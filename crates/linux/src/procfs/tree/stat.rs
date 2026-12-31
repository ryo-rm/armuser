use super::*;
use crate::syscall::calls::identity_state::creds;
use armuser_linux_logic::args::int;
use armuser_linux_logic::descriptors::procfs::{PROC_SUPER_MAGIC, SYSFS_MAGIC};

const SYSFS_SIZE: u64 = 4096;
const NODE_INOS_KEPT: usize = 1 << 16;

// A host file below /proc or /sys is on the layer's mount there, as mountinfo lists it.
fn mark_mount(path: &[u8], out: &mut ArmuHostStat) {
    let on = |mount: &[u8]| path.strip_prefix(mount).is_some_and(|rest| rest.is_empty() || rest.first() == Some(&b'/'));
    if on(b"/proc") {
        out.reserved[2] = PROC_SUPER_MAGIC;
    } else if on(b"/sys") {
        out.reserved[2] = SYSFS_MAGIC;
    }
}

impl Proc {
    // armu_host.stat without following a link at the end, over the tree of the layer and the host's.
    pub(crate) fn lstat_path(&self, path: &[u8], out: &mut ArmuHostStat) -> i32 {
        let result = self.lstat_component(path, out);
        // A privileged walk may have left a host link to a virtual directory in the path.
        if result == Errno::ENOENT.get().wrapping_neg() && self.searches_all() {
            if let Some(node) = self.in_real_directory(path).and_then(|at| self.node_at(&at)) {
                *out = self.node_stat(node);
                return 0;
            }
        }
        result
    }

    pub(crate) fn lstat_component(&self, path: &[u8], out: &mut ArmuHostStat) -> i32 {
        match self.own_node(path) {
            Some(Some(node)) => {
                *out = self.node_stat(node);
                0
            }
            Some(None) => Errno::ENOENT.get().wrapping_neg(),
            None => {
                let r = self.h.stat(path, ARMU_HOST_AT_SYMLINK_NOFOLLOW, out);
                match self.fallback_node(path).filter(|_| r == Errno::ENOENT.get().wrapping_neg()) {
                    Some(node) => {
                        *out = self.node_stat(node);
                        0
                    }
                    None => {
                        mark_mount(path, out);
                        r
                    }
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
                Some(None) => return Errno::ENOENT.get().wrapping_neg(),
                None => {
                    let r = self.h.stat(&at, flags, out);
                    if r != Errno::ENOENT.get().wrapping_neg() {
                        mark_mount(&at, out);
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
            match self.stat_link(node, &at, out) {
                Ok(Some(path)) => at = path,
                Ok(None) => return 0,
                Err(result) => return result,
            }
        }
        Errno::ELOOP.get().wrapping_neg()
    }

    fn stat_link(&self, node: Node, at: &[u8], out: &mut ArmuHostStat) -> Result<Option<Vec<u8>>, i32> {
        match self.link(node) {
            Ok(Link::Path(to)) => Ok(Some(self.link_path(at, &to))),
            Ok(Link::Gone(_)) => Err(Errno::ENOENT.get().wrapping_neg()),
            Ok(Link::Object(_, f)) => {
                *out = self.file_stat(&f).map_err(|e| int(e.cast_unsigned()))?;
                Ok(None)
            }
            Err(e) => Err(e.get().wrapping_neg()),
        }
    }

    // The inode number of a node: the same at stat, fstat and in a listing, and no two files share one. It fits the 32 bits a 32-bit program without
    // large-file support takes, and is above the numbers of pipes and sockets. Numbers are given as files are first seen; when the table is full it
    // starts over, as a kernel gives a file whose inode it dropped a new number.
    pub(crate) fn ino_of(&self, node: Node) -> u64 {
        if node.what == What::Root {
            return 1;
        }
        // Every process sees the same socket table in the run's single network namespace.
        let node = if node.what == What::Text(Field::Unix) { Node::of(node.what) } else { node };
        let inos = &self.h.state().node_inos;
        let Ok(mut inos) = inos.try_borrow_mut() else { return 0 };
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

    fn node_owner(&self, node: Node) -> (u32, u32) {
        // Only the process directory retains the ids of a zombie.
        if node.pid == 0 || node.what == What::Text(Field::Unix) {
            return (0, 0);
        }
        let ids = self
            .live(node.pid)
            .map(creds)
            .or_else(|| self.world.zombies.iter().find(|z| z.pid == node.pid && node.what == What::Process).map(|z| z.ids));
        ids.map_or((0, 0), |[user, group]| (user.eff, group.eff))
    }

    fn permissions(&self, node: Node) -> u32 {
        if node.what != What::Symlink(LinkName::Fd) {
            return node.permissions();
        }
        match self.live(node.pid).and_then(|p| p.file(u64::from(node.n))).map_or(0, |f| f.status.get() & 3) {
            0 => 0o500,
            1 => 0o300,
            _ => 0o700,
        }
    }

    fn node_size(&self, node: Node) -> u64 {
        use LinkName::*;
        if node.what == What::Symlink(Fd) {
            64
        } else if matches!(node.what, What::Symlink(NetLink | DevFd | DevStdin | DevStdout | DevStderr | DevShm)) {
            self.link(node).map_or(0, |l| match l {
                Link::Path(t) | Link::Object(t, _) | Link::Gone(t) => u64::try_from(t.len()).unwrap_or(u64::MAX),
            })
        } else if node.sysfs() && node.kind() == REG {
            SYSFS_SIZE
        } else {
            0
        }
    }

    pub(crate) fn node_stat(&self, node: Node) -> ArmuHostStat {
        use What::*;
        let reserved = [mount_flags(node), 0, node.magic()];
        if matches!(node.what, Ptmx | PtsPtmx | Slave | Tty) {
            return ArmuHostStat { reserved, ..self.terminal_stat(node) };
        }
        let kind = node.kind();
        let owner = self.node_owner(node);
        let perm = self.permissions(node);
        let nlink =
            if kind == DIR { self.children(node).iter().filter(|c| c.1.kind() == DIR).fold(2u32, |count, _| count.saturating_add(1)) } else { 1 };
        let size = self.node_size(node);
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
            reserved,
            ..ArmuHostStat::default()
        }
    }
}
