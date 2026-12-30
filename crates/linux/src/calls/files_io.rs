#![forbid(unsafe_code)]

mod allocate;
mod splice;
#[cfg(test)]
mod tests;

use crate::answer::{Answer, Halt};
use crate::host::*;
use crate::{File, Proc};
use armuser_linux_logic::args::Args;
use armuser_linux_logic::descriptors::files::{MakeNode, NodeKind, OpenAt2, SyncRange};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::Fd;

struct SavedPosition {
    hfd: i32,
    offset: i64,
}

impl File {
    // Access mode 3 checks both permissions at open but grants neither data operation.
    pub(crate) fn can_read(&self) -> bool {
        matches!(self.status.get() & 3, 0 | 2)
    }
    pub(crate) fn can_write(&self) -> bool {
        matches!(self.status.get() & 3, 1 | 2)
    }
    pub(crate) fn plain(&self) -> bool {
        self.reopen && !self.dir && !self.chr && self.pipe.is_none() && self.special.is_none()
    }

    fn io_handle(&self) -> Result<i32, Halt> {
        let fd = self.handle();
        if fd < 0 {
            Err(Halt::from_error(i64::from(fd)))
        } else {
            Ok(fd)
        }
    }
}

impl Proc {
    pub(crate) fn sync_file_range(&mut self, args: Args) -> Answer {
        let q = SyncRange::parse(args)?;
        let f = self.data_file(u64::from(q.fd.get())).ok_or(Errno::EBADF)?;
        q.range?;
        if f.memfd().is_some() {
            Ok(0)
        } else if f.dir || f.plain() {
            self.settle_file(&f)?;
            Ok(0)
        } else {
            Err(Errno::ESPIPE.into())
        }
    }

    pub(crate) fn readahead(&mut self, [fd, ..]: Args) -> Answer {
        let fd = Fd::parse(fd)?;
        let f = self.data_file(u64::from(fd.get())).filter(|f| f.can_read()).ok_or(Errno::EBADF)?;
        if f.plain() || f.memfd().is_some() {
            Ok(0)
        } else {
            Err(Errno::EINVAL.into())
        }
    }

    pub(crate) fn openat2(&mut self, args: Args) -> Answer {
        let q = OpenAt2::parse(args)?;
        let raw = self.mem.read_array::<24>(q.addr).ok_or(Errno::EFAULT)?;
        // A nonzero extension byte precedes both a later fault and invalid fields in the header.
        for offset in OpenAt2::SIZE..q.size {
            let byte = q.addr.checked_add(offset).and_then(|at| self.mem.read_u8(at)).ok_or(Errno::EFAULT)?;
            if byte != 0 {
                return Err(Errno::E2BIG.into());
            }
        }
        self.openat(q.open(raw)?)
    }

    pub(crate) fn mknodat(&mut self, args: Args) -> Answer {
        let q = MakeNode::parse(args)?;
        let (path, tail) = self.resolve_entry(q.dir, q.path).map_err(Halt::from_error)?;
        if let Some(e) = self.create_refusal(&path, tail) {
            return Err(Halt::from_error(e));
        }
        self.may_create(&path, false).map_err(Halt::from_error)?;
        if q.kind == NodeKind::Special {
            let taken = self.h.stat(&path, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut ArmuHostStat::default()) >= 0;
            return Err(if taken { Errno::EEXIST } else { Errno::EPERM }.into());
        }
        let born = self.birth(&path);
        let fd = self.h.open(&path, ARMU_HOST_O_WRONLY | ARMU_HOST_O_CREAT | ARMU_HOST_O_EXCL, q.mode & !self.umask);
        if fd < 0 {
            return Err(Halt::from_error(i64::from(fd)));
        }
        let owned = if born.plain() { Ok(()) } else { self.own_new_fd(fd, &born) };
        self.h.close(fd);
        if let Err(halt) = owned {
            // Ownership failure records the stop after close and leaves EIO in the result.
            self.halt(halt);
            return Err(Errno::EIO.into());
        }
        Ok(0)
    }

    fn seek_for_io(&self, hfd: i32, at: i64) -> Result<SavedPosition, Halt> {
        let was = self.h.seek(hfd, 0, ARMU_HOST_SEEK_CUR);
        if was < 0 {
            return Err(Halt::from_error(was));
        }
        if self.h.seek(hfd, at, ARMU_HOST_SEEK_SET) < 0 {
            return Err(Errno::EIO.into());
        }
        Ok(SavedPosition { hfd, offset: was })
    }

    fn restore_after_io(&self, file: &File, position: SavedPosition, call: &str) -> Result<(), Halt> {
        let SavedPosition { hfd, offset } = position;
        self.fetch_at_position(hfd);
        if self.h.seek(hfd, offset, ARMU_HOST_SEEK_SET) < 0 {
            return Err(Halt::host(&format!("{call}: the host did not move the file back to its position")));
        }
        file.seek_done(offset);
        Ok(())
    }
}
