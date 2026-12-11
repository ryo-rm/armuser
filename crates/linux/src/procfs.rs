// The files a program reads to learn about its process and the processor, which the layer answers itself: a host has no kernel to ask, and what its own
// /proc says would be the host's. Each is rebuilt at every open, from what the layer knows, and holds only the fields a kernel prints that the layer
// has: a field it cannot give is left out, as no program takes a made-up one for a measurement. The formats are those recorded in
// tests/e2e/linux/expected/procfs.txt.
use crate::host::*;
use crate::syscall::calls::handles_state::Answer;
use crate::syscall::calls::identity_state::creds;
use crate::Proc;

const TICK_NS: u64 = 10_000_000; // USER_HZ is 100, as AT_CLKTCK and times() say
const ENODEV: i32 = 19;
const PROC_SUPER_MAGIC: u64 = 0x9fa0;
const SYSFS_MAGIC: u64 = 0x6265_6572;
// The size sysfs reports for every file: one page.
const SYSFS_SIZE: u64 = 4096;
// The largest number of processors of the kernel the recordings come from (NR_CPUS 512): the highest number a processor can have.
const KERNEL_MAX: &str = "511\n";
const CPU: &[u8] = b"/sys/devices/system/cpu/";

pub(crate) struct File {
    pub text: Vec<u8>,
    pub answer: Answer,
    // sysfs files refuse a write at open (EACCES); a file of /proc opens and fails the write.
    pub read_only_at_open: bool,
}

impl Proc {
    // The file the layer answers for an absolute path, or None for a path the host has.
    pub(crate) fn procfs_file(&self, path: &[u8]) -> Option<File> {
        if let Some(name) = path.strip_prefix(CPU) {
            let processors = self.h.state().processors.get().max(1);
            let text = match name {
                b"possible" | b"present" | b"online" if processors == 1 => "0\n".to_string(),
                b"possible" | b"present" | b"online" => format!("0-{}\n", processors - 1),
                b"kernel_max" => KERNEL_MAX.to_string(),
                _ => return None,
            };
            return Some(File {
                text: text.into_bytes(),
                answer: Answer { size: SYSFS_SIZE, uid: 0, gid: 0, magic: SYSFS_MAGIC, write_errno: ARMU_ERRNO_EIO, map_errno: ENODEV },
                read_only_at_open: true,
            });
        }
        let rest = path.strip_prefix(b"/proc/")?;
        let mine = self.pid.to_string();
        let (who, name) = match rest.iter().position(|&c| c == b'/') {
            Some(i) => (rest.get(..i)?, rest.get(i + 1..)?),
            None => (rest, &b""[..]),
        };
        let text = if who == b"stat" && name.is_empty() {
            self.stat_text()
        } else if (who == b"self" || who == mine.as_bytes()) && name == b"status" {
            let c = creds(self);
            return Some(File {
                text: self.status_text(),
                answer: Answer { size: 0, uid: c[0].eff, gid: c[1].eff, magic: PROC_SUPER_MAGIC, write_errno: ARMU_ERRNO_EINVAL, map_errno: ENODEV },
                read_only_at_open: false,
            });
        } else {
            return None;
        };
        Some(File {
            text: text.into_bytes(),
            answer: Answer { size: 0, uid: 0, gid: 0, magic: PROC_SUPER_MAGIC, write_errno: ARMU_ERRNO_EIO, map_errno: ARMU_ERRNO_EIO },
            read_only_at_open: false,
        })
    }

    // /proc/PID/status of this process, the lines of a kernel in its order.
    fn status_text(&self) -> Vec<u8> {
        let c = creds(self);
        let leader = self.each_thread().find(|t| t.tid == self.pid).unwrap_or(&self.th);
        let mut name = Vec::new();
        for &b in leader.comm.iter().take_while(|&&b| b != 0) {
            match b {
                b'\n' => name.extend_from_slice(b"\\n"),
                b'\\' => name.extend_from_slice(b"\\\\"),
                _ => name.push(b),
            }
        }
        let mapped: u64 = self.mappings().iter().map(|m| m.end - m.start).sum();
        let resident: u64 = self.mappings().iter().map(|m| self.mapping_totals(m).0).sum();
        let ids = |v: [u32; 4]| format!("{}\t{}\t{}\t{}", v[0], v[1], v[2], v[3]);
        let mut out = b"Name:\t".to_vec();
        out.extend_from_slice(&name);
        out.extend_from_slice(
            format!(
                "\nUmask:\t{:04o}\nState:\tR (running)\nTgid:\t{pid}\nPid:\t{pid}\nPPid:\t{}\nTracerPid:\t0\nUid:\t{}\nGid:\t{}\nVmSize:\t{:8} kB\nVmHWM:\t{:8} kB\nVmRSS:\t{:8} kB\nThreads:\t{}\n",
                self.umask,
                self.ppid,
                ids([c[0].real, c[0].eff, c[0].saved, c[0].fs]),
                ids([c[1].real, c[1].eff, c[1].saved, c[1].fs]),
                mapped / 1024,
                self.mem.peak_bytes().max(resident) / 1024,
                resident / 1024,
                self.each_thread().count(),
                pid = self.pid,
            )
            .as_bytes(),
        );
        out
    }

    // /proc/stat: the one processor in ticks of 10 ms, the whole of the time the threads have run as user time and the rest of the monotonic clock as idle
    // time, then the boot time. The layer tells no system or wait time apart.
    fn stat_text(&self) -> String {
        let now = self.h.clock(ARMU_HOST_CLOCK_MONOTONIC).max(0) as u64;
        let user = self.h.state().ran_ns.get() / TICK_NS;
        let idle = (now / TICK_NS).saturating_sub(user);
        let boot = (self.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0) as u64).saturating_sub(now) / 1_000_000_000;
        format!("cpu  {user} 0 0 {idle} 0 0 0 0 0 0\ncpu0 {user} 0 0 {idle} 0 0 0 0 0 0\nbtime {boot}\n")
    }
}
