//! ARM EABI dispatch and return through the shared Linux call table.
#![forbid(unsafe_code)]

use crate::answer::Answer;
use crate::entry::Decoded;
use crate::host::ArmuHostStat;
use crate::table::Run;
use crate::Proc;
pub(crate) use armuser_linux_logic::a32::{Eabi, Layout};
use armuser_linux_logic::args::{uint, Args};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::Fd;

pub(crate) fn decode(nr: u32, regs: &[u32; 16]) -> Decoded {
    let (abi, args) = Eabi::decode(nr, regs);
    Decoded {
        pc: 0,
        len: 4,
        thumb: false,
        it: 0,
        post_it: 0,
        original: u64::from(nr),
        row: abi.name().and_then(crate::table::call),
        args,
        arm: Some(abi),
    }
}

pub(crate) fn large_regular(stat: &ArmuHostStat) -> bool {
    stat.mode & 0o170000 == 0o100000 && stat.size > u64::from(i32::MAX.cast_unsigned())
}

impl Proc {
    // The remaining calls use the native row and its request parser.
    pub(crate) fn arm_special(&mut self, call: Decoded) -> Option<i64> {
        let abi = call.arm?;
        if let Some(errno) = abi.error {
            return Some(self.halt(errno.into()));
        }
        let run = match abi.layout {
            Layout::Dup2 if call.args[0] == call.args[1] => Run(Self::dup_same),
            Layout::Unknown => {
                self.abi_diagnostic.set(Some(super::Diagnostic::UnsupportedCall(uint(call.original))));
                return Some(self.halt(Errno::ENOSYS.into()));
            }
            Layout::Cacheflush => Run(Self::cacheflush),
            Layout::SetTls => Run(Self::set_tls),
            Layout::Common
            | Layout::Dup2
            | Layout::Poll
            | Layout::Time32
            | Layout::Time64
            | Layout::Iovec
            | Layout::Mremap
            | Layout::Stat64
            | Layout::Statfs64
            | Layout::SignalAction
            | Layout::Rlimit
            | Layout::Llseek
            | Layout::Seek
            | Layout::Flock
            | Layout::Id16 => return None,
        };
        Some(run.invoke(self, call.args))
    }

    fn dup_same(&mut self, [fd, ..]: Args) -> Answer {
        let fd = u64::from(Fd::parse(fd)?.get());
        self.file(fd).ok_or(Errno::EBADF)?;
        Ok(fd)
    }

    fn cacheflush(&mut self, args: Args) -> Answer {
        let range = armuser_linux_logic::a32::Flush::parse(args)?;
        if range.len != 0 {
            self.core.invalidate(range.start, range.len);
            // Shared code may also be executable at a different address.
            for (at, n) in self.mem.shared_code() {
                self.core.invalidate(at, n);
            }
        }
        Ok(0)
    }

    fn set_tls(&mut self, [tls, ..]: Args) -> Answer {
        self.core.update_arm(|s| s.tpidruro = uint(tls));
        Ok(0)
    }

    // Completion can also follow a wait. A failed result write leaves the seek in effect.
    pub(crate) fn arm_finish(&mut self, call: Decoded, result: i64) -> i64 {
        let Some(abi) = call.arm else { return result };
        let Ok(value) = u64::try_from(result) else { return result };
        self.arm_success(abi.layout, call.args, value).map_or_else(|halt| self.halt(halt), u64::cast_signed)
    }

    fn arm_success(&mut self, layout: Layout, [addr, old, new, out, ..]: Args, result: u64) -> Answer {
        match layout {
            Layout::Mremap if result != addr || new > old => {
                // Mirror destination protections only after the shared remap, including its new tail.
                let lo = result;
                let hi = lo.checked_add(crate::page_up(new)).ok_or(Errno::ENOMEM)?;
                for (start, end, seg) in self.vm.slice(lo, hi) {
                    self.mem.protect(start, end, seg.prot);
                }
            }
            Layout::Llseek => {
                self.put(out, &result.to_le_bytes()).ok_or(Errno::EFAULT)?;
                return Ok(0);
            }
            Layout::Seek if result > u64::from(i32::MAX.cast_unsigned()) => return Err(Errno::EOVERFLOW.into()),
            Layout::Rlimit if result == 0 && old == 0 => return Err(Errno::EFAULT.into()),
            Layout::Id16 => return Ok(id16_result(result)),
            Layout::Common
            | Layout::Dup2
            | Layout::Poll
            | Layout::Time32
            | Layout::Time64
            | Layout::Iovec
            | Layout::Mremap
            | Layout::Stat64
            | Layout::Statfs64
            | Layout::SignalAction
            | Layout::Rlimit
            | Layout::Seek
            | Layout::Flock
            | Layout::Cacheflush
            | Layout::SetTls
            | Layout::Unknown => {}
        }
        Ok(result)
    }

    pub(crate) fn arm_number(&self) -> Option<u64> {
        self.th.call.map(|c| c.original)
    }
    pub(crate) fn layout(&self) -> Option<Layout> {
        self.th.call.and_then(|c| c.arm).map(|abi| abi.layout)
    }
}

// Getters substitute the overflow identifier when a legacy slot is too small.
fn id16_result(id: u64) -> u64 {
    if id > 0xffff {
        65534
    } else {
        id
    }
}

#[cfg(test)]
mod tests;
