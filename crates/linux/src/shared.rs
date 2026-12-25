// Memory that more than one mapping shows, in one process or in several (linux.h, "Shared memory"): the object that holds the bytes, and the
// records of the ranges of a process that show one. The pages are kept and shown by guest/shared.rs.
use crate::guest::Frame;
use crate::host::Host;
use crate::shared_file::Backing;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::mem::ManuallyDrop;
use std::rc::Rc;

const PAGE: u64 = 4096;

// The pages [first, end) that the len bytes at addr touch, as addresses. None when the range wraps past 2^64 or ends in the last page.
pub(crate) fn span(addr: u64, len: u64) -> Option<(u64, u64)> {
    let end = addr.checked_add(len)?.checked_add(PAGE - 1)? & !(PAGE - 1);
    Some((addr & !(PAGE - 1), end))
}

// How much of a write of n bytes at pos goes into a file of size bytes that may not grow: all of it when it ends inside. A kernel writes such a file
// page by page and stops before the first page that does not end inside it.
pub(crate) fn inside(size: u64, pos: u64, n: u64) -> u64 {
    if pos.saturating_add(n) <= size {
        n
    } else {
        n.min((size / PAGE * PAGE).saturating_sub(pos))
    }
}
// The page of an object and the byte in it that the address addr shows, where a mapping that starts at start shows the object from offset on.
// None for an address below the mapping and for a position past 2^64.
pub(crate) fn position(addr: u64, start: u64, offset: u64) -> Option<(u64, usize)> {
    let at = addr.checked_sub(start)?.checked_add(offset)?;
    Some((at / PAGE, (at % PAGE) as usize))
}

// The byte of an object that addr shows, in a mapping at start of the object from offset on. None as for position.
pub(crate) fn object_offset(addr: u64, start: u64, offset: u64) -> Option<u64> {
    addr.checked_sub(start)?.checked_add(offset)
}

// Why an object gives no page.
pub(crate) enum Miss {
    Beyond, // the page lies wholly beyond the size of the object
    Short,  // the budget of the run, or the allocator, has no room for it
    Fetch,  // the host has to fetch the bytes of the file first (fetch.rs)
}

// Sparse 4 KiB pages outside the images of the processes. A page is made at its first use, charged to the budget of host memory of the run, and
// lives as long as the object: until the last record that names the object goes. A record goes only after its pages have left the page map.
pub(crate) struct Object {
    host: Host,
    budget: u64,
    len: Cell<u64>,              // the size in bytes of an object that holds no file
    pub(crate) seals: Cell<u32>, // the seals of the memory file whose bytes the object holds; 0 for any other object
    pages: RefCell<BTreeMap<u64, Frame>>,
    pub(crate) ino: u64, // names the object in the report of mappings: its own for every object of the run, from 1
    // The inode and the name /proc/<pid>/maps shows, where it is not a deleted file of zeros with the inode above.
    pub(crate) shown: Option<(u64, Rc<[u8]>)>,
    // The file whose bytes the object holds (shared_file.rs). ManuallyDrop: the proofs of guest.rs reach the drop of an object and make none of a file,
    // and Kani cannot compile what the drop of a file reaches.
    pub(crate) file: Option<ManuallyDrop<Backing>>,
    #[cfg(armuser_sched_trace)]
    pub(crate) id: u32,
}

impl Object {
    // budget is the size of the budget of host memory.
    pub(crate) fn new(host: Host, budget: u64, len: u64) -> Rc<Object> {
        Rc::new(Object::made(host, budget, len, None))
    }
    pub(crate) fn named(host: Host, budget: u64, len: u64, ino: u64, name: Vec<u8>) -> Rc<Object> {
        let mut object = Object::made(host, budget, len, None);
        object.shown = Some((ino, name.into()));
        Rc::new(object)
    }
    // The object of a file of the host, which has its size from the file and lives as long as a mapping of it.
    pub(crate) fn of_file(host: Host, budget: u64, file: Backing) -> Rc<Object> {
        let object = Rc::new(Object::made(host, budget, 0, Some(ManuallyDrop::new(file))));
        #[cfg(armuser_sched_trace)]
        crate::share_log::record(crate::share_log::FILE_SIZE, [0, 0, 0, object.id, object.pages() as u32, 0]);
        object
    }
    fn made(host: Host, budget: u64, len: u64, file: Option<ManuallyDrop<Backing>>) -> Object {
        Object {
            host,
            budget,
            len: Cell::new(len),
            seals: Cell::new(0),
            shown: None,
            pages: RefCell::default(),
            ino: {
                let made = &host.state().objects;
                made.set(made.get() + 1);
                made.get()
            },
            #[cfg(armuser_sched_trace)]
            id: crate::share_log::number(),
            file,
        }
    }
    #[cfg(armuser_sched_trace)]
    pub(crate) fn record_seal(&self) {
        crate::share_log::record(crate::share_log::SEAL, [0, 0, 0, self.id, 0, 0]);
    }
    // Whether a view without write permission keeps stores out.
    pub(crate) fn guarded(&self) -> bool {
        self.file.is_some() || self.shown.is_some()
    }
    pub(crate) fn size(&self) -> u64 {
        self.file.as_ref().map_or(self.len.get(), |f| f.size())
    }
    // The size of the object in pages.
    pub(crate) fn pages(&self) -> u64 {
        self.size().div_ceil(PAGE)
    }
    pub(crate) fn extend_to(&self, size: u64) {
        if size > self.len.get() {
            #[cfg(armuser_sched_trace)]
            crate::share_log::record(crate::share_log::SIZE, [0, 0, 0, self.id, size.div_ceil(PAGE) as u32, 0]);
            self.len.set(size);
        }
    }
    // A memory file that grows keeps what was stored past its end, as in Linux; a file of the host does not. gone: no page map shows a page wholly
    // beyond size; otherwise those pages stay until the object goes.
    pub(crate) fn resize(&self, size: u64, gone: bool) {
        let old = match &self.file {
            Some(file) => file.replace_size(size),
            None => self.len.replace(size),
        };
        if old == size {
            return;
        }
        #[cfg(armuser_sched_trace)]
        {
            let kind = if self.file.is_some() { crate::share_log::FILE_SIZE } else { crate::share_log::SIZE };
            crate::share_log::record(kind, [u32::from(gone), 0, 0, self.id, size.div_ceil(PAGE) as u32, 0]);
        }
        if size < old || self.file.is_some() {
            self.zero_from(old.min(size));
        }
        if gone {
            self.forget_from(size.div_ceil(PAGE));
        }
    }
    pub(crate) fn holds(&self, index: u64) -> bool {
        index < self.pages()
    }
    #[cfg(armuser_sched_trace)]
    pub(crate) fn frame_number(&self, index: u64) -> u32 {
        self.pages.borrow().get(&index).map_or(0, |f| f.id)
    }
    // The page index, if it was made. It reads as zeros otherwise.
    pub(crate) fn resident(&self, index: u64) -> Option<*mut u8> {
        self.pages.borrow().get(&index).map(Frame::ptr)
    }
    // The page index, made if it was not: 4096 bytes that stay where they are while the object lives.
    pub(crate) fn frame(&self, index: u64) -> Result<*mut u8, Miss> {
        if !self.holds(index) {
            return Err(Miss::Beyond);
        }
        if let Some(p) = self.resident(index) {
            return Ok(p);
        }
        // The proofs of guest.rs make no object of a file, and Kani cannot compile the read of one.
        #[cfg(not(kani))]
        if self.file.is_some() {
            return self.load(index);
        }
        self.make(index)
    }
    // A page of zeros for the page index, which has none.
    pub(crate) fn make(&self, index: u64) -> Result<*mut u8, Miss> {
        if !self.host.state().charge(self.budget, PAGE) {
            return Err(Miss::Short);
        }
        let Some(frame) = Frame::new() else {
            self.host.state().release(PAGE);
            return Err(Miss::Short);
        };
        #[cfg(armuser_sched_trace)]
        crate::share_log::record(crate::share_log::ALLOC, [0, 0, 0, self.id, index as u32, frame.id]);
        let p = frame.ptr();
        self.pages.borrow_mut().insert(index, frame);
        Ok(p)
    }
    // The pages from the page first on go.
    pub(crate) fn forget_from(&self, first: u64) {
        let gone = self.pages.borrow_mut().split_off(&first);
        #[cfg(armuser_sched_trace)]
        for (&index, frame) in gone.iter() {
            crate::share_log::record(crate::share_log::FREE, [0, 0, 0, self.id, index as u32, frame.id]);
        }
        self.host.state().release(gone.len() as u64 * PAGE);
    }
    // The pages in [first, end) that were made.
    pub(crate) fn residents(&self, first: u64, end: u64) -> Vec<u64> {
        self.pages.borrow().range(first..end.max(first)).map(|(&i, _)| i).collect()
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        #[cfg(not(kani))]
        {
            self.close_file();
            if let Some(file) = self.file.take() {
                drop(ManuallyDrop::into_inner(file));
            }
        }
        let pages = self.pages.get_mut();
        #[cfg(armuser_sched_trace)]
        for (&index, frame) in pages.iter() {
            crate::share_log::record(crate::share_log::FREE, [0, 0, 0, self.id, index as u32, frame.id]);
        }
        self.host.state().release(pages.len() as u64 * PAGE);
    }
}

// Where a mapping begins in an object.
#[derive(Clone)]
pub(crate) struct ObjectAt {
    pub object: Rc<Object>,
    pub offset: u64,
}

impl ObjectAt {
    // The same object, by bytes further on: what a part of a mapping that starts that much later shows.
    pub(crate) fn advanced(&self, by: u64) -> ObjectAt {
        ObjectAt { object: self.object.clone(), offset: self.offset.saturating_add(by) }
    }
    // Whether next goes on where a mapping of by bytes of this one ends.
    pub(crate) fn continues(&self, by: u64, next: &ObjectAt) -> bool {
        Rc::ptr_eq(&self.object, &next.object) && self.offset.saturating_add(by) == next.offset
    }
}

// A range [start, end) of a process that shows an object. exec: the mapping may be executed.
#[derive(Clone)]
pub(crate) struct Share {
    pub end: u64,
    pub at: ObjectAt,
    pub exec: bool,
    pub write: bool,
}

// The ranges that show objects, in address order: a list like the lazy areas, which the proofs of guest.rs can also walk when it is empty.
#[derive(Clone, Default)]
pub(crate) struct Shares(Vec<(u64, Share)>);

impl Shares {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    // The index of the first range that ends past addr.
    fn past(&self, addr: u64) -> usize {
        self.0.partition_point(|(_, s)| s.end <= addr)
    }
    // The range that holds addr, with its start.
    pub(crate) fn find(&self, addr: u64) -> Option<(u64, &Share)> {
        self.0.get(self.past(addr)).filter(|(k, _)| *k <= addr).map(|(k, s)| (*k, s))
    }
    // The parts of the ranges inside [lo, hi), in address order.
    pub(crate) fn within(&self, lo: u64, hi: u64) -> Vec<(u64, Share)> {
        if lo >= hi {
            return Vec::new();
        }
        self.0
            .iter()
            .skip(self.past(lo))
            .take_while(|(k, _)| *k < hi)
            .map(|(k, s)| {
                let a = (*k).max(lo);
                (a, Share { end: s.end.min(hi), at: s.at.advanced(a - k), exec: s.exec, write: s.write })
            })
            .collect()
    }
    // Adds a range that overlaps none. It is one with a neighbour that it continues with the same permission, so that there are never more ranges
    // than mappings.
    pub(crate) fn insert(&mut self, mut start: u64, mut share: Share) {
        if start >= share.end {
            return;
        }
        let mut i = self.past(start);
        if let Some((k, below)) = i.checked_sub(1).and_then(|b| self.0.get(b)) {
            if below.end == start && below.exec == share.exec && below.write == share.write && below.at.continues(start - k, &share.at) {
                (start, share.at) = (*k, below.at.clone());
                i -= 1;
                self.0.remove(i);
            }
        }
        if let Some((k, above)) = self.0.get(i) {
            if *k == share.end && above.exec == share.exec && above.write == share.write && share.at.continues(share.end - start, &above.at) {
                share.end = above.end;
                self.0.remove(i);
            }
        }
        self.0.insert(i, (start, share));
    }
    // Takes [lo, hi) out; what is left of a range that it cuts keeps its place in the object.
    pub(crate) fn cut(&mut self, lo: u64, hi: u64) {
        if lo >= hi {
            return;
        }
        let first = self.past(lo);
        let n = self.0.iter().skip(first).take_while(|(k, _)| *k < hi).count();
        let met: Vec<(u64, Share)> = self.0.drain(first..first + n).collect();
        for (k, s) in met {
            if k < lo {
                self.insert(k, Share { end: lo, at: s.at.clone(), ..s });
            }
            if s.end > hi {
                self.insert(hi, Share { end: s.end, at: s.at.advanced(hi - k), ..s });
            }
        }
    }
    // Gives the parts inside [lo, hi) the permissions to write and to execute.
    pub(crate) fn set_permissions(&mut self, lo: u64, hi: u64, write: bool, exec: bool) {
        let parts = self.within(lo, hi);
        if parts.iter().all(|(_, s)| s.exec == exec && s.write == write) {
            return;
        }
        self.cut(lo, hi);
        for (start, s) in parts {
            self.insert(start, Share { write, exec, ..s });
        }
    }
    // The range that ends at end goes on to grown.
    pub(crate) fn extend(&mut self, end: u64, grown: u64) {
        if let Some((_, s)) = self.0.iter_mut().find(|(_, s)| s.end == end) {
            s.end = grown;
        }
    }
    pub(crate) fn iter(&self) -> impl Iterator<Item = (u64, &Share)> + '_ {
        self.0.iter().map(|(k, s)| (*k, s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(h: &crate::host::Shared) -> Rc<Object> {
        Object::new(h.host(), 16 * PAGE, 16 * PAGE)
    }

    #[test]
    fn a_change_of_execute_permission_and_back_leaves_one_range() {
        let h = crate::host::Shared::new(Default::default());
        let mut shares = Shares::default();
        shares.insert(0, Share { end: 8 * PAGE, at: ObjectAt { object: object(&h), offset: 0 }, exec: false, write: true });
        shares.set_permissions(PAGE, 2 * PAGE, true, false);
        shares.set_permissions(3 * PAGE, 4 * PAGE, true, false);
        assert_eq!(shares.iter().count(), 1);
        shares.set_permissions(PAGE, 2 * PAGE, true, true);
        assert_eq!(shares.iter().count(), 3);
        shares.set_permissions(PAGE, 2 * PAGE, true, false);
        assert_eq!(shares.iter().count(), 1);
    }
}

#[cfg(kani)]
mod proofs {
    use super::{inside, object_offset, position, span, PAGE};

    #[kani::proof]
    fn a_word_of_an_object_is_named_alike_in_every_mapping() {
        let (addr, start, offset): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
        let (other, moved, further): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
        let here = object_offset(addr, start, offset);
        let there = object_offset(other, moved, further);
        match here {
            Some(at) => assert!(addr >= start && at as u128 == (addr - start) as u128 + offset as u128),
            None => assert!(addr < start || (addr - start) as u128 + offset as u128 >= 1u128 << 64),
        }
        if let (Some(a), Some(b)) = (here, there) {
            assert!((a == b) == ((addr - start) as u128 + offset as u128 == (other - moved) as u128 + further as u128));
            kani::cover!(a == b && start != moved && offset != further);
        }
    }

    // The span of any address and length is whole pages that hold the range, or nothing where the range wraps.
    #[kani::proof]
    fn a_span_holds_its_range_and_does_not_wrap() {
        let (addr, len): (u64, u64) = (kani::any(), kani::any());
        match span(addr, len) {
            Some((first, end)) => {
                assert!(first % PAGE == 0 && end % PAGE == 0);
                assert!(first <= addr && addr - first < PAGE);
                assert!(end >= addr + len && end - (addr + len) < PAGE);
                kani::cover!(len > PAGE);
            }
            None => assert!(addr as u128 + len as u128 + PAGE as u128 > 1u128 << 64),
        }
    }

    #[kani::proof]
    fn a_write_to_a_file_that_may_not_grow_stays_inside_it() {
        let (size, pos, n): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
        kani::assume(pos.checked_add(n).is_some());
        let take = inside(size, pos, n);
        assert!(take <= n);
        if take > 0 {
            assert!(pos + take <= size);
        }
        if pos + n <= size {
            assert!(take == n);
        }
        kani::cover!(take > 0 && take < n);
    }

    // The position of any address in an object is the distance from the start of the mapping added to the offset, without overflow.
    #[kani::proof]
    fn a_position_is_the_offset_and_the_distance() {
        let (addr, start, offset): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
        match position(addr, start, offset) {
            Some((index, within)) => {
                assert!(addr >= start && (within as u64) < PAGE);
                assert!(index as u128 * PAGE as u128 + within as u128 == (addr - start) as u128 + offset as u128);
                kani::cover!(index > 0 && within > 0);
            }
            None => assert!(addr < start || (addr - start) as u128 + offset as u128 >= 1u128 << 64),
        }
    }
}
