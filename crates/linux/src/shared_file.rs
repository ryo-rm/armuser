// Shared mappings of a regular file of the host (linux.h, "Shared files"): one shared object (shared.rs) holds the bytes of a file for every mapping
// of it, in every process. A page is read from the file at its first use. A store makes its page dirty, and a dirty page is written to the file before
// the layer reads the file, at msync and fsync, and when the last mapping goes. A call that changes the file puts the new bytes in the pages.
use crate::guest::GuestMem;
use crate::host::{ArmuHostStat, Host, ARMU_HOST_O_APPEND, ARMU_HOST_SEEK_CUR, ARMU_HOST_SEEK_SET};
use crate::shared::{Miss, Object};
use crate::{File, Proc, PAGE};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;

// What names a file of the host: its inode number and identity.
pub(crate) type FileKey = (u64, u64);

// The pages one first use reads at most.
const READ_AHEAD: u64 = 16;

pub(crate) const LOST_WRITE: &str = "a write back of a shared mapping that the host refused or did not take whole (linux.h, \"Shared files\")";

// The key of a regular file that was opened by its path; None for every other descriptor and for a file the host does not name, which have no
// shared object.
pub(crate) fn key(f: &File) -> Option<FileKey> {
    if !f.reopen || f.dir || f.chr || f.pipe.is_some() || f.special.is_some() {
        return None;
    }
    key_of(f.ino, f.file_identity?)
}

// Zero is what a host gives for a number or an identity it does not have (host.h): two files would be one.
pub(crate) fn key_of(ino: u64, identity: u64) -> Option<FileKey> {
    (ino != 0 && identity != 0).then_some((ino, identity))
}

// The offset of the page index in a file of size bytes, and how many bytes of the page the file has.
pub(crate) fn extent(size: u64, index: u64) -> (u64, usize) {
    let at = index.saturating_mul(PAGE);
    (at, size.saturating_sub(at).min(PAGE) as usize)
}

// The bytes of the page index that lie in [lo, hi): where they begin in the page and how many there are. None when there are none.
pub(crate) fn window(lo: u64, hi: u64, index: u64) -> Option<(usize, usize)> {
    let at = index.checked_mul(PAGE)?;
    let first = lo.max(at);
    let end = hi.min(at.saturating_add(PAGE));
    (first < end).then(|| ((first - at) as usize, (end - first) as usize))
}

// The pages of a file that a growth from old to new bytes brought inside it, of those a mapping of len bytes from offset on has.
pub(crate) fn newly_inside(offset: u64, len: u64, old: u64, new: u64) -> Range<u64> {
    let first = old.div_ceil(PAGE).max(offset / PAGE);
    first..new.div_ceil(PAGE).min(offset.saturating_add(len) / PAGE).max(first)
}

// Whether the host would append what is written through f at an offset.
fn appends(f: &File) -> bool {
    f.hflags.get() & ARMU_HOST_O_APPEND != 0
}

// Whether the pages of a file can be written back through f.
fn writes_back(f: &File) -> bool {
    f.status.get() & 3 == 2 && !appends(f)
}

// The file behind an object.
pub(crate) struct Backing {
    pub(crate) key: FileKey,
    // The handle the pages are read and written through: that of a mapping, and of one that was open for writing once there is one.
    file: RefCell<Rc<File>>,
    size: Cell<u64>,
    dirty: RefCell<BTreeSet<u64>>,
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
    fn at<R>(&self, at: u64, f: impl FnOnce(Host, i32) -> Result<R, i64>) -> Result<R, i64> {
        let file = self.file.borrow().clone();
        let hfd = file.handle();
        if hfd < 0 {
            return Err(hfd as i64);
        }
        let h = file.host;
        let was = h.seek(hfd, 0, ARMU_HOST_SEEK_CUR);
        if was < 0 {
            return Err(was);
        }
        let to = h.seek(hfd, i64::try_from(at).unwrap_or(i64::MAX), ARMU_HOST_SEEK_SET);
        let r = if to < 0 { Err(to) } else { f(h, hfd) };
        let back = h.seek(hfd, was, ARMU_HOST_SEEK_SET);
        if back < 0 {
            return Err(back);
        }
        r
    }
    // Reads the file from `at` into buf up to the end of the file, and returns the count.
    fn read(&self, at: u64, buf: &mut [u8]) -> Result<usize, i64> {
        self.at(at, |h, hfd| {
            let mut got = 0;
            while let Some(rest) = buf.get_mut(got..).filter(|r| !r.is_empty()) {
                let r = h.read(hfd, rest);
                if r < 0 {
                    return Err(r as i64);
                }
                if r == 0 {
                    break;
                }
                got += r as usize;
            }
            Ok(got)
        })
    }
    fn write(&self, at: u64, data: &[u8]) -> Result<(), i64> {
        self.at(at, |h, hfd| {
            let mut done = 0;
            while let Some(rest) = data.get(done..).filter(|r| !r.is_empty()) {
                let r = h.write(hfd, rest);
                if r <= 0 {
                    return Err(if r < 0 { r as i64 } else { -(crate::host::ARMU_ERRNO_EIO as i64) });
                }
                done += r as usize;
            }
            Ok(())
        })
    }
}

impl Object {
    // A later mapping of the file came through `file`: a handle that writes replaces one that only reads.
    pub(crate) fn offer(&self, file: &Rc<File>) {
        let Some(b) = self.file.as_ref() else { return };
        if writes_back(file) && !writes_back(&b.file.borrow()) {
            *b.file.borrow_mut() = file.clone();
        }
    }
    pub(crate) fn mark(&self, index: u64) {
        if let Some(b) = self.file.as_ref() {
            #[cfg(armuser_sched_trace)]
            crate::share_log::record(crate::share_log::FILE_MARK, [0, 0, 0, self.id, index as u32, 0]);
            b.dirty.borrow_mut().insert(index);
        }
    }
    // Reads the page index and the ones after it that are not there from the file.
    pub(crate) fn load(&self, index: u64) -> Result<*mut u8, Miss> {
        let Some(b) = self.file.as_ref() else { return Err(Miss::Beyond) };
        let mut n = 1;
        while n < READ_AHEAD && self.holds(index + n) && self.resident(index + n).is_none() {
            n += 1;
        }
        let mut bytes = vec![0u8; (n * PAGE) as usize];
        let at = index * PAGE;
        if let Err(e) = b.read(at, &mut bytes) {
            if e == crate::fetch::AGAIN as i64 {
                let file = b.file.borrow();
                file.host.state().source.fetch.file_range(at, n * PAGE, Some(&file.path()));
                return Err(Miss::Fetch);
            }
            return Err(Miss::Beyond); // a kernel answers a page it cannot read with SIGBUS
        }
        for (i, page) in bytes.chunks(PAGE as usize).enumerate() {
            let at = index + i as u64;
            // A page further on that the budget has no room for is left for its own use.
            match self.make(at) {
                Ok(frame) => {
                    #[allow(unsafe_code)]
                    // SAFETY: a frame is a page, and page is one.
                    unsafe {
                        core::ptr::copy_nonoverlapping(page.as_ptr(), frame, page.len())
                    };
                    #[cfg(armuser_sched_trace)]
                    crate::share_log::record(crate::share_log::FILE_LOAD, [0, 0, 0, self.id, at as u32, 0]);
                }
                Err(miss) if i == 0 => return Err(miss),
                Err(_) => break,
            }
        }
        self.resident(index).ok_or(Miss::Short)
    }
    // Writes the pages of `pages` that are dirty to the file, each up to the end of the file. No page map may let a cpu store to them.
    pub(crate) fn write_back(&self, pages: &[u64]) -> Result<(), i64> {
        let Some(b) = self.file.as_ref() else { return Ok(()) };
        for &index in pages.iter().filter(|&&i| b.is_dirty(i)) {
            let (at, n) = extent(b.size(), index);
            if let Some(p) = self.resident(index).filter(|_| n != 0) {
                let mut copy = [0u8; PAGE as usize];
                #[allow(unsafe_code)]
                // SAFETY: a frame is a page, and copy is one.
                unsafe {
                    core::ptr::copy(p, copy.as_mut_ptr(), copy.len())
                };
                b.write(at, copy.get(..n).unwrap_or_default())?;
                #[cfg(armuser_sched_trace)]
                crate::share_log::record(crate::share_log::FILE_WRITE, [0, 0, 0, self.id, index as u32, 0]);
            }
            b.dirty.borrow_mut().remove(&index);
            #[cfg(armuser_sched_trace)]
            crate::share_log::record(crate::share_log::FILE_CLEAN, [0, 0, 0, self.id, index as u32, 0]);
        }
        Ok(())
    }
    // Zeroes pages [first, end) of the file, as far as it goes: MADV_REMOVE. The pages in memory are zeroed with the rest (guest/shared.rs).
    pub(crate) fn punch(&self, first: u64, end: u64) -> Result<(), i64> {
        let Some(b) = self.file.as_ref() else { return Ok(()) };
        for index in first..end.min(b.size.get().div_ceil(PAGE)) {
            let (at, len) = extent(b.size.get(), index);
            let Some(chunk) = [0u8; PAGE as usize].get(..len).map(<[u8]>::to_vec) else { break };
            b.write(at, &chunk)?;
        }
        Ok(())
    }
    // The bytes [lo, hi) of the file changed: the pages that are there take them.
    pub(crate) fn patch(&self, lo: u64, hi: u64) -> Result<(), i64> {
        let Some(b) = self.file.as_ref() else { return Ok(()) };
        let hi = hi.min(b.size());
        if lo >= hi {
            return Ok(());
        }
        for index in self.residents(lo / PAGE, hi.div_ceil(PAGE)) {
            let (Some(p), Some((from, n))) = (self.resident(index), window(lo, hi, index)) else { continue };
            let mut copy = [0u8; PAGE as usize];
            let got = b.read(index * PAGE + from as u64, copy.get_mut(..n).unwrap_or_default())?;
            #[allow(unsafe_code)]
            // SAFETY: the window lies in the page, and got is at most its length.
            unsafe {
                core::ptr::copy(copy.as_ptr(), p.add(from), got)
            };
            #[cfg(armuser_sched_trace)]
            crate::share_log::record(crate::share_log::FILE_PATCH, [0, 0, 0, self.id, index as u32, 0]);
        }
        Ok(())
    }
    // The last mapping is gone: what is dirty goes to the file.
    pub(crate) fn close_file(&self) {
        let Some(b) = self.file.as_ref() else { return };
        let pages = b.dirty_in(0, u64::MAX);
        let host = b.file.borrow().host;
        if self.write_back(&pages).is_err() {
            host.state().lost_write.set(true);
        }
        if let Ok(mut all) = host.state().files.try_borrow_mut() {
            all.retain(|_, w| w.strong_count() != 0);
        };
    }
}

// The object of the file named by key, when a mapping holds one.
pub(crate) fn object_of(h: Host, key: &FileKey) -> Option<Rc<Object>> {
    h.state().files.borrow().get(key).and_then(std::rc::Weak::upgrade)
}

pub(crate) fn mapped_through(h: Host, f: &Rc<File>) -> bool {
    let object = key(f).and_then(|key| object_of(h, &key));
    object.is_some_and(|o| o.file.as_ref().is_some_and(|b| Rc::ptr_eq(&b.file.borrow(), f)))
}

// Takes the pages of `pages` of an object out of the reach of stores on every page map of `mems`, then writes them to the file.
pub(crate) fn flush<'a>(object: &Rc<Object>, pages: &[u64], mems: impl Iterator<Item = &'a mut GuestMem>) -> Result<(), i64> {
    if pages.is_empty() {
        return Ok(());
    }
    for mem in mems {
        // A store that the layer would not see may not come after the write.
        if !mem.share_clean(object, pages) {
            return Err(-(crate::host::ARMU_ERRNO_ENOMEM as i64));
        }
    }
    object.write_back(pages)
}

impl Proc {
    pub(crate) fn resize_object(&mut self, object: &Rc<Object>, size: u64) {
        let mut hidden = true;
        if size < object.size() {
            for mem in self.memories() {
                hidden &= mem.share_hide_beyond(object, size.div_ceil(PAGE));
            }
        }
        let old = object.size();
        object.resize(size, hidden);
        self.uncover(object, old);
    }
    // A memory file grew from old bytes: the private copies of it that had pages past its end, of every process, get those that are inside it now, with
    // what the file holds there. Only those pages are visited: the cost of a system call does not follow the size of the mappings.
    pub(crate) fn uncover(&mut self, object: &Rc<Object>, old: u64) {
        let new = object.size();
        if new.div_ceil(PAGE) <= old.div_ceil(PAGE) {
            return;
        }
        self.uncover_own(object, old, new);
        for p in self.world.peers.iter_mut().chain(self.lent.iter_mut()) {
            p.uncover_own(object, old, new);
        }
    }
    fn uncover_own(&mut self, object: &Rc<Object>, old: u64, new: u64) {
        let mut page = vec![0u8; PAGE as usize];
        for (start, stop, offset) in self.vm.copies_of(object) {
            let pages = newly_inside(offset, stop - start, old, new);
            if pages.is_empty() {
                continue;
            }
            let at = |index: u64| start + (index * PAGE - offset);
            let (lo, hi) = (at(pages.start), at(pages.end));
            // The direct region marks no page as past the end, and holds the memory of the whole mapping.
            let lazy = start >= self.mem.lazy_lo();
            if lazy && self.mem.beyond_page(lo, hi - lo).is_none() {
                continue;
            }
            // Only a page that was past the end is filled: the others may hold what the process stored.
            let filled: Vec<u64> =
                object.residents(pages.start, pages.end).into_iter().filter(|&index| !lazy || self.mem.beyond_page(at(index), 1).is_some()).collect();
            if lazy {
                self.mem.unguard_beyond(lo, hi);
            }
            for index in filled {
                // No call asked for this memory, so a quarter of the block stays free. A page without it stays past the end: SIGBUS, as a kernel
                // answers a page of a file it has no memory for.
                if lazy && self.mem.free_bytes() <= self.size / 4 {
                    self.mem.guard_beyond(at(index), at(index) + PAGE);
                    continue;
                }
                object.copy_out(index * PAGE, &mut page);
                let _ = self.put_for_embedder(at(index), &page);
            }
        }
    }
    // The memories of every process of the run: this one's and, during a system call, the others'.
    pub(crate) fn memories(&mut self) -> impl Iterator<Item = &mut GuestMem> {
        std::iter::once(&mut self.mem).chain(self.world.peers.iter_mut().map(|p| &mut p.mem)).chain(self.lent.iter_mut().map(|p| &mut p.mem))
    }
    // Writes the dirty pages of [first, end) of an object to its file.
    pub(crate) fn flush_pages(&mut self, object: &Rc<Object>, first: u64, end: u64) -> Result<(), i64> {
        let Some(pages) = object.file.as_ref().map(|b| b.dirty_in(first, end)) else { return Ok(()) };
        flush(object, &pages, self.memories())
    }
    // Before the layer reads or syncs the file of f: what its mappings stored is in it. 0, or the errno of the host, negated.
    pub(crate) fn file_settle(&mut self, f: &File) -> i64 {
        if self.h.state().files.borrow().is_empty() {
            return 0;
        }
        let Some(object) = key(f).and_then(|k| object_of(self.h, &k)) else { return 0 };
        self.flush_pages(&object, 0, u64::MAX).err().unwrap_or(0)
    }
    // Every file of the run that is mapped shared: sync and syncfs.
    pub(crate) fn files_settle(&mut self) -> i64 {
        let all: Vec<Rc<Object>> = self.h.state().files.borrow().values().filter_map(std::rc::Weak::upgrade).collect();
        let mut r = 0;
        for object in all {
            if let Err(e) = self.flush_pages(&object, 0, u64::MAX) {
                r = e;
            }
        }
        r
    }
    // A call changed the file named by key: its size, or the bytes [lo, hi). The pages of its mappings follow.
    pub(crate) fn file_changed(&mut self, key: Option<FileKey>, lo: u64, hi: u64) {
        let Some(object) = key.and_then(|k| object_of(self.h, &k)) else { return };
        let Some(b) = object.file.as_ref() else { return };
        let file = b.file.borrow().clone();
        let mut st = ArmuHostStat::default();
        let hfd = file.handle();
        if hfd < 0 || self.h.fstat(hfd, &mut st) < 0 {
            self.stop(crate::ARMU_STOP_HOST, "the host did not say the size of a file that a shared mapping holds, after a call changed it");
            return;
        }
        self.resize_object(&object, st.size);
        // The bytes change beside the cpu: decoded code of them goes. Another process drops its own when it next runs.
        for (at, n) in self.mem.shared_code() {
            self.core.invalidate(at, n);
        }
        if object.patch(lo, hi).is_err() {
            self.stop(crate::ARMU_STOP_HOST, "the host did not give back the bytes it took for a file that a shared mapping holds");
        }
    }
    // A call wrote the n bytes that end at the position of the file of f.
    pub(crate) fn file_written(&mut self, f: &File, n: i64) {
        if n <= 0 || self.h.state().files.borrow().is_empty() {
            return;
        }
        let Some(k) = key(f).filter(|k| self.h.state().files.borrow().contains_key(k)) else { return };
        let end = self.h.seek(f.handle(), 0, ARMU_HOST_SEEK_CUR);
        match u64::try_from(end) {
            Ok(end) => self.file_changed(Some(k), end.saturating_sub(n as u64), end),
            Err(_) => {
                self.stop(crate::ARMU_STOP_HOST, "the host did not say the position of a file that a shared mapping holds, after a write");
            }
        }
    }
    // The handle of the shared object of key, for a mapping through f that can be written now if `write`: f itself, or for a descriptor that
    // appends one of its own, since the host would append the pages that are written back. A mapping that cannot be written takes f where there is
    // no name to open: nothing is written through it (mprotect asks Backing::appends).
    pub(crate) fn writing_handle(&mut self, f: &Rc<File>, key: &FileKey, write: bool) -> Result<Rc<File>, i64> {
        let held = object_of(self.h, key).is_some_and(|o| o.file.as_ref().is_some_and(|b| writes_back(&b.file.borrow())));
        if held || f.status.get() & 3 != 2 || !appends(f) {
            return Ok(f.clone());
        }
        let named = f.name.as_ref().filter(|p| p.state() == crate::place::State::Named).map(|p| p.path());
        let hflags = f.hflags.get() & !ARMU_HOST_O_APPEND;
        let hfd = named.as_ref().map_or(-1, |path| self.h.open(path, hflags, 0));
        if let (true, Some(path)) = (hfd >= 0, named) {
            let mut own = File::opened(self.h, hfd, f.status.get(), path, hflags);
            (own.ino, own.file_identity) = (f.ino, f.file_identity);
            let mut st = ArmuHostStat::default();
            if self.h.fstat(hfd, &mut st) >= 0 && st.ino == f.ino {
                return Ok(Rc::new(own));
            }
        }
        if !write {
            return Ok(f.clone());
        }
        Err(self.limit("mmap", "a shared mapping of a file that can be written", "opened to append, without a name that leads to it"))
    }
}

impl crate::ArmuLinux {
    // The end of the run: what every mapping stored goes to its file.
    pub(crate) fn end_of_files(&mut self) {
        let all: Vec<Rc<Object>> = self.state.files.borrow().values().filter_map(std::rc::Weak::upgrade).collect();
        for object in all {
            let Some(pages) = object.file.as_ref().map(|b| b.dirty_in(0, u64::MAX)) else { continue };
            if flush(&object, &pages, self.procs.iter_mut().map(|p| &mut p.mem)).is_err() {
                self.state.lost_write.set(true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::newly_inside;
    use crate::PAGE;

    #[test]
    fn a_growth_brings_in_only_the_pages_from_the_old_end_to_the_new_one() {
        let old = 48 * 256 * PAGE;
        assert_eq!(newly_inside(0, 49 * 256 * PAGE, old, old + 1), 48 * 256..48 * 256 + 1);
        assert!(newly_inside(0, 49 * 256 * PAGE, old - PAGE + 1, old).is_empty());
        // The mapping begins at the second page of the file and has two.
        assert_eq!(newly_inside(PAGE, 2 * PAGE, 0, 9 * PAGE), 1..3);
        assert!(newly_inside(PAGE, 2 * PAGE, 3 * PAGE, 9 * PAGE).is_empty());
    }
}

#[cfg(kani)]
mod proofs {
    use super::{extent, window};
    use crate::PAGE;

    // The bytes a page has of its file end inside the page and inside the file, for any size and page.
    #[kani::proof]
    fn a_page_has_what_the_file_has_of_it() {
        let (size, index): (u64, u64) = (kani::any(), kani::any());
        let (at, n) = extent(size, index);
        assert!(n as u64 <= PAGE);
        if n != 0 {
            assert!(at as u128 == index as u128 * PAGE as u128);
            assert!(at + n as u64 <= size);
            assert!(n as u64 == PAGE || at + n as u64 == size);
            kani::cover!((n as u64) < PAGE && index > 0);
        } else {
            assert!(index as u128 * PAGE as u128 >= size as u128);
        }
    }

    // The part of a page that a range of the file covers lies in the page and in the range.
    #[kani::proof]
    fn a_window_lies_in_its_page_and_its_range() {
        let (lo, hi, index): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
        match window(lo, hi, index) {
            Some((from, n)) => {
                assert!(n != 0 && from + n <= PAGE as usize);
                let at = index * PAGE + from as u64;
                assert!(at >= lo && at + n as u64 <= hi);
                kani::cover!(from > 0 && (from + n) < PAGE as usize);
            }
            None => assert!(index.checked_mul(PAGE).map_or(true, |a| lo.max(a) >= hi.min(a.saturating_add(PAGE)))),
        }
    }
}
