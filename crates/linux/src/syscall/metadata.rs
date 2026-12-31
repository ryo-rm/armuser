#![forbid(unsafe_code)]

use super::access::Link;
use super::*;
use crate::answer::{signed_answer, Answer, Halt};
use armuser_linux_logic::{
    descriptors::paths::{At, ChangeOwner, Owner},
    errno::Errno,
};

impl Proc {
    // fchmodat: the permission bits of the file. The type bits of the mode are not the caller's to set. The mode of a symbolic link is 0777 and stays.
    pub(super) fn change_path_mode(&mut self, at: At, mode: u32) -> Answer {
        let path = self.resolve_following(at.dir, at.path, true).map_err(Halt::from_error)?;
        if let Some(r) = self.change_terminal_path(&path, TerminalChange::Mode(mode)) {
            return r;
        }
        if self.change_target(&path, Link::Follow)?.is_some_and(|s| !self.owns(&s)) {
            return Err(Errno::EPERM.into());
        }
        signed_answer(i64::from(self.h.chmod(&path, 0, mode & 0o7777)))
    }

    fn metadata_access(&self, f: &File) -> Result<(), Errno> {
        if matches!(f.special, None | Some(Special::Socket(_))) {
            return Ok(());
        }
        if let Some(Special::Proc(file)) = &f.special {
            self.node_stat(file.node).writable_mount()?;
        }
        Err(Errno::EOPNOTSUPP)
    }

    pub(super) fn change_file_mode(&mut self, fd: u64, mode: u32) -> Answer {
        let f = self.data_file(fd).ok_or(Errno::EBADF)?;
        if let Some(Special::Terminal(end)) = &f.special {
            return self.change_terminal(end.node, TerminalChange::Mode(mode));
        }
        if let Some(memfd) = f.memfd() {
            return memfd.chmod(mode);
        }
        self.metadata_access(&f)?;
        if let Some(socket) = f.socket() {
            socket.with(|st| st.mode = mode & 0o777);
            return Ok(0);
        }
        if f.pipe.is_some() {
            return Ok(0);
        }
        let hfd = f.handle();
        if hfd < 0 {
            return Err(Halt::from_error(i64::from(hfd)));
        }
        let mut s = ArmuHostStat::default();
        if self.h.fstat(hfd, &mut s) >= 0 {
            s.writable_mount()?;
            if !self.owns(&s) {
                return Err(Errno::EPERM.into());
            }
        }
        signed_answer(i64::from(self.h.fchmod(hfd, mode & 0o7777)))
    }

    pub(super) fn fchown(&mut self, fd: u64, owner: Owner) -> Answer {
        let file = self.data_file(fd).ok_or(Errno::EBADF)?;
        self.chown_file(&file, owner)
    }

    fn chown_file(&mut self, f: &File, Owner { uid, gid }: Owner) -> Answer {
        if let Some(Special::Terminal(end)) = &f.special {
            return self.change_terminal(end.node, TerminalChange::Owner(uid, gid));
        }
        if let Some(memfd) = f.memfd() {
            return memfd.chown(self, uid, gid);
        }
        self.metadata_access(f)?;
        if f.pipe.is_some() || f.socket().is_some() {
            return Ok(0);
        }
        let hfd = f.handle();
        if hfd < 0 {
            return Err(Halt::from_error(i64::from(hfd)));
        }
        let mut s = ArmuHostStat::default();
        let known = self.h.fstat(hfd, &mut s) >= 0;
        if known {
            self.check_owner(&s, uid, gid)?;
        }
        let r = self.h.fchown(hfd, uid, gid);
        if let Some(mode) = (known && r >= 0).then_some(s).and_then(Self::without_setid) {
            self.h.fchmod(hfd, mode);
        }
        signed_answer(i64::from(r))
    }

    pub(super) fn change_path_owner(&mut self, q: ChangeOwner) -> Answer {
        Self::check_arg("fchownat", "flags", q.flags)?;
        let first = self.mem.read_u8(q.at.path).ok_or(Errno::EFAULT)?;
        let empty = first == 0 && q.flags & AT_EMPTY_PATH != 0;
        let mut follow = q.flags & AT_SYMLINK_NOFOLLOW == 0;
        let path = if empty && q.at.dir != i64::from(AT_FDCWD) {
            let f = self.file(q.at.dir.cast_unsigned()).cloned().ok_or(Errno::EBADF)?;
            if !f.link {
                return self.chown_file(&f, q.owner);
            }
            follow = false;
            f.path()
        } else if empty {
            self.cwd.named().ok_or(Errno::ENOENT)?
        } else {
            self.resolve_following(q.at.dir, q.at.path, follow).map_err(Halt::from_error)?
        };
        let Owner { uid, gid } = q.owner;
        if let Some(r) = self.change_terminal_path(&path, TerminalChange::Owner(uid, gid)) {
            return r;
        }
        let before = self.stat_of(&path, follow);
        if let Some(s) = &before {
            self.check_owner(s, uid, gid)?;
        }
        let r = self.h.chown(&path, if follow { 0 } else { ARMU_HOST_AT_SYMLINK_NOFOLLOW }, uid, gid);
        if let Some(mode) = before.filter(|_| r >= 0).and_then(Self::without_setid) {
            self.h.chmod(&path, 0, mode);
        }
        signed_answer(i64::from(r))
    }
    // The mode that a file of mode `s` has after a change of owner (chown_common), when it is not the same: the set-user-id bit goes, and the set-group-id
    // bit with it when the group may execute the file (else the bit means mandatory locking, which stays). A directory keeps both. Whoever changes the owner,
    // also to the same owner, and a call that changes nothing.
    pub(super) fn without_setid(s: ArmuHostStat) -> Option<u32> {
        let mode = s.mode & 0o7777;
        let kept = if s.mode & 0o170000 == 0o040000 { mode } else { mode & !0o4000 & !(if mode & 0o010 != 0 { 0o2000 } else { 0 }) };
        (kept != mode).then_some(kept)
    }
}
