#![forbid(unsafe_code)]

mod cpu;
#[cfg(test)]
mod tests;

use super::{Node, SystemFile, TICK_NS};
use crate::host::{ARMU_HOST_CLOCK_MONOTONIC, ARMU_HOST_CLOCK_REALTIME};
use crate::table;
use crate::thread::Wait;
use crate::Proc;
use alloc::collections::BTreeSet;
use alloc::rc::Rc;
use core::fmt::Write;
use core::num::NonZeroU64;

// The largest number of processors of the kernel the recordings come from (NR_CPUS 512): the highest number a processor can have.
const KERNEL_MAX: u32 = 511;
pub(super) fn mounts() -> Vec<u8> {
    b"armuser / armuser rw 0 0\nproc /proc proc rw 0 0\nsysfs /sys sysfs ro 0 0\n".to_vec()
}
pub(super) fn mountinfo() -> Vec<u8> {
    b"1 0 0:1 / / rw - armuser armuser rw\n2 1 0:2 / /proc rw - proc proc rw\n3 1 0:3 / /sys ro - sysfs sysfs ro\n".to_vec()
}

fn uuid(bytes: [u8; 16]) -> Vec<u8> {
    let mut out = String::with_capacity(37);
    for (i, byte) in bytes.into_iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            out.push('-')
        }
        // RFC 4122 version 4 and variant bits belong to the text, not the stored random bytes.
        let b = match i {
            6 => byte & 0x0f | 0x40,
            8 => byte & 0x3f | 0x80,
            _ => byte,
        };
        let _ = write!(out, "{b:02x}");
    }
    out.push('\n');
    out.into_bytes()
}

impl Proc {
    // The time since the run began, which is the uptime the guest is told of.
    pub(crate) fn uptime_ns(&self) -> u64 {
        self.h.clock(ARMU_HOST_CLOCK_MONOTONIC).saturating_sub(self.h.state().start_ns.get()).max(0).cast_unsigned()
    }

    // The real time the run began.
    pub(crate) fn boot_time_ns(&self) -> i64 {
        self.h.clock(ARMU_HOST_CLOCK_REALTIME).saturating_sub(i64::try_from(self.uptime_ns()).unwrap_or(i64::MAX)).max(0)
    }

    // The threads that run and that there are.
    fn counts(&self) -> (usize, usize) {
        let all = self.processes().flat_map(|p| p.each_thread().map(move |t| (p, t)));
        all.fold((0usize, 0usize), |(running, total), (p, t)| {
            let runs = p.in_rotation() && (t.tid == self.th.tid || t.wait == Wait::None);
            (running.saturating_add(usize::from(runs)), total.saturating_add(1))
        })
    }

    // Only the random callback can fail. Preserve its signed result for the read adapter.
    pub(super) fn system_text(&self, node: Node, field: SystemFile) -> Result<Vec<u8>, i32> {
        use SystemFile::*;
        let text = match field {
            CoreId | CoreList => format!("{}\n", node.n),
            PackageId | ClusterId | Overcommit | Tainted => "0\n".to_string(),
            PackageList | Possible | Present | Online => self.cpu_list() + "\n",
            CoreMask => self.cpu_mask(Some(node.n)) + "\n",
            PackageMask => self.cpu_mask(None) + "\n",
            Offline | BootArgs => "\n".to_string(),
            KernelMax => format!("{KERNEL_MAX}\n"),
            Meminfo => self.meminfo(),
            Stat => self.stat_text(),
            Cpuinfo => self.cpuinfo(),
            Uptime => self.uptime_text(),
            Loadavg => self.loadavg(),
            Version => format!("Linux version {} (armuser) #1\n", String::from_utf8_lossy(table::BASELINE_RELEASE)),
            Filesystems => "nodev\tproc\nnodev\tsysfs\n\tarmuser\n".to_string(),
            Hostname => "armuser\n".to_string(),
            KernelVersion => format!("{}\n", String::from_utf8_lossy(crate::syscall::UNAME_VERSION)),
            Osrelease => format!("{}\n", String::from_utf8_lossy(table::BASELINE_RELEASE)),
            Ostype => "Linux\n".to_string(),
            Devices => "Character devices:\n  1 mem\n  5 /dev/tty\n  5 /dev/ptmx\n136 pts\n\nBlock devices:\n".to_string(),
            Setting(value) => format!("{value}\n"),
            FileCount => self.file_count(),
            PidMax => format!("{}\n", crate::proc::PID_LIMIT),
            MaxMapCount => format!("{}\n", crate::guest::MAX_AREAS),
            PipeMaxSize => format!("{}\n", crate::events::PIPE_CAP),
            Uuid | BootId => return self.random_id(field),
        };
        Ok(text.into_bytes())
    }

    fn uptime_text(&self) -> String {
        let up = self.uptime_ns();
        let idle = up.saturating_mul(u64::from(self.processors())).saturating_sub(self.h.state().ran_ns.get());
        let seconds = |ns: u64| format!("{}.{:02}", ns / 1_000_000_000, ns / TICK_NS % 100);
        format!("{} {}\n", seconds(up), seconds(idle))
    }

    fn loadavg(&self) -> String {
        let last_pid = self.world.tasks.last_pid;
        let (running, total) = self.counts();
        format!("0.00 0.00 0.00 {running}/{total} {last_pid}\n")
    }

    fn file_count(&self) -> String {
        let files: BTreeSet<_> = self.processes().flat_map(|p| &p.fds).filter_map(|fd| fd.file.as_ref().map(Rc::as_ptr)).collect();
        format!("{}\t0\t{}\n", files.len(), super::FILE_MAX)
    }

    fn random_id(&self, field: SystemFile) -> Result<Vec<u8>, i32> {
        let mut bytes = [0u8; 16];
        let kept = &self.h.state().boot_id;
        if field == SystemFile::BootId && kept.get() != bytes {
            return Ok(uuid(kept.get()));
        }
        let raw = self.h.random(&mut bytes);
        if raw < 0 {
            return Err(raw);
        }
        if field == SystemFile::BootId {
            kept.set(bytes)
        }
        Ok(uuid(bytes))
    }

    pub(crate) fn reported_memory(&self) -> (u64, u64) {
        match self.h.state().reported_memory_bytes {
            0 => (self.size, self.mem.free_bytes()),
            total => (total, total.saturating_sub(self.mem.held_bytes())),
        }
    }

    fn meminfo(&self) -> String {
        let (total, free) = self.reported_memory();
        let (total, free) = (total / 1024, free / 1024);
        let mapped: u64 = self.processes().flat_map(|p| p.mappings()).map(|m| m.end.saturating_sub(m.start) / 1024).fold(0, u64::saturating_add);
        let rows: [(&str, u64); 23] = [
            ("MemTotal", total),
            ("MemFree", free),
            ("MemAvailable", free),
            ("Buffers", 0),
            ("Cached", 0),
            ("SwapCached", 0),
            ("Active", total.saturating_sub(free)),
            ("Inactive", 0),
            ("SwapTotal", 0),
            ("SwapFree", 0),
            ("Dirty", 0),
            ("Writeback", 0),
            ("AnonPages", total.saturating_sub(free)),
            ("Mapped", 0),
            ("Shmem", 0),
            ("KReclaimable", 0),
            ("Slab", 0),
            ("SReclaimable", 0),
            ("SUnreclaim", 0),
            ("KernelStack", 0),
            ("PageTables", 0),
            ("CommitLimit", total),
            ("Committed_AS", mapped),
        ];
        rows.iter().map(|(name, kb)| format!("{:<16}{kb:>8} kB\n", format!("{name}:"))).collect()
    }

    // The processors in ticks of 10 ms: the time the threads have run as user time and the rest of the time since the run began as idle time, shared
    // evenly, as the layer does not keep which processor ran what. It tells no system or wait time apart.
    fn stat_text(&self) -> String {
        let n = NonZeroU64::new(u64::from(self.processors())).unwrap_or(NonZeroU64::MIN);
        let user = self.h.state().ran_ns.get() / TICK_NS;
        let idle = (self.uptime_ns() / TICK_NS).saturating_mul(n.get()).saturating_sub(user);
        let mut out = format!("cpu  {user} 0 0 {idle} 0 0 0 0 0 0\n");
        for i in 0..n.get() {
            let share = |all: u64| (all / n).saturating_add(u64::from(i < all % n));
            out.push_str(&format!("cpu{i} {} 0 0 {} 0 0 0 0 0 0\n", share(user), share(idle)));
        }
        let (running, _) = self.counts();
        let made = self.world.tasks.created;
        out.push_str(&format!(
            "intr 0\nctxt 0\nbtime {}\nprocesses {made}\nprocs_running {running}\nprocs_blocked 0\nsoftirq 0 0 0 0 0 0 0 0 0 0 0\n",
            self.boot_time_ns() / 1_000_000_000
        ));
        out
    }
}
