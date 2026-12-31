use crate::addr::PageRange;
use alloc::collections::BTreeMap;
use alloc::rc::{Rc, Weak};
use alloc::vec::Vec;

pub const PROT_READ: u8 = 1;
pub const PROT_WRITE: u8 = 2;
pub const PROT_EXEC: u8 = 4;

/// The mapping table can split and join views without reading the shared object.
pub trait MappedObject: Clone {
    type Object;
    fn advanced(&self, by: u64) -> Self;
    fn continues(&self, by: u64, next: &Self) -> bool;
}

// One mapping as the guest made it: [start, end) is the key of the map, so a mapping the guest cut is two.
pub struct Seg<O: MappedObject> {
    pub end: u64,
    pub prot: u8,
    pub shared: bool,
    pub offset: u64,
    pub name: Option<Rc<[u8]>>, // the path of a file mapping
    // Only mmap knows which regular file a private copy came from. A name in a core file cannot authorize a reopen.
    pub file_id: Option<(u64, u64)>,
    pub dev: Option<DevMap>, // the device of the host that the mapping maps (device.rs)
    pub object: Option<O>,   // the shared object the mapping shows, and where it begins in it (shared.rs)
    pub read_only: bool,     // PROT_WRITE can never be added
    pub grows: bool,         // MAP_GROWSDOWN
    // A private copy of a memory file with pages past its end: the file while it lives, and the offset in it where the mapping begins.
    pub past_end: Option<(Weak<O::Object>, u64)>,
}

// Cloning a view never requires cloning the underlying object.
impl<O: MappedObject> Clone for Seg<O> {
    fn clone(&self) -> Self {
        Self {
            end: self.end,
            prot: self.prot,
            shared: self.shared,
            offset: self.offset,
            name: self.name.clone(),
            file_id: self.file_id,
            dev: self.dev,
            object: self.object.clone(),
            read_only: self.read_only,
            grows: self.grows,
            past_end: self.past_end.clone(),
        }
    }
}

impl<O: MappedObject> Seg<O> {
    pub fn anonymous(prot: u8) -> Self {
        Self {
            end: 0,
            prot,
            shared: false,
            offset: 0,
            name: None,
            file_id: None,
            dev: None,
            object: None,
            read_only: false,
            grows: false,
            past_end: None,
        }
    }

    // The mapping from by bytes further on: what is left of one that is cut there.
    fn advanced(&self, by: u64) -> Self {
        let offset = if self.name.is_some() { self.offset.saturating_add(by) } else { self.offset };
        let past_end = self.past_end.as_ref().map(|(o, at)| (o.clone(), at.saturating_add(by)));
        Seg { offset, object: self.object.as_ref().map(|o| o.advanced(by)), past_end, ..self.clone() }
    }
}

// A device of the host that a mapping maps: its identity as the host stat gave it, the protection mappable granted, and whether the descriptor was open for writing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DevMap {
    pub rdev: u64,
    pub ino: u64,
    pub granted: u8,
    pub writable: bool,
}

// A core note can name a file but cannot authorize a read. Only the loader records these identities.
#[derive(Clone)]
pub struct ImageFile {
    pub name: Rc<[u8]>,
    pub path: Rc<[u8]>,
    pub ino: u64,
    pub size: u64,
    pub mtime: i64,
}

// The mappings of a process by start address, disjoint. The heap and the stack are not here: brk_lo, brk and stack_lo say where they are.
#[derive(Clone)]
pub struct Vm<O: MappedObject> {
    segs: BTreeMap<u64, Seg<O>>,
    changes: u64,
    ids: Vec<(Rc<[u8]>, Rc<[u8]>)>,
    images: Vec<ImageFile>,
}

impl<O: MappedObject> Default for Vm<O> {
    fn default() -> Self {
        Self { segs: BTreeMap::new(), changes: 0, ids: Vec::new(), images: Vec::new() }
    }
}

impl<O: MappedObject> Vm<O> {
    pub fn remember_image(&mut self, image: ImageFile) {
        self.images.push(image);
    }

    pub fn remember_id(&mut self, name: Rc<[u8]>, id: Rc<[u8]>) {
        self.ids.push((name, id));
    }

    pub fn is_empty(&self) -> bool {
        self.segs.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Seg<O>> + '_ {
        self.segs.values()
    }
    pub fn image_bytes(&self) -> usize {
        core::mem::size_of_val(self.ids.as_slice()).saturating_add(core::mem::size_of_val(self.images.as_slice()))
    }

    pub fn clear(&mut self) {
        if self.segs.values().any(|s| s.prot & PROT_EXEC != 0) {
            self.changes = self.changes.wrapping_add(1);
        }
        self.segs.clear();
        self.ids = Vec::new();
        self.images = Vec::new();
    }
    pub fn image_file(&self, name: &Rc<[u8]>) -> Option<&ImageFile> {
        self.images.iter().find(|i| Rc::ptr_eq(&i.name, name))
    }
    pub fn build_id(&self, name: &[u8]) -> &[u8] {
        self.ids.iter().find(|(n, _)| &n[..] == name).map_or(&[], |(_, id)| &id[..])
    }
    pub fn changes(&self) -> u64 {
        self.changes
    }
    // Every mapping by its start, in address order.
    pub fn each(&self) -> impl Iterator<Item = (u64, &Seg<O>)> + '_ {
        self.segs.iter().map(|(&k, s)| (k, s))
    }
    // The name of the mapping that starts at `start`: None if none does (an anonymous one gives an empty name).
    pub fn name_at(&self, start: u64) -> Option<&[u8]> {
        self.segs.get(&start).map(|s| s.name.as_deref().unwrap_or(b""))
    }
    // Whether a mapping holds the page at addr.
    pub fn holds(&self, addr: u64) -> bool {
        self.segs.range(..=addr).next_back().is_some_and(|(_, s)| s.end > addr)
    }
    // Consecutive load segments can have different protections. Only a hole ends the mapped prefix.
    pub fn reach(&self, addr: u64, end: u64) -> u64 {
        let mut at = addr;
        while at < end {
            let Some((_, s)) = self.first_in(at, end).filter(|&(lo, _)| lo <= at) else { break };
            at = s.end;
        }
        at
    }
    pub fn above(&self, addr: u64) -> Option<(u64, &Seg<O>)> {
        self.segs.range(addr.saturating_add(1)..).next().map(|(&k, s)| (k, s))
    }
    pub fn below(&self, addr: u64) -> Option<&Seg<O>> {
        self.segs.range(..addr).next_back().map(|(_, s)| s)
    }
    // The first mapping that holds a page of [lo, hi), by its start.
    pub fn first_in(&self, lo: u64, hi: u64) -> Option<(u64, &Seg<O>)> {
        let holding = self.segs.range(..=lo).next_back().filter(|(_, s)| s.end > lo);
        holding.or_else(|| self.segs.range(lo..hi.max(lo)).next()).map(|(&k, s)| (k, s))
    }
    // Permission checks must see the first refusal in address order, including a
    // mapping that starts before the requested range and covers its first page.
    pub fn segments_in(&self, range: PageRange) -> impl Iterator<Item = &Seg<O>> {
        let (lo, hi) = range.bounds();
        let start = self.segs.range(..lo).next_back().filter(|(_, s)| s.end > lo).map_or(lo, |(&addr, _)| addr);
        self.segs.range(start..hi).map(|(_, segment)| segment)
    }
    // The parts of the mappings inside [lo, hi), in address order.
    pub fn slice(&self, lo: u64, hi: u64) -> Vec<(u64, u64, Seg<O>)> {
        let mut out: Vec<_> = self
            .segs
            .range(..hi)
            .rev()
            .take_while(|(_, s)| s.end > lo)
            .map(|(&k, s)| {
                let (a, b) = (k.max(lo), s.end.min(hi));
                (a, b, Seg { end: b, ..s.advanced(a.abs_diff(k)) })
            })
            .collect();
        out.reverse();
        out
    }

    // Removing from the high end leaves both fragments outside the remaining search.
    pub fn cut(&mut self, lo: u64, hi: u64) {
        if lo >= hi {
            return;
        }
        let mut executable = false;
        while let Some((&k, _)) = self.segs.range(..hi).next_back().filter(|(_, s)| s.end > lo) {
            let Some(s) = self.segs.remove(&k) else { break };
            executable |= s.prot & PROT_EXEC != 0;
            if s.end > hi {
                self.segs.insert(hi, s.advanced(hi.abs_diff(k)));
            }
            if k < lo {
                self.segs.insert(k, Seg { end: lo, ..s });
            }
        }
        if executable {
            self.changes = self.changes.wrapping_add(1);
        }
    }
    // The number of mappings.
    pub fn len(&self) -> usize {
        self.segs.len()
    }
    // How many mappings giving [lo, hi) the protection prot adds at most: one for each end that falls inside a mapping of another protection.
    pub fn splits(&self, lo: u64, hi: u64, prot: u8) -> usize {
        [lo, hi].into_iter().filter(|&at| self.segs.range(..at).next_back().is_some_and(|(_, s)| s.end > at && s.prot != prot)).count()
    }
    // A new mapping over what was there. It is one with a neighbour it touches that a kernel would hold as one mapping with it (the rule of
    // `mappings`), so that a range whose protection goes back is one mapping again and the count stays what a kernel counts.
    pub fn map(&mut self, lo: u64, hi: u64, seg: Seg<O>) {
        self.cut(lo, hi);
        if lo >= hi {
            return;
        }
        if seg.prot & PROT_EXEC != 0 {
            self.changes = self.changes.wrapping_add(1);
        }
        let (mut start, mut seg) = (lo, Seg { end: hi, ..seg });
        if let Some((&k, below)) = self.segs.range(..lo).next_back().filter(|(&k, b)| b.end == lo && joins(k, b, lo, &seg)) {
            seg = Seg { end: hi, ..below.clone() };
            self.segs.remove(&k);
            start = k;
        }
        if let Some(above) = self.segs.get(&hi).filter(|a| joins(start, &seg, hi, a)) {
            seg.end = above.end;
            self.segs.remove(&hi);
        }
        self.segs.insert(start, seg);
    }
    // The mapping of [lo, hi) is a private copy of the memory file object from offset on, with pages past its end.
    pub fn mark_copy(&mut self, range: core::ops::Range<u64>, object: &Rc<O::Object>, offset: u64) {
        let (lo, hi) = (range.start, range.end);
        for (a, b, s) in self.slice(lo, hi) {
            self.map(a, b, Seg { past_end: Some((Rc::downgrade(object), offset.saturating_add(a.abs_diff(lo)))), ..s });
        }
    }
    // The ranges of the private copies of object that had pages past its end, each with the offset in object where it begins.
    pub fn copies_of(&self, object: &Rc<O::Object>) -> Vec<(u64, u64, u64)> {
        let of = |s: &Seg<O>| s.past_end.as_ref().filter(|(o, _)| core::ptr::eq(o.as_ptr(), Rc::as_ptr(object))).map(|p| p.1);
        self.segs.iter().filter_map(|(&start, s)| of(s).map(|offset| (start, s.end, offset))).collect()
    }
    pub fn protect(&mut self, lo: u64, hi: u64, prot: u8) {
        for (a, b, s) in self.slice(lo, hi) {
            self.map(a, b, Seg { prot, ..s });
        }
    }
    // The mappings of [lo, hi) again at to: what mremap does with a range that moves. The old range is the caller's to cut.
    pub fn copy_to(&mut self, range: PageRange, to: u64, populated: impl Fn(u64, u64) -> bool) {
        let (lo, hi) = range.bounds();
        for (a, b, mut s) in self.slice(lo, hi) {
            let (start, end) = (to.saturating_add(a.abs_diff(lo)), to.saturating_add(b.abs_diff(lo)));
            // A populated anonymous mapping keeps its original page offsets on a move.
            // Direct pages are held even before the first touch, so their count cannot establish this.
            // The displacement stays constant through cuts.
            if s.name.is_none() && !s.shared && populated(start, end) {
                s.offset = s.offset.wrapping_add(lo).wrapping_sub(to);
            }
            self.map(start, end, s);
        }
    }
    // The part of the mapping that ends at `end` (the last one in [lo, end)), grown to `grown`: mremap in place gives the new pages its attributes.
    pub fn extend(&mut self, lo: u64, end: u64, grown: u64) {
        if end < grown {
            if let Some((&start, seg)) = self.segs.range(..end).next_back().filter(|(_, s)| s.end > lo) {
                self.map(end, grown, seg.advanced(end.abs_diff(start)));
            }
        }
    }
}

// Whether the mapping b that starts at b_start, where a (starting at a_start) ends, is one mapping with it: anonymous, or of one file at the next
// offset, with the same protection.
fn joins<O: MappedObject>(a_start: u64, a: &Seg<O>, b_start: u64, b: &Seg<O>) -> bool {
    a.prot == b.prot
        && a.shared == b.shared
        && a.name == b.name
        && a.file_id == b.file_id
        && a.dev == b.dev
        && a.read_only == b.read_only
        && a.grows == b.grows
        && match (&a.past_end, &b.past_end) {
            (None, None) => true,
            (Some((x, at)), Some((y, next))) => x.ptr_eq(y) && at.saturating_add(b_start.abs_diff(a_start)) == *next,
            _ => false,
        }
        && if a.name.is_none() { a.shared || a.offset == b.offset } else { a.offset.saturating_add(b_start.abs_diff(a_start)) == b.offset }
        && match (&a.object, &b.object) {
            (None, None) => true,
            (Some(x), Some(y)) => x.continues(b_start.abs_diff(a_start), y),
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::addr::{PageAddr, PAGE};

    #[derive(Clone)]
    struct View(u64);

    impl MappedObject for View {
        type Object = ();
        fn advanced(&self, by: u64) -> Self {
            Self(self.0.saturating_add(by))
        }
        fn continues(&self, by: u64, next: &Self) -> bool {
            self.advanced(by).0 == next.0
        }
    }

    #[test]
    fn a_cut_keeps_file_and_object_offsets() {
        let mut vm = Vm::default();
        let name: Rc<[u8]> = Rc::from(&b"file"[..]);
        vm.map(0, 3 * PAGE, Seg { name: Some(name), object: Some(View(7)), offset: PAGE, ..Seg::anonymous(PROT_READ) });
        vm.protect(PAGE, 2 * PAGE, PROT_WRITE);
        assert_eq!(vm.len(), 3);
        let (_, right) = vm.first_in(2 * PAGE, 3 * PAGE).unwrap();
        assert_eq!(right.offset, 3 * PAGE);
        assert_eq!(right.object.as_ref().unwrap().0, 7 + 2 * PAGE);
        vm.protect(PAGE, 2 * PAGE, PROT_READ);
        assert_eq!(vm.len(), 1);
        vm.cut(PAGE, 2 * PAGE);
        assert_eq!(vm.reach(0, 3 * PAGE), PAGE);
        assert_eq!(vm.len(), 2);
    }

    #[test]
    fn only_changes_to_executable_mappings_are_counted() {
        let mut vm = Vm::<View>::default();
        vm.map(0x10000, 0x20000, Seg::anonymous(PROT_READ | PROT_WRITE));
        vm.cut(0x10000, 0x11000);
        vm.protect(0x11000, 0x12000, PROT_READ);
        assert_eq!(vm.changes(), 0);
        vm.map(0x40000, 0x50000, Seg::anonymous(PROT_READ | PROT_EXEC));
        assert_eq!(vm.changes(), 1);
        vm.protect(0x40000, 0x41000, PROT_READ | PROT_WRITE);
        assert_eq!(vm.changes(), 2);
        vm.cut(0x48000, 0x49000);
        assert_eq!(vm.changes(), 3);
        vm.clear();
        assert_eq!(vm.changes(), 4);
    }

    #[test]
    fn cutting_several_executable_segments_counts_once() {
        let mut vm = Vm::<View>::default();
        vm.map(0, PAGE, Seg::anonymous(PROT_EXEC));
        vm.map(PAGE, 2 * PAGE, Seg::anonymous(PROT_EXEC | PROT_READ));
        let range = PageRange::of_bytes(PageAddr::new(0).unwrap(), 2 * PAGE).unwrap();
        vm.copy_to(range, 4 * PAGE, |_, _| true);
        assert_eq!(vm.changes(), 4);
        vm.cut(0, 2 * PAGE);
        assert_eq!(vm.changes(), 5);
        assert_eq!(vm.first_in(4 * PAGE, 6 * PAGE).unwrap().1.offset, 0u64.wrapping_sub(4 * PAGE));
    }
}
