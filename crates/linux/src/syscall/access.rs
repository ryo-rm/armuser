#![forbid(unsafe_code)]

use super::*;
use crate::answer::Halt;
use armuser_linux_logic::errno::Errno;

#[derive(Clone, Copy)]
pub(super) enum Removal {
    Source,
    Replacement,
}

#[derive(Clone, Copy)]
pub(super) enum Link {
    Follow,
    Keep,
}

impl Proc {
    // The permission checks of a kernel (the owner, group and other classes of the mode, the supplementary groups, the override of the privilege), for the
    // file-system ids of the process: the host keeps the owners and modes, the layer keeps the ids. The hosts' own checks do not apply (a host runs as one user).
    pub(crate) fn searches_all(&self) -> bool {
        capable(self, CAP_DAC_OVERRIDE) || capable(self, CAP_DAC_READ_SEARCH)
    }
    // Whether the ids uid and gid with the capabilities effective may do want (4 read, 2 write, 1 search or execute) to the file s describes.
    // CAP_DAC_OVERRIDE gives everything but the execution of a file that no one may execute, CAP_DAC_READ_SEARCH reading and the search of a directory.
    pub(crate) fn permits_fs(&self, s: &ArmuHostStat, want: u32) -> bool {
        let [user, group] = creds(self);
        let (uid, gid, effective) = (user.fs, group.fs, caps(self).effective);
        let directory = s.mode & 0o170000 == 0o040000;
        if effective >> CAP_DAC_OVERRIDE & 1 != 0 && (want & 1 == 0 || directory || s.mode & 0o111 != 0) {
            return true;
        }
        if effective >> CAP_DAC_READ_SEARCH & 1 != 0 && (want == 4 || (directory && want & 2 == 0)) {
            return true;
        }
        let class = if s.uid == uid {
            s.mode >> 6
        } else if s.gid == gid || identity_state::groups(self).contains(&s.gid) {
            s.mode >> 3
        } else {
            s.mode
        };
        class & want == want
    }
    #[expect(clippy::fn_params_excessive_bools, reason = "path adapter for open and other call groups")]
    pub(super) fn stat_of(&self, path: &[u8], follow: bool) -> Option<ArmuHostStat> {
        let mut s = ArmuHostStat::default();
        (self.stat_path(path, if follow { 0 } else { ARMU_HOST_AT_SYMLINK_NOFOLLOW }, &mut s) >= 0).then_some(s)
    }
    // Whether a process of the run executes the file at path. The host is asked only while one executes a file.
    #[expect(clippy::fn_params_excessive_bools, reason = "path adapter for open and other call groups")]
    pub(super) fn runs(&self, path: &[u8], follow: bool) -> bool {
        let busy = &self.h.state().busy;
        busy.borrow().executes_any() && self.stat_of(path, follow).is_some_and(|s| busy.borrow().executed(s.ino, s.mtime_ns))
    }
    fn parent_of(path: &[u8]) -> Vec<u8> {
        match path.iter().rposition(|&c| c == b'/') {
            Some(0) | None => vec![b'/'],
            Some(cut) => path.get(..cut).unwrap_or_default().to_vec(),
        }
    }
    // Check the mount of the object the call changes. Creation first looks up the last name, but removal
    // and rename need a writable parent even to look up that name. The host answers missing paths.
    pub(super) fn change_target(&self, path: &[u8], follow: Link) -> Result<Option<ArmuHostStat>, Errno> {
        let target = self.stat_of(path, matches!(follow, Link::Follow));
        if let Some(s) = &target {
            s.writable_mount()?;
        }
        Ok(target)
    }

    pub(super) fn entry_parent(&self, path: &[u8]) -> Result<Option<ArmuHostStat>, i64> {
        self.directory_stat(&Self::parent_of(path))
    }

    // The directory that holds the last component of rel, which names path. A final "." is in the directory path names, and
    // a final ".." in the one before it.
    pub(super) fn named_parent(&self, dirfd: i64, rel: &[u8], path: &[u8]) -> Result<Option<ArmuHostStat>, i64> {
        match tail_of(rel) {
            Tail::Name | Tail::Slash | Tail::Root => self.entry_parent(path),
            Tail::Dot => self.directory_stat(path),
            Tail::DotDot => self.directory_stat(&self.before_dot_dot(dirfd, rel)?),
        }
    }

    fn directory_stat(&self, path: &[u8]) -> Result<Option<ArmuHostStat>, i64> {
        let mut dir = ArmuHostStat::default();
        let r = self.stat_path(path, 0, &mut dir);
        if r < 0 {
            // A minimal host may omit stat or leave the root implicit.
            return if i64::from(r) == Errno::ENOSYS.negated() || (i64::from(r) == Errno::ENOENT.negated() && path == b"/") {
                Ok(None)
            } else {
                Err(i64::from(r))
            };
        }
        if dir.mode & 0o170000 != 0o040000 {
            return Err(Errno::ENOTDIR.negated());
        }
        Ok(Some(dir))
    }

    // A name that a call makes (mkdir, symlink, link, mknod, open with O_CREAT) takes write and search permission on its directory, unless the name is taken
    // (the host says EEXIST) or the directory is not there. A call that follows a symbolic link at the end of the name (follow: open without O_EXCL) makes the
    // name the link leads to, even a dangling one, and the directory of that name is the one checked.
    #[expect(clippy::fn_params_excessive_bools, reason = "path adapter for open and other call groups")]
    pub(crate) fn may_create(&self, path: &[u8], follow: bool) -> Result<(), i64> {
        if follow {
            self.may_create_name(&self.follow_end(path)?, None)
        } else {
            self.may_create_name(path, None)
        }
    }

    pub(super) fn may_create_name(&self, path: &[u8], link: Option<&ArmuHostStat>) -> Result<(), i64> {
        if path.starts_with(b"/proc/") {
            return Err(if self.node_at(path).is_some() { Errno::EEXIST } else { Errno::ENOENT }.negated());
        }
        if let Some(s) = self.stat_of(path, false) {
            return if link.is_some() || s.mount_flags() != 0 { Err(Errno::EEXIST.negated()) } else { Ok(()) };
        }
        if let Some(dir) = self.entry_parent(path)? {
            Mutation::Create(link).check(Some(&dir)).map_err(Errno::negated)?;
            if !self.permits_fs(&dir, 3) {
                return Err(Errno::EACCES.negated());
            }
        }
        Ok(())
    }
    // For a call that follows a symbolic link at the end of a path it walked (open without O_NOFOLLOW, stat without AT_SYMLINK_NOFOLLOW, chmod, execve and the
    // rest): the search permission of the directories the link goes through, which the host does not check (its own checks do not apply, as for the others). A
    // process with the privilege has nothing to be refused.
    #[expect(clippy::fn_params_excessive_bools, reason = "path adapter for open and other call groups")]
    pub(crate) fn follows(&self, path: &[u8], follow: bool) -> Result<(), i64> {
        if follow && !self.searches_all() {
            self.follow_end(path)?;
        }
        Ok(())
    }
    // An entry that goes (unlink, rmdir, the name rename takes away or replaces) needs write and search permission on its directory, and in a sticky directory
    // the entry or the directory has to be the caller's.
    pub(super) fn may_remove(&self, path: &[u8], dir: Option<ArmuHostStat>, operation: Removal) -> Result<(), Halt> {
        let replaces = matches!(operation, Removal::Replacement);
        if replaces && path.starts_with(b"/proc/") {
            return self.may_create(path, false).map_err(Halt::from_error);
        }
        let Some(dir) = dir else { return Ok(()) };
        let any_owner = capable(self, CAP_FOWNER);
        if any_owner && capable(self, CAP_DAC_OVERRIDE) {
            return Ok(());
        }
        let entry = self.stat_of(path, false);
        if !replaces && entry.is_none() {
            return Ok(());
        }
        if !self.permits_fs(&dir, 3) {
            return Err(Errno::EACCES.into());
        }
        let me = creds(self)[0].fs;
        if dir.mode & 0o1000 != 0 && entry.is_some_and(|s| s.uid != me) && dir.uid != me && !any_owner {
            return Err(Errno::EPERM.into());
        }
        Ok(())
    }
    // chmod, chown and the setting of times to a given time are for the owner of the file.
    pub(super) fn owns(&self, s: &ArmuHostStat) -> bool {
        capable(self, CAP_FOWNER) || s.uid == creds(self)[0].fs
    }
    // chown by a process without the privilege: the owner may give the file to its own group (or one it is a member of), nothing else changes hands. An id of
    // ARMU_HOST_ID_KEEP asks for no change.
    pub(super) fn check_owner(&self, s: &ArmuHostStat, uid: u32, gid: u32) -> Result<(), Errno> {
        s.writable_mount()?;
        if capable(self, CAP_CHOWN) || (uid == ARMU_HOST_ID_KEEP && gid == ARMU_HOST_ID_KEEP) {
            return Ok(());
        }
        let me = creds(self);
        let user_ok = uid == ARMU_HOST_ID_KEEP || uid == s.uid;
        let group_ok = gid == ARMU_HOST_ID_KEEP || gid == s.gid || gid == me[1].fs || identity_state::groups(self).contains(&gid);
        if s.uid == me[0].fs && user_ok && group_ok {
            Ok(())
        } else {
            Err(Errno::EPERM)
        }
    }
}

// Parent lookup precedes this check and mode checks follow it.
// Link takes write access to the destination before comparing mounts.
pub(super) enum Mutation<'a> {
    Remove,
    Create(Option<&'a ArmuHostStat>),
}

impl Mutation<'_> {
    pub(super) fn check(self, target: Option<&ArmuHostStat>) -> Result<(), Errno> {
        if let Some(dir) = target {
            dir.writable_mount()?;
            if let Self::Create(Some(source)) = self {
                source.same_mount(dir)?;
                source.writable_mount()?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_only_target_precedes_the_mount_of_a_hard_link() {
        let source = ArmuHostStat::default();
        let mut target = ArmuHostStat::default();
        target.reserved[0] = ARMU_HOST_ST_RDONLY;
        assert_eq!(Mutation::Create(Some(&source)).check(Some(&target)), Err(Errno::EROFS));
        target.reserved[0] = 0;
        target.reserved[1] = 1;
        assert_eq!(Mutation::Create(Some(&source)).check(Some(&target)), Err(Errno::EXDEV));
        target.reserved[0] = ARMU_HOST_ST_RDONLY;
        assert_eq!(Mutation::Remove.check(Some(&target)), Err(Errno::EROFS));
    }
}
