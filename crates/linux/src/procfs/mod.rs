// The files and directories of /proc, /sys and /dev that the layer answers itself, from the state it has: a host has no kernel to ask, and what its own
// /proc says would be the host's. A number shown is true of the run or a documented constant, and a file the layer has no state for is not there.
// The formats are those of proc(5) and of the recordings in tests/e2e/linux/expected/.
mod file;
mod process;
mod system;

pub(crate) use file::{Opened, ProcFile};

use crate::host::*;
use crate::place::State;
use crate::syscall::calls::identity_state::{self, creds};
use crate::syscall::{err, S_IFCHR};
use crate::thread::Thread;
use crate::{File, Proc, Special, Zombie};
use std::rc::Rc;

pub(crate) const PROC_SUPER_MAGIC: u64 = 0x9fa0;
pub(crate) const SYSFS_MAGIC: u64 = 0x6265_6572;
pub(crate) const TICK_NS: u64 = 10_000_000; // USER_HZ is 100, as AT_CLKTCK and times() say
const SYSFS_SIZE: u64 = 4096; // the size sysfs reports for every file: one page
const DIR: u32 = 0o040000;
const REG: u32 = 0o100000;
const LNK: u32 = 0o120000;
const LINKS_MAX: u32 = 40;
const NODE_INOS_KEPT: usize = 1 << 16;
const CPU_DIR: &[u8] = b"/sys/devices/system/cpu";

// The other processes of the run, lent to the process whose system call is in progress (ArmuLinux::lending). Empty at any other time.
#[derive(Default)]
pub(crate) struct World {
    pub peers: Vec<Box<Proc>>,
    pub zombies: Vec<Zombie>,
    pub next_pid: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum What {
    Root,
    SelfLink,
    ThreadSelf,
    MountsLink,
    Cpuinfo,
    Filesystems,
    Loadavg,
    Meminfo,
    Stat,
    Uptime,
    Version,
    SysDir,
    SysKernel,
    SysRandom,
    SysVm,
    Hostname,
    Osrelease,
    KernelVersion,
    Ostype,
    PidMax,
    Uuid,
    BootId,
    Overcommit,
    MaxMapCount,
    Tainted,
    SysFsKernel,
    PipeMaxSize,
    UidMap,
    GidMap,
    Process, // a directory: /proc/PID, or /proc/PID/task/TID when the node has a tid
    TaskDir,
    Auxv,
    Cgroup,
    Cmdline,
    Comm,
    Cwd,
    Environ,
    Exe,
    FdDir,
    Fd,
    FdInfoDir,
    FdInfo,
    Limits,
    Maps,
    Mountinfo,
    Mounts,
    RootLink,
    PidStat,
    Smaps,
    Statm,
    Status,
    SysFs,
    SysDevices,
    SysSystem,
    SysCpu,
    CpuN,
    Possible,
    Present,
    Online,
    Offline,
    KernelMax,
    DevStdin,
    DevStdout,
    DevStderr,
    DevFd,
    DevShm,
}

// One file of the tree. pid is the process of a file below /proc/PID, tid its thread below task/, n the number of a descriptor or a processor.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Node {
    pub what: What,
    pub pid: i64,
    pub tid: i64,
    pub n: u32,
}

impl Node {
    fn of(what: What) -> Node {
        Node { what, pid: 0, tid: 0, n: 0 }
    }
    fn with(self, what: What) -> Node {
        Node { what, ..self }
    }
    pub fn kind(self) -> u32 {
        use What::*;
        match self.what {
            Root | SysDir | SysKernel | SysRandom | SysVm | SysFsKernel | Process | TaskDir | FdDir | FdInfoDir | SysFs | SysDevices | SysSystem
            | SysCpu | CpuN => DIR,
            SelfLink | ThreadSelf | MountsLink | Cwd | Exe | Fd | RootLink | DevStdin | DevStdout | DevStderr | DevFd | DevShm => LNK,
            _ => REG,
        }
    }
    pub fn sysfs(self) -> bool {
        use What::*;
        matches!(self.what, SysFs | SysDevices | SysSystem | SysCpu | CpuN | Possible | Present | Online | Offline | KernelMax)
    }
}

const ROOT: &[(&[u8], What)] = &[
    (b"cpuinfo", What::Cpuinfo),
    (b"filesystems", What::Filesystems),
    (b"loadavg", What::Loadavg),
    (b"meminfo", What::Meminfo),
    (b"mounts", What::MountsLink),
    (b"self", What::SelfLink),
    (b"stat", What::Stat),
    (b"sys", What::SysDir),
    (b"thread-self", What::ThreadSelf),
    (b"uptime", What::Uptime),
    (b"version", What::Version),
];
const PROCESS: &[(&[u8], What)] = &[
    (b"auxv", What::Auxv),
    (b"cgroup", What::Cgroup),
    (b"cmdline", What::Cmdline),
    (b"comm", What::Comm),
    (b"cwd", What::Cwd),
    (b"environ", What::Environ),
    (b"exe", What::Exe),
    (b"fd", What::FdDir),
    (b"fdinfo", What::FdInfoDir),
    (b"gid_map", What::GidMap),
    (b"limits", What::Limits),
    (b"maps", What::Maps),
    (b"mountinfo", What::Mountinfo),
    (b"mounts", What::Mounts),
    (b"root", What::RootLink),
    (b"smaps", What::Smaps),
    (b"stat", What::PidStat),
    (b"statm", What::Statm),
    (b"status", What::Status),
    (b"uid_map", What::UidMap),
    (b"task", What::TaskDir), // of a process only: the last row
];
const SYS: &[(&[u8], What)] = &[(b"fs", What::SysFsKernel), (b"kernel", What::SysKernel), (b"vm", What::SysVm)];
const FS: &[(&[u8], What)] = &[(b"pipe-max-size", What::PipeMaxSize)];
const KERNEL: &[(&[u8], What)] = &[
    (b"hostname", What::Hostname),
    (b"osrelease", What::Osrelease),
    (b"ostype", What::Ostype),
    (b"pid_max", What::PidMax),
    (b"random", What::SysRandom),
    (b"tainted", What::Tainted),
    (b"version", What::KernelVersion),
];
const RANDOM: &[(&[u8], What)] = &[(b"boot_id", What::BootId), (b"uuid", What::Uuid)];
const VM: &[(&[u8], What)] = &[(b"max_map_count", What::MaxMapCount), (b"overcommit_memory", What::Overcommit)];
const CPU: &[(&[u8], What)] = &[
    (b"kernel_max", What::KernelMax),
    (b"offline", What::Offline),
    (b"online", What::Online),
    (b"possible", What::Possible),
    (b"present", What::Present),
];
// The entries of /dev that are there when the host has none of the name.
const DEV: &[(&[u8], What)] =
    &[(b"fd", What::DevFd), (b"shm", What::DevShm), (b"stderr", What::DevStderr), (b"stdin", What::DevStdin), (b"stdout", What::DevStdout)];

// What a link leads to: a path, or an open file that has no path of its own (a pipe, a socket, a stream), with the text readlink gives.
pub(crate) enum Link {
    Path(Vec<u8>),
    Object(Vec<u8>, Rc<File>),
    // A working directory whose name is gone: the text readlink gives, and no way through.
    Gone(Vec<u8>),
}

pub(crate) enum Task<'a> {
    Live(&'a Proc, &'a Thread),
    Zombie(&'a Zombie),
}

// The decimal number a name is, without a sign or a leading zero.
fn number(name: &[u8]) -> Option<i64> {
    if name.len() > 1 && name.first() == Some(&b'0') || name.iter().any(|c| !c.is_ascii_digit()) {
        return None;
    }
    std::str::from_utf8(name).ok()?.parse().ok()
}

impl Proc {
    pub(crate) fn processes(&self) -> impl Iterator<Item = &Proc> {
        std::iter::once(self).chain(self.world.peers.iter().map(|p| &**p))
    }

    // The process or thread that /proc/ID names: a live process by its pid, a live thread by its tid, or a child not yet waited for.
    pub(crate) fn task(&self, id: i64) -> Option<Task<'_>> {
        for p in self.processes() {
            if let Some(t) = p.each_thread().find(|t| t.tid == id) {
                return Some(Task::Live(p, t));
            }
            // The first thread may have ended while others run on: the process is still there.
            if p.pid == id {
                return p.each_thread().next().map(|t| Task::Live(p, t));
            }
        }
        self.world.zombies.iter().find(|z| z.pid == id).map(Task::Zombie)
    }

    fn live(&self, pid: i64) -> Option<&Proc> {
        self.processes().find(|p| p.pid == pid)
    }

    // The files of a directory, in the order a listing gives them.
    pub(crate) fn children(&self, dir: Node) -> Vec<(Vec<u8>, Node)> {
        use What::*;
        let table = |rows: &[(&[u8], What)]| rows.iter().map(|&(n, w)| (n.to_vec(), dir.with(w))).collect::<Vec<_>>();
        match dir.what {
            Root => {
                let mut all = table(ROOT);
                let mut pids: Vec<i64> = self.processes().map(|p| p.pid).chain(self.world.zombies.iter().map(|z| z.pid)).collect();
                pids.sort_unstable();
                all.extend(pids.into_iter().map(|pid| (pid.to_string().into_bytes(), Node { pid, ..Node::of(Process) })));
                all
            }
            SysDir => table(SYS),
            SysKernel => table(KERNEL),
            SysRandom => table(RANDOM),
            SysVm => table(VM),
            SysFsKernel => table(FS),
            Process => table(PROCESS.get(..PROCESS.len() - usize::from(dir.tid != 0)).unwrap_or_default()),
            TaskDir => {
                let mut tids: Vec<i64> = self.live(dir.pid).map_or_else(Vec::new, |p| p.each_thread().map(|t| t.tid).collect());
                tids.sort_unstable();
                tids.into_iter().map(|tid| (tid.to_string().into_bytes(), Node { tid, ..dir.with(Process) })).collect()
            }
            FdDir | FdInfoDir => {
                let what = if dir.what == FdDir { Fd } else { FdInfo };
                let fds = self.live(dir.pid).map_or(&[][..], |p| &p.fds[..]);
                (0u32..).zip(fds).filter(|(_, f)| f.file.is_some()).map(|(n, _)| (n.to_string().into_bytes(), Node { n, ..dir.with(what) })).collect()
            }
            SysFs => vec![(b"devices".to_vec(), dir.with(SysDevices))],
            SysDevices => vec![(b"system".to_vec(), dir.with(SysSystem))],
            SysSystem => vec![(b"cpu".to_vec(), dir.with(SysCpu))],
            SysCpu => {
                let mut all: Vec<_> = (0..self.processors()).map(|n| (format!("cpu{n}").into_bytes(), Node { n, ..Node::of(CpuN) })).collect();
                all.extend(table(CPU));
                all
            }
            _ => Vec::new(),
        }
    }

    pub(crate) fn processors(&self) -> u32 {
        self.h.state().processors.get().max(1)
    }

    // The node the path below a directory names. The links self and thread-self on the way are followed; None for a name that is not there.
    fn descend(&self, mut at: Node, rest: &[u8]) -> Option<Node> {
        for name in rest.split(|&c| c == b'/').filter(|n| !n.is_empty()) {
            at = match at.what {
                What::SelfLink => Node { pid: self.pid, ..Node::of(What::Process) },
                What::ThreadSelf => Node { pid: self.pid, tid: self.th.tid, ..Node::of(What::Process) },
                _ => at,
            };
            if at.kind() != DIR {
                return None;
            }
            // Any process or thread of the run is found by its number, whether or not the listing has it.
            at = match (at.what, number(name)) {
                (What::Root, Some(id)) => match self.task(id)? {
                    Task::Live(p, t) => Node { pid: p.pid, tid: if id == p.pid { 0 } else { t.tid }, ..Node::of(What::Process) },
                    Task::Zombie(z) => Node { pid: z.pid, ..Node::of(What::Process) },
                },
                _ => self.children(at).into_iter().find(|(n, _)| n == name)?.1,
            };
        }
        Some(at)
    }

    // What the layer says of a normalized absolute path: None for a path the host has, Some(None) for a path of the layer's where nothing is.
    fn own_node(&self, path: &[u8]) -> Option<Option<Node>> {
        let below = |prefix: &[u8]| path.strip_prefix(prefix).filter(|r| r.is_empty() || r.first() == Some(&b'/'));
        if let Some(rest) = below(b"/proc") {
            let node = self.descend(Node::of(What::Root), rest);
            // A name the layer has no file for at the top of /proc and of /proc/sys is the host's.
            let first = rest.split(|&c| c == b'/').find(|n| !n.is_empty()).unwrap_or_default();
            let hosts = node.is_none() && (first == b"sys" || (number(first).is_none() && !matches!(first, b"self" | b"thread-self")));
            return if hosts { None } else { Some(node) };
        }
        below(CPU_DIR).map(|rest| self.descend(Node::of(What::SysCpu), rest))
    }

    // Whether the path is one of the layer's where nothing is.
    pub(crate) fn is_missing(&self, path: &[u8]) -> bool {
        matches!(self.own_node(path), Some(None))
    }

    // The node of a path of the layer's that is there only when the host has nothing of the name.
    fn fallback_node(&self, path: &[u8]) -> Option<Node> {
        let node = match path {
            b"/sys" => Node::of(What::SysFs),
            b"/sys/devices" => Node::of(What::SysDevices),
            b"/sys/devices/system" => Node::of(What::SysSystem),
            _ => {
                let name = path.strip_prefix(b"/dev/")?;
                Node::of(DEV.iter().find(|(n, _)| *n == name)?.1)
            }
        };
        // /dev/shm is where the host keeps temporary files, so it is there only when the host has a /tmp.
        let mut s = ArmuHostStat::default();
        (node.what != What::DevShm || (self.h.stat(b"/tmp", 0, &mut s) >= 0 && s.mode & 0o170000 == DIR)).then_some(node)
    }

    // The node at a path, when the layer answers it.
    pub(crate) fn node_at(&self, path: &[u8]) -> Option<Node> {
        match self.own_node(path) {
            Some(node) => node,
            None => {
                let node = self.fallback_node(path)?;
                let mut s = ArmuHostStat::default();
                (self.h.stat(path, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut s) == -ARMU_ERRNO_ENOENT).then_some(node)
            }
        }
    }

    // armu_host.stat without following a link at the end, over the tree of the layer and the host's.
    pub(crate) fn lstat_path(&self, path: &[u8], out: &mut ArmuHostStat) -> i32 {
        match self.own_node(path) {
            Some(Some(node)) => {
                *out = self.node_stat(node);
                0
            }
            Some(None) => -ARMU_ERRNO_ENOENT,
            None => {
                let r = self.h.stat(path, ARMU_HOST_AT_SYMLINK_NOFOLLOW, out);
                match self.fallback_node(path).filter(|_| r == -ARMU_ERRNO_ENOENT) {
                    Some(node) => {
                        *out = self.node_stat(node);
                        0
                    }
                    None => r,
                }
            }
        }
    }

    // armu_host.stat over the tree of the layer and the host's: flags are those of the host's.
    pub(crate) fn stat_path(&self, path: &[u8], flags: u32, out: &mut ArmuHostStat) -> i32 {
        if flags & ARMU_HOST_AT_SYMLINK_NOFOLLOW != 0 {
            return self.lstat_path(path, out);
        }
        let mut at = path.to_vec();
        for _ in 0..LINKS_MAX {
            let node = match self.own_node(&at) {
                Some(Some(node)) => node,
                Some(None) => return -ARMU_ERRNO_ENOENT,
                None => {
                    let r = self.h.stat(&at, flags, out);
                    if r != -ARMU_ERRNO_ENOENT {
                        return r;
                    }
                    match self.fallback_node(&at) {
                        Some(node) => node,
                        None => match self.host_link_into(&at) {
                            Some(into) => {
                                at = into;
                                continue;
                            }
                            None => return r,
                        },
                    }
                }
            };
            if node.kind() != LNK {
                *out = self.node_stat(node);
                return 0;
            }
            match self.link(node) {
                Ok(Link::Path(to)) => at = self.link_path(&at, &to),
                Ok(Link::Gone(_)) => return -(ARMU_ERRNO_ENOENT),
                Ok(Link::Object(_, f)) => {
                    return match self.file_stat(&f) {
                        Ok(s) => {
                            *out = s;
                            0
                        }
                        Err(e) => e as i32,
                    }
                }
                Err(e) => return e as i32,
            }
        }
        -ARMU_ERRNO_ELOOP
    }

    // Where a link of the host at the end of path leads, when that is a file of the layer's (/etc/mtab leads to /proc/self/mounts).
    pub(crate) fn host_link_into(&self, path: &[u8]) -> Option<Vec<u8>> {
        let mut s = ArmuHostStat::default();
        if self.h.stat(path, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut s) < 0 || s.mode & 0o170000 != LNK {
            return None;
        }
        let mut target = vec![0u8; 4096];
        let n = self.h.readlink(path, &mut target);
        target.truncate(usize::try_from(n).ok()?);
        let at = self.link_path(path, &target);
        self.node_at(&at).map(|_| at)
    }

    // The path a link at `from` with the target `to` names, the links of its directories followed as far as they are there and the last name kept.
    pub(crate) fn link_path(&self, from: &[u8], to: &[u8]) -> Vec<u8> {
        let mut full = Vec::new();
        if to.first() != Some(&b'/') {
            full.extend_from_slice(from.get(..from.iter().rposition(|&c| c == b'/').unwrap_or(0)).unwrap_or_default());
            full.push(b'/');
        }
        full.extend_from_slice(to);
        self.in_real_directory(&full).unwrap_or(full)
    }

    fn in_real_directory(&self, full: &[u8]) -> Option<Vec<u8>> {
        let cut = full.iter().rposition(|&c| c == b'/')?;
        let name = full.get(cut + 1..)?;
        let dir = self.canonical(full.get(..cut)?).ok();
        if matches!(name, b"" | b"." | b"..") {
            return self.canonical(full).ok().map(|p| if p.is_empty() { b"/".to_vec() } else { p });
        }
        dir.map(|d| [&d[..], b"/", name].concat())
    }

    // The path of the file a path names, with every link followed.
    pub(crate) fn real_file(&self, full: &[u8]) -> Option<Vec<u8>> {
        let real = self.follow_last(&self.in_real_directory(full)?).ok()?;
        let mut s = ArmuHostStat::default();
        (self.lstat_path(&real, &mut s) >= 0).then_some(real)
    }

    // armu_host.readlink over the tree of the layer and the host's.
    pub(crate) fn readlink_path(&self, path: &[u8], out: &mut [u8]) -> i32 {
        let Some(node) = self.node_at(path) else {
            return if self.own_node(path).is_some() { -ARMU_ERRNO_ENOENT } else { self.h.readlink(path, out) };
        };
        if node.kind() != LNK {
            return -ARMU_ERRNO_EINVAL;
        }
        match self.link(node) {
            Ok(Link::Path(t) | Link::Object(t, _) | Link::Gone(t)) => {
                let n = t.len().min(out.len());
                if let (Some(to), Some(from)) = (out.get_mut(..n), t.get(..n)) {
                    to.copy_from_slice(from);
                }
                n as i32
            }
            Err(e) => e as i32,
        }
    }

    // Whether the path is a link to an open file that has no path: a walk ends there and cannot go through it.
    pub(crate) fn object_link(&self, path: &[u8]) -> bool {
        self.node_at(path).is_some_and(|n| matches!(self.link(n), Ok(Link::Object(..))))
    }

    // The path a call that follows the last link acts on: a link of the layer's at the end is followed, one to an open file without a path stays.
    pub(crate) fn follow_virtual(&self, mut path: Vec<u8>) -> Result<Vec<u8>, i64> {
        for _ in 0..LINKS_MAX {
            let Some(node) = self.node_at(&path).filter(|n| n.kind() == LNK) else { return Ok(path) };
            match self.link(node)? {
                Link::Path(to) => path = self.link_path(&path, &to),
                Link::Object(..) => return Ok(path),
                Link::Gone(_) => return Err(err(ARMU_ERRNO_ENOENT)),
            }
        }
        Err(err(ARMU_ERRNO_ELOOP))
    }

    // Whether the caller may look into the memory and the files of q, as a kernel asks of a process that traces it.
    fn may_inspect(&self, q: &Proc) -> bool {
        let (c, t) = (creds(self), creds(q));
        identity_state::capable(self, identity_state::CAP_SYS_PTRACE)
            || self.pid == q.pid
            || !q.identity.undumpable && (0..2).all(|k| [t[k].real, t[k].eff, t[k].saved].iter().all(|&id| id == c[k].fs))
    }

    // The live process of a node whose content only one that may trace it sees: ENOENT for one that has ended.
    pub(crate) fn inspected(&self, pid: i64) -> Result<&Proc, i64> {
        let q = self.live(pid).ok_or(err(ARMU_ERRNO_ENOENT))?;
        if self.may_inspect(q) {
            Ok(q)
        } else {
            Err(err(ARMU_ERRNO_EACCES))
        }
    }

    pub(crate) fn link(&self, node: Node) -> Result<Link, i64> {
        use What::*;
        let to = |p: &[u8]| Ok(Link::Path(p.to_vec()));
        match node.what {
            SelfLink => to(self.pid.to_string().as_bytes()),
            ThreadSelf => to(format!("{}/task/{}", self.pid, self.th.tid).as_bytes()),
            MountsLink => to(b"self/mounts"),
            DevFd => to(b"/proc/self/fd"),
            DevStdin => to(b"/proc/self/fd/0"),
            DevStdout => to(b"/proc/self/fd/1"),
            DevStderr => to(b"/proc/self/fd/2"),
            DevShm => to(b"/tmp"),
            RootLink => self.inspected(node.pid).and_then(|_| to(b"/")),
            Cwd => {
                let cwd = &self.inspected(node.pid)?.cwd;
                Ok(match cwd.state() {
                    State::Named => Link::Path(cwd.path()),
                    _ => Link::Gone(cwd.link_text()),
                })
            }
            Exe => {
                let exe = &self.inspected(node.pid)?.exe;
                if exe.is_empty() {
                    return Err(err(ARMU_ERRNO_ENOENT));
                }
                to(exe)
            }
            Fd => {
                let q = self.inspected(node.pid)?;
                let f = q.file(u64::from(node.n)).cloned().ok_or(err(ARMU_ERRNO_ENOENT))?;
                Ok(self.file_link(f))
            }
            _ => Err(err(ARMU_ERRNO_EINVAL)),
        }
    }

    // The path of a program given as bytes: the file argv[0] names when that file has the size of those bytes, else empty. Read when the program
    // starts, against the working directory it starts in.
    pub(crate) fn exe_of_name(&self, size: u64) -> Rc<[u8]> {
        let name = self.args.split(|&c| c == 0).next().unwrap_or_default();
        let cwd = self.cwd.path();
        let dirs: Vec<&[u8]> = if name.contains(&b'/') {
            vec![&cwd]
        } else {
            let path = self.env.split(|&c| c == 0).find_map(|e| e.strip_prefix(b"PATH="));
            path.map_or_else(Vec::new, |path| path.split(|&c| c == b':').collect())
        };
        let found = dirs.into_iter().filter(|_| !name.is_empty()).find_map(|dir| {
            let full = match name.first() {
                Some(b'/') => name.to_vec(),
                _ => [dir, b"/", name].concat(),
            };
            let real = self.real_file(&full)?;
            let mut s = ArmuHostStat::default();
            (self.h.stat(&real, 0, &mut s) >= 0 && s.mode & 0o170000 == REG && s.size == size).then_some(real)
        });
        found.unwrap_or_default().into()
    }

    fn file_link(&self, f: Rc<File>) -> Link {
        if let Some(pipe) = &f.pipe {
            return Link::Object(format!("pipe:[{}]", pipe.ino).into_bytes(), f);
        }
        // A name that leads nowhere reads as the open left it.
        if let Some(place) = &f.name {
            let _ = self.settle_name(place);
        }
        let name: Vec<u8> = match &f.special {
            Some(Special::Proc(_)) => return Link::Path(f.path()),
            Some(Special::Event(_)) => b"anon_inode:[eventfd]".to_vec(),
            Some(Special::Epoll(_)) => b"anon_inode:[eventpoll]".to_vec(),
            Some(Special::Timer(_)) => b"anon_inode:[timerfd]".to_vec(),
            Some(Special::Signal(_)) => b"anon_inode:[signalfd]".to_vec(),
            Some(Special::Pid(_)) => b"anon_inode:[pidfd]".to_vec(),
            Some(Special::Queue(_)) => b"anon_inode:[mqueue]".to_vec(),
            Some(Special::Mem(m)) => [b"/memfd:".as_slice(), m.name(), b" (deleted)"].concat(),
            Some(Special::Socket(_)) => format!("socket:[{}]", f.ino).into_bytes(),
            // A descriptor of a symbolic link itself reads as the path of the link, which a walk does not follow again.
            None if f.link => f.name.as_ref().map_or_else(Vec::new, |p| p.link_text()),
            None if f.reopen => {
                let path = f.path();
                if f.name.as_ref().is_some_and(|p| p.state() == State::Named) && self.h.stat(&path, 0, &mut ArmuHostStat::default()) >= 0 {
                    return Link::Path(path);
                }
                [path.as_slice(), b" (deleted)"].concat()
            }
            // A stream of the host has no path: the names are those of the null device, of a terminal, and of a pipe or a socket.
            None => match self.file_stat(&f) {
                Ok(s) if s.mode & 0o170000 == S_IFCHR && s.rdev == 0x103 => b"/dev/null".to_vec(),
                Ok(s) if s.mode & 0o170000 == S_IFCHR => b"/dev/tty".to_vec(),
                Ok(s) if s.mode & 0o170000 == 0o140000 => format!("socket:[{}]", f.hfd.get() + 1).into_bytes(),
                _ => format!("pipe:[{}]", f.hfd.get() + 1).into_bytes(),
            },
        };
        Link::Object(name, f)
    }

    // The inode number of a node: the same at stat, fstat and in a listing, and no two files share one. It fits the 32 bits a 32-bit program without
    // large-file support takes, and is above the numbers of pipes and sockets. Numbers are given as files are first seen; when the table is full it
    // starts over, as a kernel gives a file whose inode it dropped a new number.
    pub(crate) fn ino_of(&self, node: Node) -> u64 {
        let inos = &self.h.state().node_inos;
        let mut inos = inos.borrow_mut();
        if let Some(&ino) = inos.0.get(&node) {
            return u64::from(ino);
        }
        if inos.0.len() >= NODE_INOS_KEPT {
            inos.0.clear();
        }
        inos.1 = inos.1.wrapping_add(1);
        let ino = inos.1 | 1 << 31;
        inos.0.insert(node, ino);
        u64::from(ino)
    }

    // What stat says of a node, a link not followed.
    pub(crate) fn node_stat(&self, node: Node) -> ArmuHostStat {
        use What::*;
        let kind = node.kind();
        // Of a process that has ended only the directory keeps its ids: its files are root's.
        let owner = match node.pid {
            0 => None,
            pid => self.live(pid).map(creds).or_else(|| self.world.zombies.iter().find(|z| z.pid == pid && node.what == Process).map(|z| z.ids)),
        }
        .map_or((0, 0), |c| (c[0].eff, c[1].eff));
        let perm = match node.what {
            FdDir => 0o500,
            Environ | Auxv => 0o400,
            Comm | Hostname | PidMax | Overcommit | MaxMapCount | Tainted | PipeMaxSize | UidMap | GidMap => 0o644,
            Fd => {
                let access = self.live(node.pid).and_then(|p| p.file(u64::from(node.n))).map_or(0, |f| f.status.get() & 3);
                [0o500, 0o300, 0o700, 0o700].get(access as usize).copied().unwrap_or(0o700)
            }
            _ if kind == LNK => 0o777,
            _ if kind == DIR && node.sysfs() => 0o755,
            _ if kind == DIR => 0o555,
            _ => 0o444,
        };
        let nlink = if kind == DIR { 2 + self.children(node).iter().filter(|c| c.1.kind() == DIR).count() as u32 } else { 1 };
        let size = match node.what {
            Fd => 64,
            DevFd | DevStdin | DevStdout | DevStderr | DevShm => self.link(node).map_or(0, |l| match l {
                Link::Path(t) | Link::Object(t, _) | Link::Gone(t) => t.len() as u64,
            }),
            _ if node.sysfs() && kind == REG => SYSFS_SIZE,
            _ => 0,
        };
        let then = self.boot_time_ns();
        ArmuHostStat {
            ino: self.ino_of(node),
            size,
            atime_ns: then,
            mtime_ns: then,
            ctime_ns: then,
            mode: kind | perm,
            nlink,
            uid: owner.0,
            gid: owner.1,
            ..ArmuHostStat::default()
        }
    }
}
