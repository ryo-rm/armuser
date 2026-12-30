#![forbid(unsafe_code)]

mod maps;
mod net;
mod status;
#[cfg(test)]
mod tests;

use super::{Field, Node, Task, TICK_NS};
use crate::syscall::calls::identity_state::{self, creds, Cred};
use crate::thread::{Thread, Wait};
use crate::{Proc, Zombie, PAGE};
use armuser_linux_logic::errno::Errno;
use maps::sizes;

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

// status escapes newlines and backslashes. stat preserves the original bytes.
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
fn id_lines([user, group]: [Cred; 2]) -> String {
    let line = |name: &str, c: Cred| format!("{name}:\t{}\t{}\t{}\t{}\n", c.real, c.eff, c.saved, c.fs);
    line("Uid", user) + &line("Gid", group)
}

// /proc/pid/stat of a process that has ended: what is left of it, in the fields of the live form.
fn zombie_stat(z: &Zombie) -> Vec<u8> {
    let mut out = format!("{} (", z.pid).into_bytes();
    out.extend_from_slice(name_of(&z.comm));
    let own = z.cpu_ns.saturating_sub(z.children_cpu_ns) / TICK_NS;
    out.extend_from_slice(
        format!(
            ") Z {} {} {} 0 -1 4 0 0 0 0 {own} 0 {} 0 20 0 1 0 {} 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 {} 0 0 0 0 0 0 0 0 0 0 0 0 0 {}\n",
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

fn zombie_text(z: &Zombie, field: Field) -> Result<Vec<u8>, Errno> {
    match field {
        Field::PidStat => Ok(zombie_stat(z)),
        Field::Status => {
            let mut out = b"Name:\t".to_vec();
            out.extend_from_slice(&escaped(&z.comm));
            out.extend_from_slice(
                format!("\nState:\tZ (zombie)\nTgid:\t{0}\nPid:\t{0}\nPPid:\t{1}\n{2}Threads:\t1\n", z.pid, z.ppid, id_lines(z.ids)).as_bytes(),
            );
            Ok(out)
        }
        Field::Comm => Ok([name_of(&z.comm), b"\n"].concat()),
        Field::Cmdline => Ok(Vec::new()),
        Field::Unix => Err(Errno::ENOENT),
        Field::Environ
        | Field::Auxv
        | Field::Cgroup
        | Field::UidMap
        | Field::GidMap
        | Field::Mounts
        | Field::Mountinfo
        | Field::Maps
        | Field::Smaps
        | Field::Limits
        | Field::Statm
        | Field::FdInfo => Err(Errno::ESRCH),
    }
}

impl Proc {
    // The state letter of a thread: the one whose call reads is running, one that waits sleeps.
    fn state_of(&self, p: &Proc, t: &Thread) -> char {
        if !p.in_rotation() {
            return 'T';
        }
        if t.tid == self.th.tid || t.wait == Wait::None {
            'R'
        } else {
            'S'
        }
    }

    // The bytes of a file of a process or of a thread, as it is now.
    pub(super) fn process_text(&self, node: Node, field: Field, charged: u64) -> Result<Vec<u8>, Errno> {
        // An open socket table refers to the run's network namespace, even after the named task exits.
        let (p, t) = if field == Field::Unix {
            (self, self.th.as_ref())
        } else {
            let id = if node.tid != 0 { node.tid } else { node.pid };
            match self.task(id).ok_or(Errno::ESRCH)? {
                Task::Live(p, t) => (p, t),
                Task::Zombie(z) => return zombie_text(z, field),
            }
        };
        Ok(match field {
            Field::Cmdline if p.args.is_empty() => p.psargs.iter().copied().chain([0]).collect(),
            Field::Cmdline => p.args.to_vec(),
            Field::Environ => self.inspected(p.pid)?.env.to_vec(),
            Field::Auxv => self.inspected(p.pid)?.auxv.clone(),
            Field::Comm => [name_of(&t.comm), b"\n"].concat(),
            Field::Cgroup => b"0::/\n".to_vec(),
            // The one user namespace: every id is itself.
            Field::UidMap | Field::GidMap => b"         0          0 4294967295\n".to_vec(),
            Field::Unix => self.unix_text(charged)?,
            Field::Mounts => super::system::mounts(),
            Field::Mountinfo => super::system::mountinfo(),
            Field::Maps => self.inspected(p.pid)?.maps_text(),
            Field::Smaps => self.inspected(p.pid)?.smaps_text(),
            Field::Limits => limits_text(p),
            Field::PidStat => self.stat_line(p, t, node),
            Field::Statm => statm(p),
            Field::Status => self.status_text(p, t),
            Field::FdInfo => self.inspected(p.pid)?.fd_info(node.n)?,
        })
    }

    fn fd_info(&self, fd: u32) -> Result<Vec<u8>, Errno> {
        let slot = usize::try_from(fd).map_err(|_| Errno::ENOENT)?;
        let entry = self.fds.get(slot).ok_or(Errno::ENOENT)?;
        let f = entry.file.as_ref().ok_or(Errno::ENOENT)?;
        let flags = f.status.get() | if entry.cloexec { 0o2000000 } else { 0 };
        let ino = self.file_stat(f).map_or(0, |s| s.ino);
        Ok(format!("pos:\t{}\nflags:\t0{:o}\nmnt_id:\t1\nino:\t{}\n", f.pos.get(), flags, ino).into_bytes())
    }
}

fn statm(p: &Proc) -> Vec<u8> {
    let s = sizes(p);
    let pages = |bytes: u64| bytes / PAGE;
    format!("{} {} {} {} 0 {} 0\n", pages(s.mapped), pages(s.resident), pages(s.file_resident), pages(s.text), pages(s.data.saturating_add(s.stack)))
        .into_bytes()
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
