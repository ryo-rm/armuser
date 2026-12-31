// The ranges of guest memory that show a shared object (shared.rs): a page is put on the page map of the engine at its first touch, and the
// accesses of the layer go to the page of the object. The layer copies bytes through pointers and never borrows a page as a slice, since the
// engines of several processes write it.
use super::{range::within_page, PAGE_BYTES};
use super::{GuestMem, Touch, PAGE};
use crate::report::PROT_WRITE;
use crate::shared::{object_offset, position, span, Miss, Object, ObjectAt, Share};
use crate::syscall::calls::handles_state::F_SEALS_AGAINST_WRITING;
use armuser_core::ffi::{RawEngine, ARMU_ERR_UNMAPPED, ARMU_OK};
use armuser_linux_logic::{errno::Errno, io::byte_count};

use alloc::rc::Rc;

mod access;
mod frame;
pub(crate) use frame::Frame;
#[cfg(armuser_sched_trace)]
impl GuestMem {
    // One record of what was done to the ranges of this memory (share_log.rs).
    fn share_record(&mut self, kind: u32, range: [u64; 3], ids: [u32; 3]) {
        let Some(b) = self.book.as_mut() else { return };
        if b.space == 0 {
            b.space = crate::share_log::number();
        }
        crate::share_log::record_at(kind, b.space, range, ids);
    }
}

pub(crate) struct View {
    pub(crate) start: u64,
    pub(crate) end: u64,
    pub(crate) offset: u64,
    pub(crate) ino: u64,
}

impl GuestMem {
    // Makes [lo, hi), a lazy area whose pages have no memory, show the object from at on.
    // may_write: mprotect can give the range write permission. The record of a run keeps it: a seal is refused for such a range.
    #[cfg_attr(not(armuser_sched_trace), allow(unused_variables))]
    #[expect(clippy::too_many_arguments, clippy::fn_params_excessive_bools, reason = "mapping adapter for mm")]
    pub(crate) fn share(&mut self, lo: u64, hi: u64, at: ObjectAt, exec: bool, may_write: bool) {
        #[cfg(armuser_sched_trace)]
        self.share_record(
            crate::share_log::MAP,
            [lo / PAGE, (hi.saturating_sub(lo)) / PAGE, at.offset / PAGE],
            [0, at.object.id, u32::from(may_write)],
        );
        if let Some(b) = self.book.as_mut() {
            b.shares.insert(lo, Share { end: hi, at, exec });
        }
        self.share_alias();
    }
    // A byte may be executed at another address than it was written at, so ic ivau has to reach every range that may be executed.
    #[allow(unsafe_code)]
    pub(super) fn share_alias(&self) {
        let Some(b) = self.book.as_ref().filter(|b| !b.eng.is_null()) else { return };
        let (mut lo, mut hi) = (u64::MAX, 0);
        for (a, s) in b.shares.iter().filter(|(_, s)| s.exec) {
            (lo, hi) = (lo.min(a), hi.max(s.end));
        }
        // SAFETY: eng is the engine of this memory.
        unsafe { armuser_core::ffi::armu_code_alias(b.eng, lo, hi) };
    }
    // The object that the page at addr shows, and the page of it.
    fn shared_page(&self, addr: u64) -> Option<(&Object, u64)> {
        let b = self.book.as_ref()?;
        if b.shares.is_empty() {
            return None;
        }
        let (start, s) = b.shares.find(addr)?;
        let (index, _) = position(addr, start, s.at.offset)?;
        Some((&s.at.object, index))
    }
    pub(crate) fn is_shared(&self, addr: u64) -> bool {
        self.shared_page(addr).is_some()
    }
    pub(crate) fn shared_word(&self, addr: u64) -> Option<(&Object, u64)> {
        let (start, s) = self.book.as_ref()?.shares.find(addr)?;
        Some((&s.at.object, object_offset(addr, start, s.at.offset)?))
    }
    // Whether a page of [lo, hi) shows an object.
    pub(crate) fn any_shared(&self, lo: u64, hi: u64) -> bool {
        self.book.as_ref().is_some_and(|b| !b.shares.within(lo, hi).is_empty())
    }
    // In order of their addresses.
    pub(crate) fn views_from(&self, addr: u64) -> Vec<View> {
        self.views().filter(|v| v.start >= addr).collect()
    }
    pub(crate) fn objects_in(&self, lo: u64, hi: u64) -> Vec<u64> {
        self.views().filter(|v| v.start < hi && v.end > lo).map(|v| v.ino).collect()
    }
    pub(crate) fn shows(&self, object: &Rc<Object>) -> bool {
        self.book.as_ref().is_some_and(|b| b.shares.iter().any(|(_, s)| Rc::ptr_eq(&s.at.object, object)))
    }
    pub(crate) fn views_of(&self, object: &Rc<Object>) -> u64 {
        self.book.as_ref().map_or(0, |b| byte_count(b.shares.iter().filter(|(_, s)| Rc::ptr_eq(&s.at.object, object)).count()))
    }
    fn views(&self) -> impl Iterator<Item = View> + '_ {
        self.book.iter().flat_map(|b| b.shares.iter().map(|(a, s)| View { start: a, end: s.end, offset: s.at.offset, ino: s.at.object.ino }))
    }
    // The ranges that may be executed.
    pub(crate) fn shared_code(&self) -> Vec<(u64, u64)> {
        self.book.as_ref().map_or_else(Vec::new, |b| b.shares.iter().filter(|(_, s)| s.exec).map(|(a, s)| (a, s.end.saturating_sub(a))).collect())
    }
    #[expect(clippy::fn_params_excessive_bools, reason = "mapping adapter for mm")]
    pub(crate) fn share_exec(&mut self, lo: u64, hi: u64, exec: bool) {
        let Some(b) = self.book.as_mut().filter(|b| !b.shares.is_empty()) else { return };
        b.shares.set_exec(lo, hi, exec);
        self.share_alias();
    }
    // A guarded page gets no leave to be written here, so that its next store asks (first_store).
    pub(super) fn share_reprotect(&mut self, lo: u64, hi: u64) {
        let Some(b) = self.book.as_ref().filter(|b| !b.shares.is_empty()) else { return };
        let eng = b.eng;
        for v in self.shared_residents(lo, hi) {
            let at = v.saturating_mul(PAGE);
            let guarded = self.shared_page(at).is_some_and(|(o, _)| o.guarded());
            let prot = self.shown_prot(at) & if guarded { !u32::from(PROT_WRITE) } else { !0 };
            if !Self::protect_page(eng, at, prot) {
                if let Some(b) = self.book.as_mut() {
                    b.short = true;
                }
                return;
            }
            #[cfg(armuser_sched_trace)]
            if guarded && prot & u32::from(PROT_WRITE) == 0 {
                self.share_record(crate::share_log::FILE_PROTECT, [v, 1, 0], [0, 0, 0]);
            }
        }
    }
    // A page that is on no page map stays as it is. False when the core refuses, and the page is as before.
    #[allow(unsafe_code)]
    #[must_use]
    fn protect_page(eng: *mut RawEngine, v: u64, prot: u32) -> bool {
        if eng.is_null() {
            return true;
        }
        // SAFETY: eng is the engine of this memory.
        let r = unsafe { armuser_core::ffi::armu_mem_protect(eng, v, PAGE, prot) };
        r == ARMU_OK || r == ARMU_ERR_UNMAPPED
    }
    // No page map of this memory lets a store reach a page of `pages` of the object any more. False when one still may.
    #[must_use]
    pub(crate) fn share_clean(&mut self, object: &Rc<Object>, pages: &[u64]) -> bool {
        let Some(b) = self.book.as_ref() else { return true };
        let eng = b.eng;
        let mut at = Vec::new();
        for (a, s) in b.shares.iter().filter(|(_, s)| Rc::ptr_eq(&s.at.object, object)) {
            let first = s.at.offset / PAGE;
            let within = pages.iter().filter(|&&i| i >= first && i.saturating_sub(first) < s.end.saturating_sub(a) / PAGE);
            at.extend(within.map(|&i| a.saturating_add(i.saturating_sub(first).saturating_mul(PAGE))));
        }
        for v in at {
            if !Self::protect_page(eng, v, self.shown_prot(v) & !u32::from(PROT_WRITE)) {
                return false;
            }
            #[cfg(armuser_sched_trace)]
            self.share_record(crate::share_log::FILE_PROTECT, [v / PAGE, 1, 0], [0, 0, 0]);
        }
        true
    }
    // False when a page from `first` on is still on the page map.
    #[must_use]
    pub(crate) fn share_hide_beyond(&mut self, object: &Rc<Object>, first: u64) -> bool {
        let Some(b) = self.book.as_ref() else { return true };
        let eng = b.eng;
        let mut gone = Vec::new();
        for (a, s) in b.shares.iter().filter(|(_, s)| Rc::ptr_eq(&s.at.object, object)) {
            let from = s.at.offset / PAGE;
            let skip = first.saturating_sub(from).saturating_mul(PAGE);
            if skip < s.end.saturating_sub(a) {
                gone.push((a.saturating_add(skip), s.end.saturating_sub(a).saturating_sub(skip)));
            }
        }
        let mut hidden = true;
        for (v, n) in gone {
            if !Self::hide(eng, v, n) {
                hidden = false;
                if let Some(b) = self.book.as_mut() {
                    b.short = true;
                }
            }
            #[cfg(armuser_sched_trace)]
            self.share_record(crate::share_log::HIDE, [v / PAGE, n / PAGE, 0], [0, 0, 0]);
        }
        hidden
    }
    // The objects of files that [lo, hi) shows, each with the pages of it that are shown.
    pub(crate) fn files_in(&self, lo: u64, hi: u64) -> Vec<(Rc<Object>, u64, u64)> {
        let Some(b) = self.book.as_ref().filter(|b| !b.shares.is_empty()) else { return Vec::new() };
        let parts = b.shares.within(lo, hi).into_iter().filter(|(_, s)| s.at.object.file.is_some());
        parts.map(|(a, s)| (s.at.object.clone(), s.at.offset / PAGE, (s.at.offset / PAGE).saturating_add((s.end.saturating_sub(a)) / PAGE))).collect()
    }
    pub(crate) fn holds_unwritable(&self, addr: u64, n: u64) -> bool {
        let Some(b) = self.book.as_ref().filter(|b| !b.shares.is_empty()) else { return false };
        let end = addr.saturating_add(n.max(1));
        b.shares.iter().any(|(a, s)| a < end && s.end > addr && s.at.object.guarded()) && !self.permits(addr, n, PROT_WRITE)
    }
    // Whether a mapping of this memory shows a file.
    pub(crate) fn shows_files(&self) -> bool {
        self.book.as_ref().is_some_and(|b| b.shares.iter().any(|(_, s)| s.at.object.file.is_some()))
    }
    // Reads the pages of files that [addr, addr + n) shows, n > 0, and that are not there. It stops at one the host does not give: the access
    // that follows answers for it, and a page to be fetched is on record (Fetch).
    // Checking for an empty map here took 0.851 native and 0.943 wasm32 times the syscall prefetch time with the check inside files_in.
    #[inline]
    pub(crate) fn share_load(&self, addr: u64, n: u64) {
        if self.book.as_ref().is_some_and(|b| !b.shares.is_empty()) {
            self.load_files(addr, n);
        }
    }

    fn load_files(&self, addr: u64, n: u64) {
        let Some((lo, hi)) = span(addr, n) else { return };
        for (object, first, end) in self.files_in(lo, hi) {
            for index in first..end.min(object.pages()) {
                if object.resident(index).is_none() && object.frame(index).is_err() {
                    return;
                }
            }
        }
    }
    // Whether a mapping of this memory can write a file.
    pub(crate) fn writes_files(&self) -> bool {
        self.book.as_ref().is_some_and(|b| b.shares.iter().any(|(a, s)| s.at.object.file.is_some() && self.permits_some(a, s.end, PROT_WRITE)))
    }
    // False when [addr, addr + n) holds no page of a guarded object that may be written.
    pub(crate) fn first_store(&mut self, addr: u64, n: u64) -> bool {
        let Some(b) = self.book.as_ref().filter(|b| !b.shares.is_empty()) else { return false };
        let eng = b.eng;
        let mut taken = Vec::new();
        let mut refused = false;
        for v in addr / PAGE..=addr.saturating_add(n.max(1).saturating_sub(1)) / PAGE {
            let Some((start, s)) = b.shares.find(v.saturating_mul(PAGE)) else { continue };
            let Some((index, _)) = position(v.saturating_mul(PAGE), start, s.at.offset) else { continue };
            if self.permits(v.saturating_mul(PAGE), 1, PROT_WRITE) && s.at.object.guarded() && s.at.object.resident(index).is_some() {
                s.at.object.mark(index);
                if Self::protect_page(eng, v.saturating_mul(PAGE), self.shown_prot(v.saturating_mul(PAGE))) {
                    taken.push(v);
                } else {
                    refused = true;
                }
            }
        }
        #[cfg(armuser_sched_trace)]
        for &v in &taken {
            if self.shared_page(v.saturating_mul(PAGE)).is_none_or(|(o, _)| o.file.is_none()) {
                continue;
            }
            self.share_record(crate::share_log::FILE_SHOW, [v, 1, 0], [1, 0, 0]);
        }
        // The instruction would fault again without end: the process has no memory for the change (take_short).
        if refused {
            if let Some(b) = self.book.as_mut() {
                b.short = true;
            }
        }
        refused || !taken.is_empty()
    }
    // Where the accessible bytes from addr on end, at most at end: at the first page that lies beyond its object.
    pub(crate) fn share_bound(&self, addr: u64, end: u64) -> u64 {
        let Some(b) = self.book.as_ref().filter(|b| !b.shares.is_empty()) else { return end };
        // By reference: the proofs of guest.rs walk this with no range, and a copy of one would bring the drop of an object into them.
        for (a, s) in b.shares.iter() {
            let size = s.at.object.pages().saturating_mul(PAGE);
            let limit = a.saturating_add(size.saturating_sub(s.at.offset));
            if limit < s.end && s.end > addr && a < end {
                return limit.max(addr).min(end);
            }
        }
        end
    }
    // The page numbers (address / 4096) of [lo, hi) whose page of an object was made.
    pub(super) fn shared_residents(&self, lo: u64, hi: u64) -> Vec<u64> {
        let Some(b) = self.book.as_ref().filter(|b| !b.shares.is_empty()) else { return Vec::new() };
        let mut out = Vec::new();
        for (a, s) in b.shares.within(lo, hi) {
            let first = s.at.offset / PAGE;
            out.extend(
                s.at.object
                    .residents(first, first.saturating_add((s.end.saturating_sub(a)) / PAGE))
                    .into_iter()
                    .map(|i| (a / PAGE).saturating_add(i.saturating_sub(first))),
            );
        }
        out
    }
    // Takes the pages of the ranges in [lo, hi) off the page map. False when the core refuses: the records stay, and so do the objects.
    fn share_hide(&mut self, eng: *mut RawEngine, lo: u64, hi: u64) -> bool {
        let Some(b) = self.book.as_ref() else { return true };
        let parts: Vec<(u64, u64)> = b.shares.within(lo, hi).iter().map(|(a, s)| (*a, s.end)).collect();
        for (a, z) in parts {
            if !Self::hide(eng, a, z.saturating_sub(a)) {
                return false;
            }
            #[cfg(armuser_sched_trace)]
            self.share_record(crate::share_log::HIDE, [a / PAGE, (z.saturating_sub(a)) / PAGE, 0], [0, 0, 0]);
        }
        true
    }
    // Takes [lo, hi) out of the ranges that show objects. False, and every record kept, when a page did not leave the page map.
    pub(crate) fn unshare(&mut self, lo: u64, hi: u64) -> bool {
        if !self.any_shared(lo, hi) {
            return true;
        }
        let eng = self.book.as_ref().map_or(core::ptr::null_mut(), |b| b.eng);
        if !self.share_hide(eng, lo, hi) {
            return false;
        }
        // The record of what goes comes before the object goes with it.
        #[cfg(armuser_sched_trace)]
        self.share_record_cut(lo, hi);
        if let Some(b) = self.book.as_mut() {
            b.shares.cut(lo, hi);
        }
        self.share_alias();
        true
    }
    #[cfg(armuser_sched_trace)]
    fn share_record_cut(&mut self, lo: u64, hi: u64) {
        let parts: Vec<(u64, u64)> = self.book.as_ref().map_or_else(Vec::new, |b| b.shares.within(lo, hi).iter().map(|(a, s)| (*a, s.end)).collect());
        for (a, z) in parts {
            self.share_record(crate::share_log::UNMAP, [a / PAGE, (z.saturating_sub(a)) / PAGE, 0], [0, 0, 0]);
        }
    }
    // The ranges inside [from, from + n) become ranges at to, where none is. The caller moves the areas. False when the page map refused.
    pub(super) fn share_move(&mut self, from: u64, to: u64, n: u64) -> bool {
        let end = from.saturating_add(n);
        if !self.any_shared(from, end) {
            return true;
        }
        let eng = self.book.as_ref().map_or(core::ptr::null_mut(), |b| b.eng);
        if !self.share_hide(eng, from, end) {
            return false;
        }
        let Some(b) = self.book.as_mut() else { return true };
        let parts = b.shares.within(from, end);
        b.shares.cut(from, end);
        for (a, s) in &parts {
            b.shares.insert(a.saturating_sub(from).saturating_add(to), Share { end: s.end.saturating_sub(from).saturating_add(to), ..s.clone() });
        }
        self.share_alias();
        #[cfg(armuser_sched_trace)]
        for (a, s) in parts {
            self.share_record(
                crate::share_log::MOVE,
                [a / PAGE, (s.end.saturating_sub(a)) / PAGE, (a.saturating_sub(from).saturating_add(to)) / PAGE],
                [0, 0, 0],
            );
        }
        true
    }
    // The range that ends at end goes on to grown: the next pages of its object, or pages beyond it.
    pub(crate) fn share_grow(&mut self, end: u64, grown: u64) {
        if !self.is_shared(end.wrapping_sub(PAGE)) {
            return;
        }
        #[cfg(armuser_sched_trace)]
        if let Some((object, index)) = self.shared_page(end.saturating_sub(PAGE)).map(|(o, i)| (o.id, i.saturating_add(1))) {
            self.share_record(crate::share_log::MAP, [end / PAGE, (grown.saturating_sub(end)) / PAGE, index], [1, object, 0]);
        }
        if let Some(b) = self.book.as_mut() {
            b.shares.extend(end, grown);
        }
        self.share_alias();
    }
    // The child of a fork has the records of src and shows the same objects; its page map gets their pages at the first touch.
    pub(super) fn share_fork(&mut self, src: &GuestMem) {
        let (Some(from), Some(b)) = (src.book.as_ref(), self.book.as_mut()) else { return };
        if from.shares.is_empty() {
            return;
        }
        b.shares = from.shares.clone();
        #[cfg(armuser_sched_trace)]
        {
            let parent = from.space;
            self.share_record(crate::share_log::FORK, [0, 0, 0], [parent, 0, 0]);
        }
        self.share_alias();
    }
    // The engine that had the pages on its page map is gone: the next touch shows them on the new one.
    pub(super) fn share_engine_gone(&mut self) {
        #[cfg(armuser_sched_trace)]
        if self.book.as_ref().is_some_and(|b| !b.shares.is_empty()) {
            self.share_record(crate::share_log::HIDE_ALL, [0, 0, 0], [0, 0, 0]);
        }
    }
    // The memory goes, after its engine.
    pub(super) fn share_drop(&mut self) {
        #[cfg(armuser_sched_trace)]
        if self.book.as_ref().is_some_and(|b| !b.shares.is_empty()) {
            self.share_record(crate::share_log::DROP, [0, 0, 0], [0, 0, 0]);
        }
    }
}
