#![forbid(unsafe_code)]

use super::identity::Birth;
use super::identity_state::{capable, creds, CAP_DAC_OVERRIDE, CAP_FOWNER};
use crate::answer::Halt;
use crate::host::{ArmuHostStat, FileKind, ARMU_HOST_AT_SYMLINK_NOFOLLOW, ARMU_HOST_ST_RDONLY};
use crate::Proc;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::open::OpenFlags as Flags;

impl Proc {
    pub(super) fn check_open(&self, path: &[u8], flags: Flags) -> Result<Option<Birth>, Halt> {
        self.follows(path, flags.follows()).map_err(Halt::from_error)?;
        if flags.contains(Flags::TRUNC) && self.shares(path) {
            return Err(self.limit_halt("openat", "O_TRUNC of a file that a shared mapping holds", ""));
        }
        if flags.contains(Flags::PATH) {
            return Ok(None);
        }
        let at = if flags.contains(Flags::NOFOLLOW) { ARMU_HOST_AT_SYMLINK_NOFOLLOW } else { 0 };
        let has_sockets = self.h.state().sockets.try_borrow().is_ok_and(|g| g.has_paths());
        if has_sockets && self.h.path_stat(path, at).is_ok_and(|named| self.names_socket(&named)) {
            return Err(Errno::ENXIO.into());
        }
        // Without O_EXCL the host does not tell us whether we created the file.
        let born = flags.contains(Flags::CREAT).then(|| self.birth(path)).filter(|b| !b.plain());
        let existed = born.is_some() && !flags.exclusive() && self.h.path_stat(path, 0).is_ok();
        if flags.writes() || flags.contains(Flags::CREAT) || flags.contains(Flags::TRUNC) || !capable(self, CAP_DAC_OVERRIDE) {
            self.check_open_permissions(path, flags)?;
        }
        if flags.contains(Flags::NOATIME) && !flags.exclusive() && !capable(self, CAP_FOWNER) {
            self.check_noatime(path, flags, at)?;
        }
        if (flags.writes() || flags.contains(Flags::TRUNC)) && !flags.exclusive() && self.runs(path, flags.follows()) {
            return Err(Errno::ETXTBSY.into());
        }
        Ok(born.filter(|_| !existed))
    }

    fn check_open_permissions(&self, path: &[u8], flags: Flags) -> Result<(), Halt> {
        match self.stat_of(path, !flags.contains(Flags::NOFOLLOW)) {
            Some(found) if !flags.exclusive() => self.may_open(&found, flags)?,
            None if flags.contains(Flags::CREAT) => self.may_create(path, flags.follows()).map_err(Halt::from_error)?,
            Some(_) | None => {}
        }
        Ok(())
    }

    pub(crate) fn may_open(&self, stat: &ArmuHostStat, flags: Flags) -> Result<(), Errno> {
        let read = flags.contains(Flags::RDWR) || !flags.contains(Flags::WRONLY);
        let write = flags.writes() || flags.contains(Flags::TRUNC);
        if stat.kind() == FileKind::Directory && write {
            return Ok(()); // The host answers EISDIR.
        }
        let want = (u32::from(read) << 2) | (u32::from(write) << 1);
        self.file_access(stat, want, flags)
    }

    // Sysfs and O_TRUNC refuse writes before the mode check. On a read-only bind
    // mount an ordinary open or truncate checks the mode first.
    pub(crate) fn file_access(&self, stat: &ArmuHostStat, want: u32, flags: Flags) -> Result<(), Errno> {
        let writes = stat.kind() == FileKind::Regular && want & 2 != 0 && !flags.contains(Flags::DIRECTORY);
        let mount_first = flags.contains(Flags::TRUNC) || stat.reserved[2] == armuser_linux_logic::descriptors::procfs::SYSFS_MAGIC;
        if writes && mount_first {
            stat.writable_mount()?;
        }
        if !self.permits_fs(stat, want) {
            return Err(Errno::EACCES);
        }
        if writes && !mount_first {
            stat.writable_mount()?;
        }
        Ok(())
    }

    // File type errors precede the O_NOATIME ownership check.
    fn check_noatime(&self, path: &[u8], flags: Flags, at: u32) -> Result<(), Errno> {
        let Ok(before) = self.h.path_stat(path, at) else { return Ok(()) };
        let [user, _] = creds(self);
        if before.uid == user.fs {
            return Ok(());
        }
        match before.kind() {
            FileKind::Symlink => Ok(()),
            FileKind::Directory if flags.contains(Flags::CREAT) => Err(Errno::EISDIR),
            FileKind::Directory if flags.writes() || flags.contains(Flags::TRUNC) => Ok(()),
            FileKind::Directory => Err(Errno::EPERM),
            FileKind::Regular | FileKind::Character | FileKind::Other => flags.contains(Flags::DIRECTORY).then_some(()).ok_or(Errno::EPERM),
        }
    }
}

impl ArmuHostStat {
    pub(crate) fn mount_flags(&self) -> u64 {
        self.reserved[0] & ARMU_HOST_ST_RDONLY
    }

    // The last word names a mount of the layer. Host files there can differ in flags and mount id from the layer's own.
    pub(crate) fn same_mount(&self, other: &Self) -> Result<(), Errno> {
        let host = |s: &Self| (s.reserved[1], s.mount_flags());
        if self.reserved[2] != other.reserved[2] || self.reserved[2] == 0 && host(self) != host(other) {
            return Err(Errno::EXDEV);
        }
        Ok(())
    }

    pub(crate) fn writable_mount(&self) -> Result<(), Errno> {
        if self.mount_flags() != 0 {
            return Err(Errno::EROFS);
        }
        Ok(())
    }
}
