#![forbid(unsafe_code)]

use super::*;
use crate::answer::{signed_answer, Answer, Halt};
use armuser_linux_logic::{
    descriptors::paths::{At, Pair},
    errno::Errno,
    io::{byte_count, Buffer},
};

impl Proc {
    pub(super) fn read_link_at(&mut self, at: At, dst: Buffer) -> Answer {
        let link = self.file(at.dir.cast_unsigned()).filter(|f| f.link && self.mem.read_u8(at.path) == Some(0)).map(|f| f.path());
        let path = link.map_or_else(|| self.resolve(at.dir, at.path), Ok).map_err(Halt::from_error)?;
        let len = usize::try_from(dst.len.min(PATH_MAX)).map_err(|_| Errno::EINVAL)?;
        let mut out = vec![0u8; len];
        let r = self.readlink_path(&path, &mut out);
        let count = usize::try_from(r).map_err(|_| Halt::from_error(i64::from(r)))?;
        self.put(dst.addr, out.get(..count).ok_or(Errno::EFAULT)?).ok_or(Errno::EFAULT)?;
        Ok(byte_count(count))
    }
    pub(super) fn may_add_entry(&self, path: &[u8], link: Option<&ArmuHostStat>) -> Result<(), i64> {
        self.may_create_name(path, link)?;
        if self.devpts_child(path) {
            return Err(if self.node_at(path).is_some() { Errno::EEXIST } else { Errno::EPERM }.negated());
        }
        Ok(())
    }

    // symlinkat: the target is kept as the guest wrote it, a path that need not exist.
    pub(super) fn create_symlink(&mut self, target_addr: u64, at: At) -> Answer {
        let target = self.string(target_addr).map_err(Halt::from_error)?;
        if target.is_empty() {
            return Err(Errno::ENOENT.into());
        }
        let (path, tail) = self.resolve_entry(at.dir, at.path).map_err(Halt::from_error)?;
        if let Some(e) = self.create_refusal(&path, tail) {
            return Err(Halt::from_error(e));
        }
        self.may_add_entry(&path, None).map_err(Halt::from_error)?;
        let born = self.birth(&path);
        let r = self.h.symlink(&target, &path);
        if r >= 0 && !born.plain() && !self.own_new_path(&path, &born, None) {
            return Ok(0);
        }
        signed_answer(i64::from(r))
    }

    pub(super) fn link_entry(&mut self, q: Pair) -> Answer {
        Self::check_arg("linkat", "flags", q.flags)?;
        let mut from = self.resolve(q.from.dir, q.from.path).map_err(Halt::from_error)?;
        if q.flags & AT_SYMLINK_FOLLOW != 0 {
            from = if self.searches_all() { self.follow_last(&from) } else { self.follow_end(&from) }.map_err(Halt::from_error)?;
        }
        // The source lookup precedes even reading the destination name.
        let mut source = ArmuHostStat::default();
        let r = self.lstat_path(&from, &mut source);
        if r < 0 {
            return Err(Halt::from_error(i64::from(r)));
        }
        let (to, tail) = self.resolve_entry(q.to.dir, q.to.path).map_err(Halt::from_error)?;
        if self.devpts_child(&from) != self.devpts_child(&to) {
            return Err(Errno::EXDEV.into());
        }
        if let Some(e) = self.create_refusal(&to, tail) {
            return Err(Halt::from_error(e));
        }
        self.may_add_entry(&to, Some(&source)).map_err(Halt::from_error)?;
        self.make_link(&from, to)
    }

    fn make_link(&mut self, from: &[u8], to: Vec<u8>) -> Answer {
        let mut named = ArmuHostStat::default();
        let state = self.h.state();
        let socket = state.sockets.try_borrow().is_ok_and(|g| g.has_paths())
            && self.h.stat(from, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut named) >= 0
            && self.names_socket(&named);
        let cost = if socket { calls::sockets_state::Global::name_cost(&to) } else { 0 };
        if cost != 0 && !self.charge(cost) {
            return Err(Errno::ENOMEM.into());
        }
        let r = i64::from(self.h.link(from, &to));
        let kept = r == 0 && socket && state.sockets.try_borrow_mut().is_ok_and(|mut g| g.add_link(named.ino, to));
        if !kept && cost != 0 {
            state.release(cost);
        }
        if r == Errno::ENOSYS.negated() {
            return signed_answer(
                self.stop(ARMU_STOP_UNIMPLEMENTED, "unimplemented link (the host has no link, or cannot name a symbolic link itself)"),
            );
        }
        signed_answer(r)
    }
}
