// Unsafe place 2 of 3 (lib.rs): the allocator, and the lifetime of what an engine owns.
//
// The core has no allocator of its own: it calls the embedder's calloc and free. This file wraps them in owning types (Block, NewLayout, HostAlloc),
// keeps the lists of what the engine owns (decoded pages, slot tables, cpus), and hands out references whose lifetime states how long the
// thing is kept:
//   &Layout from a Pin        until the cpu's next check point: a change frees a layout once every running cpu has announced a later
//                             one, for which it waits (memory.rs, quiesce) or looks once (sweep_behind)
//   &Layout from a MuGuard    while mu is held: sweep frees layouts under mu
//   &Layout from a Change     while op is held and until the holder sweeps
//   PageHead from RawEngine::page    while mu is held (for this crate only)
//   Page from a Cursor        while the cursor is borrowed: until that cpu's next call of Pin::checkpoint, which takes the cursor by
//                             exclusive reference, or the end of its run ("Reclaiming decoded pages" below). The compiler refuses a
//                             page or a chunk that is kept across either (tests/compile_fail/src/bin/page_past_checkpoint.rs)
//   Chunk from Page::chunk    as the page it is in: a page keeps a chunk it has until the page is freed ("Decoded pages" below)
//   &Rec from Chunk::at       as the chunk it is in, or for good (the one empty record)
//   &Insn from Seen::insn     as the record: a record that holds an instruction is never written again
//   &mut CpuState from Regs   until the next call of a method of the Regs: the memory hook reads the registers of the cpu that runs (Regs)
// A PageRef, a SlotsRef and an Owner are tokens only this file makes; they must go back to the engine they came from. What builds and publishes
// a layout is open to this crate only (pub(crate)), so the Spans and tokens of one engine cannot reach another through the public API.
// Which host memory a layout may name is decided by the safe code that edits layouts (memory.rs, build), which the C++ unit tests and Miri test.
use crate::api::MemHook;
use crate::api::SET_WORDS;
use crate::decode::{Insn, Op, EMPTY};
#[cfg(feature = "aot")]
use crate::jit::{AotEntry, JitStats};
use crate::memory::{CodeEntry, Extent};
use crate::safe::{Error, Event, Features, Hwcaps, Prot, RunFlags};
use crate::state::*;
use crate::vmem::{FrameView, Frames, Remembered, Span, View, Vol};
use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};
use core::ptr::{null, null_mut, NonNull};
use core::sync::atomic::Ordering::*;
use core::sync::atomic::{AtomicPtr, AtomicU16, AtomicU32, AtomicU64, AtomicUsize};

// The embedder's allocator. In the standalone WebAssembly module of the core alone the two functions are imports of the module "env"; a crate that
// links the core and defines them (the plain module of the wasm crate) gets them resolved inside the module.
#[cfg_attr(all(target_arch = "wasm32", target_os = "unknown", armuser_freestanding), link(wasm_import_module = "env"))]
extern "C" {
    fn calloc(n: usize, size: usize) -> *mut c_void;
    fn free(p: *mut c_void);
}
// The blocks of decoded code, which are the blocks armu_code_cache_bytes counts (the decoded pages and the slabs of chunks), and no other block.
// With cfg(armuser_code_allocator) the embedder serves them by a pair of its own (mem.h, armu_code_calloc), so that it can keep what can be
// decoded again apart from what cannot, without telling the blocks by their size; without it they are blocks of calloc like the rest.
#[cfg(armuser_code_allocator)]
extern "C" {
    fn armu_code_calloc(n: usize, size: usize) -> *mut c_void;
    fn armu_code_free(p: *mut c_void);
}
#[cfg(not(armuser_code_allocator))]
use self::{calloc as armu_code_calloc, free as armu_code_free};

// A type whose all-zero bytes are a value, that owns nothing, and that calloc aligns: 8 bytes is what the core asks of the embedder's
// calloc, and what every type it places in such a block needs (ALLOCATED below). Emscripten's allocator gives no more on wasm32.
pub unsafe trait Zeroed: Copy {}
#[cfg(all(feature = "aot", not(armuser_shared_memory)))]
unsafe impl Zeroed for crate::jit::BoundSpan {}
unsafe impl Zeroed for u8 {}
unsafe impl Zeroed for u64 {}
unsafe impl Zeroed for Extent {}
unsafe impl Zeroed for CodeEntry {}
#[cfg(feature = "aot")]
unsafe impl Zeroed for u32 {}
#[cfg(feature = "aot")]
unsafe impl Zeroed for crate::jit::AotEntry {}
#[cfg(feature = "aot")]
unsafe impl Zeroed for crate::jit::Module {}
#[cfg(any(feature = "jit", test))]
unsafe impl Zeroed for charges::Account {}

// n zeroed elements from calloc, freed on drop. Indexing goes through the slice, so it is checked.
#[cfg(not(kani))]
pub struct Block<T: Zeroed> {
    p: *mut T,
    n: usize,
}
// For the Kani verifier a block is an array of typed elements inside the owner: its model of the allocator hands out untyped bytes, a pointer read
// back from them may point anywhere, and the solver does not finish on the layouts. A block of more than KANI_ROOM elements is refused, as by an allocator without memory.
#[cfg(kani)]
pub const KANI_ROOM: usize = 6;
#[cfg(kani)]
pub struct Block<T: Zeroed> {
    a: [T; KANI_ROOM],
    n: usize,
}
#[cfg(kani)]
impl<T: Zeroed> Block<T> {
    pub const fn empty() -> Block<T> {
        Block { a: unsafe { core::mem::zeroed() }, n: 0 }
    }
    pub fn zeroed(n: usize) -> Option<Block<T>> {
        if n > KANI_ROOM {
            return None;
        }
        Some(Block { a: unsafe { core::mem::zeroed() }, n })
    }
    fn shorten(&mut self, n: usize) {
        self.n = n;
    }
}
#[cfg(kani)]
impl<T: Zeroed> Deref for Block<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.a[..self.n]
    }
}
#[cfg(kani)]
impl<T: Zeroed> DerefMut for Block<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.a[..self.n]
    }
}
#[cfg(not(kani))]
impl<T: Zeroed> Block<T> {
    const FITS: () = assert!(core::mem::align_of::<T>() <= 8 && core::mem::size_of::<T>() != 0);
    pub const fn empty() -> Block<T> {
        Block { p: null_mut(), n: 0 }
    }
    // None when the allocator has no memory (calloc refuses a product that overflows).
    pub fn zeroed(n: usize) -> Option<Block<T>> {
        let () = Self::FITS;
        if n == 0 {
            return Some(Block::empty());
        }
        let p = unsafe { calloc(n, core::mem::size_of::<T>()) } as *mut T;
        if p.is_null() {
            None
        } else {
            Some(Block { p, n })
        }
    }
    // Keep the first n elements; the block is freed by its pointer.
    fn shorten(&mut self, n: usize) {
        self.n = n;
    }
}
#[cfg(not(kani))]
impl<T: Zeroed> Deref for Block<T> {
    type Target = [T];
    #[inline(always)]
    fn deref(&self) -> &[T] {
        if self.n == 0 {
            &[]
        } else {
            unsafe { core::slice::from_raw_parts(self.p, self.n) }
        }
    }
}
#[cfg(not(kani))]
impl<T: Zeroed> DerefMut for Block<T> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut [T] {
        if self.n == 0 {
            &mut []
        } else {
            unsafe { core::slice::from_raw_parts_mut(self.p, self.n) }
        }
    }
}
#[cfg(not(kani))]
impl<T: Zeroed> Drop for Block<T> {
    fn drop(&mut self) {
        unsafe { free(self.p as *mut c_void) }
    }
}

// ---- decoded pages, and slot tables ----

// Decoded pages. Each decoded start has a 32-byte record. AArch32 needs 2048 positions because Thumb can start on either halfword.
// An engine keeps the records of its pages in one of two forms, chosen when it is made (armu_config.code_chunk_insns, Geo):
//   whole    the 1024 records in a row behind the header of the page, taken from the allocator with it. A record is found from the
//            page with no load in between: the form for code that calls across its pages all the time.
//   chunked  a table of pointers behind the header, one for each chunk of the page (the records of 32, 64, ... or 512 words in a
//            row), null until a cpu first runs into a word of the chunk (memory.rs, fill). Most words of a page never run, so the
//            page costs its table and the chunks code ran in; a cpu that leaves a chunk inside the page loads the table (run.rs).
// A record is empty (zero tag, the zeros the allocator gave) until its word is decoded. The cpus share a page, also while it fills, so
// it is written under this protocol:
//   one writer at a time, the holder of mu (Pages::put), and only into an empty record and into an empty entry of the table;
//   a new chunk enters the table with one atomic store (Release) when every record of it is empty, and stays until the page is freed:
//   a reader that loads an entry (Acquire) sees no chunk or a chunk of records that are empty or whole;
//   the writer stores every field of a record but the operation, then the operation with one atomic store (Release);
//   a reader loads the operation atomically (Acquire) and looks at the rest only for a nonzero tag (Rec::load, Seen::insn).
// So a reader sees an empty record or a whole instruction, and a record that holds an instruction never changes again: the reference a reader
// gets is to memory nobody writes. Which lock or order protects what:
//   a record                 written under mu by Pages::put, read without a lock: the two stores above
//   an entry of the table    written under mu by Pages::chunk, once, null to a chunk; read without a lock (Page::chunk, Acquire)
//   PageBox::geo             written before the page is sealed (Pages::new_page), never again
//   the trailer of a chunk   (its slab) written under mu when a page takes the chunk, read when the page is freed (free_page)
//   a slab and Shared::slabs under mu, or with the engine to oneself (engine_free)
//   the memory of a chunk    goes back to its slab only with its page, in free_page: a page is freed when no cpu can reach it
//                            ("Reclaiming decoded pages" below), and a cpu reaches a chunk only through the cursor that reached the page
// Model: proofs/core/CoreMap.tla, where a page with its chunks is one unit (its note A11 says why that is enough). The steps:
//   Rec::load of an empty record under the cursor            Empty (the cursor has the page) or Miss (it has none, or another)
//   run.rs, next_chunk: the cursor moves to another chunk    no step: the cpu holds the page it held, Exec with p = th[c].pg
//   Pages::rec, Pages::new_chunk and Pages::put in the fill  FInst (a page of the direct region) and FSlow (of the page map), under mu;
//                                                            without memory for a chunk, their branch to the fault under ~HasFree
//   Pin::checkpoint taking the cursor                        CA2: th[c].cur becomes NoDec, before the pass of the epoch
//   free_page giving the chunks back to their slabs          the collection that frees the page (ColTake; PageLive is what it must keep)
#[repr(transparent)]
pub struct Rec<I = Insn>(UnsafeCell<core::mem::MaybeUninit<I>>);
// The protocol above.
unsafe impl<I: Record> Sync for Rec<I> {}
const _: () = assert!(
    core::mem::offset_of!(Insn, op) == 0
        && core::mem::size_of::<Op>() == 2
        && core::mem::align_of::<Insn>() >= 2
        && core::mem::align_of::<Insn>() <= 8
        && core::mem::size_of::<Insn>() == 32
        && Op::NONE as u16 == 0
);
const REC: usize = core::mem::size_of::<Rec>();
// The empty record a cursor without a chunk reads. Nothing writes it.
pub static NO_REC: Rec = Rec(UnsafeCell::new(core::mem::MaybeUninit::new(EMPTY)));
mod sealed {
    pub trait Sealed: Sized {
        fn publish(self, r: super::Open<'_, Self>)
        where
            Self: super::Record;
    }
}
pub trait Record: sealed::Sealed + Copy + Sync + 'static {
    const TAG_OFFSET: usize;
    type Tag: Copy + Eq;
    const EMPTY_TAG: Self::Tag;
    const EMPTY_REC: &'static Rec<Self>;
    const POSITION_SHIFT: u32;
    fn read(rec: &Rec<Self>) -> Self::Tag;
}
impl Record for Insn {
    const TAG_OFFSET: usize = core::mem::offset_of!(Insn, op);
    type Tag = Op;
    const EMPTY_TAG: Op = Op::NONE;
    const EMPTY_REC: &'static Rec<Self> = &NO_REC;
    const POSITION_SHIFT: u32 = 2;
    #[inline(always)]
    fn read(rec: &Rec<Self>) -> Op {
        // The value of an Op: Pages::put stores nothing else, and the allocator gave zeros, which are Op::NONE.
        unsafe { core::mem::transmute::<u16, Op>(rec.op().load(Acquire)) }
    }
}
impl sealed::Sealed for Insn {
    #[inline(always)]
    fn publish(self, r: Open<'_, Self>) {
        // Every field is named, with no `..`: a field added to Insn is a compile error here, not a zero in a lazily filled record.
        let Insn { op, rd, rn, rm, ra, sf, a, b, c, imm, imm2 } = self;
        let rec = r.0;
        if op == Op::NONE || rec.op().load(Relaxed) != Op::NONE as u16 {
            return;
        }
        let p = rec.0.get().cast::<Insn>();
        // No reader looks behind an operation that is Op::NONE, and mu keeps other writers out: these fields are this thread's alone.
        unsafe {
            (&raw mut (*p).rd).write(rd);
            (&raw mut (*p).rn).write(rn);
            (&raw mut (*p).rm).write(rm);
            (&raw mut (*p).ra).write(ra);
            (&raw mut (*p).sf).write(sf);
            (&raw mut (*p).a).write(a);
            (&raw mut (*p).b).write(b);
            (&raw mut (*p).c).write(c);
            (&raw mut (*p).imm).write(imm);
            (&raw mut (*p).imm2).write(imm2);
        }
        rec.op().store(op as u16, Release);
    }
}

impl<I: Record> Rec<I> {
    // What the slabs and Rec::op assume of every record type: the size of the slab's records, and an alignment that holds the u16 tag.
    const LAYOUT: () = assert!(
        I::TAG_OFFSET == 0
            && core::mem::size_of::<I::Tag>() == 2
            && core::mem::size_of::<I>() == REC
            && core::mem::align_of::<I>() >= 2
            && core::mem::align_of::<I>() <= 8
    );
    // The operation of the record, as an atomic: no reference to the record is made, a writer may be storing its other fields.
    #[inline(always)]
    fn op(&self) -> &AtomicU16 {
        const { Self::LAYOUT };
        unsafe { AtomicU16::from_ptr(self.0.get() as *mut u16) }
    }
    // The operation of the record as it is now: Op::NONE while the record is empty. The run loop reads every instruction through this,
    // with one load.
    #[inline(always)]
    pub fn load(&self) -> Seen<'_, I> {
        Seen { op: I::read(self), rec: self }
    }
}

// What one load of a record's operation saw.
#[derive(Clone, Copy)]
pub struct Seen<'a, I: Record = Insn> {
    pub op: I::Tag,
    rec: &'a Rec<I>,
}
impl<'a, I: Record> Seen<'a, I> {
    // The instruction of the record, or None if the record was empty.
    #[inline(always)]
    pub fn insn(self) -> Option<&'a I> {
        if self.op == I::EMPTY_TAG {
            return None;
        }
        // The store that made the operation visible came after the stores of the other fields, and nothing writes the record again.
        Some(unsafe { &*self.rec.0.get().cast::<I>() })
    }
    #[inline(always)]
    pub fn is_empty(self) -> bool {
        self.op == I::EMPTY_TAG
    }
}

// Geo fixes the record unit and chunk size for the lifetime of an engine. For either record type the page body holds
// all records or one pointer per chunk. Kani checks the table and slab bounds in the_sizes_of_a_form_of_decoded_pages_fit_each_other.
// HALFWORD shares the exponent byte to keep the header size unchanged for 2048-position pages.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Geo(u8);
impl Geo {
    #[cfg(feature = "aarch32")]
    const HALFWORDS: Geo = Geo(Self::HALFWORD | 5);
    const HALFWORD: u8 = 128;
    fn shift(self) -> u8 {
        self.0 & !Self::HALFWORD
    }
    fn unit(self) -> u32 {
        if self.0 & Self::HALFWORD != 0 {
            1
        } else {
            2
        }
    }
    fn positions(self) -> usize {
        4096 >> self.unit()
    }
    fn entries(self) -> usize {
        self.positions() >> self.shift()
    }
    fn accepts<I: Record>(self) -> bool {
        self.unit() == I::POSITION_SHIFT
    }
    const WHOLE: u8 = 10;
    // A page of the core's default form holds its records whole: a call into another function of the page, and the return, cost what
    // any other instruction costs, and that is what an embedder of the core alone runs (the Linux layer has its own default, linux.h).
    pub const DEFAULT: Geo = Geo(Geo::WHOLE);
    // armu_config.code_chunk_insns: the words of a chunk, 1024 for whole pages, 0 for the default. None for any other number.
    pub fn new(words: u32) -> Option<Geo> {
        match words {
            0 => Some(Geo::DEFAULT),
            32 | 64 | 128 | 256 | 512 | 1024 => Some(Geo(words.trailing_zeros() as u8)),
            _ => None,
        }
    }
    #[inline(always)]
    fn whole(self) -> bool {
        self.shift() >= Geo::WHOLE
    }
    #[inline(always)]
    pub(crate) fn chunk<'a, I: Record>(self, pg: Page<'a, I>, k: usize) -> Option<Chunk<'a, I>> {
        if pg.head.geo() != self {
            return None;
        }
        pg.chunk_as(self, k)
    }
    // That chunk, if the word k is decoded: what the cursor of the run loop moves to.
    #[inline(always)]
    pub(crate) fn decoded<'a, I: Record>(self, pg: Page<'a, I>, k: usize) -> Option<Chunk<'a, I>> {
        let c = self.chunk(pg, k)?;
        (!c.rec(k).load().is_empty()).then_some(c)
    }
    // The words of a chunk (of the page, when whole).
    #[inline(always)]
    fn words(self) -> usize {
        1 << self.shift()
    }
    #[inline(always)]
    fn slab_chunks(self) -> usize {
        PAGE_WORDS >> self.shift()
    }
    // The bits of pc minus the address of the first word of a chunk that are clear for the pcs of the chunk's words, and for no other pc.
    #[inline(always)]
    fn nmask<I: Record>(self) -> u64 {
        !(((1u64 << self.shift()) - 1) << I::POSITION_SHIFT)
    }
    // What a page takes from the allocator: its header, and the records or the table.
    fn page_bytes(self) -> usize {
        core::mem::size_of::<PageBox>() + if self.whole() { PAGE_WORDS * REC } else { self.entries() * core::mem::size_of::<AtomicPtr<Rec>>() }
    }
    // From a chunk of a slab to the next: its records and its trailer, a pointer to the slab.
    fn stride(self) -> usize {
        self.words() * REC + core::mem::size_of::<u64>()
    }
    // What a slab takes from the allocator.
    fn slab_bytes(self) -> usize {
        core::mem::size_of::<Slab>() + self.slab_chunks() * self.stride()
    }
    // Slab::used of a slab without a free chunk.
    fn full(self) -> u32 {
        u32::MAX >> (32 - self.slab_chunks() as u32)
    }
}

// A run of records in a row that a cursor reads: a chunk of a chunked page, the records of a whole page, or the one empty record. The run
// loop finds a record at the address of the first plus a shift of pc's offset, with one test that the pc is aligned and inside, or walks
// the records that remain behind that one.
#[derive(Clone, Copy)]
pub struct Chunk<'a, I: Record = Insn> {
    recs: *const Rec<I>, // (!nmask >> I::POSITION_SHIFT) + 1 records, kept for 'a
    nmask: u64,          // Geo::nmask of the page, or all ones: only the offset 0 is inside
    _p: PhantomData<&'a Rec<I>>,
}
impl<'a, I: Record> Chunk<'a, I> {
    // What a cursor without a chunk reads: every pc finds an empty record.
    pub const NONE: Chunk<'static, I> = Chunk { recs: I::EMPTY_REC, nmask: u64::MAX, _p: PhantomData };
    // The record of the pc that is `off` bytes behind the first word of the chunk; the empty record for a pc that is not aligned or
    // not in the chunk.
    #[inline(always)]
    pub fn at(self, off: u64) -> &'a Rec<I> {
        if off & self.nmask == 0 {
            // The mask admits only aligned offsets below the byte length of the chunk.
            unsafe { &*self.recs.add((off >> I::POSITION_SHIFT) as usize) }
        } else {
            I::EMPTY_REC
        }
    }
    #[inline(always)]
    pub(crate) fn remaining(self, off: u64) -> &'a [Rec<I>] {
        if off & self.nmask != 0 {
            return &[];
        }
        let start = (off >> I::POSITION_SHIFT) as usize;
        let len = (!self.nmask >> I::POSITION_SHIFT) as usize + 1;
        // The mask admits only aligned offsets below the byte length of the chunk, so start < len, and the chunk keeps its len records for 'a.
        unsafe { core::slice::from_raw_parts(self.recs.add(start), len - start) }
    }
    // The address of the first word of the chunk, when pc is the address of one of its words.
    #[inline(always)]
    pub fn base(self, pc: u64) -> u64 {
        pc & self.nmask & (u64::MAX << I::POSITION_SHIFT)
    }
    // The record of the word k of the page. The index is masked to the chunk, so that it needs no check.
    #[inline(always)]
    fn rec(self, k: usize) -> &'a Rec<I> {
        unsafe { &*self.recs.add(k & (!self.nmask >> I::POSITION_SHIFT) as usize) }
    }
}

// A decoded page of an engine that is kept for 'a (the head of this file): a handle, not a reference, because what lies behind the
// header depends on the form and the header is written when the page is retired.
#[derive(Clone, Copy)]
pub struct PageHead<'a>(NonNull<PageBox>, PhantomData<&'a PageBox>);
impl<'a> PageHead<'a> {
    #[inline(always)]
    fn geo(self) -> Geo {
        unsafe { (&raw const (*self.0.as_ptr()).geo).read() }
    }
    // Only records with the page's position shift may be read from its body.
    #[inline(always)]
    pub(crate) fn view<I: Record>(self) -> Option<Page<'a, I>> {
        if self.geo().accepts::<I>() {
            Some(Page { head: self, _records: PhantomData })
        } else {
            None
        }
    }
    // The slot of the page's compiled code, its hotness counter and the words the run loop asked to enter at (jit/mod.rs).
    // With shared memory, the slot is that of the worker w (jit/mod.rs, Worker).
    #[cfg(feature = "aot")]
    #[inline(always)]
    pub fn jit(self, w: crate::jit::Worker) -> (&'a AtomicU32, &'a AtomicU32, &'a [AtomicU32; PAGE_WORDS / 32]) {
        unsafe { (w.of(&(*self.0.as_ptr()).jit), &(*self.0.as_ptr()).heat, &(*self.0.as_ptr()).want) }
    }
    #[cfg(feature = "aot")]
    #[inline(always)]
    pub fn jit_bytes(self, w: crate::jit::Worker) -> &'a AtomicU32 {
        unsafe { w.of(&(*self.0.as_ptr()).jit_bytes) }
    }
    #[cfg(feature = "aot")]
    pub fn forget_jit_charge(self, w: crate::jit::Worker) -> u32 {
        #[cfg(feature = "jit")]
        {
            self.group_threshold(w).store(0, Relaxed);
            self.rebuild(w).store(0, Relaxed);
            self.rejected(w).store(0, Relaxed);
        }
        self.jit_bytes(w).swap(0, Relaxed)
    }
    #[cfg(feature = "jit")]
    pub fn rebuild(self, w: crate::jit::Worker) -> &'a AtomicU32 {
        unsafe { w.of(&(*self.0.as_ptr()).rebuild) }
    }
    #[cfg(feature = "jit")]
    pub fn rejected(self, w: crate::jit::Worker) -> &'a AtomicU64 {
        unsafe { w.of(&(*self.0.as_ptr()).rejected) }
    }
    #[cfg(feature = "jit")]
    pub fn group_threshold(self, w: crate::jit::Worker) -> &'a core::sync::atomic::AtomicU8 {
        unsafe { w.of(&(*self.0.as_ptr()).group_threshold) }
    }
    #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
    pub fn clear_operands(self) {
        // A quiet sweep has stopped every CPU that could use the previous binding.
        unsafe {
            let empty = crate::jit::EMPTY_OPERANDS.as_ptr().cast_mut();
            let p = (*self.0.as_ptr()).operands.swap(empty, Relaxed);
            if p != empty {
                free(p.cast());
            }
        }
    }
    #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
    pub fn bind_operands(self) -> usize {
        unsafe {
            let cell = &(*self.0.as_ptr()).operands;
            let p = cell.load(Relaxed);
            if p != crate::jit::EMPTY_OPERANDS.as_ptr().cast_mut() {
                return p as usize;
            }
            let p: *mut crate::jit::OperandSpan = calloc(64, core::mem::size_of::<crate::jit::OperandSpan>()).cast();
            if !p.is_null() {
                cell.store(p, Relaxed);
            }
            p as usize
        }
    }
    #[cfg(feature = "aot")]
    pub fn jit_looked(self) -> &'a AtomicU64 {
        unsafe { &(*self.0.as_ptr()).looked }
    }
    // jit/: with shared memory, the page's number among the decoded pages the engine made, by which a cpu counts its entries into the page
    // (jit/heat.rs); a new one when the engine forgets its compiled code (control.rs, sweep). Written under mu.
    #[cfg(all(feature = "jit", armuser_shared_memory))]
    pub fn jit_serial(self) -> &'a AtomicU32 {
        unsafe { &(*self.0.as_ptr()).serial }
    }
    #[cfg(feature = "aot")]
    pub fn addr(self) -> usize {
        self.0.as_ptr() as usize
    }
    #[cfg(feature = "aot")]
    pub(crate) fn map_page(self) -> Option<u64> {
        unsafe { (*self.0.as_ptr()).mpage.load(Relaxed).checked_sub(1) }
    }
    #[cfg(feature = "aot")]
    pub(crate) fn set_map_page(self, page: u64) {
        unsafe { (*self.0.as_ptr()).mpage.store(page + 1, Relaxed) }
    }
}

#[derive(Clone, Copy)]
pub struct Page<'a, I: Record> {
    pub(crate) head: PageHead<'a>,
    _records: PhantomData<&'a Rec<I>>,
}
impl<'a, I: Record> Page<'a, I> {
    // What lies behind the header: the records of a whole page, the table of a chunked one.
    #[inline(always)]
    fn body(self) -> *mut u8 {
        unsafe { (self.head.0.as_ptr() as *mut u8).add(core::mem::size_of::<PageBox>()) }
    }
    // The entry of the table of a chunked page for the word k. The index is masked to the page, so that it needs no check.
    #[inline(always)]
    fn entry(self, g: Geo, k: usize) -> &'a AtomicPtr<Rec<I>> {
        unsafe { &*(self.body() as *const AtomicPtr<Rec<I>>).add((k & (g.positions() - 1)) >> g.shift()) }
    }
    // The chunk that holds the word k of the page: of a whole page its records, of a chunked page the chunk if a word of it was decoded.
    #[inline(always)]
    pub fn chunk(self, k: usize) -> Option<Chunk<'a, I>> {
        self.chunk_as(self.head.geo(), k)
    }
    // The same for a caller that knows the form g of the page.
    #[inline(always)]
    fn chunk_as(self, g: Geo, k: usize) -> Option<Chunk<'a, I>> {
        if !g.accepts::<I>() {
            return None;
        }
        if g.whole() {
            // The mask of a whole page is a constant here: nothing a reader of the records waits for depends on g.
            return Some(Chunk { recs: self.body() as *const Rec<I>, nmask: Geo::DEFAULT.nmask::<I>(), _p: PhantomData });
        }
        // A chunk in the table is freed with the page (free_page), which is kept for 'a.
        let c = self.entry(g, k).load(Acquire);
        if c.is_null() {
            return None;
        }
        Some(Chunk { recs: c, nmask: g.nmask::<I>(), _p: PhantomData })
    }
    // jit/: the page at the address that addr gave, which the caller holds as it held that page (jit/: the page of the running
    // compiled code, or one of the table of vmem.rs, JitCode).
    #[cfg(feature = "aot")]
    pub(crate) fn at_addr(p: usize) -> Option<Page<'a, I>> {
        NonNull::new(p as *mut PageBox).map(|p| PageHead(p, PhantomData)).and_then(PageHead::view)
    }
    // The record of the word k of the page as it is now: empty also where the page has no chunk.
    #[inline(always)]
    pub fn load(self, k: usize) -> Seen<'a, I> {
        match self.chunk(k) {
            Some(c) => c.rec(k).load(),
            None => I::EMPTY_REC.load(),
        }
    }
}

// Where chunks come from. The engine takes the memory of chunks from the allocator in slabs of 1024 records, not chunk by
// chunk: a general allocator keeps its own words beside every block it frees, so that a thousand small blocks freed leave a thousand
// pages that are not zero, where an embedder that drops the decoded code before a snapshot (linux.h, armu_linux_drop_code_cache) wants pages
// it can leave out. A slab goes back to the allocator when its last chunk does, and a chunk that goes back to its slab is zero again:
// what is held and not in use is zero. The slabs that have a free chunk are on the list Shared::slabs; a full one is found again
// through the trailers of its chunks. All of it under mu, or with the engine to oneself (engine_free).
// Behind the header lie Geo::slab_chunks chunks, Geo::stride bytes apart: the records of a chunk, then its trailer, a pointer to the slab.
#[repr(C, align(8))]
struct Slab {
    next: *mut Slab, // Shared::slabs, while a chunk of the slab is free
    prev: *mut Slab,
    used: u32, // bit k: the chunk k is a chunk of a page
}

// The slab bookkeeping without the memory: which chunk a slab hands out next, and where a chunk lies. The Kani harnesses check these.
// The chunk a slab with the bits `used` hands out, and its bits after: None if it has no free chunk.
fn slab_pick(g: Geo, used: u32) -> Option<(usize, u32)> {
    let k = (!used).trailing_zeros() as usize;
    if k >= g.slab_chunks() {
        return None;
    }
    Some((k, used | 1 << k))
}
// The bytes from the start of a slab to its chunk k.
fn slab_at(g: Geo, k: usize) -> usize {
    core::mem::size_of::<Slab>() + k * g.stride()
}
// The chunk that lies `at` bytes behind the start of its slab.
fn slab_index(g: Geo, at: usize) -> usize {
    (at.wrapping_sub(core::mem::size_of::<Slab>()) / g.stride()) & g.slab_chunks().wrapping_sub(1)
}

// A chunk that no page has, every record empty, from the first slab of the list or from a new one, and the bytes that took from the
// allocator. None without memory.
unsafe fn slab_take(list: *mut *mut Slab, g: Geo) -> Option<(*mut Rec, usize)> {
    let mut s = *list;
    let mut bytes = 0;
    if s.is_null() {
        // Zero: no chunk in use, every record of every chunk empty, alone on the list.
        s = armu_code_calloc(1, g.slab_bytes()) as *mut Slab;
        if s.is_null() {
            return None;
        }
        bytes = g.slab_bytes();
        *list = s;
    }
    // A slab on the list has a free chunk.
    let (k, used) = slab_pick(g, (*s).used)?;
    (*s).used = used;
    if used == g.full() {
        // Full: the head leaves the list.
        *list = (*s).next;
        if !(*s).next.is_null() {
            (*(*s).next).prev = null_mut();
        }
        (*s).next = null_mut();
    }
    let c = (s as *mut u8).add(slab_at(g, k)) as *mut Rec;
    (c.add(g.words()) as *mut *mut Slab).write(s);
    Some((c, bytes))
}

// c, a chunk of slab_take with the same g that nothing can reach any more, goes back to its slab with its records empty again, and the
// slab to the allocator if that was its last chunk in use. The bytes given back to the allocator.
unsafe fn slab_give(list: *mut *mut Slab, g: Geo, c: *mut Rec) -> usize {
    let s = (c.add(g.words()) as *mut *mut Slab).read();
    (c as *mut u8).write_bytes(0, g.words() * REC);
    let k = slab_index(g, (c as usize).wrapping_sub(s as usize));
    let full = (*s).used == g.full();
    (*s).used &= !(1u32 << k);
    if (*s).used == 0 {
        // A slab that was not full is on the list.
        if !full {
            if (*s).prev.is_null() {
                *list = (*s).next;
            } else {
                (*(*s).prev).next = (*s).next;
            }
            if !(*s).next.is_null() {
                (*(*s).next).prev = (*s).prev;
            }
        }
        armu_code_free(s as *mut c_void);
        return g.slab_bytes();
    }
    if full {
        (*s).prev = null_mut();
        (*s).next = *list;
        if !(*list).is_null() {
            (*(*list)).prev = s;
        }
        *list = s;
    }
    0
}

// Reclaiming decoded pages and slot tables, by quiescent states (Hart, McKenney, Demke Brown and Walpole, Performance of memory reclamation for lockless synchronization, JPDC 67(12), 2007). A page that leaves the code table or its slot is retired under mu (Pages::retire, Pages::clear),
// and so is the slot table that a grown direct region replaces (Pages::regrow): it joins the tail of Shared::retired with the next epoch as
// its stamp, and every cpu gets ATTN_CODE. A cpu reaches a decoded page and its chunks only through the cursor of run_loop, and a slot table only through
// a layout it loaded. At a check point that took ATTN_CODE the cpu gives up the cursor and the layout and, under mu, stores the epoch in
// `passed` (MuGuard::pass): the table and the slots hold none of the pages retired so far, and the layout it loads next names none of the
// slot tables, so it cannot reach them again. MuGuard::collect frees, oldest first, everything retired whose stamp each cpu has passed or
// that does not run (no layout, and its next run finds only what the current layout and the table hold: the slot is cleared
// and the layout stored, and `running` is claimed, with SeqCst, so one of the two sees the other; the page its last run ended in
// is its cursor's again only if no retirement was announced to it since, Pin::new). collect runs where something can
// become free: after a retirement by a thread outside a run, after a pass, and when a run ends with something retired. A cpu that retires
// inside an instruction has not passed, so no page is freed under a cursor. A run that retires nothing and finds nothing retired takes
// no lock for any of this: its end reads `nretired`.
// What must die with a retired block is behind its header, and free_retired is the one place where it dies: the chunks of a page with it.
// Model: proofs/core/CoreMap.tla (PageLive, SlotsLive, PagesFreed; skip_self, no_end_collect and late_pass are what goes wrong otherwise).
//
// Nothing here walks a slot table: a table has a slot per 4 KiB of the direct region, which an embedder may make as large as its address
// space, and the allocator hands the table out untouched. The decoded pages that slots hold are on the list Shared::live, each with the
// index of its slot, for what would otherwise look at every slot: an invalidation of a wide range, a region that grows, the end of the engine.

// What waits on Shared::retired: the header of a decoded page and of a slot table.
#[repr(C, align(8))]
struct Retired {
    next: *mut Retired,
    page: bool, // the header of a PageBox: free_page frees it
    stamp: u64, // the epoch of its retirement
}

// A decoded page and what belongs to it. The code table or a slot holds it, or it is retired. Behind it lie the records of the page
// or the table of its chunks (Page::body).
#[repr(C, align(8))]
struct PageBox {
    link: Retired,
    next: *mut PageBox, // Shared::live, while a slot holds the page
    prev: *mut PageBox,
    at: usize, // the index of that slot
    geo: Geo,  // the form of the engine, written before the page is sealed and never again
    // jit/: the table index of the page's compiled code, 0 none, u32::MAX refused; dies with the page. With shared memory one for each worker,
    // whose function table it indexes (jit/mod.rs, Worker).
    #[cfg(feature = "aot")]
    jit: crate::jit::PerWorker<AtomicU32>,
    #[cfg(feature = "aot")]
    heat: AtomicU32,
    #[cfg(feature = "aot")]
    want: [AtomicU32; PAGE_WORDS / 32], // jit/: a bit for each word the run loop asked to enter at
    #[cfg(feature = "aot")]
    mpage: AtomicU64,
    #[cfg(feature = "aot")]
    jit_bytes: crate::jit::PerWorker<AtomicU32>, // PageHead::jit_bytes
    #[cfg(feature = "aot")]
    looked: AtomicU64, // PageHead::jit_looked: a bit for each of up to 64 workers
    #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
    operands: AtomicPtr<crate::jit::OperandSpan>,
    #[cfg(all(feature = "jit", armuser_shared_memory))]
    serial: AtomicU32, // PageHead::jit_serial
    #[cfg(feature = "jit")]
    group_threshold: crate::jit::PerWorker<core::sync::atomic::AtomicU8>,
    #[cfg(feature = "jit")]
    rebuild: crate::jit::PerWorker<AtomicU32>,
    #[cfg(feature = "jit")]
    rejected: crate::jit::PerWorker<AtomicU64>,
}
#[cfg(all(feature = "jit", not(armuser_shared_memory)))]
pub(crate) const OPERAND_OFF: u32 = core::mem::offset_of!(PageBox, operands) as u32;
#[cfg(all(feature = "jit", armuser_shared_memory))]
pub(crate) const OPERAND_OFF: u32 = 0;
// jit/: where compiled code reads the table index of a page's compiled code, from the page a slot holds (jit/emit.rs, E::link).
#[cfg(feature = "aot")]
pub(crate) const JIT_OFF: u32 = core::mem::offset_of!(PageBox, jit) as u32;
#[cfg(feature = "aot")]
pub(crate) const WANT_OFF: u32 = core::mem::offset_of!(PageBox, want) as u32;
const _: () = assert!(
    core::mem::align_of::<PageBox>() >= core::mem::align_of::<Rec>() && core::mem::align_of::<PageBox>() >= core::mem::align_of::<AtomicPtr<Rec>>()
);
const _: () =
    assert!(core::mem::align_of::<Slab>() >= core::mem::align_of::<Rec>() && core::mem::size_of::<*mut Slab>() <= core::mem::size_of::<u64>());
// ALLOCATED: what is placed at the start of a block of calloc needs no more than the 8 bytes calloc aligns to. (A cpu, which wants a
// cache line, aligns itself inside a larger block: cpu_new.)
const _: () = {
    use core::mem::align_of;
    assert!(
        align_of::<Slab>() <= 8
            && align_of::<Retired>() <= 8
            && align_of::<PageBox>() <= 8
            && align_of::<Node>() <= 8
            && align_of::<Alloc>() <= 8
            && align_of::<RawEngine>() <= 8
    );
};

// p is the header of a block of this file that nothing can reach any more; slabs is Shared::slabs of its engine. The bytes of
// decoded code that went back to the allocator with it.
unsafe fn free_retired(
    p: *mut Retired,
    slabs: *mut *mut Slab,
    #[cfg(feature = "aot")] eng: &RawEngine,
    #[cfg(feature = "aot")] filter: &mut Block<u32>,
    #[cfg(feature = "aot")] charges: &mut Charges,
) -> usize {
    if (*p).page {
        return free_page(
            p as *mut PageBox,
            slabs,
            #[cfg(feature = "aot")]
            eng,
            #[cfg(feature = "aot")]
            filter,
            #[cfg(feature = "aot")]
            charges,
        );
    }
    free(p as *mut c_void);
    0
}
// p is a decoded page that nothing can reach any more: its chunks go back to their slabs. The bytes that went back to the allocator
// (Pages::new_page and Pages::chunk count what came from it).
// With the compiler, the page's compiled code goes with it (jit/mod.rs, freed).
unsafe fn free_page(
    p: *mut PageBox,
    slabs: *mut *mut Slab,
    #[cfg(feature = "aot")] eng: &RawEngine,
    #[cfg(feature = "aot")] filter: &mut Block<u32>,
    #[cfg(feature = "aot")] charges: &mut Charges,
) -> usize {
    #[cfg(armuser_jit_trace)]
    trace::put(trace::FREE_PAGE, &[trace::id(p)]);
    let g = (*p).geo;
    let mut bytes = g.page_bytes();
    if !g.whole() {
        let table = (p as *mut u8).add(core::mem::size_of::<PageBox>()) as *const AtomicPtr<Rec>;
        for k in 0..g.entries() {
            let c = (*table.add(k)).load(Relaxed);
            if !c.is_null() {
                bytes += slab_give(slabs, g, c);
            }
        }
    }
    #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
    crate::jit::freed(eng, filter, charges, (*p).jit.load(Relaxed), (*p).mpage.load(Relaxed), (*p).jit_bytes.load(Relaxed));
    #[cfg(all(feature = "aot", armuser_shared_memory))]
    crate::jit::freed(eng, filter, charges, &(*p).jit, (*p).mpage.load(Relaxed), &(*p).jit_bytes);
    #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
    {
        let bank = (*p).operands.load(Relaxed);
        if bank != crate::jit::EMPTY_OPERANDS.as_ptr().cast_mut() {
            free(bank.cast());
        }
    }
    armu_code_free(p as *mut c_void);
    bytes
}

// A decoded page of an engine, or none. RawEngine::page of the engine it came from turns it into the page. The code table or the slot that holds
// it owns the page; what takes it out hands it to Pages::retire, once.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PageRef(*mut PageBox);
impl PageRef {
    pub const NONE: PageRef = PageRef(null_mut());
    pub fn is_none(self) -> bool {
        self.0.is_null()
    }
}

// A new decoded page without a decoded word, that nothing holds yet. seal hands it to the table or the slot that will hold it. Dropped
// unsealed, it is freed.
pub struct PageBuf<'g>(*mut PageBox, &'g AtomicUsize);
impl PageBuf<'_> {
    pub fn seal(self) -> PageRef {
        let p = self.0;
        core::mem::forget(self);
        PageRef(p)
    }
}
impl Drop for PageBuf<'_> {
    fn drop(&mut self) {
        // It was never sealed: it has no chunk of a slab.
        let bytes = unsafe { (*self.0).geo.page_bytes() };
        unsafe { armu_code_free(self.0 as *mut c_void) };
        self.1.fetch_sub(bytes, Relaxed);
    }
}

// The decoded page of one 4 KiB page of the direct region: none until the first fetch, none again after an invalidation. A cpu reads it
// without the lock, with SeqCst as the stores that clear it (the note on reclaiming above). A slot holds a page only while the current
// layout makes its page executable: page_install fills it under mu after that test, and the change that takes the right away clears it
// in the hold of mu that publishes the layout (memory.rs, region_set_exec), so a cpu that finds a page in a slot needs no test of its own.
#[repr(transparent)]
pub struct Slot(AtomicPtr<PageBox>);
impl Slot {
    #[inline(always)]
    pub(crate) fn get(&self) -> PageRef {
        PageRef(self.0.load(SeqCst))
    }
    // An empty slot gets its page. Under mu.
    fn set(&self, p: *mut PageBox) {
        self.0.store(p, SeqCst)
    }
    // The page leaves the slot. Under mu.
    fn take(&self) -> *mut PageBox {
        self.0.swap(null_mut(), SeqCst)
    }
}

// The slot table of a direct region of n pages: p points behind the Retired header of its block.
#[derive(Clone, Copy)]
pub struct SlotsRef {
    p: *const Slot,
    n: usize,
}

// ---- layouts ----

// An immutable snapshot of the address space. Every change builds a new one (NewLayout) and publishes it (MuGuard::install).
pub struct Layout {
    pub(crate) direct_view: View,
    pub(crate) frame_view: FrameView,
    gen: u64,     // publication number, rises by one per layout
    pub dlo: u64, // direct region [dlo, dlo + dsize); dsize = 0 when none
    pub dsize: u64,
    pub(crate) dhost: Span,     // dsize bytes; empty when the region is a frame region
    pub(crate) dframes: Frames, // the frame table of a frame region (armu_mem_map_frames): a pointer for each of its dsize / 4096 pages; none for a direct region
    pub dprot: u32,             // 0 when none: the access check fails on the prot test before the range test matters
    pub hlo: u64,               // hostcall region (HOSTCALL)
    pub hsize: u64,
    slots: SlotsRef,    // one decoded page per 4 KiB of the direct region
    ext: Block<Extent>, // the page map: the first `next` are sorted by lo and do not overlap
    next: u32,
    breakpoints: Block<u64>, // sorted, no duplicates
    exec: Block<u64>,        // the executable ranges of a direct region without X: see Layout::exec
}
impl Layout {
    pub fn gen(&self) -> u64 {
        self.gen
    }
    #[inline(always)]
    pub fn extents(&self) -> &[Extent] {
        self.ext.get(..self.next as usize).unwrap_or(&[])
    }
    #[inline(always)]
    pub fn breakpoints(&self) -> &[u64] {
        &self.breakpoints
    }
    // The ends of the executable ranges of a direct region made without X (armu_mem_region_set_exec): guest addresses, rising, an even number of
    // them; a range begins at each even index and ends before the address at the next one. So an address is executable when an odd number
    // of them is at or below it, and the union and the difference of ranges are one pass (memory.rs, exec_edit).
    pub fn exec(&self) -> &[u64] {
        &self.exec
    }
    #[inline(always)]
    pub fn slots(&self) -> &[Slot] {
        if self.slots.n == 0 {
            &[]
        } else {
            unsafe { core::slice::from_raw_parts(self.slots.p, self.slots.n) }
        }
    }
}

// A layout and the one it replaced. Readers hold &Layout only, so the link can change under them.
struct Node {
    prev: *mut Node, // owned by the engine's change lock
    l: Layout,
}

// A layout under construction: its one owner fills it. Dropped unpublished, it is freed.
pub struct NewLayout(*mut Node);
impl NewLayout {
    // Room for cap extents (none in use yet) and nbreakpoints breakpoints (zero), the rest copied from base.
    pub(crate) fn like(base: &Layout, cap: u32, nbreakpoints: usize) -> Option<NewLayout> {
        let ext = Block::zeroed(cap as usize)?;
        let breakpoints = Block::zeroed(nbreakpoints)?;
        let mut exec = Block::zeroed(base.exec.len())?;
        for (to, from) in exec.iter_mut().zip(base.exec.iter()) {
            *to = *from;
        }
        let l = Layout {
            direct_view: View::NONE,
            frame_view: FrameView::NONE,
            gen: 0,
            dlo: base.dlo,
            dsize: base.dsize,
            dhost: base.dhost,
            dframes: base.dframes,
            dprot: base.dprot,
            hlo: base.hlo,
            hsize: base.hsize,
            slots: base.slots,
            ext,
            next: 0,
            breakpoints,
            exec,
        };
        NewLayout::boxed(l)
    }
    // No region, no extent, no breakpoint.
    pub(crate) fn empty() -> Option<NewLayout> {
        NewLayout::boxed(Layout {
            direct_view: View::NONE,
            frame_view: FrameView::NONE,
            gen: 0,
            dlo: 0,
            dsize: 0,
            dhost: Span::NONE,
            dframes: Frames::NONE,
            dprot: 0,
            hlo: 0,
            hsize: 0,
            slots: SlotsRef { p: core::ptr::null(), n: 0 },
            ext: Block::empty(),
            next: 0,
            breakpoints: Block::empty(),
            exec: Block::empty(),
        })
    }
    fn boxed(l: Layout) -> Option<NewLayout> {
        let n = alloc_one::<Node>();
        if n.is_null() {
            return None; // l is dropped: its blocks are freed
        }
        unsafe { n.write(Node { prev: null_mut(), l }) };
        Some(NewLayout(n))
    }
    // Every extent there is room for; set_count says how many of them count.
    pub fn room(&mut self) -> &mut [Extent] {
        &mut self.ext
    }
    pub fn set_count(&mut self, n: u32) {
        self.next = if n as usize <= self.ext.len() { n } else { self.ext.len() as u32 };
    }
    pub fn breakpoints_mut(&mut self) -> &mut [u64] {
        &mut self.breakpoints
    }
    // Keep the first n breakpoints.
    pub fn set_breakpoints(&mut self, n: usize) {
        if n < self.breakpoints.len() {
            self.breakpoints.shorten(n);
        }
    }
    // Room for n ends of executable ranges, all zero, in place of those of the base; set_exec says how many of them count.
    pub fn exec_room(&mut self, n: usize) -> Option<&mut [u64]> {
        self.exec = Block::zeroed(n)?;
        Some(&mut self.exec)
    }
    // Keep the first n of them.
    pub fn set_exec(&mut self, n: usize) {
        if n < self.exec.len() {
            self.exec.shorten(n);
        }
    }
    pub fn set_slots(&mut self, s: SlotsRef) {
        self.slots = s;
    }
    // The region of the layout is a frame region with this table.
    pub(crate) fn set_frames(&mut self, f: Frames) {
        self.dframes = f;
    }
}
impl Deref for NewLayout {
    type Target = Layout;
    fn deref(&self) -> &Layout {
        unsafe { &(*self.0).l }
    }
}
impl DerefMut for NewLayout {
    fn deref_mut(&mut self) -> &mut Layout {
        unsafe { &mut (*self.0).l }
    }
}
impl Drop for NewLayout {
    fn drop(&mut self) {
        unsafe { free_node(self.0) }
    }
}
// Memory for one T, not initialized, or null.
#[cfg(not(kani))]
fn alloc_one<T>() -> *mut T {
    unsafe { calloc(1, core::mem::size_of::<T>()) as *mut T }
}
// For the Kani verifier: a typed object (see Block).
#[cfg(kani)]
fn alloc_one<T>() -> *mut T {
    extern crate std;
    std::boxed::Box::leak(std::boxed::Box::<core::mem::MaybeUninit<T>>::new(core::mem::MaybeUninit::uninit())).as_mut_ptr()
}
unsafe fn free_node(n: *mut Node) {
    core::ptr::drop_in_place(n);
    #[cfg(not(kani))]
    free(n as *mut c_void);
}

// ---- host memory the engine allocated for a page map (armu_mem_map with host NULL) ----

struct Alloc {
    next: *mut Alloc,
    p: *mut u8,
    refs: u32,  // scratch of the sweep: an extent of a layout that stays names it
    keep: bool, // not an extent's: stays until the engine is freed
}

// The extent's memory is the engine's (the token of its allocation) or the caller's.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Owner(*mut Alloc);
impl Owner {
    pub const CALLER: Owner = Owner(null_mut());
}

// Zeroed host memory that no layout names yet. Dropped unpublished, it is freed; MuGuard::install hands it to the engine.
pub struct HostAlloc {
    a: *mut Alloc,
    p: *mut u8,
    size: u64,
}
impl HostAlloc {
    pub(crate) fn zeroed(size: u64) -> Option<HostAlloc> {
        let n = usize::try_from(size).ok()?;
        unsafe {
            let a = calloc(1, core::mem::size_of::<Alloc>()) as *mut Alloc;
            let p = calloc(1, n) as *mut u8;
            if a.is_null() || p.is_null() {
                free(a as *mut c_void);
                free(p as *mut c_void);
                return None;
            }
            a.write(Alloc { next: null_mut(), p, refs: 0, keep: false });
            Some(HostAlloc { a, p, size })
        }
    }
    // For the layout that is published together with this allocation (MuGuard::install), and for nothing that outlives it.
    pub(crate) fn span(&self) -> Span {
        unsafe { Span::from_raw(self.p, self.size) }
    }
    pub fn owner(&self) -> Owner {
        Owner(self.a)
    }
    // The memory is not an extent's (a direct region): the engine keeps it until it is freed.
    pub fn kept(self) -> HostAlloc {
        unsafe { (*self.a).keep = true };
        self
    }
}
impl Drop for HostAlloc {
    fn drop(&mut self) {
        unsafe {
            free((*self.a).p as *mut c_void);
            free(self.a as *mut c_void);
        }
    }
}

// ---- the engine ----

// The table of the decoded pages of the page map, sorted by page number. memory.rs searches and edits it under mu.
pub struct Table {
    pub code: Block<CodeEntry>,
    pub ncode: u32,
    // With the compiler: the decoded pages of the table counted by page number (jit/mod.rs, FILTER_SIZE), for the stores of compiled code;
    // empty until the engine first enters compiled code.
    #[cfg(feature = "aot")]
    pub filter: Block<u32>,
    #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
    pub(crate) spans: Block<crate::jit::BoundSpan>,
    #[cfg(feature = "aot")]
    pub(crate) charges: Charges,
}

// What mu guards.
pub struct Shared {
    cur: *mut Node, // the published layout; replaced under op and mu, so op alone may read it
    gen: u64,
    cpus: *mut RawCpu,
    live: *mut PageBox, // the decoded pages that the slots of the current layout hold
    nlive: usize,       // how many
    allocs: *mut Alloc,
    table: Table,
    hook: Option<MemHook>,
    epoch: u64,            // the stamp of the page retired last
    retired: *mut Retired, // the retired pages and slot tables, oldest first
    retired_tail: *mut Retired,
    slabs: *mut Slab, // the slabs of chunks that have a free chunk
    #[cfg(feature = "aot")]
    installed: crate::jit::Installed, // the modules made ahead of time (jit.h, armu_aot_install)
}

#[cfg(feature = "aarch32")]
#[path = "engine/a32.rs"]
mod a32;
#[cfg(feature = "aarch32")]
pub use a32::{ArmEngine, GuestCpu};

/// The C object behind an [`Engine`] (`armu_engine`): the functions of [`crate::ffi`] take its address.
// armu_engine.
pub struct RawEngine {
    #[cfg(feature = "aarch32")]
    pub(crate) aarch32: bool,
    #[cfg(feature = "aarch32")]
    pub(crate) arm_features: u64,
    #[cfg(feature = "aarch32")]
    arm_rights: *const core::sync::atomic::AtomicU8,
    mu: Lock, // short: the published layout, the cpu list, the code table, owned, the hook
    op: Lock, // serializes changes of the address space; held across the wait for running cpus
    sh: UnsafeCell<Shared>,
    layout: AtomicPtr<Node>,
    pub(crate) nlive: AtomicU32, // Table::ncode, readable without mu: raised before a page is decoded, lowered after the cpus were told that pages went
    nretired: AtomicU32,         // the length of Shared::retired, readable without mu by a run that ends
    code_cache_bytes: AtomicUsize, // what the decoded pages take from the allocator, the retired ones too; written under mu
    // The addresses whose decoded code the guest's ic ivau drops whatever address it names, [lo, hi), empty when hi <= lo: where one physical
    // byte may be executed at several addresses, which only the layer that mapped them knows (armu_code_alias).
    pub(crate) alias_lo: AtomicU64,
    pub(crate) alias_hi: AtomicU64,
    geo: Geo,          // the form of the decoded pages, fixed at creation
    features: u64,     // the feature set of the engine (features.rs), fixed at creation
    features_off: u64, // the features the core reports and this engine leaves out: what its decoder refuses. 0 for the default set
    #[cfg(feature = "aot")]
    pub(crate) jit: crate::jit::EngineJit, // the settings and counters of compiled code (jit.h)
    #[cfg(all(feature = "aot", armuser_shared_memory))]
    next: AtomicPtr<RawEngine>, // the next of ENGINES, under its lock
}
// Everything behind the shared reference is atomic, or reached under one of the two locks.
unsafe impl Sync for RawEngine {}
unsafe impl Send for RawEngine {}

pub struct MuGuard<'e> {
    eng: &'e RawEngine,
    _g: Guard<'e>,
}
// The holder of op: the one thread that may change the address space.
pub struct Change<'e> {
    pub(crate) can_wait: bool,
    eng: &'e RawEngine,
    _g: Guard<'e>,
}

// For the core and the crates of this repository: no part of the API.
#[doc(hidden)]
impl RawEngine {
    #[inline(always)]
    pub fn features(&self) -> u64 {
        self.features
    }
    #[inline(always)]
    pub fn features_off(&self) -> u64 {
        self.features_off
    }
    pub fn lock(&self) -> MuGuard<'_> {
        MuGuard { _g: self.mu.lock(), eng: self }
    }
    pub(crate) fn change(&self) -> Option<Change<'_>> {
        #[cfg(feature = "aot")]
        let can_wait = !crate::jit::loading_here(self);
        #[cfg(not(feature = "aot"))]
        let can_wait = true;
        let guard = self.op.lock_for_change(can_wait)?;
        Some(Change { _g: guard, eng: self, can_wait })
    }
    // armu_code_cache_bytes.
    pub fn code_cache_bytes(&self) -> u64 {
        self.code_cache_bytes.load(Relaxed) as u64
    }
    // The decoded page of a token of this engine that the table or a slot held when the caller read it, under mu or as a running cpu. The page
    // is kept as the head of this file says, which is shorter than the borrow of the engine: a running cpu hands it to its cursor
    // (Cursor::enter) and goes on with what the cursor gives back, which Pin::checkpoint ends.
    #[inline(always)]
    pub(crate) fn page(&self, r: PageRef) -> Option<PageHead<'_>> {
        NonNull::new(r.0).map(|p| PageHead(p, PhantomData))
    }
    #[inline(always)]
    pub(crate) fn page_of<I: Record>(&self, r: PageRef) -> Option<Page<'_, I>> {
        // No reference to the box: its header is written when the page is retired.
        self.page(r).and_then(PageHead::view).filter(|pg| pg.head.geo() == self.geo)
    }
    #[cfg(feature = "jit")]
    pub(crate) fn jit_header(&self, p: usize) -> Option<PageHead<'_>> {
        self.page(PageRef(p as *mut PageBox)).filter(|pg| pg.geo() == self.geo)
    }
    // The form of the decoded pages of the engine.
    pub fn geo(&self) -> Geo {
        self.geo
    }

    // The two places where a run takes mu for the retired pages. Out of line: a run that has nothing to pass or to collect pays a test for each.
    #[cold]
    #[inline(never)]
    fn pass(&self, c: &CpuShared) {
        self.lock().pass(c);
    }
    #[cold]
    #[inline(never)]
    fn collect_retired(&self) {
        #[cfg(not(armuser_jit_trace))]
        self.lock().collect();
        #[cfg(armuser_jit_trace)]
        {
            let mut g = self.lock();
            trace::put(trace::END_COLLECT, &[trace::id(self)]);
            g.collect();
        }
    }
}

impl<'e> Change<'e> {
    pub fn engine(&self) -> &'e RawEngine {
        self.eng
    }
    // The current layout: only this holder replaces it, and only its sweep frees it.
    pub fn current(&self) -> &Layout {
        unsafe { &(*(*self.eng.sh.get()).cur).l }
    }
}

impl<'e> MuGuard<'e> {
    #[cfg(armuser_jit_trace)]
    pub(crate) fn trace_engine(&self) -> &'e RawEngine {
        self.eng
    }
    fn sh(&self) -> *mut Shared {
        self.eng.sh.get()
    }
    // Plain runtime modules live only in this engine. Its epoch has a stable
    // address and no concurrent writer in a single-threaded instance.
    #[cfg(any(all(feature = "jit", not(armuser_shared_memory)), all(test, not(loom), not(kani))))]
    pub(crate) fn code_epoch(&self) -> (usize, u64) {
        unsafe { ((&raw const (*self.sh()).epoch) as usize, (*self.sh()).epoch) }
    }
    // The current layout, the code table, and the maker and retirer of decoded pages and slot tables.
    pub(crate) fn parts(&mut self) -> (&Layout, &mut Table, Pages<'_>) {
        unsafe { (&(*(*self.sh()).cur).l, &mut (*self.sh()).table, Pages(self.sh(), self.eng)) }
    }
    // The cpu c, which holds no decoded page, has passed every page retired so far; then collect.
    fn pass(&mut self, c: &CpuShared) {
        #[cfg(armuser_jit_trace)]
        trace::put(trace::PASS, &[trace::id(self.eng), trace::id(&c.running)]);
        c.passed.store(unsafe { (*self.sh()).epoch }, Relaxed);
        self.collect();
    }
    // Free the retired pages and slot tables that no cpu can reach: those whose stamp every running cpu has passed.
    pub(crate) fn collect(&mut self) {
        unsafe {
            // The running flags are read in one hold of the trace lock, which their writes take too (Gate::enter, Drop for Running): the
            // event is the moment of the reads.
            #[cfg(armuser_jit_trace)]
            let t = trace::Hold::new();
            #[cfg(armuser_jit_trace)]
            t.put(trace::COLLECT, &[trace::id(self.eng)]);
            let sh = self.sh();
            let tail = (*sh).retired_tail;
            if tail.is_null() {
                return;
            }
            let newest = (*tail).stamp;
            let mut safe = u64::MAX; // the lowest epoch a running cpu has passed
            self.each_cpu(|c| {
                let p = c.passed.load(Relaxed);
                if p < newest && c.running() {
                    safe = safe.min(p);
                }
                true
            });
            #[cfg(armuser_jit_trace)]
            drop(t);
            let mut n = self.eng.nretired.load(Relaxed);
            let mut bytes = 0;
            while !(*sh).retired.is_null() && (*(*sh).retired).stamp <= safe {
                let p = (*sh).retired;
                (*sh).retired = (*p).next;
                bytes += free_retired(
                    p,
                    &raw mut (*sh).slabs,
                    #[cfg(feature = "aot")]
                    self.eng,
                    #[cfg(feature = "aot")]
                    &mut (*sh).table.filter,
                    #[cfg(feature = "aot")]
                    &mut (*sh).table.charges,
                );
                n = n.saturating_sub(1);
            }
            self.eng.code_cache_bytes.fetch_sub(bytes, Relaxed);
            if (*sh).retired.is_null() {
                (*sh).retired_tail = null_mut();
            }
            self.eng.nretired.store(n, SeqCst);
        }
    }
    pub fn current(&self) -> &Layout {
        unsafe { &(*(*self.sh()).cur).l }
    }
    // How many layouts the engine holds: the current one and those a sweep has yet to free (for the tests of this repository).
    pub fn layouts(&self) -> usize {
        let mut n = 0;
        let mut p = unsafe { (*self.sh()).cur };
        while !p.is_null() {
            n += 1;
            p = unsafe { (*p).prev };
        }
        n
    }
    pub fn table(&self) -> &Table {
        unsafe { &(*self.sh()).table }
    }
    pub fn hook(&self) -> Option<MemHook> {
        unsafe { (*self.sh()).hook }
    }
    pub(crate) fn set_hook(&mut self, w: Option<MemHook>) {
        unsafe { (*self.sh()).hook = w }
    }
    // f for every cpu of the engine, until it returns false. Whether it never did.
    pub fn each_cpu(&self, mut f: impl FnMut(&CpuShared) -> bool) -> bool {
        unsafe {
            let mut c = (*self.sh()).cpus;
            while !c.is_null() {
                if !f(&(*c).sh) {
                    return false;
                }
                c = (*c).next;
            }
        }
        true
    }
    // Make nl the current layout and return its generation. host is memory it names that the engine is to own.
    pub(crate) fn install(&mut self, _op: &Change<'e>, mut nl: NewLayout, host: Option<HostAlloc>) -> u64 {
        nl.direct_view = View::of(&nl);
        nl.frame_view = FrameView::of(&nl);
        unsafe {
            let sh = self.sh();
            let n = nl.0;
            core::mem::forget(nl);
            (*sh).gen += 1;
            (*n).l.gen = (*sh).gen;
            (*n).prev = (*sh).cur;
            (*sh).cur = n;
            if let Some(h) = host {
                (*h.a).next = (*sh).allocs;
                (*sh).allocs = h.a;
                core::mem::forget(h);
            }
            self.eng.layout.store(n, SeqCst);
            (*sh).gen
        }
    }
    // No running cpu holds a layout of a generation below `from` (memory.rs: quiesce, where from is the generation of the current
    // layout, or the scan of sweep_behind): free those layouts, all but the current one, and the page-map memory no extent of a
    // layout that stays names. The exclusive borrow of the change ends every &Layout it handed out.
    pub(crate) fn sweep(&mut self, _op: &mut Change<'e>, from: u64) {
        unsafe {
            let sh = self.sh();
            // The list runs from the current layout to older ones: the first node below `from` and everything behind it go.
            let mut last = (*sh).cur;
            while !(*last).prev.is_null() && (*(*last).prev).l.gen >= from {
                last = (*last).prev;
            }
            let mut p = (*last).prev;
            (*last).prev = null_mut();
            while !p.is_null() {
                let n = (*p).prev;
                free_node(p);
                p = n;
            }
            let mut a = (*sh).allocs;
            while !a.is_null() {
                (*a).refs = 0;
                a = (*a).next;
            }
            let mut kept = (*sh).cur;
            while !kept.is_null() {
                for x in (*kept).l.extents() {
                    if !x.own.0.is_null() {
                        (*x.own.0).refs = 1;
                    }
                }
                kept = (*kept).prev;
            }
            let mut pp: *mut *mut Alloc = &raw mut (*sh).allocs;
            while !(*pp).is_null() {
                let a = *pp;
                if (*a).refs != 0 || (*a).keep {
                    pp = &raw mut (*a).next;
                    continue;
                }
                *pp = (*a).next;
                free((*a).p as *mut c_void);
                free(a as *mut c_void);
            }
        }
    }
}

// A record of a page of the engine whose mu the maker holds (Pages::rec): what Pages::put may write.
#[derive(Clone, Copy)]
pub struct Open<'p, I: Record = Insn>(&'p Rec<I>);
impl<'p, I: Record> Open<'p, I> {
    #[inline(always)]
    pub fn load(self) -> Seen<'p, I> {
        self.0.load()
    }
}

// The decoded pages and the slot tables of the engine, under mu.
pub struct Pages<'g>(*mut Shared, &'g RawEngine);
impl<'g> Pages<'g> {
    // Allocate an unsealed page in this engine's geometry with empty records or null chunk pointers.
    // The caller must populate it only with the matching record type and seal it before publication.
    pub fn new_page(&self) -> Option<PageBuf<'g>> {
        let g = self.1.geo;
        let p = unsafe { armu_code_calloc(1, g.page_bytes()) } as *mut PageBox;
        if p.is_null() {
            return None;
        }
        unsafe {
            #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
            (*p).operands.store(crate::jit::EMPTY_OPERANDS.as_ptr().cast_mut(), Relaxed);

            (&raw mut (*p).link.page).write(true);
            (&raw mut (*p).geo).write(g);
            #[cfg(all(feature = "jit", armuser_shared_memory))]
            (&raw mut (*p).serial).write(AtomicU32::new(self.1.jit.page_serial()));
        }
        self.1.code_cache_bytes.fetch_add(g.page_bytes(), Relaxed);
        Some(PageBuf(p, &self.1.code_cache_bytes))
    }
    // The chunk of the word k of pg, a page that the code table or a slot of this engine holds in this hold of mu: the one the page has,
    // or a new one, every record empty, which enters the table of the page. None when the allocator has no memory.
    #[inline(always)]
    fn chunk<'p, I: Record>(&self, pg: Page<'p, I>, k: usize) -> Option<Chunk<'p, I>> {
        match self.1.geo.chunk(pg, k) {
            Some(c) => Some(c),
            None => self.new_chunk(pg, k),
        }
    }
    // Out of line: once for a chunk, where chunk runs once for a word.
    #[cold]
    #[inline(never)]
    fn new_chunk<'p, I: Record>(&self, pg: Page<'p, I>, k: usize) -> Option<Chunk<'p, I>> {
        // Only a chunked page lacks a chunk, and pg has the form of this engine: the slabs are of that form.
        const { Rec::<I>::LAYOUT };
        let g = pg.head.geo();
        if !g.accepts::<I>() || g.whole() || g != self.1.geo {
            return None;
        }
        let (c, bytes) = unsafe { slab_take(&raw mut (*self.0).slabs, g) }?;
        self.1.code_cache_bytes.fetch_add(bytes, Relaxed);
        // mu keeps other writers out, and the entry was empty: the page owns the chunk from here on (free_page).
        pg.entry(g, k).store(c.cast(), Release);
        pg.chunk(k)
    }
    // The record of the word k of pg, a page that the code table or a slot of this engine holds in this hold of mu, for the fill to
    // look at and to write: a chunked page that lacks the chunk of the word gets it here. None when the allocator has no memory for
    // the chunk.
    #[inline(always)]
    pub(crate) fn rec<'p, I: Record>(&self, pg: Page<'p, I>, k: usize) -> Option<Open<'p, I>> {
        Some(Open(self.chunk(pg, k)?.rec(k)))
    }
    // The record r, if it is empty, gets the instruction i. A record that has an instruction keeps it. The order of the stores is the
    // protocol of "Decoded pages" above.
    #[inline(always)]
    pub(crate) fn put<I: Record>(&self, r: Open<'_, I>, i: I) {
        i.publish(r);
    }
    // The page r left the code table in this hold of mu: it is freed when no cpu can reach it (collect). The caller raises ATTN_CODE for
    // every cpu before it releases mu.
    pub fn retire(&self, r: PageRef) {
        if !r.is_none() {
            #[cfg(armuser_jit_trace)]
            trace::put(trace::RETIRE, &[trace::id(self.1), trace::id(r.0)]);
            unsafe { self.push(r.0 as *mut Retired) }
        }
    }
    // r, the header of a block that nothing new can reach, joins the retired ones with the next epoch.
    unsafe fn push(&self, r: *mut Retired) {
        let sh = self.0;
        (*sh).epoch += 1;
        (*r).stamp = (*sh).epoch;
        (*r).next = null_mut();
        if (*sh).retired_tail.is_null() {
            (*sh).retired = r;
        } else {
            (*(*sh).retired_tail).next = r;
        }
        (*sh).retired_tail = r;
        self.1.nretired.fetch_add(1, SeqCst);
    }
    // p leaves Shared::live.
    unsafe fn unlink(&self, p: *mut PageBox) {
        let sh = self.0;
        if (*p).prev.is_null() {
            (*sh).live = (*p).next;
        } else {
            (*(*p).prev).next = (*p).next;
        }
        if !(*p).next.is_null() {
            (*(*p).next).prev = (*p).prev;
        }
        (*sh).nlive = (*sh).nlive.saturating_sub(1);
    }
    // The empty slot k of l, the current layout, gets the page r. Without such a slot the page is freed and the result is none.
    pub fn fill(&self, l: &Layout, k: usize, r: PageBuf<'g>) -> PageRef {
        let Some(slot) = l.slots().get(k) else { return PageRef::NONE };
        let p = r.seal().0;
        unsafe {
            let sh = self.0;
            (*p).at = k;
            (*p).prev = null_mut();
            (*p).next = (*sh).live;
            if !(*sh).live.is_null() {
                (*(*sh).live).prev = p;
            }
            (*sh).live = p;
            (*sh).nlive += 1;
        }
        slot.set(p);
        PageRef(p)
    }
    // The pages in the slots [from, to] of l, the current layout, leave them and are retired. Whether one did: the caller then raises
    // ATTN_CODE for every cpu before it releases mu. The work is bounded by the pages that slots hold, not by the range.
    pub fn clear(&self, l: &Layout, from: u64, to: u64) -> bool {
        let slots = l.slots();
        let mut went = false;
        unsafe {
            let sh = self.0;
            if to.saturating_sub(from) < (*sh).nlive as u64 {
                for k in from..=to {
                    let Some(slot) = usize::try_from(k).ok().and_then(|k| slots.get(k)) else { break };
                    let p = slot.take();
                    if !p.is_null() {
                        self.unlink(p);
                        self.push(p as *mut Retired);
                        went = true;
                    }
                }
                return went;
            }
            let mut p = (*sh).live;
            while !p.is_null() {
                let next = (*p).next;
                if (from..=to).contains(&((*p).at as u64)) {
                    if let Some(slot) = slots.get((*p).at) {
                        slot.take();
                    }
                    self.unlink(p);
                    self.push(p as *mut Retired);
                    went = true;
                }
                p = next;
            }
        }
        went
    }
    // A slot table of n empty slots, for a layout that regrow then fills.
    pub fn new_slots(&self, n: usize) -> Option<SlotsRef> {
        let bytes = n.checked_mul(core::mem::size_of::<Slot>())?.checked_add(core::mem::size_of::<Retired>())?;
        let r = unsafe { calloc(1, bytes) } as *mut Retired;
        if r.is_null() {
            return None;
        }
        Some(SlotsRef { p: unsafe { r.add(1) } as *const Slot, n })
    }
    // The direct region grows: new, which this hold of mu then installs, has a table of its own (new_slots, set_slots) that is no smaller
    // than the table of old, the current layout. The pages move to it, so that a page has one owner, and the table of old, which a cpu
    // may still read and which holds nothing now, is retired. The caller raises ATTN_CODE for every cpu before it releases mu.
    pub fn regrow(&self, old: &Layout, new: &NewLayout) {
        if old.slots.p == new.slots.p {
            return;
        }
        unsafe {
            let sh = self.0;
            let mut p = (*sh).live;
            while !p.is_null() {
                let next = (*p).next;
                if let Some(slot) = old.slots().get((*p).at) {
                    slot.take();
                }
                match new.slots().get((*p).at) {
                    Some(slot) => slot.set(p),
                    None => {
                        self.unlink(p);
                        self.push(p as *mut Retired);
                    }
                }
                p = next;
            }
            if !old.slots.p.is_null() {
                self.push((old.slots.p as *mut Retired).sub(1));
            }
        }
    }
}

// ---- compiled code ----

// With shared memory (jit/control.rs, quiet): mu, and every cpu of the engine held by its running flag (sync.rs, HELD), so that none runs until
// this goes: a run that starts meanwhile finds the cpu held and returns ARMU_ERR_BUSY (run.rs, enter), and the calls of cpu.h that hold a cpu wait
// until this goes (Gate::enter_call).
// cpu_new and cpu_free take mu, so the cpus held are the cpus of the engine throughout. A held cpu counts as running to a collection, which keeps
// what it would have freed: none runs under mu meanwhile but the holder's.
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) struct Held<'e>(MuGuard<'e>);
#[cfg(all(feature = "aot", armuser_shared_memory))]
impl<'e> MuGuard<'e> {
    // Every cpu held, or the guard back when one runs (then none is held).
    pub(crate) fn hold(self) -> Result<Held<'e>, MuGuard<'e>> {
        if sync::hold(|f| self.each_cpu(|c| f(&c.running))) {
            Ok(Held(self))
        } else {
            Err(self)
        }
    }
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
impl Drop for Held<'_> {
    fn drop(&mut self) {
        sync::unhold(|f| self.0.each_cpu(|c| f(&c.running)));
    }
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
impl<'e> Deref for Held<'e> {
    type Target = MuGuard<'e>;
    fn deref(&self) -> &MuGuard<'e> {
        &self.0
    }
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
impl<'e> DerefMut for Held<'e> {
    fn deref_mut(&mut self) -> &mut MuGuard<'e> {
        &mut self.0
    }
}

// For the compiler (jit/): the code table with its filter and the installed modules, and every decoded page, under mu.
#[cfg(feature = "aot")]
impl MuGuard<'_> {
    pub(crate) fn jit_parts(&mut self) -> (&mut Table, &mut crate::jit::Installed) {
        unsafe { (&mut (*self.sh()).table, &mut (*self.sh()).installed) }
    }
    // f for every decoded page of the engine: those the slots of the current layout hold, those of the code table, and the retired ones,
    // whose records no cpu reads any more but whose slot of compiled code the page still owns until it is freed.
    pub(crate) fn each_page(&mut self, mut f: impl FnMut(PageHead<'_>, &mut Charges)) {
        unsafe {
            let sh = self.sh();
            let mut p = (*sh).live;
            while let Some(pg) = NonNull::new(p) {
                f(PageHead(pg, PhantomData), &mut (*sh).table.charges);
                p = (*p).next;
            }
            for c in (*sh).table.code.iter().take((*sh).table.ncode as usize) {
                if let Some(pg) = NonNull::new(c.code.0) {
                    f(PageHead(pg, PhantomData), &mut (*sh).table.charges);
                }
            }
            let mut r = (*sh).retired;
            while !r.is_null() {
                if (*r).page {
                    if let Some(pg) = NonNull::new(r as *mut PageBox) {
                        f(PageHead(pg, PhantomData), &mut (*sh).table.charges);
                    }
                }
                r = (*r).next;
            }
        }
    }
}

// The slots of compiled code and the numbers of workers (slots.rs), and the atomics, the lock and the counters of compiled code (sync.rs).
#[cfg(any(feature = "aot", loom))]
mod slots;
#[cfg(any(feature = "aot", loom))]
pub(crate) mod sync;
#[cfg(armuser_jit_trace)]
pub(crate) mod trace;
#[cfg(feature = "aot")]
pub(crate) use slots::*;

#[cfg(any(feature = "jit", test))]
mod charges;
#[cfg(feature = "jit")]
pub(crate) use charges::{Charges, GROUP};
#[cfg(all(feature = "aot", not(feature = "jit")))]
pub(crate) struct Charges;

#[cfg(all(feature = "aot", not(feature = "jit")))]
impl Charges {
    pub(crate) const EMPTY: Self = Self;
    pub(crate) fn retire(&mut self, charge: u32) -> u64 {
        u64::from(charge)
    }
}

// The instance's slots, and the functions of jit/ on them.
#[cfg(feature = "aot")]
static SLOTS: Slots = Slots::new();

#[cfg(all(feature = "aot", not(armuser_shared_memory)))]
#[no_mangle]
pub extern "C" fn armu_private_jit_bound(count: u32) -> *const u32 {
    SLOTS.bound_ptr(count != 0)
}

#[cfg(all(feature = "aot", not(armuser_shared_memory)))]
pub(crate) fn slots_contain(first: u32, count: u32) -> bool {
    SLOTS.contains(first, count)
}

/// `armu_jit_slots`: the range of slots of the instance, once.
#[cfg(feature = "aot")]
pub(crate) fn slots_set(first: u32, count: u32) -> i32 {
    SLOTS.set(first, count)
}
#[cfg(feature = "aot")]
pub(crate) fn slots_ready() -> bool {
    SLOTS.ready()
}
#[cfg(feature = "aot")]
pub(crate) fn slots_forget() {
    SLOTS.forget()
}
#[cfg(feature = "aot")]
pub(crate) fn slots_take(n: u32, who: crate::jit::Worker) -> Option<u32> {
    #[cfg(armuser_shared_memory)]
    return SLOTS.take(n, who.number());
    #[cfg(not(armuser_shared_memory))]
    {
        let _ = who;
        SLOTS.take(n, 0)
    }
}
#[cfg(feature = "aot")]
pub(crate) fn slots_give(first: u32, n: u32) {
    SLOTS.give(first, n)
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) fn slots_release(first: u32, n: u32, empty: impl FnMut(u32, u32)) {
    SLOTS.release(first, n, &crate::api::JsWorker(None), empty)
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) fn slots_drain(w: crate::jit::Worker, empty: impl FnMut(u32)) {
    SLOTS.drain(w.number(), empty)
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) fn slots_worker(take: bool) -> Option<u32> {
    SLOTS.worker(take, &crate::api::JsWorker(None))
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) fn slots_worker_asked(take: bool, e: &RawEngine) -> (Option<u32>, bool) {
    SLOTS.worker_asked(take, &crate::api::JsWorker(Some(e)))
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) fn slots_still_held<G>(w: crate::jit::Worker, g: G) -> Option<G> {
    SLOTS.still_held(w.number(), &crate::api::JsWorker(None), g)
}
// With shared memory: the calling worker gives its number back (Slots::give_back), after sweep(w) forgot its code in every engine.
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) fn slots_give_back(sweep: impl FnOnce(crate::jit::Worker)) {
    SLOTS.give_back(&crate::api::JsWorker(None), |w| sweep(crate::jit::Worker::numbered(w)))
}
// With shared memory: the engines of the instance, linked by RawEngine::next from FIRST_ENGINE under the lock ENGINES. engine_new puts an engine
// in, engine_free takes it out before it frees it; each_engine holds the lock across f, so an engine it reaches is not freed meanwhile. The lock
// is taken before an engine's mu, never inside it.
#[cfg(all(feature = "aot", armuser_shared_memory))]
static ENGINES: Lock = Lock::new();
#[cfg(all(feature = "aot", armuser_shared_memory))]
static FIRST_ENGINE: AtomicPtr<RawEngine> = AtomicPtr::new(null_mut());
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) fn each_engine(mut f: impl FnMut(&RawEngine)) {
    let _g = ENGINES.lock();
    let mut e = FIRST_ENGINE.load(Relaxed);
    while let Some(r) = unsafe { e.as_ref() } {
        f(r);
        e = r.next.load(Relaxed);
    }
}
#[cfg(all(feature = "aot", armuser_shared_memory, armuser_test_entries))]
pub(crate) fn numbers_take(n: u32) {
    SLOTS.numbers_take(n)
}

// ---- cpus ----

// The part of a cpu other threads reach: all atomic.
pub struct CpuShared {
    // ATTN_* bits: raised by other threads, polled by the run loop at block boundaries. Private, and lowered by nothing but a check
    // point of the cpu (Pin::checkpoint, which takes the cursor in the same call) and the answer to a stop request (Pin::take_stop,
    // which leaves the other bits): ATTN_CODE is what keeps a run from starting in a decoded page that was retired while the cpu
    // did not run (Pin::new), so code that could clear it could send a cpu into freed memory
    // (tests/compile_fail/src/bin/attn_cleared.rs).
    attn: AtomicU32,
    running: AtomicU32, // 1 while the cpu runs, or the calls of cpu.h that hold it; with shared memory sync::HELD while Held holds it
    seen: AtomicU64,    // the layout generation this cpu loaded at its last block boundary; read by a change that waits
    passed: AtomicU64,  // the epoch of retired pages this cpu passed last; written and read under mu
}
impl CpuShared {
    pub fn running(&self) -> bool {
        self.running.load(SeqCst) != 0
    }
    pub fn seen(&self) -> u64 {
        self.seen.load(SeqCst)
    }
    // armu_cpu_request_stop: from any thread.
    pub fn request_stop(&self) {
        self.attn.fetch_or(ATTN_STOP, Release);
    }
    // Other threads tell the cpu of something its next check point must see: bits of ATTN_*. SeqCst: a cpu that starts a run takes
    // over the page its last run ended in only if it does not see ATTN_CODE, having claimed `running` first; a collection reads
    // `running` after this (Pin::new).
    pub(crate) fn raise(&self, bits: u32) {
        self.attn.fetch_or(bits, SeqCst);
    }
}

// What a cpu keeps from one run to the next, so that a run that follows another at once (after a host call, a system call) does not
// start from nothing. Only the holder of the running flag reaches it (the Pin and the Cursor made from its Running), and no safe code outside this crate holds it:
// what is in it is what a run of this cpu put there.
pub struct Kept {
    pub(crate) near: Remembered, // the pages of the page map the cpu remembers (vmem.rs, Near)
    #[cfg(feature = "aot")]
    jit: crate::jit::ContextCache,
    code: KeptCode, // the decoded page the cursor of its run loop is in
}
impl Kept {
    // Of a cpu that has not run.
    const NONE: Kept = Kept {
        #[cfg(feature = "aot")]
        jit: crate::jit::ContextCache::EMPTY,
        near: Remembered::NONE,
        code: KeptCode { page: null_mut(), base: 0, gen: 0 },
    };
}

// The decoded page the cursor of a cpu's run loop is in (null: none) and the guest address of its first word, with the generation of
// the layout the cpu's pin holds. The cursor's page lives here and not in the run, so that the end of a run has nothing to write and
// the next run finds the page its cursor was in. While the cpu runs the page is one its cursor keeps (Cursor::enter, Pin::checkpoint).
// While it does not run this is a note, not a hold: nothing keeps a page for such a cpu, and Pin::new decides, under the rule written
// there, whether the note is a page again.
struct KeptCode {
    page: *mut PageBox,
    base: u64,
    gen: u64,
}

/// The C object behind a [`Cpu`] (`armu_cpu`): the functions of [`crate::ffi`] take its address, and a memory hook is called with it.
// armu_cpu. The state is the first field: armu_cpu_state_ptr is the handle itself. No reference to the whole is ever made: the thread that runs the cpu
// borrows st and cx, the holder of the running flag borrows kept, any thread borrows sh, and the links are the engine's, under mu.
#[repr(C, align(64))]
pub struct RawCpu {
    #[cfg(not(feature = "aarch32"))]
    st: CpuState,
    #[cfg(feature = "aarch32")]
    st: a32::Bank,
    sh: CpuShared,
    cx: Ctx,
    kept: Kept,
    eng: *const RawEngine,
    next: *mut RawCpu, // the engine's cpu list
    prev: *mut RawCpu,
    raw: *mut c_void, // what the allocator returned
}
const _: () = assert!(core::mem::offset_of!(RawCpu, st) == 0);

// The way into a run of one cpu: the shared part with the engine it belongs to.
#[derive(Clone, Copy)]
pub struct Gate<'a> {
    cpu: *mut RawCpu,
    sh: &'a CpuShared,
    kept: *mut Kept, // of the same cpu, live for 'a
    eng: &'a RawEngine,
}
impl<'a> Gate<'a> {
    pub fn engine(&self) -> &'a RawEngine {
        self.eng
    }
    pub fn shared(&self) -> &'a CpuShared {
        self.sh
    }
    // The handle, for the hook callback.
    pub fn handle(&self) -> *mut RawCpu {
        self.cpu
    }
    // running.compare_exchange(0, 1): None when the cpu already runs, or, with shared memory, is held (Held), which refuses a run.
    pub fn enter(&self) -> Option<Running<'a>> {
        #[cfg(armuser_jit_trace)]
        let t = trace::Hold::new();
        self.sh.running.compare_exchange(0, 1, SeqCst, Relaxed).ok()?;
        #[cfg(armuser_jit_trace)]
        t.put(trace::RUN, &[trace::id(self.eng), trace::id(&self.sh.running)]);
        Some(Running { sh: self.sh, kept: self.kept, eng: self.eng })
    }
    // As enter, for the calls of cpu.h that hold the cpu for their length (api.rs): None only when the cpu runs. With shared memory a hold of
    // the cpu (Held) is waited out (sync.rs, claim_after_hold), so that such a call does what cpu.h says of a cpu that does not run.
    #[cfg(all(feature = "aot", armuser_shared_memory))]
    pub fn enter_call(&self) -> Option<Running<'a>> {
        let mut run = None;
        sync::claim_after_hold(
            || {
                run = self.enter();
                run.is_some()
            },
            || self.sh.running.load(SeqCst),
        );
        run
    }
    #[cfg(not(all(feature = "aot", armuser_shared_memory)))]
    #[inline(always)]
    pub fn enter_call(&self) -> Option<Running<'a>> {
        self.enter()
    }
}

// A gate may go to another thread: it holds shared references to atomics and to the engine (which is Sync), a raw pointer that is only
// handed to the hook callback as the cpu's handle, and the pointer to what the cpu keeps, which only the Running that `enter` makes
// follows. Its one action, `enter`, is a compare-exchange.
unsafe impl Send for Gate<'_> {}

// The cpu runs, from the compare-exchange on its running flag until this is dropped.
pub struct Running<'a> {
    sh: &'a CpuShared,
    kept: *mut Kept,
    eng: &'a RawEngine,
}
#[cfg(feature = "aot")]
impl Running<'_> {
    pub(crate) fn pin_with_context(&mut self) -> ((Pin<'_>, Cursor<'_>, u32), &mut crate::jit::ContextCache) {
        // The running claim owns all three disjoint parts of Kept. Pin accesses near, Cursor accesses code.
        let cache = unsafe { &mut (*self.kept).jit };
        (Pin::new(self), cache)
    }
}
impl Drop for Running<'_> {
    fn drop(&mut self) {
        #[cfg(armuser_jit_trace)]
        {
            let t = trace::Hold::new();
            self.sh.running.store(0, SeqCst);
            t.put(trace::END, &[trace::id(self.eng), trace::id(&self.sh.running)]);
        }
        #[cfg(not(armuser_jit_trace))]
        self.sh.running.store(0, SeqCst);
        // The run may have been the last thing that kept a retired page. SeqCst after the store above: a retirement either is counted here
        // or finds this cpu stopped.
        if self.eng.nretired.load(SeqCst) != 0 {
            self.eng.collect_retired();
        } else {
            #[cfg(armuser_jit_trace)]
            trace::put(trace::END_IDLE, &[trace::id(self.eng)]);
        }
    }
}

// What keeps a layout alive for a running cpu: the generation it announced in `seen`. A change that frees something waits until every running cpu
// has announced a generation that no longer names it, so a layout loaded while the cpu runs stays until the cpu's next check point, and so does the
// memory it names. A pin borrows the Running it was made from, so the cpu runs for as long as the pin and what it handed out are held.
pub struct Pin<'r> {
    sh: &'r CpuShared,
    eng: &'r RawEngine,
    kept: *mut Kept, // of the cpu that runs, this thread's alone while the Running is borrowed
    cl: *const Node, // the layout of the last check point
    _run: PhantomData<&'r mut CpuShared>,
}

// The decoded page the run loop's cursor is in, for the cpu that runs: the one way a cpu holds a decoded page and the chunks of it.
// A page and a chunk borrow the cursor they came from, and a check point takes the cursor by exclusive reference (Pin::checkpoint):
// code that keeps one of them across the check point that may free the page does not compile.
pub struct Cursor<'r> {
    code: *mut KeptCode, // of the cpu that runs, this thread's alone while the Running is borrowed
    _run: PhantomData<&'r mut CpuShared>,
}
impl<'r> Cursor<'r> {
    // The decoded page of the cursor and the guest address of its first word, if the cursor has a page.
    #[inline(always)]
    pub fn page(&self) -> Option<(Page<'_, Insn>, u64)> {
        self.page_of()
    }
    #[inline(always)]
    pub(crate) fn page_of<I: Record>(&self) -> Option<(Page<'_, I>, u64)> {
        // Not null: the page the last run ended in, which Pin::new left in place, or a page this run found since its last check point.
        let k = unsafe { &*self.code };
        let head = PageHead(NonNull::new(k.page)?, PhantomData);
        let base = k.base;
        head.view().map(|page| (page, base))
    }
    // The cursor is in `page`, based at base, from here on, and `chunk`, a chunk of that page, is what the run loop reads: the chunk
    // as one the cursor keeps. For this crate only: the page is one that the code table or a slot of the cpu's engine held when this
    // cpu, running, read it since its last check point, and so one no collection frees before the next (the head of this file).
    #[inline(always)]
    pub(crate) fn enter<'c, I: Record>(&'c self, page: Page<'_, I>, base: u64, chunk: Chunk<'_, I>) -> Chunk<'c, I> {
        unsafe {
            (*self.code).page = page.head.0.as_ptr();
            (*self.code).base = base;
        }
        Chunk { recs: chunk.recs, nmask: chunk.nmask, _p: PhantomData }
    }
    // The cursor is in no page from here on.
    #[inline(always)]
    pub(crate) fn leave(&self) {
        unsafe { (*self.code).page = null_mut() }
    }
}

impl<'r> Pin<'r> {
    // layout.load(SeqCst), then seen.store: sequentially consistent, as the pair with the running flag (the wait of a change for running cpus).
    // Then the attention word, which is returned as it was, and the decision whether the run starts with its cursor in the decoded
    // page the last run of the cpu ended in (KeptCode), without a fetch. A cpu that does not run holds nothing and is not waited for:
    // that page may have been retired and freed since. It stays the cursor's page only if
    //   the layout loaded here is the one the cpu held when the last run ended. This is what stops a run from executing code whose
    //   right to execute was revoked: protect, unmap and region_set_exec(off) (memory.rs) install the new layout before they raise
    //   the bit, so a cpu that enters in between loads the new layout, announces it in seen and loads the word before the raise;
    //   the change does not wait for it (quiesce sees a current seen) and returns while the cpu runs the page it noted before the
    //   change. A protect of the page map retires no page, so the bit does not cover it at all. And
    //   the attention word has no ATTN_CODE. Whatever retires a page raises the bit for every cpu in the hold of mu that retires,
    //   before anything collects (memory.rs, raise_attn), and only a check point of this cpu, which takes the cursor, lowers it.
    //   The cpu claimed `running` before this load, and a collection loads `running` after the raise, all four SeqCst: either this
    //   load sees the bit, or every collection of what was retired finds the cpu running without having passed the stamp and keeps
    //   the page until the cpu's next check point, as it keeps a page under the cursor of a run that did not end.
    // The pin and the cursor borrow the Running exclusively: one pair at a time, and the running flag stays up while either is held.
    // Model: proofs/core/CoreMap.tla, SStop with th[c].kc and th[c].kg; kept_code_unchecked is the start without the look at the word, kept_code_any_layout the start without the
    // comparison of the generation.
    pub fn new(run: &'r mut Running<'_>) -> (Pin<'r>, Cursor<'r>, u32) {
        let cl = run.eng.layout.load(SeqCst);
        let gen = unsafe { (*cl).l.gen };
        run.sh.seen.store(gen, SeqCst);
        let attn = run.sh.attn.load(SeqCst);
        let kept = run.kept;
        let code = unsafe { &raw mut (*kept).code };
        unsafe {
            if attn & ATTN_CODE != 0 || (*code).gen != gen {
                (*code).page = null_mut();
                (*code).gen = gen;
                // jit/: the pages compiled code continues in are kept as the cursor's page is (vmem.rs, JitCode).
                #[cfg(feature = "aot")]
                (*kept).near.forget_code();
            }
        }
        (Pin { sh: run.sh, eng: run.eng, kept, cl, _run: PhantomData }, Cursor { code, _run: PhantomData }, attn)
    }
    // A check point: load the layout and announce it. The exclusive borrows end every &Layout this pin handed out before and every
    // page and chunk the cursor handed out, and the cursor is in no page after it: the run loop goes on with the empty chunk.
    // The attention word is taken here and nowhere else, so that ATTN_CODE is never lowered without the cursor being taken; the bits
    // it held are the result. Where it held ATTN_CODE, pages or a slot table were retired, and the cpu passes them, before it loads
    // the layout: the one it held may name a retired table, the one it loads after the pass does not. The pass is this cpu's promise
    // that it holds none of the pages retired so far, which the exclusive borrow of its own cursor shows. With the cursor of another
    // cpu this is no check point: nothing is taken and nothing moves (0).
    pub fn checkpoint(&mut self, cur: &mut Cursor<'_>) -> u32 {
        let k = unsafe { &raw mut (*self.kept).code };
        if !core::ptr::eq(cur.code, k) {
            return 0;
        }
        #[cfg(armuser_jit_trace)]
        let t = trace::Hold::new();
        let attn = self.sh.attn.swap(0, AcqRel);
        #[cfg(armuser_jit_trace)]
        if attn & ATTN_CODE != 0 {
            t.put(trace::CHECK, &[trace::id(self.eng), trace::id(&self.sh.running)]);
        }
        #[cfg(armuser_jit_trace)]
        drop(t);
        unsafe { (*k).page = null_mut() };
        if attn & ATTN_CODE != 0 {
            self.eng.pass(self.sh);
        }
        let cl = self.eng.layout.load(Acquire);
        let gen = unsafe { (*cl).l.gen };
        debug_assert!(gen >= self.sh.seen.load(Relaxed)); // layouts only move forward: quiesce relies on it
        self.sh.seen.store(gen, SeqCst);
        unsafe { (*k).gen = gen };
        self.cl = cl;
        attn
    }
    // The layout of the last check point.
    #[inline(always)]
    pub fn layout(&self) -> &Layout {
        unsafe { &(*self.cl).l }
    }
    // The layout published last: layout.load(Acquire) inside an instruction.
    #[inline(always)]
    pub fn latest(&self) -> &Layout {
        unsafe { &(*self.eng.layout.load(Acquire)).l }
    }
    #[inline(always)]
    pub fn engine(&self) -> &'r RawEngine {
        self.eng
    }
    // The pages of the page map the cpu remembers. For the code of this crate only: what is in them must be what a run of this cpu put there.
    #[inline(always)]
    pub(crate) fn near(&mut self) -> &mut Remembered {
        unsafe { &mut (*self.kept).near }
    }
    // jit/: the address of the attention word, which compiled code polls.
    #[cfg(feature = "aot")]
    pub fn attn_addr(&self) -> usize {
        self.sh.attn.as_ptr() as usize
    }
    // Whether a check point is due: another thread raised a bit of the attention word.
    #[inline(always)]
    pub fn attention(&self) -> bool {
        self.sh.attn.load(Relaxed) != 0
    }
    // The run answers the stop request it found pending at its start (Pin::new): that bit alone goes.
    pub(crate) fn take_stop(&self) {
        self.sh.attn.fetch_and(!ATTN_STOP, AcqRel);
    }
}

// The registers of a cpu for the thread that may run it, held by pointer: no reference to them lives between two calls of a method, so that the
// memory hook may read them through the cpu's handle while a run is inside an access, and the run holds no `&mut CpuState` that the read would
// alias. A run with a hook works on a copy and sets the registers from it before each instruction that may call the hook (cpu_run_entered).
pub struct Regs<'a> {
    st: *mut CpuState, // of a cpu this thread may run, live for 'a
    _p: PhantomData<&'a mut CpuState>,
}
impl Regs<'_> {
    #[inline(always)]
    pub fn get(&mut self) -> &mut CpuState {
        unsafe { &mut *self.st }
    }
    // A copy of the registers. Every bit pattern of a CpuState is a value: integers only.
    #[inline(always)]
    pub fn copy(&mut self) -> CpuState {
        unsafe { self.st.read() }
    }
    // The registers := st, but for reserved, which a run checks is zero and never writes. st cannot be borrowed from these registers, which
    // `get` alone hands out, under the exclusive borrow of self; ptr::copy does not rely on that. Out of line: the run loop calls it from
    // every instruction that gets the memory side, and a copy inlined at each would grow the loop.
    #[inline(never)]
    pub fn set(&mut self, st: &CpuState) {
        const N: usize = core::mem::offset_of!(CpuState, reserved);
        unsafe { core::ptr::copy((st as *const CpuState).cast::<u8>(), self.st.cast::<u8>(), N) }
    }
}
// For the core and the crates of this repository: no part of the API.
#[doc(hidden)]
impl RawCpu {
    // The parts of a cpu for the thread that may run it: c is a live handle, and no other thread runs it or touches its state meanwhile (cpu.h).
    pub unsafe fn parts<'a>(c: *mut RawCpu) -> (Regs<'a>, &'a mut Ctx, Gate<'a>) {
        (Regs { st: (&raw mut (*c).st).cast(), _p: PhantomData }, &mut (*c).cx, RawCpu::gate(c))
    }
    // The way into a run, made from the shared part alone: no reference to the registers or the run's part exists yet, so a caller may find the cpu
    // already running (ARMU_ERR_BUSY) without having aliased the running thread's `&mut`. c is a live handle.
    pub unsafe fn gate<'a>(c: *mut RawCpu) -> Gate<'a> {
        Gate { cpu: c, sh: &(*c).sh, kept: &raw mut (*c).kept, eng: &*(*c).eng }
    }
    // The part any thread may use: c is a live handle.
    pub unsafe fn shared<'a>(c: *const RawCpu) -> &'a CpuShared {
        &(*c).sh
    }
    // The registers alone: c is a live A64 handle that does not run.
    pub unsafe fn state<'a>(c: *mut RawCpu) -> &'a mut CpuState {
        &mut *Self::state_ptr(c)
    }
    // armu_cpu_clear_exclusive: c is a live handle that does not run.
    pub unsafe fn clear_monitor(c: *mut RawCpu) {
        (*c).cx.mon_ok = false;
    }
    // A copy of the name of the last fault: c is a live handle that does not run (the run writes the text).
    pub unsafe fn text(c: *const RawCpu) -> [u8; 128] {
        (&raw const (*c).cx.text).read()
    }
    pub unsafe fn state_ptr(c: *mut RawCpu) -> *mut CpuState {
        #[cfg(feature = "aarch32")]
        if (*(*c).eng).aarch32 {
            return null_mut();
        }
        (&raw mut (*c).st).cast()
    }
    // The feature set of the cpu's engine.
    pub unsafe fn features(c: *const RawCpu) -> u64 {
        (*(*c).eng).features
    }
}

// A new engine with an empty layout, the feature set features (a set features::select returned) and decoded pages of the form geo, or null.
pub fn engine_new(features: u64, geo: Geo) -> *mut RawEngine {
    let Some(l) = NewLayout::empty() else { return null_mut() };
    let e = alloc_one::<RawEngine>();
    if !e.is_null() {
        unsafe {
            engine_write(
                e,
                l,
                features,
                geo,
                #[cfg(feature = "aarch32")]
                false,
            )
        };
    }
    e
}

// Writes a new engine with the layout l into e, memory for an engine that holds none.
unsafe fn engine_write(e: *mut RawEngine, l: NewLayout, features: u64, geo: Geo, #[cfg(feature = "aarch32")] aarch32: bool) {
    unsafe {
        let n = l.0;
        core::mem::forget(l);
        e.write(RawEngine {
            #[cfg(feature = "aarch32")]
            aarch32,
            #[cfg(feature = "aarch32")]
            arm_features: 0,
            #[cfg(feature = "aarch32")]
            arm_rights: core::ptr::null(),
            mu: Lock::new(),
            op: Lock::new(),
            sh: UnsafeCell::new(Shared {
                cur: n,
                gen: 0,
                cpus: null_mut(),
                live: null_mut(),
                nlive: 0,
                allocs: null_mut(),
                table: Table {
                    code: Block::empty(),
                    ncode: 0,
                    #[cfg(feature = "aot")]
                    filter: Block::empty(),
                    #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
                    spans: Block::empty(),
                    #[cfg(feature = "aot")]
                    charges: Charges::EMPTY,
                },
                hook: None,
                epoch: 0,
                retired: null_mut(),
                retired_tail: null_mut(),
                slabs: null_mut(),
                #[cfg(feature = "aot")]
                installed: crate::jit::Installed::NONE,
            }),
            layout: AtomicPtr::new(n),
            nlive: AtomicU32::new(0),
            nretired: AtomicU32::new(0),
            code_cache_bytes: AtomicUsize::new(0),
            alias_lo: AtomicU64::new(0),
            alias_hi: AtomicU64::new(0),
            geo,
            features,
            // Under the Kani verifier the model engine leaves nothing out: no harness depends on the set, and the walk of the feature table has no bound it could unwind.
            features_off: if cfg!(kani) { 0 } else { crate::features::all() & !features },
            #[cfg(feature = "aot")]
            jit: crate::jit::EngineJit::new(),
            #[cfg(all(feature = "aot", armuser_shared_memory))]
            next: AtomicPtr::new(null_mut()),
        });
        #[cfg(all(feature = "aot", armuser_shared_memory))]
        {
            let _g = ENGINES.lock();
            (*e).next.store(FIRST_ENGINE.load(Relaxed), Relaxed);
            FIRST_ENGINE.store(e, Relaxed);
        }
        #[cfg(armuser_jit_trace)]
        trace::put(trace::ENGINE_NEW, &[trace::id(e), (*e).jit.serial as u32]);
    }
}

// For tests/unit/test_threads.cpp: frees what the engine e holds, as engine_free does, and makes a new engine of the same features and geo in
// its memory, so that the new engine has the address of the one freed. False, with e as it was, when there is no memory for the new layout.
#[cfg(all(armuser_test_entries, feature = "aot", armuser_shared_memory))]
pub unsafe fn engine_renew(e: *mut RawEngine) -> bool {
    let Some(l) = NewLayout::empty() else { return false };
    let (features, geo) = ((*e).features, (*e).geo);
    engine_drop(e);
    engine_write(
        e,
        l,
        features,
        geo,
        #[cfg(feature = "aarch32")]
        false,
    );
    true
}

// e came from engine_new and nothing uses it any more. Its cpus are to be freed first (cpu.h); one that is left is cut off from the
// engine here, so that freeing it later frees its own memory and follows no pointer into this one.
pub unsafe fn engine_free(e: *mut RawEngine) {
    if e.is_null() {
        return;
    }
    engine_drop(e);
    #[cfg(not(kani))]
    free(e as *mut c_void);
}

// Frees what the engine e holds, leaving its own memory.
unsafe fn engine_drop(e: *mut RawEngine) {
    #[cfg(armuser_jit_trace)]
    trace::put(trace::ENGINE_FREE, &[trace::id(e)]);
    // Out of the list first, so that no worker that gives its number back (each_engine) reaches the engine while it is freed.
    #[cfg(all(feature = "aot", armuser_shared_memory))]
    {
        let _g = ENGINES.lock();
        let mut at = &FIRST_ENGINE;
        while let Some(r) = at.load(Relaxed).as_ref() {
            if core::ptr::eq(r, e) {
                at.store(r.next.load(Relaxed), Relaxed);
                break;
            }
            at = &r.next;
        }
    }
    let sh = (*e).sh.get();
    let mut c = (*sh).cpus;
    while !c.is_null() {
        let next = (*c).next;
        (*c).eng = core::ptr::null();
        c = next;
    }
    // The decoded pages that the code table and the slots hold, the slot table of the current layout (an older layout names the same
    // one or a retired one), and what is retired.
    #[cfg(feature = "aot")]
    let eng = &*e;
    for c in (*sh).table.code.iter().take((*sh).table.ncode as usize) {
        free_page(
            c.code.0,
            &raw mut (*sh).slabs,
            #[cfg(feature = "aot")]
            eng,
            #[cfg(feature = "aot")]
            &mut (*sh).table.filter,
            #[cfg(feature = "aot")]
            &mut (*sh).table.charges,
        );
    }
    let mut p = (*sh).live;
    while !p.is_null() {
        let n = (*p).next;
        free_page(
            p,
            &raw mut (*sh).slabs,
            #[cfg(feature = "aot")]
            eng,
            #[cfg(feature = "aot")]
            &mut (*sh).table.filter,
            #[cfg(feature = "aot")]
            &mut (*sh).table.charges,
        );
        p = n;
    }
    let slots = (*(*sh).cur).l.slots.p;
    if !slots.is_null() {
        free_retired(
            (slots as *mut Retired).sub(1),
            &raw mut (*sh).slabs,
            #[cfg(feature = "aot")]
            eng,
            #[cfg(feature = "aot")]
            &mut (*sh).table.filter,
            #[cfg(feature = "aot")]
            &mut (*sh).table.charges,
        );
    }
    let mut r = (*sh).retired;
    while !r.is_null() {
        let n = (*r).next;
        free_retired(
            r,
            &raw mut (*sh).slabs,
            #[cfg(feature = "aot")]
            eng,
            #[cfg(feature = "aot")]
            &mut (*sh).table.filter,
            #[cfg(feature = "aot")]
            &mut (*sh).table.charges,
        );
        r = n;
    }
    // The instances of installed modules, which no page holds any more.
    #[cfg(feature = "aot")]
    crate::jit::engine_freed(eng, &mut (*sh).installed);
    let mut p = (*sh).cur;
    while !p.is_null() {
        let n = (*p).prev;
        free_node(p);
        p = n;
    }
    let mut a = (*sh).allocs;
    while !a.is_null() {
        let n = (*a).next;
        free((*a).p as *mut c_void);
        free(a as *mut c_void);
        a = n;
    }
    core::ptr::drop_in_place(e); // the code table
}

// A new cpu on the engine's list, or null.
pub fn cpu_new(e: &RawEngine) -> *mut RawCpu {
    unsafe {
        let raw = calloc(1, core::mem::size_of::<RawCpu>() + 63); // the allocator's alignment is smaller than a cache line
        if raw.is_null() {
            return null_mut();
        }
        let c = (raw as *mut u8).add((raw as usize).wrapping_neg() & 63) as *mut RawCpu;
        // CpuState and CpuShared are valid as the zeros calloc gave.
        (&raw mut (*c).cx).write(Ctx::new());
        (&raw mut (*c).kept).write(Kept::NONE);
        (*c).raw = raw;
        (*c).eng = e;
        let g = e.lock();
        let sh = g.sh();
        (*c).sh.passed.store((*sh).epoch, Relaxed); // it holds no page, and is not told of the retirements before it
        (*c).next = (*sh).cpus;
        if !(*sh).cpus.is_null() {
            (*(*sh).cpus).prev = c;
        }
        (*sh).cpus = c;
        #[cfg(armuser_jit_trace)]
        trace::put(trace::CPU_NEW, &[trace::id(e), trace::id(&(*c).sh.running)]);
        c
    }
}

// c came from cpu_new and does not run. Its engine is alive, or was freed before it (engine_free), which leaves nothing to unlink.
pub unsafe fn cpu_free(c: *mut RawCpu) {
    if c.is_null() {
        return;
    }
    if !(*c).eng.is_null() {
        let g = (*(*c).eng).lock();
        #[cfg(armuser_jit_trace)]
        trace::put(trace::CPU_FREE, &[trace::id((*c).eng), trace::id(&(*c).sh.running)]);
        let sh = g.sh();
        if !(*c).prev.is_null() {
            (*(*c).prev).next = (*c).next;
        } else {
            (*sh).cpus = (*c).next;
        }
        if !(*c).next.is_null() {
            (*(*c).next).prev = (*c).prev;
        }
    }
    free((*c).raw);
}

// ---- the safe API: owning handles for Rust callers. The C functions of api.rs are the same calls on raw handles, and the headers hold the contract ----

/// The configuration of a new engine; [`Config::default`] is the defaults. It holds no pointer, so it cannot be made wrong in a way that is undefined.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// The instructions of a chunk of decoded code: 32, 64, 128, 256, 512, or 1024 (or 0) for whole pages.
    pub code_chunk_insns: u32,
    /// The feature set of the engine, a union of [`feature_mask`](crate::feature_mask) values; `None` is every feature the core reports.
    pub features: Option<Features>,
}
/// An engine: one guest address space, its decoded code and its feature set, shared by the cpus made from it (`armu_engine`).
pub struct Engine(*mut RawEngine);
unsafe impl Send for Engine {}
unsafe impl Sync for Engine {}
impl Engine {
    /// An engine with every feature the core reports and decoded code in whole pages, or `ARMU_ERR_NOMEM` when the allocator refuses.
    pub fn new() -> Result<Engine, Error> {
        Engine::with_config(&Config::default())
    }
    /// `armu_engine_new`: an engine for the configuration, or its `ARMU_ERR_*` code.
    pub fn with_config(config: &Config) -> Result<Engine, Error> {
        // The pointer and the size of the C structure are made here from values that cannot dangle, so no caller can give them wrong.
        let none = [0u64; SET_WORDS];
        let words = config.features.as_ref().map_or(&none[..], |f| f.words());
        let raw = crate::state::RawConfig {
            code_chunk_insns: config.code_chunk_insns,
            features: if config.features.is_some() { words.as_ptr() } else { null() },
            feature_words: SET_WORDS as u32,
            ..Default::default()
        };
        let mut e = null_mut();
        match unsafe { crate::api::armu_engine_new(&raw, &mut e) } {
            ARMU_OK => Ok(Engine(e)),
            code => Err(Error::new(code)),
        }
    }
    /// `armu_cpu_new`: a new cpu (a guest thread), or `ARMU_ERR_NOMEM` when the allocator refuses. It borrows the engine, so the engine outlives it.
    pub fn new_cpu(&self) -> Result<Cpu<'_>, Error> {
        #[cfg(feature = "aarch32")]
        if self.raw().aarch32 {
            return Err(Error::new(ARMU_ERR_ARG));
        }
        let c = cpu_new(self.raw());
        if c.is_null() {
            Err(Error::new(ARMU_ERR_NOMEM))
        } else {
            Ok(Cpu(c, PhantomData))
        }
    }
    /// The address of the C object, for the functions of [`crate::ffi`]. It is valid while the engine is.
    pub fn as_raw(&self) -> *mut RawEngine {
        self.0
    }
    // The engine as the core's own code takes it.
    #[doc(hidden)]
    pub fn raw(&self) -> &RawEngine {
        unsafe { &*self.0 }
    }
    /// `armu_engine_features`: the feature set of the engine, a union of [`feature_mask`](crate::feature_mask) values.
    pub fn features(&self) -> Features {
        Features::of(self.raw().features())
    }
    /// `armu_engine_hwcaps`: the `AT_HWCAP` and `AT_HWCAP2` bits of Linux arm64 for the engine's features.
    pub fn hwcaps(&self) -> Hwcaps {
        let mut words = [0u64; 2];
        unsafe { crate::api::armu_engine_hwcaps(self.0, words.as_mut_ptr(), words.len()) };
        Hwcaps { hwcap: words[0], hwcap2: words[1] }
    }
    /// `armu_engine_set_hostcall_region`: a fetch from `[lo, lo + size)` ends the run with `ARMU_EV_HOSTCALL`.
    /// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
    pub fn set_hostcall_region(&self, lo: u64, size: u64) -> Result<(), Error> {
        Error::check(crate::memory::set_hostcall_region(self.raw(), lo, size))
    }
    /// `armu_engine_set_breakpoints`: a run ends with `ARMU_EV_BREAKPOINT` before it executes the instruction at one of the addresses.
    pub fn set_breakpoints(&self, addrs: &[u64]) -> Result<(), Error> {
        Error::check(crate::memory::set_breakpoints(self.raw(), addrs))
    }
    /// `armu_mem_map_direct` with zeroed memory that the engine allocates and keeps: the direct region `[lo, lo + size)`. Each call allocates
    /// new memory, so the region cannot grow through this method: a second call is `ARMU_ERR_ARG`.
    /// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
    pub fn map_direct(&self, lo: u64, size: u64, prot: Prot) -> Result<(), Error> {
        Error::check(crate::memory::map_direct(self.raw(), lo, size, prot.bits()))
    }
    /// `armu_mem_map_frames` on a [`FrameTable`]: the frame region `[lo, lo + 4096 * table.pages())`, whose pages get their memory one
    /// by one. The region lasts as long as the engine, so the engine is returned in a form that borrows the table; on an `ARMU_ERR_*`
    /// code the engine comes back unchanged.
    /// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
    pub fn map_frames(self, lo: u64, table: &FrameTable, prot: Prot) -> Result<EngineWithFrames<'_>, (Engine, Error)> {
        let size = (table.n as u64).saturating_mul(PAGE);
        // The table and its frames are valid until the table is dropped, which the borrow puts after the engine; a frame leaves the
        // table only through `&mut FrameTable`, which the borrow rules out while the engine exists.
        match crate::memory::frames(self.raw(), lo, size, unsafe { Frames::from_raw(table.words as *const *mut u8, table.n) }, prot.bits()) {
            ARMU_OK => Ok(EngineWithFrames(self, PhantomData)),
            code => Err((self, Error::new(code))),
        }
    }
    /// `armu_mem_region_set_exec`: makes pages of a direct region or a frame region mapped without [`Prot::X`] executable, or not executable again.
    /// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
    pub fn region_set_exec(&self, addr: u64, size: u64, exec: bool) -> Result<(), Error> {
        Error::check(crate::memory::region_set_exec(self.raw(), addr, size, exec))
    }
    /// `armu_mem_map` with zeroed memory that the engine owns: pages of the page map at `[addr, addr + size)`.
    /// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
    pub fn map(&self, addr: u64, size: u64, prot: Prot) -> Result<(), Error> {
        Error::check(crate::memory::map(self.raw(), addr, size, prot.bits()))
    }
    /// `armu_mem_unmap`: takes the pages of the range out of the page map.
    /// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
    pub fn unmap(&self, addr: u64, size: u64) -> Result<(), Error> {
        Error::check(crate::memory::unmap(self.raw(), addr, size))
    }
    /// `armu_mem_protect`: changes the [`Prot`] of mapped pages of the page map.
    /// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
    pub fn protect(&self, addr: u64, size: u64, prot: Prot) -> Result<(), Error> {
        Error::check(crate::memory::protect(self.raw(), addr, size, prot.bits()))
    }
    /// `armu_mem_set_hook`: sets or removes the hook that runs with [`RunFlags::MEM_HOOK`] call before each load and store on the page map.
    pub fn mem_set_hook(&self, hook: Option<MemHook>) -> Result<(), Error> {
        Error::check(crate::memory::set_hook(self.raw(), hook))
    }
    /// `armu_mem_read`: copies guest memory at `addr` into `buf`, whatever its protection; nothing is copied unless the whole range is mapped.
    /// Not on bytes that a running cpu stores to meanwhile: that is a data race (mem.h), which this method does not exclude.
    pub fn read(&self, addr: u64, buf: &mut [u8]) -> Result<(), Error> {
        Error::check(crate::memory::read(self.raw(), addr, Vol::of_slice(buf)))
    }
    /// `armu_mem_write`: copies `buf` into guest memory at `addr`, whatever its protection, and invalidates the decoded code it overlaps.
    /// Not on bytes that a running cpu loads or stores meanwhile: that is a data race (mem.h), which this method does not exclude.
    pub fn write(&self, addr: u64, buf: &[u8]) -> Result<(), Error> {
        // The buffer is only read, as that of the C entry.
        Error::check(crate::memory::write(self.raw(), addr, unsafe { Vol::from_raw(buf.as_ptr() as *mut u8, buf.len()) }))
    }
    /// `armu_code_invalidate`: drops the decoded code of the range, after the host changed code in the direct region behind the engine's back.
    pub fn code_invalidate(&self, addr: u64, size: u64) {
        crate::memory::code_invalidate(self.raw(), addr, size)
    }
    /// `armu_code_cache_bytes`: the host memory the decoded code of the engine holds.
    pub fn code_cache_bytes(&self) -> u64 {
        self.raw().code_cache_bytes()
    }
    /// `armu_jit_enable`: the engine compiles the pages it runs often to WebAssembly from now on, with these settings; `ARMU_ERR_BUSY` while a cpu
    /// of it runs.
    #[cfg(feature = "jit")]
    pub fn jit_enable(&self, config: &JitConfig) -> Result<(), Error> {
        Error::check(crate::jit::enable(self.raw(), config.threshold, config.max_code_bytes))
    }
    /// `armu_jit_disable`: the engine compiles no more pages and forgets those it compiled; `ARMU_ERR_BUSY` while a cpu of it runs.
    #[cfg(feature = "jit")]
    pub fn jit_disable(&self) -> Result<(), Error> {
        Error::check(crate::jit::disable(self.raw()))
    }
    /// `armu_jit_record`: the host gets each page the engine compiles from now on, with its key (`armu_jit_recorded`), or no more.
    #[cfg(feature = "jit")]
    pub fn jit_record(&self, on: bool) {
        crate::jit::record(self.raw(), on)
    }
    /// `armu_aot_install`: the engine runs the code of the installed modules where a page's key is in `entries`, which are in increasing order of key and module.
    #[cfg(feature = "aot")]
    pub fn aot_install(&self, entries: &[AotEntry]) -> Result<(), Error> {
        Error::check(crate::jit::install(self.raw(), entries.iter().copied()))
    }
    /// `armu_aot_header`: what the key of a page of this engine holds besides its words and the frame region.
    #[cfg(feature = "aot")]
    pub fn aot_header(&self) -> crate::jit::AotHeader {
        crate::jit::header(self.raw().features_off())
    }
    /// `armu_aot_clear`: the engine runs no installed module any more.
    #[cfg(feature = "aot")]
    pub fn aot_clear(&self) -> Result<(), Error> {
        Error::check(crate::jit::clear(self.raw()))
    }
    /// `armu_jit_stats`: the counters of the engine's compiled code.
    #[cfg(feature = "aot")]
    pub fn jit_stats(&self) -> JitStats {
        crate::jit::stats(self.raw())
    }
    /// `armu_jit_after_restore`: the engine was written back into a new instance of the module, and forgets every slot of the old one and its
    /// range (`armu_jit_slots`).
    #[cfg(feature = "aot")]
    pub fn jit_after_restore(&self) -> Result<(), Error> {
        Error::check(crate::jit::after_restore(self.raw()))
    }
}

#[cfg(any(feature = "jit", test))]
pub(crate) const DEFAULT_JIT_THRESHOLD: u32 = 30_000;

/// The settings of compiled code for an engine ([`Engine::jit_enable`], `armu_jit_config`).
/// The default allows 30000 page entries before the first compilations and sets no limit on emitted code.
#[cfg(feature = "jit")]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JitConfig {
    /// The entries of the run loop into a decoded page before the page is compiled: 0 compiles it at the first. A page needs more once the
    /// engine has compiled many, except while it records and with shared memory (`armu_jit_config.threshold`, include/armuser/jit.h).
    pub threshold: u32,
    /// The emitted bytes of the live compiled pages past which no page is compiled; 0 is no limit.
    pub max_code_bytes: u64,
}
#[cfg(feature = "jit")]
impl Default for JitConfig {
    fn default() -> Self {
        Self { threshold: DEFAULT_JIT_THRESHOLD, max_code_bytes: 0 }
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { engine_free(self.0) }
    }
}

/// A frame table for [`Engine::map_frames`]: one frame of 4096 zeroed bytes for each page that was given one, owned by the table
/// (`armu_mem_map_frames` with a table and frames of the caller is the C form, in [`crate::ffi`]).
pub struct FrameTable {
    words: *mut AtomicPtr<u8>, // n pointers from calloc: null, or a frame from calloc that the table frees
    n: usize,
}
// The pointers are atomic, and a frame is guest memory, which is reached through the engine only.
unsafe impl Send for FrameTable {}
unsafe impl Sync for FrameTable {}
impl FrameTable {
    /// A table of `pages` pages, none of which has a frame, or `ARMU_ERR_ARG` when `pages` is 0 and `ARMU_ERR_NOMEM` when the allocator refuses.
    pub fn new(pages: usize) -> Result<FrameTable, Error> {
        if pages == 0 {
            return Err(Error::new(ARMU_ERR_ARG));
        }
        // Zero is the null pointer in every word.
        let words = unsafe { calloc(pages, core::mem::size_of::<AtomicPtr<u8>>()) } as *mut AtomicPtr<u8>;
        if words.is_null() {
            return Err(Error::new(ARMU_ERR_NOMEM));
        }
        Ok(FrameTable { words, n: pages })
    }
    /// The number of pages of the table.
    pub fn pages(&self) -> usize {
        self.n
    }
    fn word(&self, page: usize) -> Option<&AtomicPtr<u8>> {
        if page >= self.n {
            return None;
        }
        // page < n: inside the table, which lives as long as self.
        Some(unsafe { &*self.words.add(page) })
    }
    /// Whether `page` has a frame.
    pub fn has_frame(&self, page: usize) -> bool {
        self.word(page).is_some_and(|w| !w.load(Acquire).is_null())
    }
    /// Gives `page` a frame of zeroed bytes, from any thread and while cpus run: `ARMU_OK`, also when the page has one already,
    /// `ARMU_ERR_ARG` for a page outside the table, `ARMU_ERR_NOMEM` when the allocator refuses. A running cpu may read the zeros before a later
    /// write: [`provide_with`](FrameTable::provide_with) fills the frame before it is given.
    pub fn provide(&self, page: usize) -> Result<(), Error> {
        self.give(page, None)
    }
    /// Gives `page` a frame that holds `bytes` from the moment a cpu can find it, with the errors of [`provide`](FrameTable::provide). A page that
    /// has a frame keeps it and its bytes.
    pub fn provide_with(&self, page: usize, bytes: &[u8; PAGE as usize]) -> Result<(), Error> {
        self.give(page, Some(bytes))
    }
    fn give(&self, page: usize, bytes: Option<&[u8; PAGE as usize]>) -> Result<(), Error> {
        let Some(w) = self.word(page) else { return Err(Error::new(ARMU_ERR_ARG)) };
        if !w.load(Acquire).is_null() {
            return Ok(());
        }
        // The allocator aligns to 8 bytes (Zeroed), which is what the atomics of a guest need of a frame.
        let frame = unsafe { calloc(1, PAGE as usize) } as *mut u8;
        if frame.is_null() {
            return Err(Error::new(ARMU_ERR_NOMEM));
        }
        if let Some(bytes) = bytes {
            unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), frame, PAGE as usize) };
        }
        // The frame has its bytes before the pointer is stored (mem.h). Another thread may have given the page its frame meanwhile.
        if w.compare_exchange(null_mut(), frame, Release, Relaxed).is_err() {
            unsafe { free(frame as *mut c_void) };
        }
        Ok(())
    }
    /// Takes the frame of `page` back, with its bytes. The exclusive borrow is what `armu_mem_map_frames` asks for a pointer that is
    /// cleared: no engine uses the table, so no cpu runs on it.
    pub fn remove(&mut self, page: usize) {
        if let Some(w) = self.word(page) {
            unsafe { free(w.swap(null_mut(), Relaxed) as *mut c_void) };
        }
    }
}
impl Drop for FrameTable {
    fn drop(&mut self) {
        for page in 0..self.n {
            self.remove(page);
        }
        unsafe { free(self.words as *mut c_void) };
    }
}

/// An [`Engine`] with a frame region on a [`FrameTable`] it borrows ([`Engine::map_frames`]): the engine, for as long as the table lives.
pub struct EngineWithFrames<'t>(Engine, PhantomData<&'t FrameTable>);
impl Deref for EngineWithFrames<'_> {
    type Target = Engine;
    fn deref(&self) -> &Engine {
        &self.0
    }
}

/// One cpu of an engine: a guest thread with its registers (`armu_cpu`). One thread at a time owns it.
pub struct Cpu<'e>(*mut RawCpu, PhantomData<&'e RawEngine>);
unsafe impl Send for Cpu<'_> {}
impl Cpu<'_> {
    /// `armu_cpu_state_ptr`: the registers, to read and to write between runs.
    pub fn state(&mut self) -> &mut CpuState {
        unsafe { RawCpu::state(self.0) }
    }
    /// `armu_event_text`: the name of the last fault, without a terminating NUL (ASCII; empty before the first fault).
    pub fn event_text(&self) -> &str {
        let text = unsafe { &(*self.0).cx.text };
        let len = text.iter().position(|&b| b == 0).unwrap_or(text.len());
        core::str::from_utf8(&text[..len]).unwrap_or("")
    }
    // The cpu as the core's own code takes it.
    pub(crate) fn parts(&mut self) -> (Regs<'_>, &mut Ctx, Gate<'_>) {
        unsafe { RawCpu::parts(self.0) }
    }
    /// `armu_cpu_run`: runs until an event, at most about `budget` instructions (0: no limit), with [`RunFlags`]. `Err` is the error of a run that did not start.
    pub fn run(&mut self, budget: u64, flags: RunFlags) -> Result<Event, Error> {
        let (mut st, cx, gate) = self.parts();
        crate::run::cpu_run(&mut st, cx, gate, budget, flags.bits()).map_err(Error::new).and_then(|raw| crate::safe::event(&raw))
    }
    /// `armu_cpu_request_stop`: the next run of the cpu ends at its first check point with `ARMU_YIELD_STOP_REQUEST`. For a stop of a run in
    /// progress, from another thread, take a [`StopHandle`] with [`Cpu::split`].
    pub fn request_stop(&self) {
        unsafe { RawCpu::shared(self.0) }.request_stop();
    }
    /// `armu_cpu_clear_exclusive`: forgets the address a load-exclusive marked, as `clrex` does (a context switch of the embedder's).
    pub fn clear_exclusive(&mut self) {
        unsafe { RawCpu::clear_monitor(self.0) }
    }
    /// `armu_sysreg_read`: the value an `mrs` of the system register `enc` reads, or `ARMU_ERR_ARG` for a register the core does not have.
    pub fn sysreg_read(&mut self, enc: u32) -> Result<u64, Error> {
        let mut v = 0;
        match unsafe { crate::api::armu_sysreg_read(self.0, enc, &mut v) } {
            ARMU_OK => Ok(v),
            code => Err(Error::new(code)),
        }
    }
    /// `armu_sysreg_write`: what an `msr` to the system register `enc` does.
    pub fn sysreg_write(&mut self, enc: u32, value: u64) -> Result<(), Error> {
        Error::check(unsafe { crate::api::armu_sysreg_write(self.0, enc, value) })
    }
    /// The address of the C object, for the functions of [`crate::ffi`]: what a [`MemHookFn`](crate::MemHookFn) is called with.
    pub fn as_raw(&self) -> *mut RawCpu {
        self.0
    }
    /// The cpu as two halves: one runs it, the other stops that run from any thread.
    pub fn split(&mut self) -> (CpuRunner<'_>, StopHandle<'_>) {
        let (st, cx, gate) = self.parts();
        (CpuRunner { st, cx, gate }, StopHandle(gate.shared()))
    }
}
impl Drop for Cpu<'_> {
    fn drop(&mut self) {
        unsafe { cpu_free(self.0) }
    }
}

// For the tests of this repository (__private): the parts of a cpu, as the core's own code takes them. Not a method of Cpu: the public
// type offers nothing that hands out the way into a run.
#[doc(hidden)]
pub fn cpu_parts<'a>(cpu: &'a mut Cpu<'_>) -> (Regs<'a>, &'a mut Ctx, Gate<'a>) {
    cpu.parts()
}

/// The half of a [`Cpu::split`] that runs the cpu and holds its registers.
pub struct CpuRunner<'a> {
    st: Regs<'a>,
    cx: &'a mut Ctx,
    gate: Gate<'a>,
}
impl CpuRunner<'_> {
    /// The registers, as [`Cpu::state`].
    pub fn state(&mut self) -> &mut CpuState {
        self.st.get()
    }
    /// A run, as [`Cpu::run`].
    pub fn run(&mut self, budget: u64, flags: RunFlags) -> Result<Event, Error> {
        crate::run::cpu_run(&mut self.st, self.cx, self.gate, budget, flags.bits()).map_err(Error::new).and_then(|raw| crate::safe::event(&raw))
    }
}
// The registers and the run's part go where the runner goes, as with the Cpu they are borrowed from; the gate is Send.
unsafe impl Send for CpuRunner<'_> {}

/// The half of a [`Cpu::split`] that any thread may hold: it stops a run of the cpu.
#[derive(Clone, Copy)]
pub struct StopHandle<'a>(&'a CpuShared);
impl StopHandle<'_> {
    /// `armu_cpu_request_stop`: the run in progress, or else the next one, ends at its next check point with `ARMU_YIELD_STOP_REQUEST`.
    pub fn request_stop(&self) {
        self.0.request_stop();
    }
}

// For the harnesses of the Kani verifier: an engine that is never freed, so that the verifier does not walk engine_free on every way out of a harness.
#[cfg(kani)]
impl RawEngine {
    pub fn model() -> &'static RawEngine {
        unsafe { engine_new(0, Geo::DEFAULT).as_ref().expect("the model allocates") }
    }
}

// For the harnesses of the Kani verifier: the shared part of a cpu that is on no engine's list, and the way into a run of it. The harnesses run one
// thread, so nothing waits for such a cpu; they avoid cpu_new, whose alignment of the allocation the verifier's solver is slow on.
#[cfg(kani)]
impl CpuShared {
    pub fn model() -> CpuShared {
        CpuShared { attn: AtomicU32::new(0), running: AtomicU32::new(0), seen: AtomicU64::new(0), passed: AtomicU64::new(0) }
    }
}
#[cfg(kani)]
impl<'a> Gate<'a> {
    pub fn model(sh: &'a CpuShared, eng: &'a RawEngine) -> Gate<'a> {
        extern crate std;
        let kept = std::boxed::Box::leak(std::boxed::Box::new(Kept::NONE));
        Gate { cpu: null_mut(), sh, kept, eng }
    }
}

// A harness for the Kani verifier (the `rust-proofs` job of `.github/workflows/ci.yml` runs it); vmem.rs has those of the memory boundary. Block and alloc_one
// are replaced by typed models there, so their calls of the allocator are not under the verifier: the Miri run of the `rust-proofs` job of `.github/workflows/ci.yml` executes them.
#[cfg(kani)]
mod proofs {
    use super::*;

    // NewLayout::like: room for cap extents with none in use, nbreakpoints breakpoints, the regions of the base; set_count, set_breakpoints and set_exec never count more than the room.
    #[kani::proof]
    #[kani::unwind(7)]
    fn a_new_layout_has_the_room_asked_for() {
        let Some(mut base) = NewLayout::empty() else { return };
        base.dlo = kani::any();
        base.hsize = kani::any();
        let Some(mut l) = NewLayout::like(&base, 4, 3) else { return };
        assert!(l.extents().is_empty() && l.room().len() == 4 && l.breakpoints().len() == 3 && l.dlo == base.dlo && l.hsize == base.hsize);
        l.set_count(kani::any());
        assert!(l.extents().len() <= 4);
        l.set_breakpoints(kani::any());
        assert!(l.breakpoints().len() <= 3);
        // the ends of the executable ranges: none in a layout made from one without, and never more than the room
        assert!(l.exec().is_empty());
        let Some(room) = l.exec_room(4) else { return };
        assert!(room.len() == 4);
        l.set_exec(kani::any());
        assert!(l.exec().len() <= 4);
        kani::cover!(l.extents().len() == 4);
    }

    // The sizes of every form of decoded pages fit each other (Geo): for each number armu_config.code_chunk_insns takes, and for no bound but
    // the 64 bits of the values. The index of a word's entry is inside the table, the chunks of a slab lie inside the slab one behind
    // the other with room for their trailers, a chunk is found again from its address, and a page of the form has as many words as a
    // page of code. No memory is touched: these are the numbers the pointer arithmetic of Page, slab_take and slab_give is made of.
    #[kani::proof]
    fn the_sizes_of_a_form_of_decoded_pages_fit_each_other() {
        let words: u32 = kani::any();
        let Some(g) = Geo::new(words) else {
            assert!(words != 0 && words != 1024 && !(words.is_power_of_two() && (32..=512).contains(&words)));
            return;
        };
        assert!(words == 0 || g.words() == words as usize);
        check_geometry::<Insn>(g);
        #[cfg(feature = "aarch32")]
        {
            assert!(Geo::HALFWORDS.positions() == 2048 && Geo::HALFWORDS.entries() == 64 && Geo::HALFWORDS.slab_chunks() == 32);
            check_geometry::<crate::a32::classes::Insn32>(Geo::HALFWORDS);
        }
    }
    fn check_geometry<I: Record>(g: Geo) {
        assert!(g.accepts::<I>() && g.positions() << I::POSITION_SHIFT == 4096);
        assert!(g.words() * g.entries() == g.positions());
        assert!(g.whole() == (g.entries() == 1));
        // Page::entry and Chunk::rec, for any word index
        let k: usize = kani::any();
        assert!((k & (g.positions() - 1)) >> g.shift() < g.entries());
        assert!((k & (!g.nmask::<I>() >> I::POSITION_SHIFT) as usize) < g.words());
        // the two give the record of the word: its chunk, and its place in the chunk
        let w = k & (g.positions() - 1);
        assert!(((w >> g.shift()) << g.shift()) + (w & (!g.nmask::<I>() >> I::POSITION_SHIFT) as usize) == w);
        if !g.whole() {
            let c: usize = kani::any();
            kani::assume(c < g.slab_chunks());
            let at = slab_at(g, c);
            assert!(at >= core::mem::size_of::<Slab>() && at % core::mem::align_of::<Rec<I>>() == 0);
            assert!(g.words() * REC + core::mem::size_of::<*mut Slab>() <= g.stride());
            assert!(at + g.stride() <= g.slab_bytes());
            assert!(slab_index(g, at) == c);
            assert!(
                g.slab_chunks() >= 2
                    && g.slab_chunks() <= 32
                    && g.full().count_ones() as usize == g.slab_chunks()
                    && g.full() & g.full().wrapping_add(1) == 0
            );
            kani::cover!(g.slab_chunks() == 32 && c == 31);
            kani::cover!(if I::POSITION_SHIFT == 2 { g.slab_chunks() == 2 } else { w == 2047 });
        }
        assert!(g.page_bytes() > core::mem::size_of::<PageBox>() && g.page_bytes() <= core::mem::size_of::<PageBox>() + PAGE_WORDS * REC);
    }

    // Chunk::at, the one way the run loop reaches a record: for any pc offset, a chunk of each size hands out a record of its own
    // (the verifier checks the pointer against the array) or the empty record, and it hands out its own exactly for the aligned
    // offsets inside it. Bound: chunks of 32 and of 64 records; the arithmetic of the other sizes is the harness above.
    #[kani::proof]
    fn a_chunk_hands_out_its_own_records_or_the_empty_one() {
        check_chunk::<Insn, 64>(if kani::any() { Geo(5) } else { Geo(6) });
        #[cfg(feature = "aarch32")]
        check_chunk::<crate::a32::classes::Insn32, 32>(Geo::HALFWORDS);
    }
    fn check_chunk<I: Record, const N: usize>(g: Geo) {
        let unit = 1u64 << I::POSITION_SHIFT;
        let recs = [const { Rec::<I>(UnsafeCell::new(core::mem::MaybeUninit::zeroed())) }; N];
        let c = Chunk { recs: recs.as_ptr(), nmask: g.nmask::<I>(), _p: PhantomData };
        let off: u64 = kani::any();
        let r = c.at(off) as *const Rec<I>;
        let inside = off % unit == 0 && off / unit < g.words() as u64;
        assert!((r == I::EMPTY_REC as *const Rec<I>) == !inside);
        let remaining = c.remaining(off);
        assert!(remaining.is_empty() == !inside);
        if inside {
            assert!(remaining.as_ptr() == r);
            assert!(remaining.len() == g.words() - (off / unit) as usize);
            assert!(r == recs.as_ptr().wrapping_add((off / unit) as usize));
        }
        assert!(!inside || c.base(0x40_0000 + off) == 0x40_0000);
        // the cursor without a chunk: the empty record for every pc
        assert!(Chunk::<I>::NONE.at(off) as *const Rec<I> == I::EMPTY_REC as *const Rec<I>);
        let empty = Chunk::<I>::NONE.remaining(off);
        assert!(empty.len() == usize::from(off == 0));
        assert!(off != 0 || empty.as_ptr() == I::EMPTY_REC as *const Rec<I>);
        let k: usize = kani::any();
        let r = c.rec(k) as *const Rec<I>;
        assert!(r == recs.as_ptr().wrapping_add(k % g.words()));
        kani::cover!(inside && off / unit == N as u64 - 1);
    }

    // Which chunk a slab hands out (slab_pick): one that is free, with its bit set after, and none exactly when the slab is full. With
    // the bit cleared again (slab_give) the slab is as before. The list of the slabs is pointers read back from allocated memory,
    // which the verifier's model of the allocator does not follow (Block above): the Miri run executes it, through every order in
    // which slabs fill and empty (crates/core/tests/safe_api.rs).
    #[kani::proof]
    fn a_slab_hands_out_a_free_chunk_until_it_is_full() {
        let words: u32 = kani::any();
        let Some(g) = Geo::new(words) else { return };
        kani::assume(!g.whole());
        let used: u32 = kani::any();
        kani::assume(used & !g.full() == 0);
        match slab_pick(g, used) {
            Some((k, after)) => {
                assert!(k < g.slab_chunks() && used & (1 << k) == 0 && after == used | 1 << k && after & !g.full() == 0);
                assert!(after & !(1u32 << k) == used);
            }
            None => assert!(used == g.full()),
        }
        kani::cover!(slab_pick(g, used).is_none());
        kani::cover!(g.slab_chunks() == 32 && slab_pick(g, used) == Some((31, u32::MAX)));
    }
}

#[cfg(all(test, not(loom), not(kani)))]
mod epoch_tests;
