#![forbid(unsafe_code)]

use super::access::{Mutation, Removal};
use super::*;
use crate::answer::{signed_answer, Answer, Halt};
use armuser_linux_logic::descriptors::paths::{At, Pair};
use armuser_linux_logic::errno::Errno;

struct Rename<'a> {
    from: &'a [u8],
    to: &'a [u8],
    tail: Tail,
    flags: u64,
}

enum Change {
    Move,
    Same,
}

fn tree_root(path: &[u8]) -> bool {
    path == b"/proc" || path == b"/sys"
}

impl Proc {
    pub(super) fn make_entry(&mut self, at: At, mode: u32) -> Answer {
        let (path, tail) = self.resolve_entry(at.dir, at.path).map_err(Halt::from_error)?;
        if tail != Tail::Slash {
            if let Some(e) = self.create_refusal(&path, tail) {
                return Err(Halt::from_error(e));
            }
        }
        self.may_add_entry(&path, None).map_err(Halt::from_error)?;
        let born = self.birth(&path);
        let perm = mode & 0o1777 & !self.umask;
        let r = self.h.mkdir(&path, perm);
        if r >= 0 && !born.plain() && !self.own_new_path(&path, &born, Some(perm)) {
            return Ok(0);
        }
        signed_answer(i64::from(r))
    }

    pub(super) fn remove_entry(&mut self, at: At, flags: u64) -> Answer {
        Self::check_arg("unlinkat", "flags", flags)?;
        let (mut path, tail, rel) = self.resolve_named_entry(at.dir, at.path).map_err(Halt::from_error)?;
        if self.may_be_tracked(&path) {
            path = self.real_name(at.dir, &rel, path);
        }
        let directory = flags & AT_REMOVEDIR != 0;
        let entry = if directory { Entry::Remove } else { Entry::Unlink };
        if let Some(e) = self.entry_refusal(&path, tail, entry) {
            return Err(Halt::from_error(e));
        }
        let dir = self.entry_parent(&path).map_err(Halt::from_error)?;
        Mutation::Remove.check(dir.as_ref())?;
        self.may_remove(&path, dir, Removal::Source)?;
        self.check_pty_entry(&path)?;
        let mut named = ArmuHostStat::default();
        let socket = !directory
            && self.h.state().sockets.try_borrow().is_ok_and(|g| g.has_paths())
            && self.h.stat(&path, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut named) >= 0
            && self.names_socket(&named);
        if directory && tree_root(&path) {
            return Err(Errno::EBUSY.into());
        }
        let places = self.settled_places();
        let r = self.h.unlink(&path, if directory { ARMU_HOST_AT_REMOVEDIR } else { 0 });
        if r != 0 {
            return signed_answer(i64::from(r));
        }
        for place in &places {
            place.removed(&path);
        }
        if socket {
            if named.nlink <= 1 {
                self.forget_socket(&named);
            } else if let Ok(mut global) = self.h.state().sockets.try_borrow_mut() {
                global.forget_path(named.ino, &path, self.h.state());
            }
        }
        Ok(0)
    }

    fn check_pty_entry(&self, path: &[u8]) -> Result<(), Errno> {
        if self.devpts_child(path) {
            return Err(if self.node_at(path).is_some() { Errno::EPERM } else { Errno::ENOENT });
        }
        Ok(())
    }

    pub(super) fn names_socket(&self, s: &ArmuHostStat) -> bool {
        s.mode & 0o170000 == 0o100000 && self.h.state().sockets.try_borrow().is_ok_and(|g| g.names(s.ino))
    }

    fn forget_socket(&self, s: &ArmuHostStat) {
        if let Ok(mut global) = self.h.state().sockets.try_borrow_mut() {
            global.forget_inode(s.ino, self.h.state());
        }
    }

    pub(super) fn move_entry(&mut self, q: Pair) -> Answer {
        let (mut from, from_tail, from_rel) = self.resolve_named_entry(q.from.dir, q.from.path).map_err(Halt::from_error)?;
        let (mut to, tail, to_rel) = self.resolve_named_entry(q.to.dir, q.to.path).map_err(Halt::from_error)?;
        // Settle both names together so a tracked entry keeps its new location.
        if self.may_be_tracked(&from) || self.may_be_tracked(&to) {
            from = self.real_name(q.from.dir, &from_rel, from);
            to = self.real_name(q.to.dir, &to_rel, to);
        }
        let flags = q.flags;
        let from_dir = self.named_parent(q.from.dir, &from_rel, &from).map_err(Halt::from_error)?;
        let to_dir = self.named_parent(q.to.dir, &to_rel, &to).map_err(Halt::from_error)?;
        // Different mounts precede a refused last component, which precedes a read-only mount.
        if let (Some(a), Some(b)) = (&from_dir, &to_dir) {
            a.same_mount(b)?;
        }
        if let Some(e) = self.entry_refusal(&from, from_tail, Entry::Move) {
            return Err(Halt::from_error(e));
        }
        if matches!(tail, Tail::Dot | Tail::DotDot | Tail::Root) {
            return Err(if flags & RENAME_NOREPLACE != 0 { Errno::EEXIST } else { Errno::EBUSY }.into());
        }
        for dir in [&from_dir, &to_dir].into_iter().flatten() {
            dir.writable_mount()?;
        }
        let names = Rename { from: &from, to: &to, tail, flags };
        let mut moved = ArmuHostStat::default();
        if flags != 0 && matches!(self.rename_flags(&names, &mut moved)?, Change::Same) {
            return Ok(0);
        }
        self.may_remove(&from, from_dir, Removal::Source)?;
        self.may_remove(&to, to_dir, Removal::Replacement)?;
        self.check_pty_entry(&from)?;
        if tail == Tail::Slash && self.h.stat(&from, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut moved) >= 0 && moved.mode & 0o170000 != 0o040000 {
            return Err(Errno::ENOTDIR.into());
        }
        if flags & 4 != 0 {
            Self::check_arg("renameat2", "flags", flags)?;
        }
        self.commit_rename(names, &mut moved)
    }

    // NOREPLACE checks for an existing target before checking replacement permissions.
    fn rename_flags(&mut self, q: &Rename<'_>, moved: &mut ArmuHostStat) -> Result<Change, Halt> {
        let source = self.lstat_path(q.from, moved);
        if source < 0 {
            return Err(Halt::from_error(i64::from(source)));
        }
        let mut other = ArmuHostStat::default();
        let target = self.lstat_path(q.to, &mut other);
        if q.flags & RENAME_NOREPLACE != 0 && target != Errno::ENOENT.get().saturating_neg() {
            return Err(if target < 0 { Halt::from_error(i64::from(target)) } else { Errno::EEXIST.into() });
        }
        let same = q.from == q.to || moved.ino != 0 && moved.ino == other.ino;
        if q.flags & 4 != 0 && target >= 0 {
            if same {
                return Ok(Change::Same);
            }
            let directory = moved.mode & 0o170000 == 0o040000;
            if directory != (other.mode & 0o170000 == 0o040000) {
                return Err(if directory { Errno::ENOTDIR } else { Errno::EISDIR }.into());
            }
        }
        if q.flags == RENAME_EXCHANGE {
            if target < 0 {
                return Err(Halt::from_error(i64::from(target)));
            }
            if q.tail == Tail::Slash && other.mode & 0o170000 != 0o040000 {
                return Err(Errno::ENOTDIR.into());
            }
            if same {
                return Ok(Change::Same);
            }
            Self::check_arg("renameat2", "flags", q.flags)?;
        }
        Ok(Change::Move)
    }

    fn last_socket_name(&self, from: &[u8], to: &[u8]) -> Option<ArmuHostStat> {
        let mut replaced = ArmuHostStat::default();
        let state = self.h.state();
        let socket = from != to
            && state.sockets.try_borrow().is_ok_and(|g| g.has_paths())
            && self.h.stat(to, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut replaced) >= 0
            && replaced.nlink <= 1
            && self.names_socket(&replaced);
        socket.then_some(replaced)
    }

    fn commit_rename(&mut self, Rename { from, to, .. }: Rename<'_>, moved: &mut ArmuHostStat) -> Answer {
        let state = self.h.state();
        let replaced = self.last_socket_name(from, to);
        let mut places = self.settled_places();
        if from == to || places.iter().any(|p| p.named().is_some_and(|n| n == from || n == to)) && self.one_file(from, to) {
            places.clear();
        }
        if tree_root(from) || tree_root(to) {
            let source = self.lstat_path(from, moved);
            if source < 0 {
                return Err(Halt::from_error(i64::from(source)));
            }
            return Err(Errno::EBUSY.into());
        }
        let growth = places.iter().fold(0u64, |n, p| n.saturating_add(p.growth(from, to)));
        let sockets = state.sockets.try_borrow().map_or(0, |g| g.moved_cost(from, to, false));
        let extra = growth.checked_add(sockets).ok_or(Errno::ENOMEM)?;
        if extra != 0 && !self.charge(extra) {
            return Err(Errno::ENOMEM.into());
        }
        let r = self.h.rename(from, to);
        if r != 0 {
            state.release(extra);
            return signed_answer(i64::from(r));
        }
        for place in &places {
            place.renamed(from, to);
        }
        if let Some(replaced) = replaced {
            self.forget_socket(&replaced);
        }
        if let Ok(mut global) = state.sockets.try_borrow_mut() {
            global.moved(from, to, false, state);
        }
        if state.sockets.try_borrow().is_err() {
            state.release(sockets);
        }
        Ok(0)
    }

    fn one_file(&self, a: &[u8], b: &[u8]) -> bool {
        let number = |path: &[u8]| self.stat_of(path, false).map(|s| s.ino).filter(|&ino| ino != 0);
        number(a).is_some_and(|ino| number(b) == Some(ino))
    }
}
