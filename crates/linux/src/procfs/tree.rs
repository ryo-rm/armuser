#![forbid(unsafe_code)]

mod links;
mod stat;
#[cfg(test)]
mod tests;

use crate::host::*;
use crate::thread::Thread;
use crate::{File, Proc, Zombie};
use alloc::rc::Rc;
pub(super) use armuser_linux_logic::descriptors::procfs::{number, Field, SystemFile, DIR, FILE_MAX, ROOT};
use armuser_linux_logic::descriptors::procfs::{LinkName, LNK, REG};
pub(crate) use armuser_linux_logic::descriptors::procfs::{Node, What, DEV};
use armuser_linux_logic::errno::Errno;

pub(crate) const TICK_NS: u64 = 10_000_000; // USER_HZ is 100.
const LINKS_MAX: u32 = 40;
const CPU_DIR: &[u8] = b"/sys/devices/system/cpu";

// The other processes of the run, lent to the process whose system call is in progress (ArmuLinux::lending). Empty at any other time.
#[derive(Default)]
pub(crate) struct World {
    pub peers: Vec<Box<Proc>>,
    pub zombies: Vec<Zombie>,
    pub tasks: crate::proc::TaskStats,
}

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

impl Proc {
    pub(crate) fn processes(&self) -> impl Iterator<Item = &Proc> {
        core::iter::once(self).chain(self.world.peers.iter().map(|p| &**p))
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

    pub(super) fn dead_net(&self, dir: Node) -> bool {
        dir.what == What::Net && self.live(dir.pid).is_none()
    }

    // Process numbers follow the fixed entries. Processor and terminal numbers precede them.
    pub(crate) fn children(&self, dir: Node) -> Vec<(Vec<u8>, Node)> {
        use What::*;
        let fixed = dir.entries().iter().map(|&(name, what)| (name.to_vec(), dir.with(what)));
        if dir.what == Root {
            let mut pids: Vec<_> = self.processes().map(|p| p.pid).chain(self.world.zombies.iter().map(|z| z.pid)).collect();
            pids.sort_unstable();
            return fixed.chain(pids.into_iter().map(|pid| (pid.to_string().into_bytes(), Node { pid, ..Node::of(Process) }))).collect();
        }
        if dir.what == Pts {
            let Ok(terminals) = self.h.state().terminals.try_borrow() else { return Vec::new() };
            return terminals.indices().map(|n| (n.to_string().into_bytes(), Node { n, ..dir.with(Slave) })).chain(fixed).collect();
        }
        if dir.what == SysCpu {
            return (0..self.processors()).map(|n| (format!("cpu{n}").into_bytes(), Node { n, ..Node::of(CpuN) })).chain(fixed).collect();
        }
        if dir.what == TaskDir {
            let mut tids: Vec<i64> = self.live(dir.pid).map_or_else(Vec::new, |p| p.each_thread().map(|t| t.tid).collect());
            tids.sort_unstable();
            return tids.into_iter().map(|tid| (tid.to_string().into_bytes(), Node { tid, ..dir.with(Process) })).collect();
        }
        if matches!(dir.what, FdDir | FdInfoDir) {
            let what = if dir.what == FdDir { Symlink(LinkName::Fd) } else { Text(Field::FdInfo) };
            let Some(p) = self.live(dir.pid) else { return Vec::new() };
            return (0u32..)
                .zip(&p.fds)
                .filter(|(_, f)| f.file.is_some())
                .map(|(n, _)| (n.to_string().into_bytes(), Node { n, ..dir.with(what) }))
                .collect();
        }
        fixed.collect()
    }

    pub(crate) fn processors(&self) -> u32 {
        self.h.state().processors.get().max(1)
    }

    // On a miss, the last directory reached determines whether the host can supply the name.
    fn descend(&self, mut at: Node, rest: &[u8]) -> Result<Node, Node> {
        for name in rest.split(|&c| c == b'/').filter(|n| !n.is_empty()) {
            if at.what == What::Symlink(LinkName::SelfLink) {
                at = Node { pid: self.pid, ..Node::of(What::Process) };
            } else if at.what == What::Symlink(LinkName::ThreadSelf) {
                at = Node { pid: self.pid, tid: self.th.tid, ..Node::of(What::Process) };
            }
            at = self.child(at, name).ok_or(at)?;
        }
        Ok(at)
    }

    // Direct lookup avoids building a directory for each component of /proc/self/maps (0.79× native, 0.78× wasm32).
    fn child(&self, dir: Node, name: &[u8]) -> Option<Node> {
        use What::*;
        if self.dead_net(dir) {
            return None;
        }
        if let Some(&(_, what)) = dir.entries().iter().find(|(n, _)| *n == name) {
            return Some(dir.with(what));
        }
        // A thread can be looked up at the root even though only processes are listed there.
        if dir.what == Root {
            let id = number(name)?;
            return Some(match self.task(id)? {
                Task::Live(p, t) => Node { pid: p.pid, tid: if id == p.pid { 0 } else { t.tid }, ..Node::of(Process) },
                Task::Zombie(z) => Node { pid: z.pid, ..Node::of(Process) },
            });
        }
        if dir.what == SysCpu {
            let n = u32::try_from(number(name.strip_prefix(b"cpu")?)?).ok()?;
            return (n < self.processors()).then_some(Node { n, ..Node::of(CpuN) });
        }
        if dir.what == TaskDir {
            let tid = number(name)?;
            return self.live(dir.pid)?.each_thread().any(|t| t.tid == tid).then_some(Node { tid, ..dir.with(Process) });
        }
        if matches!(dir.what, FdDir | FdInfoDir) {
            let n = u32::try_from(number(name)?).ok()?;
            self.live(dir.pid)?.file(u64::from(n))?;
            let what = if dir.what == FdDir { Symlink(LinkName::Fd) } else { Text(Field::FdInfo) };
            return Some(Node { n, ..dir.with(what) });
        }
        None
    }

    // What the layer says of a normalized absolute path: None for a path the host has, Some(None) for a path of the layer's where nothing is.
    fn own_node(&self, path: &[u8]) -> Option<Option<Node>> {
        let below = |prefix: &[u8]| path.strip_prefix(prefix).filter(|r| r.is_empty() || r.first() == Some(&b'/'));
        if let Some(rest) = below(b"/proc") {
            return match self.descend(Node::of(What::Root), rest) {
                Ok(node) => Some(Some(node)),
                Err(dir) => {
                    // Unknown names outside task directories and under net belong to the host.
                    let shared = dir.pid == 0 || (dir.what == What::Net && !self.dead_net(dir));
                    if shared && rest.split(|&c| c == b'/').all(|name| name.len() <= 255) {
                        None
                    } else {
                        Some(None)
                    }
                }
            };
        }
        if path == b"/dev/tty" && self.tty_index().is_some() {
            return Some(Some(Node::of(What::Tty)));
        }
        // While a layer PTY is open, devpts covers the host directory as
        // one mount. Otherwise existing host files and devices keep priority.
        if let Some(rest) = below(b"/dev/pts") {
            let terminals = self.h.state().terminals.try_borrow().ok()?;
            if !terminals.active() {
                return None;
            }
            let Some(name) = rest.strip_prefix(b"/") else { return Some(Some(Node::of(What::Pts))) };
            if name == b"ptmx" {
                return Some(Some(Node::of(What::PtsPtmx)));
            }
            let n = number(name).and_then(|i| u32::try_from(i).ok());
            return Some(n.filter(|&i| terminals.live(i)).map(|n| Node { n, ..Node::of(What::Slave) }));
        }
        below(CPU_DIR).map(|rest| self.descend(Node::of(What::SysCpu), rest).ok())
    }

    pub(crate) fn devpts_child(&self, path: &[u8]) -> bool {
        path.strip_prefix(b"/dev/pts/").is_some_and(|name| !name.contains(&b'/')) && self.node_at(b"/dev/pts").is_some()
    }

    // Whether the path is one of the layer's where nothing is.
    pub(crate) fn is_missing(&self, path: &[u8]) -> bool {
        matches!(self.own_node(path), Some(None))
    }

    // The node of a path of the layer's that is there only when the host has nothing of the name.
    fn fallback_node(&self, path: &[u8]) -> Option<Node> {
        let node = match path {
            b"/dev/pts/ptmx" => Node::of(What::PtsPtmx),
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
        (node.what != What::Symlink(LinkName::DevShm) || (self.h.stat(b"/tmp", 0, &mut s) >= 0 && s.mode & 0o170000 == DIR)).then_some(node)
    }

    // The node at a path, when the layer answers it.
    pub(crate) fn node_at(&self, path: &[u8]) -> Option<Node> {
        self.own_node(path).unwrap_or_else(|| self.added_node(path))
    }

    // A name covered by a controlling terminal is still listed by the host.
    pub(crate) fn added_node(&self, path: &[u8]) -> Option<Node> {
        let node = self.fallback_node(path)?;
        let mut s = ArmuHostStat::default();
        (self.h.stat(path, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut s) == Errno::ENOENT.get().wrapping_neg()).then_some(node)
    }
}

pub(crate) fn mount_flags(node: Node) -> u64 {
    if node.sysfs() {
        ARMU_HOST_ST_RDONLY
    } else {
        0
    }
}

impl Proc {
    pub(crate) fn track_node(&self, node: Node, place: &Rc<crate::place::Place>) {
        let mut places = self.h.state().places.borrow_mut();
        places.track_task(place, node.pid);
        if node.tid != node.pid {
            places.track_task(place, node.tid);
        }
    }
}
