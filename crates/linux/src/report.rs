// What a process's memory is made of, for the embedder (linux.h, "Memory report"): the mappings the guest asked for with their protection, offset and file,
// and what the layer holds for each. The bookkeeping of mm.rs says where memory is; this says what the guest asked it to be, which nothing else keeps,
// so every call that changes the address space also changes the Vm here.
use crate::guest::GuestMem;
use crate::shared::{Object, ObjectAt};
use crate::{ArmuLinux, Proc, GUEST_LO, PAGE};
use armuser_elf::{ElfSource, Unread};
use std::collections::BTreeMap;
use std::ffi::c_char;
use std::rc::{Rc, Weak};

pub(crate) const PROT_READ: u8 = 1;
pub(crate) const PROT_WRITE: u8 = 2;
pub(crate) const PROT_EXEC: u8 = 4;
const SHARED: u32 = 1;
pub(crate) const UNKNOWN: u64 = u64::MAX;

// One mapping as the guest made it: [start, end) is the key of the map, so a mapping the guest cut is two.
#[derive(Clone)]
pub(crate) struct Seg {
    pub end: u64,
    pub prot: u8,
    pub shared: bool,
    pub offset: u64,
    pub name: Option<Rc<[u8]>>,   // the path of a file mapping
    pub dev: Option<DevMap>,      // the device of the host that the mapping maps (device.rs)
    pub object: Option<ObjectAt>, // the shared object the mapping shows, and where it begins in it (shared.rs)
    pub read_only: bool,          // PROT_WRITE can never be added
    pub grows: bool,              // MAP_GROWSDOWN
    // A private copy of a memory file with pages past its end: the file while it lives, and the offset in it where the mapping begins.
    pub past_end: Option<(Weak<Object>, u64)>,
}

impl Seg {
    // The mapping from by bytes further on: what is left of one that is cut there.
    fn advanced(&self, by: u64) -> Seg {
        let offset = if self.name.is_some() { self.offset.saturating_add(by) } else { self.offset };
        let past_end = self.past_end.as_ref().map(|(o, at)| (o.clone(), at.saturating_add(by)));
        Seg { offset, object: self.object.as_ref().map(|o| o.advanced(by)), past_end, ..self.clone() }
    }
}

// A device of the host that a mapping maps: its identity as the host stat gave it, the protection mappable granted, and whether the descriptor was open for writing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct DevMap {
    pub rdev: u64,
    pub ino: u64,
    pub granted: u8,
    pub writable: bool,
}

// The mappings of a process by start address, disjoint. The heap and the stack are not here: brk_lo, brk and stack_lo say where they are.
#[derive(Clone, Default)]
pub(crate) struct Vm {
    segs: BTreeMap<u64, Seg>,
    changes: u64,
    ids: Vec<(Rc<[u8]>, Rc<[u8]>)>,
}

impl Vm {
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Seg> + '_ {
        self.segs.values()
    }
    pub fn clear(&mut self) {
        if self.segs.values().any(|s| s.prot & PROT_EXEC != 0) {
            self.changes = self.changes.wrapping_add(1);
        }
        self.segs.clear();
        self.ids.clear();
    }
    pub fn build_id(&self, name: &[u8]) -> &[u8] {
        self.ids.iter().find(|(n, _)| &n[..] == name).map_or(&[], |(_, id)| &id[..])
    }
    pub fn changes(&self) -> u64 {
        self.changes
    }
    // Every mapping by its start, in address order.
    pub fn each(&self) -> impl Iterator<Item = (u64, &Seg)> + '_ {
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
    pub fn above(&self, addr: u64) -> Option<(u64, &Seg)> {
        self.segs.range(addr.saturating_add(1)..).next().map(|(&k, s)| (k, s))
    }
    pub fn below(&self, addr: u64) -> Option<&Seg> {
        self.segs.range(..addr).next_back().map(|(_, s)| s)
    }
    // The first mapping that holds a page of [lo, hi), by its start.
    pub fn first_in(&self, lo: u64, hi: u64) -> Option<(u64, &Seg)> {
        let holding = self.segs.range(..=lo).next_back().filter(|(_, s)| s.end > lo);
        holding.or_else(|| self.segs.range(lo..hi).next()).map(|(&k, s)| (k, s))
    }
    // The mappings that hold a page of [lo, hi), whole.
    fn overlapping(&self, lo: u64, hi: u64) -> Vec<(u64, Seg)> {
        self.segs.range(..hi).rev().take_while(|(_, s)| s.end > lo).map(|(&k, s)| (k, s.clone())).collect()
    }
    // The parts of the mappings inside [lo, hi), in address order.
    pub fn slice(&self, lo: u64, hi: u64) -> Vec<(u64, u64, Seg)> {
        let mut out: Vec<(u64, u64, Seg)> = self
            .overlapping(lo, hi)
            .into_iter()
            .map(|(k, s)| {
                let (a, b) = (k.max(lo), s.end.min(hi));
                (a, b, Seg { end: b, ..s.advanced(a - k) })
            })
            .collect();
        out.reverse();
        out
    }
    // Takes [lo, hi) out of the mappings; what is left of one that it cuts keeps its file offset.
    pub fn cut(&mut self, lo: u64, hi: u64) {
        if lo >= hi {
            return;
        }
        let cut = self.overlapping(lo, hi);
        if cut.iter().any(|(_, s)| s.prot & PROT_EXEC != 0) {
            self.changes = self.changes.wrapping_add(1);
        }
        for (k, s) in cut {
            self.segs.remove(&k);
            if k < lo {
                self.segs.insert(k, Seg { end: lo, ..s.clone() });
            }
            if s.end > hi {
                self.segs.insert(hi, s.advanced(hi - k));
            }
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
    pub fn map(&mut self, lo: u64, hi: u64, seg: Seg) {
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
    pub fn set_past_end(&mut self, lo: u64, hi: u64, object: &Rc<Object>, offset: u64) {
        for (a, b, s) in self.slice(lo, hi) {
            self.map(a, b, Seg { past_end: Some((Rc::downgrade(object), offset + (a - lo))), ..s });
        }
    }
    // The ranges of the private copies of object that had pages past its end, each with the offset in object where it begins.
    pub fn copies_of(&self, object: &Rc<Object>) -> Vec<(u64, u64, u64)> {
        let of = |s: &Seg| s.past_end.as_ref().filter(|(o, _)| std::ptr::eq(o.as_ptr(), Rc::as_ptr(object))).map(|p| p.1);
        self.segs.iter().filter_map(|(&start, s)| of(s).map(|offset| (start, s.end, offset))).collect()
    }
    pub fn protect(&mut self, lo: u64, hi: u64, prot: u8) {
        for (a, b, s) in self.slice(lo, hi) {
            self.map(a, b, Seg { prot, ..s });
        }
    }
    // The mappings of [lo, hi) again at to: what mremap does with a range that moves. The old range is the caller's to cut.
    pub fn copy_to(&mut self, lo: u64, hi: u64, to: u64) {
        for (a, b, s) in self.slice(lo, hi) {
            self.map(a - lo + to, b - lo + to, s);
        }
    }
    // The part of the mapping that ends at `end` (the last one in [lo, end)), grown to `grown`: mremap in place gives the new pages its attributes.
    pub fn extend(&mut self, lo: u64, end: u64, grown: u64) {
        if let Some((a, _, s)) = self.slice(lo, end).pop() {
            self.map(end, grown, s.advanced(end - a));
        }
    }
}

// Whether the mapping b that starts at b_start, where a (starting at a_start) ends, is one mapping with it: anonymous, or of one file at the next
// offset, with the same protection.
fn joins(a_start: u64, a: &Seg, b_start: u64, b: &Seg) -> bool {
    a.prot == b.prot
        && a.shared == b.shared
        && a.name == b.name
        && a.dev == b.dev
        && a.read_only == b.read_only
        && a.grows == b.grows
        && match (&a.past_end, &b.past_end) {
            (None, None) => true,
            (Some((x, at)), Some((y, next))) => x.ptr_eq(y) && at.saturating_add(b_start - a_start) == *next,
            _ => false,
        }
        && (a.name.is_none() || a.offset.saturating_add(b_start - a_start) == b.offset)
        && match (&a.object, &b.object) {
            (None, None) => true,
            (Some(x), Some(y)) => x.continues(b_start - a_start, y),
            _ => false,
        }
}

// What the report says of a mapping. kind: 0 a mapping of the guest, 1 the heap, 2 the stack.
pub(crate) struct Mapping {
    pub start: u64,
    pub end: u64,
    pub prot: u8,
    pub shared: bool,
    pub offset: u64,
    pub name: Option<Rc<[u8]>>,
    pub kind: u8,
    pub object: u64, // names the shared object the mapping shows, 0 for none: two of them are two mappings
    pub shown: Option<(u64, Rc<[u8]>)>,
}

const HEAP: &[u8] = b"[heap]";
const STACK: &[u8] = b"[stack]";

impl Proc {
    // The mappings of the process in address order. Neighbours that a kernel would hold as one (anonymous, or of one file at the next offset, with the
    // same protection) are one.
    pub(crate) fn mappings(&self) -> Vec<Mapping> {
        let mut all: Vec<Mapping> = self
            .vm
            .segs
            .iter()
            .map(|(&start, s)| Mapping {
                start,
                end: s.end,
                prot: s.prot,
                shared: s.shared,
                offset: s.object.as_ref().map_or(s.offset, |o| o.offset),
                name: s.name.clone(),
                kind: 0,
                object: s.object.as_ref().filter(|o| o.object.file.is_none()).map_or(0, |o| o.object.ino),
                shown: s.object.as_ref().and_then(|o| o.object.shown.clone()),
            })
            .collect();
        let heap = crate::page_up(self.brk);
        // A mapping at a fixed address inside the heap is a mapping of its own, listed above: the heap is what lies beside it, as a kernel cuts the
        // heap around such a mapping, and no address is listed twice.
        let mut at = self.brk_lo;
        for (lo, hi) in self.vm.slice(self.brk_lo, heap).into_iter().map(|(lo, hi, _)| (lo, hi)).chain(std::iter::once((heap, heap))) {
            if lo > at {
                all.push(Mapping {
                    start: at,
                    end: lo,
                    prot: PROT_READ | PROT_WRITE,
                    shared: false,
                    offset: 0,
                    name: None,
                    kind: 1,
                    object: 0,
                    shown: None,
                });
            }
            at = at.max(hi);
        }
        let top = GUEST_LO + self.size;
        if self.stack_lo != 0 && self.stack_lo < top {
            all.push(Mapping {
                start: self.stack_lo,
                end: top,
                prot: PROT_READ | PROT_WRITE,
                shared: false,
                offset: 0,
                name: None,
                kind: 2,
                object: 0,
                shown: None,
            });
        }
        all.sort_by_key(|m| m.start);
        let mut out: Vec<Mapping> = Vec::with_capacity(all.len());
        for m in all {
            let joins = out.last().is_some_and(|l| {
                l.kind == 0
                    && m.kind == 0
                    && l.end == m.start
                    && l.prot == m.prot
                    && l.shared == m.shared
                    && l.name == m.name
                    && l.object == m.object
                    && (l.name.is_none() && l.object == 0 || l.offset.saturating_add(l.end - l.start) == m.offset)
            });
            match out.last_mut().filter(|_| joins) {
                Some(l) => l.end = m.end,
                None => out.push(m),
            }
        }
        out
    }

    // The bytes the process holds for [lo, hi): the pages that have memory in a lazy area, and in the direct region the pages that are taken (every
    // page of a mapping, since the layer takes a mapping whole), or, when the run records first touches, the pages that were touched.
    fn held_in(&self, lo: u64, hi: u64) -> u64 {
        self.mem.held_range(lo, hi)
    }

    pub(crate) fn mapping_totals(&self, m: &Mapping) -> (u64, u64) {
        let rss = self.held_in(m.start, m.end);
        // A page that holds something in an anonymous mapping was written (or read once, in a lazy area, which holds it too). The layer does not tell
        // the pages of a file mapping that still equal the file from the others: that would be a read of the file again.
        let dirty = if m.name.is_some() || m.shared { UNKNOWN } else { rss };
        (rss, dirty)
    }

    // The name the report gives a mapping: a path, a bracket name, or none.
    pub(crate) fn mapping_name(m: &Mapping) -> &[u8] {
        match m.kind {
            1 => HEAP,
            2 => STACK,
            _ => m.name.as_deref().unwrap_or(b""),
        }
    }

    // The mappings of a program the loader placed: each segment as a kernel maps it, the part the file holds under the file's name and the zeros past
    // it anonymous.
    pub(crate) fn map_image(&mut self, file: &dyn ElfSource, bias: u64, name: Option<&Rc<[u8]>>) -> Result<(), Unread> {
        let mut id = [0; armuser_elf::PROFILE_BUILD_ID_MAX];
        if let (Some(name), Some(n)) = (name, crate::abi!(self, None, armuser_elf::build_id_from(file, &mut id)?)) {
            self.vm.ids.push((name.clone(), Rc::from(id.get(..n).unwrap_or(&[]))));
        }
        let mut segs = Vec::new();
        crate::abi!(self, self.arm_segments(file, &mut segs)?, armuser_elf::segments_from(file, |s| segs.push(s))?);
        for s in segs {
            let prot = (if s.flags & 4 != 0 { PROT_READ } else { 0 })
                | (if s.flags & 2 != 0 { PROT_WRITE } else { 0 })
                | (if s.flags & 1 != 0 { PROT_EXEC } else { 0 });
            let Some(va) = s.vaddr.checked_add(bias) else { continue };
            let lo = va & !(PAGE - 1);
            let file_end = crate::page_up(va.saturating_add(s.filesz));
            let end = crate::page_up(va.saturating_add(s.memsz));
            if s.filesz != 0 {
                let offset = s.offset & !(PAGE - 1);
                self.vm.map(
                    lo,
                    file_end.min(end),
                    Seg {
                        end: 0,
                        prot,
                        shared: false,
                        offset,
                        name: name.cloned(),
                        dev: None,
                        object: None,
                        read_only: false,
                        grows: false,
                        past_end: None,
                    },
                );
            }
            self.mem.guard(lo, end.max(lo), prot);
            // A segment the file holds nothing of is anonymous from its first page; one it holds some of has the zeros after the last page of the file.
            let zeros = if s.filesz == 0 { lo } else { file_end };
            if end > zeros {
                self.vm.map(
                    zeros,
                    end,
                    Seg {
                        end: 0,
                        prot,
                        shared: false,
                        offset: 0,
                        name: None,
                        dev: None,
                        object: None,
                        read_only: false,
                        grows: false,
                        past_end: None,
                    },
                );
            }
        }
        Ok(())
    }
}

impl GuestMem {
    // The bytes held for the pages of [lo, hi): see Proc::held_in.
    pub(crate) fn held_range(&self, lo: u64, hi: u64) -> u64 {
        self.held_pages(lo, hi).saturating_mul(PAGE)
    }
}

// The C view (include/armuser/diagnostics.h). Every layout here is fixed: a field is added in the place of a reserved one.
/// The memory of a run in totals (`armu_memory_run`).
#[repr(C)]
pub struct ArmuMemoryRun {
    /// The live processes.
    pub processes: u64,
    /// Their mappings.
    pub mappings: u64,
    /// The memory each process may hold (`memory_bytes`).
    pub memory_bytes: u64,
    /// The bytes the live processes hold.
    pub held_bytes: u64,
    /// The most that any one process held at a time.
    pub peak_bytes: u64,
    /// The bytes of their blocks that nothing holds.
    pub free_bytes: u64,
    /// The decoded code of their engines.
    pub code_cache_bytes: u64,
    /// The size of the linear memory of a WebAssembly build, else 0.
    pub wasm_memory_bytes: u64,
    /// Zero; the place of later counters.
    pub reserved: [u64; 4],
}

const _: () = assert!(core::mem::size_of::<ArmuMemoryRun>() == 96);

/// The memory of one process (`armu_memory_process`).
#[repr(C)]
pub struct ArmuMemoryProcess {
    /// The process.
    pub pid: i64,
    /// The number of its mappings.
    pub mappings: u64,
    /// The sum of their sizes.
    pub mapped_bytes: u64,
    /// The sum of their resident bytes.
    pub rss_bytes: u64,
    /// The memory the process may hold.
    pub memory_bytes: u64,
    /// The bytes it holds.
    pub held_bytes: u64,
    /// The most it held at a time.
    pub peak_bytes: u64,
    /// The bytes of its block that nothing holds.
    pub free_bytes: u64,
    /// The decoded code of its engine.
    pub code_cache_bytes: u64,
    /// Zero; the place of later counters.
    pub reserved: [u64; 4],
}

const _: () = assert!(core::mem::size_of::<ArmuMemoryProcess>() == 104);

/// One mapping of a process, as a line of `/proc/pid/smaps` (`armu_memory_mapping`).
#[repr(C)]
pub struct ArmuMemoryMapping {
    /// The first address.
    pub start: u64,
    /// The end, exclusive.
    pub end: u64,
    /// The offset in the file.
    pub offset: u64,
    /// The size.
    pub size_bytes: u64,
    /// The resident bytes, or `u64::MAX` when unknown.
    pub rss_bytes: u64,
    /// The bytes written and not shared, or `u64::MAX` when unknown.
    pub private_dirty_bytes: u64,
    /// `ARMU_PROT_*` as the guest asked.
    pub prot: u32,
    /// `ARMU_MEMORY_*` bits.
    pub flags: u32,
    /// The length of the name, which `armu_linux_memory_mapping_name` copies.
    pub name_bytes: u32,
    /// 0.
    pub pad: u32,
}

// The size of the linear memory of a WebAssembly build, else 0.
fn wasm_memory_bytes() -> u64 {
    #[cfg(target_arch = "wasm32")]
    return core::arch::wasm32::memory_size::<0>() as u64 * 65536;
    #[cfg(target_arch = "wasm64")]
    return core::arch::wasm64::memory_size::<0>() as u64 * 65536;
    #[cfg(not(any(target_arch = "wasm32", target_arch = "wasm64")))]
    0
}

fn process_totals(q: &Proc) -> ArmuMemoryProcess {
    let maps = q.mappings();
    let (mut size, mut rss) = (0u64, 0u64);
    for m in &maps {
        size = size.saturating_add(m.end - m.start);
        rss = rss.saturating_add(q.mapping_totals(m).0);
    }
    ArmuMemoryProcess {
        pid: q.pid,
        mappings: maps.len() as u64,
        mapped_bytes: size,
        rss_bytes: rss,
        memory_bytes: q.mem.size(),
        held_bytes: q.mem.held_bytes(),
        peak_bytes: q.mem.peak_bytes().max(q.children_peak),
        free_bytes: q.mem.free_bytes(),
        code_cache_bytes: q.core.code_cache_bytes(),
        reserved: [0; 4],
    }
}

/// `armu_linux_memory_run`: the memory of the run in totals.
///
/// # Safety
/// The pointers are as `include/armuser/diagnostics.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_memory_run(p: *const ArmuLinux, out: *mut ArmuMemoryRun) -> i32 {
    if p.is_null() || out.is_null() {
        return crate::ARMU_ERR_ARG;
    }
    if crate::shared_of(p).running.get() {
        return crate::ARMU_ERR_BUSY;
    }
    let mut r = ArmuMemoryRun {
        processes: 0,
        mappings: 0,
        memory_bytes: 0,
        held_bytes: 0,
        peak_bytes: 0,
        free_bytes: 0,
        code_cache_bytes: 0,
        wasm_memory_bytes: wasm_memory_bytes(),
        reserved: [0; 4],
    };
    for q in &(&*p).procs {
        let t = process_totals(q);
        r.processes += 1;
        r.mappings += t.mappings;
        r.memory_bytes = r.memory_bytes.max(t.memory_bytes);
        r.held_bytes = r.held_bytes.saturating_add(t.held_bytes);
        r.peak_bytes = r.peak_bytes.max(t.peak_bytes);
        r.free_bytes = r.free_bytes.saturating_add(t.free_bytes);
        r.code_cache_bytes = r.code_cache_bytes.saturating_add(t.code_cache_bytes);
    }
    out.write(r);
    crate::ARMU_OK
}

/// `armu_linux_memory_process`: the memory of one live process, by index.
///
/// # Safety
/// The pointers are as `include/armuser/diagnostics.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_memory_process(p: *const ArmuLinux, index: usize, out: *mut ArmuMemoryProcess) -> i32 {
    if p.is_null() || out.is_null() {
        return crate::ARMU_ERR_ARG;
    }
    if crate::shared_of(p).running.get() {
        return crate::ARMU_ERR_BUSY;
    }
    match (&*p).procs.get(index) {
        Some(q) => {
            out.write(process_totals(q));
            crate::ARMU_OK
        }
        None => crate::ARMU_ERR_ARG,
    }
}

/// `armu_linux_memory_mappings`: the mappings of a process from an index on, and their number.
///
/// # Safety
/// The pointers are as `include/armuser/diagnostics.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_memory_mappings(
    p: *const ArmuLinux,
    process: usize,
    first: usize,
    out: *mut ArmuMemoryMapping,
    cap: usize,
    total: *mut usize,
) -> i32 {
    if p.is_null() || total.is_null() || (out.is_null() && cap != 0) {
        return crate::ARMU_ERR_ARG;
    }
    if crate::shared_of(p).running.get() {
        return crate::ARMU_ERR_BUSY;
    }
    let Some(q) = (&*p).procs.get(process) else { return crate::ARMU_ERR_ARG };
    let all = q.mappings();
    total.write(all.len());
    for (i, m) in all.iter().skip(first).take(cap).enumerate() {
        let (rss, dirty) = q.mapping_totals(m);
        out.add(i).write(ArmuMemoryMapping {
            start: m.start,
            end: m.end,
            offset: m.offset,
            size_bytes: m.end - m.start,
            rss_bytes: rss,
            private_dirty_bytes: dirty,
            prot: m.prot as u32,
            flags: if m.shared { SHARED } else { 0 },
            name_bytes: Proc::mapping_name(m).len() as u32,
            pad: 0,
        });
    }
    crate::ARMU_OK
}

/// `armu_linux_memory_mapping_name`: copies the name of the mapping that starts at an address.
///
/// # Safety
/// The pointers are as `include/armuser/diagnostics.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_memory_mapping_name(
    p: *const ArmuLinux,
    process: usize,
    start: u64,
    buf: *mut c_char,
    n: usize,
    len: *mut usize,
) -> i32 {
    if p.is_null() || len.is_null() || (buf.is_null() && n != 0) {
        return crate::ARMU_ERR_ARG;
    }
    if crate::shared_of(p).running.get() {
        return crate::ARMU_ERR_BUSY;
    }
    let Some(q) = (&*p).procs.get(process) else { return crate::ARMU_ERR_ARG };
    // A part of the heap starts at the start of the heap or where a mapping inside the heap ends (Proc::mappings), and no mapping holds its first page.
    let heap = start >= q.brk_lo && start < crate::page_up(q.brk) && !q.vm.holds(start) && (start == q.brk_lo || q.vm.holds(start - 1));
    let name: &[u8] = if heap {
        HEAP
    } else if start == q.stack_lo && q.stack_lo != 0 {
        STACK
    } else {
        match q.vm.name_at(start) {
            Some(n) => n,
            None => return crate::ARMU_ERR_ARG,
        }
    };
    let k = name.len().min(n);
    if k != 0 {
        core::ptr::copy_nonoverlapping(name.as_ptr(), buf as *mut u8, k);
    }
    len.write(name.len());
    crate::ARMU_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(prot: u8) -> Seg {
        Seg { end: 0, prot, shared: false, offset: 0, name: None, dev: None, object: None, read_only: false, grows: false, past_end: None }
    }

    #[test]
    fn only_changes_to_executable_mappings_are_counted() {
        let mut vm = Vm::default();
        vm.map(0x10000, 0x20000, seg(PROT_READ | PROT_WRITE));
        vm.cut(0x10000, 0x11000);
        vm.protect(0x11000, 0x12000, PROT_READ);
        assert_eq!(vm.changes(), 0);
        vm.map(0x40000, 0x50000, seg(PROT_READ | PROT_EXEC));
        assert_eq!(vm.changes(), 1);
        vm.protect(0x40000, 0x41000, PROT_READ | PROT_WRITE);
        assert_eq!(vm.changes(), 2);
        vm.cut(0x48000, 0x49000);
        assert_eq!(vm.changes(), 3);
        vm.clear();
        assert_eq!(vm.changes(), 4);
    }
}
