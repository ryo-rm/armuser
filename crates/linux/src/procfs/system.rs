// The files about the whole run: memory, time, processors and what the kernel is called.
use super::{Node, What, TICK_NS};
use crate::host::*;
use crate::syscall::err;
use crate::table;
use crate::thread::Wait;
use crate::Proc;

// The largest number of processors of the kernel the recordings come from (NR_CPUS 512): the highest number a processor can have.
const KERNEL_MAX: u32 = 511;
// PID_MAX_LIMIT of a 64-bit kernel: no process or thread has a number as large.
const PID_MAX: u32 = 4_194_304;
// The identity of the processor the core is (MIDR_EL1, which a guest reads with mrs).
const MIDR: u32 = 0x410f_d034;
// The core has no generic timer whose rate a kernel would derive this from.
const BOGOMIPS: &str = "100.00";
// The features in the order of their bits, as /proc/cpuinfo of an arm64 kernel names AT_HWCAP and AT_HWCAP2.
const HWCAP: &[&str] = &[
    "fp", "asimd", "evtstrm", "aes", "pmull", "sha1", "sha2", "crc32", "atomics", "fphp", "asimdhp", "cpuid", "asimdrdm", "jscvt", "fcma", "lrcpc",
    "dcpop", "sha3", "sm3", "sm4", "asimddp", "sha512", "sve", "asimdfhm", "dit", "uscat", "ilrcpc", "flagm", "ssbs", "sb", "paca", "pacg",
];
const HWCAP2: &[&str] = &[
    "dcpodp",
    "sve2",
    "sveaes",
    "svepmull",
    "svebitperm",
    "svesha3",
    "svesm4",
    "flagm2",
    "frint",
    "svei8mm",
    "svef32mm",
    "svef64mm",
    "svebf16",
    "i8mm",
    "bf16",
    "dgh",
    "rng",
    "bti",
    "mte",
    "ecv",
    "afp",
    "rpres",
];
// The same for a 32-bit process.
#[cfg(feature = "aarch32")]
const ARM_HWCAP: &[&str] = &[
    "swp",
    "half",
    "thumb",
    "26bit",
    "fastmult",
    "fpa",
    "vfp",
    "edsp",
    "java",
    "iwmmxt",
    "crunch",
    "thumbee",
    "neon",
    "vfpv3",
    "vfpv3d16",
    "tls",
    "vfpv4",
    "idiva",
    "idivt",
    "vfpd32",
    "lpae",
    "evtstrm",
    "fphp",
    "asimdhp",
    "asimddp",
    "asimdfhm",
    "asimdbf16",
    "i8mm",
];
#[cfg(feature = "aarch32")]
const ARM_HWCAP2: &[&str] = &["aes", "pmull", "sha1", "sha2", "crc32", "sb", "ssbs"];

pub(super) fn mounts() -> Vec<u8> {
    b"armuser / armuser rw 0 0\nproc /proc proc rw 0 0\nsysfs /sys sysfs ro 0 0\n".to_vec()
}
pub(super) fn mountinfo() -> Vec<u8> {
    b"1 0 0:1 / / rw - armuser armuser rw\n2 1 0:2 / /proc rw - proc proc rw\n3 1 0:3 / /sys ro - sysfs sysfs ro\n".to_vec()
}

fn names(bits: u64, table: &[&str]) -> String {
    table.iter().enumerate().filter(|(i, _)| bits & (1 << i) != 0).map(|(_, n)| format!("{n} ")).collect()
}

fn uuid(mut bytes: [u8; 16]) -> Vec<u8> {
    // Version 4, the variant of RFC 4122.
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let mut out = String::new();
    for (i, b) in bytes.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        out.push_str(&format!("{b:02x}"));
    }
    out.push('\n');
    out.into_bytes()
}

impl Proc {
    // The time since the run began, which is the uptime the guest is told of.
    pub(crate) fn uptime_ns(&self) -> u64 {
        self.h.clock(ARMU_HOST_CLOCK_MONOTONIC).saturating_sub(self.h.state().start_ns.get()).max(0) as u64
    }

    // The real time the run began.
    pub(crate) fn boot_time_ns(&self) -> i64 {
        self.h.clock(ARMU_HOST_CLOCK_REALTIME).saturating_sub(self.uptime_ns().min(i64::MAX as u64) as i64).max(0)
    }

    // The threads that run and that there are.
    fn counts(&self) -> (usize, usize) {
        let all = self.processes().flat_map(|p| p.each_thread());
        all.fold((0, 0), |(running, total), t| (running + usize::from(t.tid == self.th.tid || t.wait == Wait::None), total + 1))
    }

    pub(super) fn system_text(&self, node: Node) -> Result<Vec<u8>, i64> {
        let last_pid = self.world.next_pid.saturating_sub(1).max(self.pid);
        let processors = self.processors();
        let list = if processors == 1 { "0\n".to_string() } else { format!("0-{}\n", processors - 1) };
        let text = match node.what {
            What::Meminfo => self.meminfo(),
            What::Stat => self.stat_text(),
            What::Cpuinfo => self.cpuinfo(),
            What::Uptime => {
                let up = self.uptime_ns();
                let idle = up.saturating_mul(u64::from(processors)).saturating_sub(self.h.state().ran_ns.get());
                let seconds = |ns: u64| format!("{}.{:02}", ns / 1_000_000_000, ns / TICK_NS % 100);
                format!("{} {}\n", seconds(up), seconds(idle))
            }
            // The layer keeps no averages over time.
            What::Loadavg => {
                let (running, total) = self.counts();
                format!("0.00 0.00 0.00 {running}/{total} {last_pid}\n")
            }
            What::Version => format!("Linux version {} (armuser) #1\n", String::from_utf8_lossy(table::BASELINE_RELEASE)),
            What::Filesystems => "nodev\tproc\nnodev\tsysfs\n\tarmuser\n".to_string(),
            What::Hostname => "armuser\n".to_string(),
            What::KernelVersion => format!("{}\n", String::from_utf8_lossy(crate::syscall::UNAME_VERSION)),
            What::Osrelease => format!("{}\n", String::from_utf8_lossy(table::BASELINE_RELEASE)),
            What::Ostype => "Linux\n".to_string(),
            What::PidMax => format!("{PID_MAX}\n"),
            // A mapping with MAP_NORESERVE passes the budget, as under the heuristic of a kernel.
            What::Overcommit => "0\n".to_string(),
            What::MaxMapCount => format!("{}\n", crate::guest::MAX_AREAS),
            What::Tainted => "0\n".to_string(),
            What::PipeMaxSize => format!("{}\n", crate::events::PIPE_CAP),
            What::Uuid | What::BootId => {
                let mut bytes = [0u8; 16];
                let kept = &self.h.state().boot_id;
                if node.what == What::BootId && kept.get() != bytes {
                    bytes = kept.get();
                } else {
                    let r = self.h.random(&mut bytes);
                    if r < 0 {
                        return Err(i64::from(r));
                    }
                    if node.what == What::BootId {
                        kept.set(bytes);
                    }
                }
                return Ok(uuid(bytes));
            }
            What::Possible | What::Present | What::Online => list,
            What::Offline => "\n".to_string(),
            What::KernelMax => format!("{KERNEL_MAX}\n"),
            _ => return Err(err(ARMU_ERRNO_EINVAL)),
        };
        Ok(text.into_bytes())
    }

    fn meminfo(&self) -> String {
        let total = self.size / 1024;
        let free = self.mem.free_bytes() / 1024;
        let mapped: u64 = self.processes().flat_map(|p| p.mappings()).map(|m| (m.end - m.start) / 1024).sum();
        let rows: [(&str, u64); 23] = [
            ("MemTotal", total),
            ("MemFree", free),
            ("MemAvailable", free),
            ("Buffers", 0),
            ("Cached", 0),
            ("SwapCached", 0),
            ("Active", total - free),
            ("Inactive", 0),
            ("SwapTotal", 0),
            ("SwapFree", 0),
            ("Dirty", 0),
            ("Writeback", 0),
            ("AnonPages", total - free),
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
        let n = u64::from(self.processors());
        let user = self.h.state().ran_ns.get() / TICK_NS;
        let idle = (self.uptime_ns() / TICK_NS).saturating_mul(n).saturating_sub(user);
        let mut out = format!("cpu  {user} 0 0 {idle} 0 0 0 0 0 0\n");
        for i in 0..n {
            let share = |all: u64| all / n + u64::from(i < all % n);
            out.push_str(&format!("cpu{i} {} 0 0 {} 0 0 0 0 0 0\n", share(user), share(idle)));
        }
        let (running, _) = self.counts();
        let made = self.world.next_pid.saturating_sub(crate::proc::FIRST_PID).max(1);
        out.push_str(&format!(
            "intr 0\nctxt 0\nbtime {}\nprocesses {made}\nprocs_running {running}\nprocs_blocked 0\nsoftirq 0 0 0 0 0 0 0 0 0 0 0\n",
            self.boot_time_ns() / 1_000_000_000
        ));
        out
    }

    // One block per configured processor, in the form the class of the reading process sees.
    fn cpuinfo(&self) -> String {
        let (all, all2) = self.core.hwcaps();
        let (model, features) = crate::abi!(
            self,
            (format!("model name\t: ARMv8 Processor rev {} (v8l)\n", MIDR & 0xf), names(all & !(1 << 19), ARM_HWCAP) + &names(all2, ARM_HWCAP2)),
            {
                let (hwcap, hwcap2) = table::visible_hwcaps(all, all2);
                (String::new(), names(hwcap, HWCAP) + &names(hwcap2, HWCAP2))
            }
        );
        (0..self.processors())
            .map(|i| {
                format!(
                    "processor\t: {i}\n{model}BogoMIPS\t: {BOGOMIPS}\nFeatures\t: {features}\nCPU implementer\t: 0x{:02x}\nCPU architecture: 8\nCPU variant\t: 0x{:x}\nCPU part\t: 0x{:03x}\nCPU revision\t: {}\n\n",
                    MIDR >> 24,
                    (MIDR >> 20) & 0xf,
                    (MIDR >> 4) & 0xfff,
                    MIDR & 0xf,
                )
            })
            .collect()
    }
}
