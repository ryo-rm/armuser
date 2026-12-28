// The files below /proc/PID and /proc/PID/task/TID, each made from what the layer keeps of the process.
use super::{Node, Task, What, TICK_NS};
use crate::host::*;
use crate::report;
use crate::syscall::calls::identity_state::{self, caps, creds, Cred};
use crate::syscall::err;
use crate::thread::{Thread, Wait};
use crate::{Proc, Zombie, PAGE};

const ESRCH: i32 = 3;
const PROT_READ: u8 = 1;
const PROT_WRITE: u8 = 2;
const PROT_EXEC: u8 = 4;
const STACK: u8 = 2;
// The names of /proc/PID/limits and their units, in the order of the resources.
const LIMITS: [(&str, &str); 16] = [
    ("Max cpu time", "seconds"),
    ("Max file size", "bytes"),
    ("Max data size", "bytes"),
    ("Max stack size", "bytes"),
    ("Max core file size", "bytes"),
    ("Max resident set", "bytes"),
    ("Max processes", "processes"),
    ("Max open files", "files"),
    ("Max locked memory", "bytes"),
    ("Max address space", "bytes"),
    ("Max file locks", "locks"),
    ("Max pending signals", "signals"),
    ("Max msgqueue size", "bytes"),
    ("Max nice priority", ""),
    ("Max realtime priority", ""),
    ("Max realtime timeout", "us"),
];

// The name of a thread as status shows it.
fn escaped(comm: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &b in comm.iter().take_while(|&&b| b != 0) {
        match b {
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\\' => out.extend_from_slice(b"\\\\"),
            _ => out.push(b),
        }
    }
    out
}
pub(super) fn name_of(comm: &[u8]) -> &[u8] {
    comm.split(|&c| c == 0).next().unwrap_or_default()
}

// The Uid and Gid lines of status.
fn id_lines(c: [Cred; 2]) -> String {
    let line = |name: &str, c: Cred| format!("{name}:\t{}\t{}\t{}\t{}\n", c.real, c.eff, c.saved, c.fs);
    line("Uid", c[0]) + &line("Gid", c[1])
}

// /proc/pid/stat of a process that has ended: what is left of it, in the fields of the live form.
fn zombie_stat(z: &Zombie) -> Vec<u8> {
    let mut out = format!("{} (", z.pid).into_bytes();
    out.extend_from_slice(name_of(&z.comm));
    let own = z.cpu_ns.saturating_sub(z.children_cpu_ns) / TICK_NS;
    out.extend_from_slice(
        format!(
            ") Z {} {} {} 0 -1 0 0 0 0 0 {own} 0 {} 0 20 0 1 0 {} 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 {} 0 0 0 0 0 0 0 0 0 0 0 0 0 {}\n",
            z.ppid,
            z.pgid,
            z.sid,
            z.children_cpu_ns / TICK_NS,
            z.started_ns / TICK_NS,
            if z.clone_child { 0 } else { 17 },
            z.wstatus,
        )
        .as_bytes(),
    );
    out
}

// What a process has mapped and holds, in bytes.
struct Sizes {
    mapped: u64,
    resident: u64,
    file_resident: u64,
    text: u64,
    data: u64,
    stack: u64,
}
fn sizes(p: &Proc) -> Sizes {
    let mut s = Sizes { mapped: 0, resident: 0, file_resident: 0, text: 0, data: 0, stack: 0 };
    for m in p.mappings() {
        let (size, rss) = (m.end - m.start, p.mapping_totals(&m).0);
        s.mapped += size;
        s.resident += rss;
        if m.name.is_some() {
            s.file_resident += rss;
        }
        if m.kind == STACK {
            s.stack += size;
        } else if m.prot & PROT_EXEC != 0 {
            s.text += size;
        } else if m.prot & PROT_WRITE != 0 {
            s.data += size;
        }
    }
    s
}

impl Proc {
    // The state letter of a thread: the one whose call reads is running, one that waits sleeps.
    fn state_of(&self, t: &Thread) -> char {
        if t.tid == self.th.tid || t.wait == Wait::None {
            'R'
        } else {
            'S'
        }
    }

    // The bytes of a file of a process or of a thread, as it is now.
    pub(super) fn process_text(&self, node: Node) -> Result<Vec<u8>, i64> {
        let id = if node.tid != 0 { node.tid } else { node.pid };
        let (p, t) = match self.task(id).ok_or(err(ESRCH))? {
            Task::Live(p, t) => (p, t),
            Task::Zombie(z) => {
                return match node.what {
                    What::PidStat => Ok(zombie_stat(z)),
                    What::Status => {
                        let mut out = b"Name:\t".to_vec();
                        out.extend_from_slice(&escaped(&z.comm));
                        out.extend_from_slice(
                            format!("\nState:\tZ (zombie)\nTgid:\t{0}\nPid:\t{0}\nPPid:\t{1}\n{2}Threads:\t1\n", z.pid, z.ppid, id_lines(z.ids))
                                .as_bytes(),
                        );
                        Ok(out)
                    }
                    What::Comm => Ok([name_of(&z.comm), b"\n"].concat()),
                    What::Cmdline => Ok(Vec::new()),
                    _ => Err(err(ESRCH)),
                };
            }
        };
        Ok(match node.what {
            What::Cmdline if p.args.is_empty() => p.psargs.iter().copied().chain([0]).collect(),
            What::Cmdline => p.args.to_vec(),
            What::Environ => self.inspected(p.pid)?.env.to_vec(),
            What::Auxv => self.inspected(p.pid)?.auxv.clone(),
            What::Comm => [name_of(&t.comm), b"\n"].concat(),
            What::Cgroup => b"0::/\n".to_vec(),
            // The one user namespace: every id is itself.
            What::UidMap | What::GidMap => b"         0          0 4294967295\n".to_vec(),
            What::Mounts => super::system::mounts(),
            What::Mountinfo => super::system::mountinfo(),
            What::Maps => {
                self.inspected(p.pid)?;
                self.maps_text(p)
            }
            What::Smaps => {
                self.inspected(p.pid)?;
                self.smaps_text(p)
            }
            What::Limits => limits_text(p),
            What::PidStat => self.stat_line(p, t, node.tid != 0),
            What::Statm => {
                let s = sizes(p);
                let pages = |bytes: u64| bytes / PAGE;
                format!("{} {} {} {} 0 {} 0\n", pages(s.mapped), pages(s.resident), pages(s.file_resident), pages(s.text), pages(s.data + s.stack))
                    .into_bytes()
            }
            What::Status => self.status_text(p, t),
            What::FdInfo => {
                self.inspected(p.pid)?;
                let f = p.file(u64::from(node.n)).ok_or(err(ARMU_ERRNO_ENOENT))?;
                let cloexec = p.fds.get(node.n as usize).is_some_and(|d| d.cloexec);
                let flags = f.status.get() | if cloexec { 0o2000000 } else { 0 };
                let ino = self.file_stat(f).map_or(0, |s| s.ino);
                format!("pos:\t{}\nflags:\t0{:o}\nmnt_id:\t1\nino:\t{}\n", f.pos.get(), flags, ino).into_bytes()
            }
            _ => return Err(err(ARMU_ERRNO_EINVAL)),
        })
    }

    // proc(5), /proc/pid/stat: the 52 fields. What the layer does not tell apart or keep is 0.
    fn stat_line(&self, p: &Proc, t: &Thread, thread: bool) -> Vec<u8> {
        let s = sizes(p);
        let cpu = |ns: u64| ns / TICK_NS;
        let nice = i64::from(identity_state::nice(p));
        let mut out = format!("{} (", if thread { t.tid } else { p.pid }).into_bytes();
        out.extend_from_slice(name_of(&t.comm));
        out.extend_from_slice(
            format!(
                ") {} {} {} {} 0 -1 0 0 0 0 0 {} 0 {} 0 {} {nice} {} 0 {} {} {} {} 0 0 0 0 0 0 0 0 0 0 0 0 {} 0 0 0 0 0 0 0 0 {} 0 0 0 0 0\n",
                self.state_of(t),
                p.ppid,
                p.pgid,
                p.sid,
                cpu(if thread { t.cpu_ns } else { p.cpu_ns }),
                cpu(p.children_cpu_ns),
                20 + nice,
                p.threads(),
                p.started_ns / TICK_NS,
                s.mapped,
                s.resident / PAGE,
                identity_state::limit(p, 5).0,
                if p.clone_child { 0 } else { 17 },
                p.brk_lo,
            )
            .as_bytes(),
        );
        out
    }

    // proc(5), /proc/pid/status: the lines the layer has the state for, in the order of a kernel.
    fn status_text(&self, p: &Proc, t: &Thread) -> Vec<u8> {
        let c = creds(p);
        let s = sizes(p);
        let kb = |bytes: u64| format!("{:8} kB", bytes / 1024);
        let state = if self.state_of(t) == 'R' { "R (running)" } else { "S (sleeping)" };
        let groups: String = identity_state::groups(p).iter().map(|g| format!("{g} ")).collect();
        let mut ignored = 0u64;
        let mut caught = 0u64;
        for (sig, action) in (0u32..).zip(&p.sigactions).skip(1) {
            let handler = action.get(..8).and_then(|h| h.try_into().ok()).map_or(0, u64::from_le_bytes);
            match handler {
                0 => {}
                1 => ignored |= 1 << (sig - 1),
                _ => caught |= 1 << (sig - 1),
            }
        }
        let processors = self.processors();
        // Groups of 32 processors, the highest first.
        let top = (!processors.is_multiple_of(32)).then(|| format!("{:x}", (1u32 << (processors % 32)) - 1));
        let mask = top.into_iter().chain((0..processors / 32).map(|_| "ffffffff".to_string())).collect::<Vec<_>>().join(",");
        let list = if processors == 1 { "0".to_string() } else { format!("0-{}", processors - 1) };
        let sets = caps(p);
        let peak = p.mem.peak_bytes().max(s.resident);
        let mut out = b"Name:\t".to_vec();
        out.extend_from_slice(&escaped(&t.comm));
        out.extend_from_slice(
            format!(
                "\nUmask:\t{:04o}\nState:\t{state}\nTgid:\t{}\nNgid:\t0\nPid:\t{}\nPPid:\t{}\nTracerPid:\t0\n{}FDSize:\t{}\nGroups:\t{groups}\n",
                p.umask,
                p.pid,
                t.tid,
                p.ppid,
                id_lines(c),
                p.fds.len().max(64),
            )
            .as_bytes(),
        );
        out.extend_from_slice(
            format!(
                "VmSize:\t{}\nVmLck:\t{}\nVmHWM:\t{}\nVmRSS:\t{}\nVmData:\t{}\nVmStk:\t{}\nVmExe:\t{}\nThreads:\t{}\n",
                kb(s.mapped),
                kb(0),
                kb(peak),
                kb(s.resident),
                kb(s.data),
                kb(s.stack),
                kb(s.text),
                p.threads(),
            )
            .as_bytes(),
        );
        out.extend_from_slice(
            format!(
                "SigPnd:\t{:016x}\nShdPnd:\t{:016x}\nSigBlk:\t{:016x}\nSigIgn:\t{ignored:016x}\nSigCgt:\t{caught:016x}\nCapInh:\t{:016x}\nCapPrm:\t{:016x}\nCapEff:\t{:016x}\nCapBnd:\t{:016x}\nCapAmb:\t{:016x}\nNoNewPrivs:\t{}\nCpus_allowed:\t{mask}\nCpus_allowed_list:\t{list}\n",
                t.pending,
                p.pending,
                t.sigmask,
                sets.inheritable,
                sets.permitted,
                sets.effective,
                sets.bounding,
                sets.ambient,
                u8::from(p.no_new_privs),
            )
            .as_bytes(),
        );
        out
    }

    // proc(5), /proc/pid/maps.
    fn maps_text(&self, p: &Proc) -> Vec<u8> {
        let mut out = Vec::new();
        for m in p.mappings() {
            self.maps_line(&m, &mut out);
        }
        out
    }

    // proc(5), /proc/pid/smaps: the line of maps and the sizes the memory report has. A field the layer cannot tell is left out, and so are
    // Shared_Clean and Shared_Dirty: a fork copies here, so no number would be what a kernel says of pages a parent and its child share.
    fn smaps_text(&self, p: &Proc) -> Vec<u8> {
        let mut out = Vec::new();
        for m in p.mappings() {
            self.maps_line(&m, &mut out);
            let (rss, dirty) = p.mapping_totals(&m);
            let fields = [
                ("Size", Some(m.end - m.start)),
                ("KernelPageSize", Some(PAGE)),
                ("MMUPageSize", Some(PAGE)),
                ("Rss", Some(rss)),
                ("Pss", (!m.shared).then_some(rss)),
                ("Private_Clean", (dirty != report::UNKNOWN).then(|| rss.saturating_sub(dirty))),
                ("Private_Dirty", (dirty != report::UNKNOWN).then_some(dirty)),
                ("Swap", Some(0)),
            ];
            for (name, bytes) in fields {
                if let Some(bytes) = bytes {
                    out.extend_from_slice(format!("{:<16}{:>8} kB\n", format!("{name}:"), bytes / 1024).as_bytes());
                }
            }
        }
        out
    }

    // The device is that of every file the layer's stat reports.
    fn maps_line(&self, m: &report::Mapping, out: &mut Vec<u8>) {
        let flag = |bit: u8, c: char| if m.prot & bit != 0 { c } else { '-' };
        // A shared object is what a kernel calls a deleted file of zeros.
        let file = m.name.is_some() || m.object != 0;
        let ino = m.name.as_deref().map_or_else(
            || m.shown.as_ref().map_or(m.object, |s| s.0),
            |name| {
                let mut s = ArmuHostStat::default();
                if self.h.stat(name, 0, &mut s) >= 0 {
                    s.ino
                } else {
                    0
                }
            },
        );
        let line = format!(
            "{:08x}-{:08x} {}{}{}{} {:08x} {} {} ",
            m.start,
            m.end,
            flag(PROT_READ, 'r'),
            flag(PROT_WRITE, 'w'),
            flag(PROT_EXEC, 'x'),
            if m.shared { 's' } else { 'p' },
            if file { m.offset } else { 0 },
            if file { "00:01" } else { "00:00" },
            ino,
        );
        let name: &[u8] = match &m.shown {
            Some((_, name)) => name,
            None if m.object != 0 => b"/dev/zero (deleted)",
            None => Proc::mapping_name(m),
        };
        out.extend_from_slice(line.as_bytes());
        if !name.is_empty() {
            out.resize(out.len() + 73usize.saturating_sub(line.len()), b' ');
            for &c in name {
                match c {
                    b'\n' => out.extend_from_slice(b"\\012"),
                    _ => out.push(c),
                }
            }
        }
        out.push(b'\n');
    }
}

fn limits_text(p: &Proc) -> Vec<u8> {
    let show = |v: u64| if v == u64::MAX { "unlimited".to_string() } else { v.to_string() };
    let mut out = format!("{:<25} {:<20} {:<20} {:<10}\n", "Limit", "Soft Limit", "Hard Limit", "Units");
    for (resource, (name, unit)) in LIMITS.iter().enumerate() {
        let (soft, hard) = identity_state::limit(p, resource);
        let unit = if unit.is_empty() { String::new() } else { format!("{unit:<10}") };
        out.push_str(&format!("{name:<25} {:<20} {:<20} {unit}\n", show(soft), show(hard)));
    }
    out.into_bytes()
}
