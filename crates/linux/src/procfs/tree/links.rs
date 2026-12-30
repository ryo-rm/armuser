use super::*;
use crate::place::State;
use crate::syscall::calls::identity_state::{self, creds};
use crate::syscall::S_IFCHR;
use crate::Special;

impl Proc {
    // A host lookup can fail because a link anywhere in the path crosses into a virtual mount.
    pub(crate) fn host_link_into(&self, path: &[u8]) -> Option<Vec<u8>> {
        let at = self.canonical_file(path).ok()?;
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

    pub(super) fn in_real_directory(&self, full: &[u8]) -> Option<Vec<u8>> {
        let cut = full.iter().rposition(|&c| c == b'/')?;
        let name = full.get(cut.checked_add(1)?..)?;
        let dir = self.canonical(full.get(..cut)?).ok();
        if matches!(name, b"" | b"." | b"..") {
            return self.canonical(full).ok().map(|p| if p.is_empty() { b"/".to_vec() } else { p });
        }
        dir.map(|d| [d.as_slice(), b"/", name].concat())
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
            return if self.own_node(path).is_some() { Errno::ENOENT.get().wrapping_neg() } else { self.h.readlink(path, out) };
        };
        if node.kind() != LNK {
            return Errno::EINVAL.get().wrapping_neg();
        }
        match self.link(node) {
            Ok(Link::Path(t) | Link::Object(t, _) | Link::Gone(t)) => {
                let n = t.len().min(out.len());
                if let (Some(to), Some(from)) = (out.get_mut(..n), t.get(..n)) {
                    to.copy_from_slice(from);
                }
                i32::try_from(n).unwrap_or_else(|_| Errno::EOVERFLOW.get().wrapping_neg())
            }
            Err(e) => e.get().wrapping_neg(),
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
            match self.link(node).map_err(Errno::negated)? {
                Link::Path(to) => path = self.link_path(&path, &to),
                Link::Object(..) => return Ok(path),
                Link::Gone(_) => return Err(Errno::ENOENT.negated()),
            }
        }
        Err(Errno::ELOOP.negated())
    }

    // Whether the caller may look into the memory and the files of q, as a kernel asks of a process that traces it.
    pub(in crate::procfs) fn may_inspect(&self, q: &Proc) -> bool {
        let (c, t) = (creds(self), creds(q));
        identity_state::capable(self, identity_state::CAP_SYS_PTRACE)
            || self.pid == q.pid
            || !q.identity.undumpable
                && c.iter().zip(t).all(|(caller, target)| [target.real, target.eff, target.saved].iter().all(|&id| id == caller.fs))
    }

    // The live process of a node whose content only one that may trace it sees: ENOENT for one that has ended.
    pub(in crate::procfs) fn inspected(&self, pid: i64) -> Result<&Proc, Errno> {
        let q = self.live(pid).ok_or(Errno::ENOENT)?;
        if self.may_inspect(q) {
            Ok(q)
        } else {
            Err(Errno::EACCES)
        }
    }

    pub(in crate::procfs) fn link(&self, node: Node) -> Result<Link, Errno> {
        use LinkName::*;
        let What::Symlink(name) = node.what else { return Err(Errno::EINVAL) };
        let to = |p: &[u8]| Ok(Link::Path(p.to_vec()));
        match name {
            SelfLink => to(self.pid.to_string().as_bytes()),
            ThreadSelf => to(format!("{}/task/{}", self.pid, self.th.tid).as_bytes()),
            MountsLink => to(b"self/mounts"),
            NetLink => to(b"self/net"),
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
                    State::Removed | State::Unnamed => Link::Gone(cwd.link_text()),
                })
            }
            Exe => {
                let exe = &self.inspected(node.pid)?.exe;
                if exe.is_empty() {
                    return Err(Errno::ENOENT);
                }
                to(exe)
            }
            Fd => {
                let q = self.inspected(node.pid)?;
                let f = q.file(u64::from(node.n)).cloned().ok_or(Errno::ENOENT)?;
                Ok(self.file_link(f))
            }
        }
    }

    // Resolve argv[0] in the initial working directory and require the size of the program image.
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
        // A stale name still supplies the text recorded at open.
        if let Some(place) = &f.name {
            let _ = self.settle_name(place);
        }
        let name: Vec<u8> = match &f.special {
            Some(Special::Proc(_)) => {
                if let Some(place) = &f.name {
                    if place.state() != State::Named {
                        return Link::Gone(place.link_text());
                    }
                }
                return Link::Path(f.path());
            }
            Some(Special::Terminal(end)) => return end.link(&f),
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
                Ok(s) if s.mode & 0o170000 == 0o140000 => format!("socket:[{}]", f.hfd.get().wrapping_add(1)).into_bytes(),
                _ => format!("pipe:[{}]", f.hfd.get().wrapping_add(1)).into_bytes(),
            },
        };
        Link::Object(name, f)
    }
}
