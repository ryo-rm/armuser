#![forbid(unsafe_code)]

use crate::answer::Halt;
use crate::host::{ARMU_HOST_SEEK_CUR, ARMU_HOST_SEEK_SET};
use crate::{page_up, File, Proc};
use alloc::rc::Rc;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::byte_count;

#[derive(Clone, Copy)]
pub(super) struct FileRead {
    pub len: u64,
    pub offset: u64,
}

pub(super) struct FirstPiece {
    hfd: i32,
    was: i64,
    chunk: Vec<u8>,
    got: usize,
}

const RESTORE: &str = "mmap: the host did not move the file back to its position";

impl Proc {
    pub(super) fn held_of(&self, f: Option<&File>, offset: u64) -> Option<u64> {
        let f = f.filter(|f| !f.chr)?;
        let mut st = crate::host::ArmuHostStat::default();
        let hfd = f.handle();
        (hfd >= 0 && self.h.fstat(hfd, &mut st) >= 0).then(|| page_up(st.size).saturating_sub(offset))
    }

    // Probe before placement, restoring the position even if the host requests a fetch.
    pub(super) fn read_first(&mut self, f: &File, read: FileRead, probe: u64) -> Result<FirstPiece, Halt> {
        let hfd = f.handle();
        if hfd < 0 {
            return Err(Halt::from_error(i64::from(hfd)));
        }
        let was = self.h.seek(hfd, 0, ARMU_HOST_SEEK_CUR);
        if was < 0 {
            return Err(Halt::from_error(was));
        }
        let size = usize::try_from(probe.min(1 << 20)).map_err(|_| Errno::ENOMEM)?;
        let mut chunk = vec![0; size];
        let r = self.h.seek(hfd, read.offset.cast_signed(), ARMU_HOST_SEEK_SET);
        let got = if r < 0 || chunk.is_empty() { r.min(0) } else { i64::from(self.h.read(hfd, &mut chunk)) };
        if got == i64::from(crate::fetch::AGAIN) {
            self.h.state().source.fetch.file_range(read.offset, read.len, None);
        }
        if self.h.seek(hfd, was, ARMU_HOST_SEEK_SET) < 0 {
            return Err(Halt::host(RESTORE));
        }
        let got = usize::try_from(got).map_err(|_| Halt::from_error(got))?;
        Ok(FirstPiece { hfd, was, chunk, got })
    }

    pub(super) fn read_into(&mut self, first: FirstPiece, addr: u64, read: FileRead) -> Result<(), Halt> {
        let FirstPiece { hfd, was, got, .. } = first;
        if got == 0 {
            return Ok(());
        }
        if byte_count(got) >= read.len {
            return self.write_piece(&first, addr);
        }
        let pos = read.offset.cast_signed().saturating_add(byte_count(got).cast_signed());
        let seek = self.h.seek(hfd, pos, ARMU_HOST_SEEK_SET);
        let result = if seek < 0 { Err(Halt::from_error(seek)) } else { self.read_more(first, addr, read) };
        if self.h.seek(hfd, was, ARMU_HOST_SEEK_SET) < 0 {
            // The bytes were already copied. A host stop must not undo the mapping.
            self.halt(Halt::host(RESTORE));
            return Ok(());
        }
        result
    }

    fn write_piece(&mut self, piece: &FirstPiece, at: u64) -> Result<(), Halt> {
        let bytes = piece.chunk.get(..piece.got).ok_or_else(|| Halt::host("mmap: the host read more bytes than requested"))?;
        self.mem.write(at, bytes).ok_or(Errno::EFAULT)?;
        Ok(())
    }

    fn read_more(&mut self, mut piece: FirstPiece, addr: u64, read: FileRead) -> Result<(), Halt> {
        let mut done = 0u64;
        while piece.got != 0 && done < read.len {
            self.write_piece(&piece, addr.checked_add(done).ok_or(Errno::EFAULT)?)?;
            done = done.checked_add(byte_count(piece.got)).ok_or(Errno::EFAULT)?;
            if done >= read.len {
                break;
            }
            let want = usize::try_from(read.len.abs_diff(done)).unwrap_or(usize::MAX).min(piece.chunk.len());
            let next = self.h.read(piece.hfd, piece.chunk.get_mut(..want).unwrap_or_default());
            if next == crate::fetch::AGAIN {
                self.h.state().source.fetch.file_range(read.offset, read.len, None);
            }
            piece.got = usize::try_from(next).map_err(|_| Halt::from_error(i64::from(next)))?;
        }
        Ok(())
    }

    // Growth continues at the next file offset, even across a hole left by a shrink.
    pub(super) fn read_image_pages(&mut self, lo: u64, hi: u64, tail: Option<&(Rc<[u8]>, u64)>) -> Result<(), Halt> {
        let Some((name, offset)) = tail else { return Ok(()) };
        let Some(image) = self.vm.image_file(name) else {
            self.mem.guard_beyond(lo, hi);
            return Ok(());
        };
        let len = hi.abs_diff(lo);
        let held = page_up(image.size).saturating_sub(*offset);
        if held == 0 || self.may_reopen(&image.path, 4).is_err() {
            self.mem.guard_beyond(lo, hi);
            return Ok(());
        }
        let fd = self.h.open(&image.path, crate::host::ARMU_HOST_O_RDONLY, 0);
        if fd < 0 {
            return Err(Halt::from_error(i64::from(fd)));
        }
        let f = File::opened(self.h, fd, 0, image.path.to_vec(), 0);
        let mut st = crate::host::ArmuHostStat::default();
        if self.h.fstat(fd, &mut st) < 0 || (st.ino, st.size, st.mtime_ns) != (image.ino, image.size, image.mtime) {
            self.mem.guard_beyond(lo, hi);
            return Ok(());
        }
        if held < len {
            self.mem.guard_beyond(lo.saturating_add(held), hi);
        }
        let read = FileRead { len, offset: *offset };
        let first = self.read_first(&f, read, len)?;
        self.read_into(first, lo, read).map_err(|e| if self.mem.take_short() { Errno::ENOMEM.into() } else { e })
    }
}
