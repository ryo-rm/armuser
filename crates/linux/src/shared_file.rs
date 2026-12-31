#![forbid(unsafe_code)]

use crate::answer::Halt;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::mm::shared::{extent, newly_inside, window};
use armuser_linux_logic::mm::Prot;
const PAGE_BYTES: usize = 4096;

// Shared mappings of a regular file of the host (linux.h, "Shared files"): one shared object (shared.rs) holds the bytes of a file for every mapping
// of it, in every process. A page is read from the file at its first use. A store makes its page dirty, and a dirty page is written to the file before
// the layer reads the file, at msync and fsync, and when the last mapping goes. A call that changes the file puts the new bytes in the pages.
use crate::guest::GuestMem;
use crate::host::{ArmuHostStat, Host, ARMU_HOST_O_APPEND, ARMU_HOST_SEEK_CUR};
use crate::shared::{Miss, Object};
use crate::{File, Proc, PAGE};
use alloc::rc::Rc;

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

mod backing;
pub(crate) use backing::Backing;
use backing::{appends, writes_back};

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
            crate::share_log::record(crate::share_log::FILE_MARK, [0, 0, 0, self.id, crate::shared::trace_word(index), 0]);
            b.dirty.borrow_mut().insert(index);
        }
    }
    // Reads the page index and the ones after it that are not there from the file.
    pub(crate) fn load(&self, index: u64) -> Result<*mut u8, Miss> {
        let Some(b) = self.file.as_ref() else { return Err(Miss::Beyond) };
        let mut n = 1u64;
        while n < READ_AHEAD {
            let next = index.saturating_add(n);
            if !self.holds(next) || self.resident(next).is_some() {
                break;
            }
            n = n.saturating_add(1);
        }
        let len = n.saturating_mul(PAGE);
        let mut bytes = vec![0; usize::try_from(len).map_err(|_| Miss::Short)?];
        let at = index.checked_mul(PAGE).ok_or(Miss::Beyond)?;
        if let Err(e) = b.read(at, &mut bytes) {
            if matches!(e, Halt::FetchFirst) {
                let file = b.file.borrow();
                file.host.state().source.fetch.file_range(at, len, Some(&file.path()));
                return Err(Miss::Fetch);
            }
            return Err(Miss::Beyond);
        }
        for (i, page) in bytes.chunks(PAGE_BYTES).enumerate() {
            let slot = index.saturating_add(byte_count(i));
            // A later page that does not fit can wait until its own first use.
            if self.copy_in(slot.saturating_mul(PAGE), page) != page.len() {
                break;
            }
            #[cfg(armuser_sched_trace)]
            crate::share_log::record(crate::share_log::FILE_LOAD, [0, 0, 0, self.id, crate::shared::trace_word(slot), 0]);
        }
        self.resident(index).ok_or(Miss::Short)
    }
    // Writes the pages of `pages` that are dirty to the file, each up to the end of the file. No page map may let a cpu store to them.
    pub(crate) fn write_back(&self, pages: &[u64]) -> Result<(), Halt> {
        let Some(b) = self.file.as_ref() else { return Ok(()) };
        for &index in pages.iter().filter(|&&i| b.is_dirty(i)) {
            let (at, n) = extent(b.size(), index);
            if n != 0 && self.resident(index).is_some() {
                let mut copy = [0u8; PAGE_BYTES];
                self.copy_out(at, &mut copy);
                b.write(at, copy.get(..n).unwrap_or_default())?;
                #[cfg(armuser_sched_trace)]
                crate::share_log::record(crate::share_log::FILE_WRITE, [0, 0, 0, self.id, crate::shared::trace_word(index), 0]);
            }
            b.dirty.borrow_mut().remove(&index);
            #[cfg(armuser_sched_trace)]
            crate::share_log::record(crate::share_log::FILE_CLEAN, [0, 0, 0, self.id, crate::shared::trace_word(index), 0]);
        }
        Ok(())
    }
    // Zeroes pages [first, end) of the file, as far as it goes: MADV_REMOVE. The pages in memory are zeroed with the rest (guest/shared.rs).
    pub(crate) fn punch(&self, first: u64, end: u64) -> Result<(), Halt> {
        let Some(b) = self.file.as_ref() else { return Ok(()) };
        for index in first..end.min(b.size.get().div_ceil(PAGE)) {
            let (at, len) = extent(b.size.get(), index);
            let Some(chunk) = [0u8; PAGE_BYTES].get(..len) else { break };
            b.write(at, chunk)?;
        }
        Ok(())
    }
    // The bytes [lo, hi) of the file changed: the pages that are there take them.
    pub(crate) fn patch(&self, lo: u64, hi: u64) -> Result<(), Halt> {
        let Some(b) = self.file.as_ref() else { return Ok(()) };
        let hi = hi.min(b.size());
        if lo >= hi {
            return Ok(());
        }
        for index in self.residents(lo / PAGE, hi.div_ceil(PAGE)) {
            let Some((from, n)) = window(lo, hi, index) else { continue };
            let mut copy = [0u8; PAGE_BYTES];
            let at = index.saturating_mul(PAGE).saturating_add(byte_count(from));
            let got = b.read(at, copy.get_mut(..n).ok_or(Errno::EIO)?)?;
            let bytes = copy.get(..got).ok_or(Errno::EIO)?;
            if self.copy_in(at, bytes) != got {
                return Err(Errno::ENOMEM.into());
            }
            #[cfg(armuser_sched_trace)]
            crate::share_log::record(crate::share_log::FILE_PATCH, [0, 0, 0, self.id, crate::shared::trace_word(index), 0]);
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
    h.state().files.borrow().get(key).and_then(alloc::rc::Weak::upgrade)
}

pub(crate) fn mapped_through(h: Host, f: &Rc<File>) -> bool {
    let object = key(f).and_then(|key| object_of(h, &key));
    object.is_some_and(|o| o.file.as_ref().is_some_and(|b| Rc::ptr_eq(&b.file.borrow(), f)))
}

// Takes the pages of `pages` of an object out of the reach of stores on every page map of `mems`, then writes them to the file.
pub(crate) fn flush<'a>(object: &Rc<Object>, pages: &[u64], mems: impl Iterator<Item = &'a mut GuestMem>) -> Result<(), Halt> {
    if pages.is_empty() {
        return Ok(());
    }
    for mem in mems {
        // A store that the layer would not see may not come after the write.
        if !mem.share_clean(object, pages) {
            return Err(Errno::ENOMEM.into());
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
        object.resize(size, if hidden { crate::shared::Views::Hidden } else { crate::shared::Views::Visible });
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
        let mut page = vec![0u8; PAGE_BYTES];
        for (start, stop, offset) in self.vm.copies_of(object) {
            let pages = newly_inside(offset, stop.abs_diff(start), old, new);
            if pages.is_empty() {
                continue;
            }
            let at = |index: u64| start.saturating_add(index.saturating_mul(PAGE).saturating_sub(offset));
            let (lo, hi) = (at(pages.start), at(pages.end));
            // The direct region marks no page as past the end, and holds the memory of the whole mapping.
            let lazy = start >= self.mem.lazy_lo();
            if lazy && self.mem.beyond_page(lo, hi.abs_diff(lo)).is_none() {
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
                    self.mem.guard_beyond(at(index), at(index).saturating_add(PAGE));
                    continue;
                }
                object.copy_out(index.saturating_mul(PAGE), &mut page);
                let _ = self.put_for_embedder(at(index), &page);
            }
        }
    }
    // The memories of every process of the run: this one's and, during a system call, the others'.
    pub(crate) fn memories(&mut self) -> impl Iterator<Item = &mut GuestMem> {
        core::iter::once(&mut self.mem).chain(self.world.peers.iter_mut().map(|p| &mut p.mem)).chain(self.lent.iter_mut().map(|p| &mut p.mem))
    }
    // Writes the dirty pages of [first, end) of an object to its file.
    pub(crate) fn flush_pages(&mut self, object: &Rc<Object>, first: u64, end: u64) -> Result<(), Halt> {
        let Some(pages) = object.file.as_ref().map(|b| b.dirty_in(first, end)) else { return Ok(()) };
        flush(object, &pages, self.memories())
    }
    // Flush mapped stores before reading the file through another descriptor.
    pub(crate) fn settle_file(&mut self, f: &File) -> Result<(), Halt> {
        if self.h.state().files.borrow().is_empty() {
            return Ok(());
        }
        let Some(object) = key(f).and_then(|k| object_of(self.h, &k)) else { return Ok(()) };
        self.flush_pages(&object, 0, u64::MAX)
    }

    // A writeback stop records the diagnostic but still lets the current I/O finish.
    pub(crate) fn settle_before_io(&mut self, f: &File) -> Result<(), Halt> {
        match self.settle_file(f) {
            Err(halt @ (Halt::Stop(_) | Halt::Park { .. })) => {
                self.halt(halt);
                Ok(())
            }
            result => result,
        }
    }
    // Every file of the run that is mapped shared: sync and syncfs.
    pub(crate) fn files_settle(&mut self) -> i64 {
        let all: Vec<Rc<Object>> = self.h.state().files.borrow().values().filter_map(alloc::rc::Weak::upgrade).collect();
        let mut r = 0;
        for object in all {
            if let Err(e) = self.flush_pages(&object, 0, u64::MAX) {
                r = self.halt(e);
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
            Ok(end) => self.file_changed(Some(k), end.saturating_sub(n.cast_unsigned()), end),
            Err(_) => {
                self.stop(crate::ARMU_STOP_HOST, "the host did not say the position of a file that a shared mapping holds, after a write");
            }
        }
    }
    // The handle of the shared object of key, for a mapping through f that can be written now with PROT_WRITE: f itself, or for a descriptor that
    // appends one of its own, since the host would append the pages that are written back. A mapping that cannot be written takes f where there is
    // no name to open: nothing is written through it (mprotect asks Backing::appends).
    pub(crate) fn writing_handle(&mut self, f: &Rc<File>, key: &FileKey, prot: Prot) -> Result<Rc<File>, Halt> {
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
        if !prot.contains(Prot::WRITE) {
            return Ok(f.clone());
        }
        Err(self.limit_halt("mmap", "a shared mapping of a file that can be written", "opened to append, without a name that leads to it"))
    }
}

impl crate::ArmuLinux {
    // The end of the run: what every mapping stored goes to its file.
    pub(crate) fn end_of_files(&mut self) {
        let all: Vec<Rc<Object>> = self.state.files.borrow().values().filter_map(alloc::rc::Weak::upgrade).collect();
        for object in all {
            let Some(pages) = object.file.as_ref().map(|b| b.dirty_in(0, u64::MAX)) else { continue };
            if flush(&object, &pages, self.procs.iter_mut().map(|p| &mut p.mem)).is_err() {
                self.state.lost_write.set(true);
            }
        }
    }
}

#[cfg(kani)]
mod proofs {
    use super::{byte_count, extent, window, PAGE_BYTES};
    use crate::PAGE;

    // The bytes a page has of its file end inside the page and inside the file, for any size and page.
    #[kani::proof]
    fn a_page_has_what_the_file_has_of_it() {
        let (size, index): (u64, u64) = (kani::any(), kani::any());
        let (at, n) = extent(size, index);
        assert!(byte_count(n) <= PAGE);
        if n != 0 {
            assert!(u128::from(at) == u128::from(index).saturating_mul(u128::from(PAGE)));
            assert!(at.checked_add(byte_count(n)).is_some_and(|end| end <= size));
            assert!(byte_count(n) == PAGE || at.checked_add(byte_count(n)) == Some(size));
            kani::cover!((byte_count(n)) < PAGE && index > 0);
        } else {
            assert!(u128::from(index).saturating_mul(u128::from(PAGE)) >= u128::from(size));
        }
    }

    // The part of a page that a range of the file covers lies in the page and in the range.
    #[kani::proof]
    fn a_window_lies_in_its_page_and_its_range() {
        let (lo, hi, index): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
        match window(lo, hi, index) {
            Some((from, n)) => {
                assert!(n != 0 && from.saturating_add(n) <= PAGE_BYTES);
                let at = index.saturating_mul(PAGE).saturating_add(byte_count(from));
                assert!(at >= lo && at.checked_add(byte_count(n)).is_some_and(|end| end <= hi));
                kani::cover!(from > 0 && (from.saturating_add(n)) < PAGE_BYTES);
            }
            None => assert!(index.checked_mul(PAGE).map_or(true, |a| lo.max(a) >= hi.min(a.saturating_add(PAGE)))),
        }
    }
}
