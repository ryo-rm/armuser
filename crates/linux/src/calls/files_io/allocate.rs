use crate::answer::{signed_answer, Answer, Halt};
use crate::host::ARMU_HOST_O_APPEND;
use crate::shared_file::key;
use crate::{File, Proc};
use armuser_linux_logic::args::Args;
use armuser_linux_logic::descriptors::files::{Action, Fallocate};
use armuser_linux_logic::errno::Errno;
use core::ops::Range;

const PUNCH_MAX: u64 = 1 << 20;

impl Proc {
    pub(crate) fn fallocate(&mut self, args: Args) -> Answer {
        let q = Fallocate::parse(args)?;
        let f = self.data_file(u64::from(q.fd.get())).ok_or(Errno::EBADF)?;
        let range = q.range?;
        if !f.can_write() {
            return Err(Errno::EBADF.into());
        }
        if f.pipe.is_some() {
            return Err(Errno::ESPIPE.into());
        }
        if f.memfd().is_none() && !f.plain() {
            return Err(Errno::ENODEV.into());
        }
        let end = range.end?;
        if let Some(m) = f.memfd() {
            m.allocate_range(self, range.action, range.start.cast_unsigned()..end.cast_unsigned())?;
            return Ok(0);
        }
        self.allocate_file(&f, range.action, range.start..end)
    }

    fn allocate_file(&mut self, f: &File, action: Action, range: Range<i64>) -> Answer {
        if action == Action::Unsupported {
            return Err(self.limit_halt("fallocate", "a mode other than 0, KEEP_SIZE and PUNCH_HOLE with KEEP_SIZE", ""));
        }
        let hfd = f.io_handle()?;
        let size = i64::try_from(self.h.file_stat(hfd)?.size).unwrap_or(i64::MAX);
        if action == Action::Extend && range.end > size {
            let result = self.h.ftruncate(hfd, range.end);
            // Refresh the size even when the host refused the extension.
            self.file_changed(key(f), 0, 0);
            return signed_answer(i64::from(result));
        }
        if action != Action::Punch || range.start >= size {
            return Ok(0);
        }
        if f.hflags.get() & ARMU_HOST_O_APPEND != 0 {
            return Err(self.limit_halt("fallocate", "PUNCH_HOLE on a file opened with O_APPEND", ""));
        }
        if self.write_stales("fallocate", f) {
            return Ok(0);
        }
        if range.end >= size {
            let cut = self.h.ftruncate(hfd, range.start);
            if cut < 0 {
                return Err(Halt::from_error(i64::from(cut)));
            }
            if self.h.ftruncate(hfd, size) < 0 {
                return Err(Halt::host("fallocate: the host did not grow the file back to its size"));
            }
            self.file_changed(key(f), range.start.cast_unsigned(), size.cast_unsigned());
            return Ok(0);
        }
        self.punch(f, hfd, range)
    }

    fn punch(&mut self, f: &File, hfd: i32, range: Range<i64>) -> Answer {
        if range.end.abs_diff(range.start) > PUNCH_MAX {
            return Err(self.limit_halt("fallocate", "PUNCH_HOLE of more than 1 MiB inside a file", ""));
        }
        let saved = self.seek_for_io(hfd, range.start)?;
        let mut at = range.start;
        let result = self.zero_range(hfd, &mut at, range.end);
        // Even a failed write leaves a prefix. Failure to restore the position takes precedence.
        self.restore_after_io(f, saved, "fallocate")?;
        self.file_changed(key(f), range.start.cast_unsigned(), at.cast_unsigned());
        result
    }

    fn zero_range(&self, hfd: i32, at: &mut i64, end: i64) -> Answer {
        let zeros = [0; 4096];
        while *at < end {
            let count = usize::try_from(end.abs_diff(*at).min(4096)).map_err(|_| Errno::EIO)?;
            let chunk = zeros.get(..count).ok_or(Errno::EIO)?;
            let w = self.h.write(hfd, chunk);
            if w < 0 {
                return Err(Halt::from_error(i64::from(w)));
            }
            if w == 0 {
                return Err(Errno::EIO.into());
            }
            *at = at.saturating_add(i64::from(w));
        }
        Ok(0)
    }
}
