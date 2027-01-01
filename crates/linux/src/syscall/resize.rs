#![forbid(unsafe_code)]

use super::*;
use crate::answer::{signed_answer, Answer, Halt};
use armuser_linux_logic::{
    args::uint,
    descriptors::paths::{Access, At},
    errno::Errno,
    open::OpenFlags,
};

impl Proc {
    // ftruncate: the size of the file of a descriptor opened for writing. The position does not move.
    pub(super) fn resize_file(&mut self, fd: u64, length: i64) -> Answer {
        let f = self.data_file(fd).ok_or(Errno::EBADF)?;
        if let Some(kind) = f.special.as_ref().and_then(|s| s.kind()) {
            return kind.truncate(self, &f, length);
        }
        if f.pipe.is_some() || f.special.is_some() || f.dir || !f.can_write() {
            return Err(Errno::EINVAL.into());
        }
        let hfd = f.handle();
        if hfd < 0 {
            return Err(Halt::from_error(i64::from(hfd)));
        }
        let r = self.h.ftruncate(hfd, length);
        if r >= 0 {
            self.file_changed(crate::shared_file::key(&f), 0, 0);
        }
        signed_answer(i64::from(r))
    }

    pub(super) fn resize_path(&mut self, path_addr: u64, length: i64) -> Answer {
        use armuser_linux_logic::descriptors::procfs::{PROC_SUPER_MAGIC, REG};
        let path = self.resolve_following(i64::from(AT_FDCWD), path_addr, true).map_err(Halt::from_error)?;
        let node = self.node_at(&path);
        if self.object_link(&path) || node.is_some_and(|node| node.kind() == S_IFCHR) {
            return Err(Errno::EINVAL.into());
        }
        if let Some(s) = self.stat_of(&path, true) {
            self.may_open(&s, OpenFlags::WRONLY)?;
            if node.is_some_and(|node| node.magic() == PROC_SUPER_MAGIC && node.kind() == REG) {
                return Ok(0);
            }
        }
        if self.runs(&path, true) {
            return Err(Errno::ETXTBSY.into());
        }
        let state = self.h.state();
        let (fetch, epoch) = (&state.source.fetch, state.epoch.get());
        let hfd = fetch.take_held(&path, epoch).unwrap_or_else(|| self.h.open(&path, ARMU_HOST_O_WRONLY, 0));
        if hfd < 0 {
            return Err(Halt::from_error(i64::from(hfd)));
        }
        let r = self.h.ftruncate(hfd, length);
        if r == crate::fetch::AGAIN {
            // A fetch retry must find the same open file.
            fetch.file_range(0, length.cast_unsigned(), Some(&path));
            if let Some((old, _)) = fetch.hold(hfd, epoch, &path).filter(|&(_, at)| at == epoch) {
                self.h.close(old);
            }
            return Err(Halt::FetchFirst);
        }
        let mut s = ArmuHostStat::default();
        if r >= 0 && !state.files.borrow().is_empty() && self.h.fstat(hfd, &mut s) >= 0 {
            self.file_changed(crate::shared_file::key_of(s.ino, s.file_identity), 0, 0);
        }
        self.h.close(hfd);
        signed_answer(i64::from(r))
    }

    pub(super) fn faccessat(&mut self, Access { at, mode, flags }: Access) -> Answer {
        Self::check_arg("faccessat2", "flags", flags)?;
        if flags & 0x200 != 0 {
            self.access_path(at, uint(mode), flags)
        } else {
            as_real(self, |p| p.access_path(at, uint(mode), flags))
        }
    }

    fn access_path(&mut self, at: At, want: u32, flags: u64) -> Answer {
        let follow = flags & AT_SYMLINK_NOFOLLOW == 0;
        let path = self.resolve_following(at.dir, at.path, follow).map_err(Halt::from_error)?;
        let mut s = ArmuHostStat::default();
        let r = self.stat_path(&path, if follow { 0 } else { ARMU_HOST_AT_SYMLINK_NOFOLLOW }, &mut s);
        if r < 0 {
            return Err(Halt::from_error(i64::from(r)));
        }
        if self.permits_fs(&s, want) {
            Ok(0)
        } else {
            Err(Errno::EACCES.into())
        }
    }
}
