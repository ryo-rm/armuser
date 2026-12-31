#![forbid(unsafe_code)]

use super::FileKey;
use crate::answer::Halt;
use crate::host::{Host, ARMU_HOST_O_APPEND, ARMU_HOST_SEEK_CUR, ARMU_HOST_SEEK_SET};
use crate::{File, PAGE};
use alloc::collections::BTreeSet;
use alloc::rc::Rc;
use armuser_linux_logic::errno::Errno;
use core::cell::{Cell, RefCell};

// Whether the host would append what is written through f at an offset.
pub(super) fn appends(f: &File) -> bool {
    f.hflags.get() & ARMU_HOST_O_APPEND != 0
}

// Whether the pages of a file can be written back through f.
pub(super) fn writes_back(f: &File) -> bool {
    f.status.get() & 3 == 2 && !appends(f)
}

// The file behind an object.
pub(crate) struct Backing {
    pub(crate) key: FileKey,
    // The handle the pages are read and written through: that of a mapping, and of one that was open for writing once there is one.
    pub(super) file: RefCell<Rc<File>>,
    pub(super) size: Cell<u64>,
    pub(super) dirty: RefCell<BTreeSet<u64>>,
}

impl Backing {
    pub(crate) fn new(file: Rc<File>, size: u64, key: FileKey) -> Backing {
        Backing { key, file: RefCell::new(file), size: Cell::new(size), dirty: RefCell::default() }
    }
    pub(crate) fn size(&self) -> u64 {
        self.size.get()
    }
    pub(crate) fn replace_size(&self, size: u64) -> u64 {
        let old = self.size.replace(size);
        if old != size {
            self.dirty.borrow_mut().split_off(&size.div_ceil(PAGE));
        }
        old
    }
    // Whether the pages are read through a descriptor that appends and none that can write them back was to be had.
    pub(crate) fn appends(&self) -> bool {
        appends(&self.file.borrow())
    }
    pub(crate) fn is_dirty(&self, index: u64) -> bool {
        self.dirty.borrow().contains(&index)
    }
    // The dirty pages in [first, end).
    pub(crate) fn dirty_in(&self, first: u64, end: u64) -> Vec<u64> {
        self.dirty.borrow().range(first..end.max(first)).copied().collect()
    }
    // Runs f on the handle with its position at `at`, and puts the position back.
    fn at<R>(&self, at: u64, f: impl FnOnce(Host, i32) -> Result<R, Halt>) -> Result<R, Halt> {
        let file = self.file.borrow().clone();
        let hfd = file.handle();
        if hfd < 0 {
            return Err(Halt::from_error(i64::from(hfd)));
        }
        let h = file.host;
        let was = h.seek(hfd, 0, ARMU_HOST_SEEK_CUR);
        if was < 0 {
            return Err(Halt::from_error(was));
        }
        let to = h.seek(hfd, i64::try_from(at).unwrap_or(i64::MAX), ARMU_HOST_SEEK_SET);
        let r = if to < 0 { Err(Halt::from_error(to)) } else { f(h, hfd) };
        let back = h.seek(hfd, was, ARMU_HOST_SEEK_SET);
        if back < 0 {
            return Err(Halt::from_error(back));
        }
        r
    }
    // Reads the file from `at` into buf up to the end of the file, and returns the count.
    pub(super) fn read(&self, at: u64, buf: &mut [u8]) -> Result<usize, Halt> {
        self.at(at, |h, hfd| {
            let mut got = 0usize;
            while let Some(rest) = buf.get_mut(got..).filter(|r| !r.is_empty()) {
                let r = h.read(hfd, rest);
                if r < 0 {
                    return Err(Halt::from_error(i64::from(r)));
                }
                if r == 0 {
                    break;
                }
                got = got.checked_add(usize::try_from(r).map_err(|_| Errno::EIO)?).ok_or(Errno::EIO)?;
            }
            Ok(got)
        })
    }
    pub(super) fn write(&self, at: u64, data: &[u8]) -> Result<(), Halt> {
        self.at(at, |h, hfd| {
            let mut done = 0usize;
            while let Some(rest) = data.get(done..).filter(|r| !r.is_empty()) {
                let r = h.write(hfd, rest);
                if r <= 0 {
                    return Err(if r < 0 { Halt::from_error(i64::from(r)) } else { Errno::EIO.into() });
                }
                done = done.checked_add(usize::try_from(r).map_err(|_| Errno::EIO)?).ok_or(Errno::EIO)?;
            }
            Ok(())
        })
    }
}
