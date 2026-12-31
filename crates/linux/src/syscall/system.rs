#![forbid(unsafe_code)]

use super::*;
use crate::answer::{signed_answer, Answer, Halt};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{byte_count, Buffer};

impl Proc {
    pub(super) fn uname(&mut self, addr: u64) -> Answer {
        // struct utsname: sysname, nodename, release, version, machine, domainname
        // A 32-bit program is named the machine a kernel names under the personality of a 32-bit system (PER_LINUX32), as AT_PLATFORM is "v8l".
        let machine: &[u8] = crate::abi!(self, b"armv8l", b"aarch64");
        let fields: [&[u8]; 6] = [b"Linux", b"armuser", table::BASELINE_RELEASE, UNAME_VERSION, machine, b"(none)"];
        let mut u = [0u8; 6 * 65];
        for (field, f) in u.as_chunks_mut::<65>().0.iter_mut().zip(fields) {
            if let Some(d) = field.get_mut(..f.len()) {
                d.copy_from_slice(f);
            }
        }
        if self.put(addr, &u).is_some() {
            Ok(0)
        } else {
            Err(Errno::EFAULT.into())
        }
    }

    // sched_getparam: every process runs with the ordinary policy and priority 0.
    pub(super) fn sched_getparam(&mut self, pid: i32, addr: u64) -> Answer {
        if addr == 0 || pid < 0 {
            return Err(Errno::EINVAL.into());
        }
        if pid != 0 && i64::from(pid) != self.pid && i64::from(pid) != self.th.tid {
            return Err(self.limit_halt("sched_getparam", "of another process", ""));
        }
        if self.put(addr, &0u32.to_le_bytes()).is_some() {
            Ok(0)
        } else {
            Err(Errno::EFAULT.into())
        }
    }

    // sched_getscheduler: the ordinary policy.
    pub(super) fn sched_getscheduler(&self, pid: i32) -> Answer {
        if pid < 0 {
            return Err(Errno::EINVAL.into());
        }
        if pid != 0 && i64::from(pid) != self.pid && i64::from(pid) != self.th.tid {
            return Err(self.limit_halt("sched_getscheduler", "of another process", ""));
        }
        Ok(0)
    }

    pub(super) fn sync(&mut self, fd: u64) -> Answer {
        let f = self.data_file(fd).ok_or(Errno::EBADF)?;
        if f.memfd().is_some() {
            return Ok(0);
        }
        if f.pipe.is_some() || f.special.is_some() {
            return Err(Errno::EINVAL.into());
        }
        self.settle_file(&f)?;
        Ok(0)
    }

    pub(super) fn getrandom(&mut self, Buffer { addr, len: n }: Buffer, flags: u32) -> Answer {
        // GRND_NONBLOCK, GRND_RANDOM and GRND_INSECURE change nothing here: the host never blocks and its bytes are always secure.
        Self::check_arg("getrandom", "flags", u64::from(flags))?;
        if flags & 6 == 6 {
            return Err(Errno::EINVAL.into()); // GRND_RANDOM with GRND_INSECURE
        }
        // The bytes go out in pieces. Where the memory that takes them ends, the call ends with the count so far, as a short copy does in Linux.
        let n = n.min(u64::from(i32::MAX.cast_unsigned()));
        let mut buf = [0u8; 256];
        let mut done = 0u64;
        while done < n {
            let Some(window) = buf.get_mut(..usize::try_from(n.saturating_sub(done).min(256)).unwrap_or(256)) else { break };
            let r = self.h.random(window);
            if r < 0 {
                return Err(Halt::from_error(i64::from(r)));
            }
            let efault = if done != 0 { Ok(done) } else { Err(Errno::EFAULT.into()) };
            let Some(at) = addr.checked_add(done) else { return efault };
            self.grow_down(at);
            let fit = self.mem.reach_to_write(at, byte_count(window.len()));
            let Some(bytes) = window.get(..usize::try_from(fit).unwrap_or(usize::MAX)).filter(|b| !b.is_empty()) else { return efault };
            if self.put(at, bytes).is_none() {
                return efault;
            }
            done = done.saturating_add(fit);
            if fit < byte_count(window.len()) {
                break;
            }
        }
        Ok(done)
    }

    // mincore: which pages are in memory. A page of a lazy area is once it was touched, as a kernel reports it; a page of the direct region that
    // a mapping holds reports 1, where a kernel reports 0 for a page of a new anonymous mapping that nothing has touched, and a page of a
    // reservation that mprotect has not opened reports 0, as a kernel does and as the memory report counts it. The range must be mapped, and the
    // vector writable.
    pub(super) fn mincore(&mut self, Buffer { addr, len }: Buffer, vec: u64) -> Answer {
        if !addr.is_multiple_of(PAGE) {
            return Err(Errno::EINVAL.into());
        }
        if len == 0 {
            return Ok(0);
        }
        let Some(end) = addr.checked_add(len).and_then(|e| e.checked_add(PAGE - 1)).map(|e| e & !(PAGE - 1)) else {
            return Err(Errno::ENOMEM.into());
        };
        if !self.mapped(addr, end) {
            return Err(Errno::ENOMEM.into());
        }
        // A lazy area can be larger than any buffer: the vector is written in pieces.
        let (pages, mut done) = (end.saturating_sub(addr) / PAGE, 0u64);
        let mut piece = vec![0u8; usize::try_from(pages.min(65536)).unwrap_or(65536)];
        while done < pages {
            let n = usize::try_from(pages.saturating_sub(done).min(65536)).unwrap_or(65536);
            let Some(part) = piece.get_mut(..n) else { return Err(Errno::EFAULT.into()) };
            self.mem.resident_into(addr.saturating_add(done.saturating_mul(PAGE)), part);
            let Some(at) = vec.checked_add(done) else { return Err(Errno::EFAULT.into()) };
            if self.put(at, piece.get(..n).unwrap_or_default()).is_none() {
                return Err(Errno::EFAULT.into());
            }
            done = done.saturating_add(byte_count(n));
        }
        Ok(0)
    }

    pub(super) fn sysinfo(&mut self, addr: u64) -> Answer {
        let up = self.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
        if up < 0 {
            return signed_answer(up);
        }
        let up = up.saturating_sub(self.h.state().start_ns.get()).max(0);
        let threads: usize = self.processes().fold(0usize, |n, p| n.saturating_add(p.threads()));
        let mut k = [0u8; 112]; // struct sysinfo of a 64-bit kernel
        put_u64(&mut k, 0, up.cast_unsigned().div_ceil(1_000_000_000)); // uptime
        let (total, free) = self.reported_memory();
        put_u64(&mut k, 32, total); // totalram
        put_u64(&mut k, 40, free); // freeram
        put_u64(&mut k, 80, byte_count(threads)); // procs (16 bits at byte 80)
        put_u64(&mut k, 104, 1); // mem_unit (32 bits at byte 104)
        if crate::abi!(self, self.put(addr, &crate::a32::layout::sysinfo(&k)), self.put(addr, &k)).is_some() {
            Ok(0)
        } else {
            Err(Errno::EFAULT.into())
        }
    }

    // sched_getaffinity: the processors of the configuration, at most 64, which a kernel answers with a mask of one word.
    pub(super) fn sched_getaffinity(&mut self, pid: i64, Buffer { addr: mask, len: size }: Buffer) -> Answer {
        if pid != 0 && pid != self.pid && pid != self.th.tid {
            return Err(self.limit_halt("sched_getaffinity", "of another process", ""));
        }
        let processors = u64::from(self.h.state().processors.get().clamp(1, 64));
        // The mask is counted in the words of the guest: a 32-bit one takes a multiple of four bytes, and a kernel writes at most one word of 64 bits.
        if !size.is_multiple_of(crate::abi!(self, 4u64, 8u64)) || size.saturating_mul(8) < processors {
            return Err(Errno::EINVAL.into());
        }
        let n = size.min(8);
        let bytes = (u64::MAX >> 64u64.saturating_sub(processors)).to_le_bytes();
        let count = usize::try_from(n).unwrap_or(8);
        if bytes.get(..count).and_then(|part| self.put(mask, part)).is_none() {
            return Err(Errno::EFAULT.into());
        }
        Ok(n)
    }
}
