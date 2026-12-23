// Unsafe place 1 of 3 (lib.rs): guest memory. The only code that turns a guest address into a host pointer.
//
// Guest memory is host memory that other cpus (host threads) and the embedder may write at any time. It is therefore never borrowed as a slice or
// a reference: every access here is a checked read or write of an integer or a copy of bytes, by value, or an atomic operation through an Atom.
// "Vol" names that, and no more: the accesses are plain loads and stores of the host, not volatile and not atomic ones.
//   Span   a run of host bytes that a layout names: an address and a length, no access. Made from a raw pointer by the C entry (the caller's
//          memory) and by the allocator (the engine's), cut and joined by the layout edits of memory.rs, which can only shrink it or join neighbours.
//   Vol    a Span while a layout that names it is held: the accesses. Every offset is checked against the length.
//   Mem    the memory side of a running cpu: the fast path of the direct region (one unsigned range test and one permission test,
//          addr - lo <= size - n) and the door to the slow side (memory.rs), which is safe code over Vol.
//   Frames the frame table of a frame region: one pointer per page, which a running cpu loads at every access to the page.
//   Near   the pages of the page map a running cpu has looked up since its last check point: an access inside one of them is a compare of the
//          page number and a host access, without a search of the extents.
//   Atom   n bytes inside a Vol, aligned in the host: the atomic operations of the exclusive and atomic instructions.
// A plain guest access is a plain host access: two cpus that race on guest memory without the guest's atomics race in the host too. For
// the guest that is the race its own program has. For the host program it is a data race, which Rust does not define, and the one place
// the core relies on what the language leaves undefined: as an interpreter with shared guest memory does, it relies on each such access
// being the one host load, store or copy written here, the load giving each byte some value the byte held and the store writing its value,
// and on nothing else. That holds on the targets because no compiler sees both sides (the other access is another thread's run of the same
// code, on memory reached through a pointer from an atomic or a lock), and because AArch64 and the shared memory of WebAssembly define a
// racing plain access so, a wide or unaligned one possibly torn into bytes. It affects an embedder that runs cpus of one engine on several
// threads. Miri reports such a race, so the tests of the core make cpus race only through atomic instructions. The copies of armu_mem_read
// and armu_mem_write are plain too, and mem.h forbids them on bytes a running cpu accesses meanwhile. A relaxed atomic access for every
// guest access would define the race; it needs a split into bytes where the host address is not aligned, and copies of bytes.
use crate::engine::{Cursor, Geo, Layout, Pin, RawEngine};
use crate::memory::{mem_miss, mem_slow_rd, mem_slow_wr, mem_wrote, page_at};
use crate::state::*;
use core::marker::PhantomData;
use core::sync::atomic::fence;
use core::sync::atomic::Ordering::{AcqRel, Acquire, SeqCst};
use core::sync::atomic::{AtomicI16, AtomicI32, AtomicI64, AtomicI8, AtomicPtr, AtomicU16, AtomicU32, AtomicU64, AtomicU8};

mod sealed {
    pub trait Sealed {}
}
// An integer the guest loads or stores whole. Guest memory is little-endian, as is every host this builds for. Sealed: every bit pattern of an
// implementor is a value.
pub trait Scalar: Copy + sealed::Sealed {
    const N: u32;
    fn to_u64(self) -> u64;
    fn from_u64(v: u64) -> Self;
}
macro_rules! scalar { ($($t:ty),*) => { $(
    impl sealed::Sealed for $t {}
    impl Scalar for $t {
        const N: u32 = core::mem::size_of::<$t>() as u32;
        #[inline(always)] fn to_u64(self) -> u64 { self as u64 }
        #[inline(always)] fn from_u64(v: u64) -> $t { v as $t }
    }
)* } }
scalar!(u8, u16, u32, u64, i8, i16, i32);

#[inline(always)]
fn first8(b: &[u8; 16]) -> u64 {
    let [b0, b1, b2, b3, b4, b5, b6, b7, ..] = *b;
    u64::from_le_bytes([b0, b1, b2, b3, b4, b5, b6, b7])
}

// ---- Span ----

// len bytes of host memory at p. Valid from the call that gave the memory to the engine until the memory left every layout a cpu can still hold
// (mem.h: unmap, a replacing map, armu_engine_free). It grants no access by itself.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct Span {
    p: *mut u8,
    len: u64,
}
impl Span {
    #[cfg(feature = "jit")]
    pub(crate) const POINTER_OFFSET: u32 = core::mem::offset_of!(Span, p) as u32;
    pub const NONE: Span = Span { p: core::ptr::null_mut(), len: 0 };
    // p is valid for reads and writes of len bytes for as long as a layout names the span, and len fits the host's address space.
    pub unsafe fn from_raw(p: *mut u8, len: u64) -> Span {
        Span { p, len }
    }
    #[inline(always)]
    pub fn len(&self) -> u64 {
        self.len
    }
    // The host address, to compare two spans; never to access.
    #[inline(always)]
    pub fn addr(&self) -> usize {
        self.p as usize
    }
    // The len bytes at off, if they lie inside.
    #[inline(always)]
    pub fn sub(&self, off: u64, len: u64) -> Option<Span> {
        if off > self.len || len > self.len - off {
            return None;
        }
        // off <= self.len, which fits usize: the offset stays inside the memory or one past its end.
        Some(Span { p: unsafe { self.p.add(off as usize) }, len })
    }
    // Both as one, when next begins where this one ends.
    pub fn join(&self, next: &Span) -> Option<Span> {
        let len = self.len.checked_add(next.len)?;
        if usize::try_from(len).is_err() || self.p.wrapping_add(self.len as usize) != next.p {
            return None;
        }
        Some(Span { p: self.p, len })
    }
    // The span for as long as l, a layout that names it, is held.
    #[inline(always)]
    pub(crate) fn held<'a>(&self, _l: &'a Layout) -> Vol<'a> {
        Vol { s: *self, held: PhantomData }
    }
}

// ---- Frames ----

// The frame table of a frame region (mem.h, armu_mem_map_frames): one pointer per 4 KiB page of the region, to the PAGE bytes of host memory
// the page has (its frame), or null while it has none. The table and the frames are the caller's, for as long as the engine lives. The
// caller gives a page its frame while cpus run: it fills the frame, then stores the pointer (Release or stronger), and a cpu that loads
// the pointer (Acquire) finds the bytes. It takes a frame back, or gives a page another one, only while no cpu runs, so a pointer a cpu
// loaded inside an instruction is a frame until that instruction is done: nothing here keeps one longer.
// proofs/core/CoreMap.tla has the table as frm: PageIn gives a page its frame, in two steps, Evict takes it back, FAcc1 and FAcc2 are an
// access of a cpu; word_before_bytes and evict_running are the two orders that fail.
// With the clean bit (mem.h, ARMU_FRAMES_CLEAN_BIT) bit 0 of a pointer says that the page has not been stored to since the embedder set it:
// the frame is the pointer without the bit, a read uses it as it is, and a write clears the bit first (frame_to_write), so that the
// embedder knows which frames still hold what it put there. clean is the mask of that bit: 1 with it, 0 without, and then a pointer is the
// frame whatever its low bit.
#[derive(Clone, Copy)]
pub struct Frames {
    p: *const AtomicPtr<u8>,
    n: usize,
    clean: usize,
    pub(crate) fixed: bool,
}
impl Frames {
    pub const NONE: Frames = Frames { p: core::ptr::null(), n: 0, clean: 0, fixed: false };
    // p is valid for reads of n pointers for as long as a layout names the table, and every pointer of it that is not null (without its
    // clean bit, when the table has one) is to PAGE bytes valid for reads and writes until the pointer is changed to another frame, which
    // happens only while no cpu of the engine runs.
    pub unsafe fn from_raw(p: *const *mut u8, n: usize) -> Frames {
        // An atomic pointer has the size and the alignment of a pointer.
        Frames { p: p as *const AtomicPtr<u8>, n, clean: 0, fixed: false }
    }
    // The same table, whose pointers carry the clean bit.
    pub fn with_clean_bit(self) -> Frames {
        Frames { clean: 1, ..self }
    }
    pub fn has_clean_bit(&self) -> bool {
        self.clean != 0
    }
    // The pages of the table.
    #[inline(always)]
    pub fn len(&self) -> usize {
        self.n
    }
    #[inline(always)]
    pub fn is_none(&self) -> bool {
        self.n == 0
    }
    // Whether both are the same table.
    pub fn same_table(&self, other: &Frames) -> bool {
        self.p == other.p && self.n == other.n && self.clean == other.clean && self.fixed == other.fixed
    }
    // The frame of page k of the region, if the table has the page and the page has a frame. One load: a caller that needs the answer
    // twice keeps it.
    #[inline(always)]
    pub fn frame(&self, k: u64) -> Option<Span> {
        if k >= self.n as u64 {
            return None;
        }
        // k < n: the pointer is inside the table.
        let frame = unsafe { (*self.p.add(k as usize)).load(Acquire) };
        let bare = frame.map_addr(|a| a & !self.clean);
        if bare.is_null() {
            return None;
        }
        Some(Span { p: bare, len: PAGE })
    }
    // The frame of page k for a write: as frame, and a clean page is not clean any more when this returns. The bit is cleared before
    // the write is made, so an embedder that finds it set while no cpu runs knows that no store reached the frame since it set it. Only
    // the bit changes, from the frame with it to the frame without: another cpu that clears it first leaves the same pointer, and the
    // embedder changes a pointer that is not null only while no cpu runs.
    #[inline(always)]
    pub fn frame_to_write(&self, k: u64) -> Option<Span> {
        if k >= self.n as u64 {
            return None;
        }
        // k < n: the pointer is inside the table.
        let word = unsafe { &*self.p.add(k as usize) };
        let frame = word.load(Acquire);
        let bare = frame.map_addr(|a| a & !self.clean);
        if bare.is_null() {
            return None;
        }
        if frame != bare {
            let _ = word.compare_exchange(frame, bare, AcqRel, Acquire);
        }
        Some(Span { p: bare, len: PAGE })
    }
}

// ---- Vol ----

// Host bytes that may change under the reader: a Span of a held layout, or a caller's buffer.
#[derive(Clone, Copy)]
pub struct Vol<'a> {
    s: Span,
    held: PhantomData<&'a ()>,
}
impl<'a> Vol<'a> {
    // A buffer of the caller as the other end of a copy.
    pub fn of_slice(b: &'a mut [u8]) -> Vol<'a> {
        Vol { s: Span { p: b.as_mut_ptr(), len: b.len() as u64 }, held: PhantomData }
    }
    // p is valid for reads and writes of len bytes during 'a (a buffer of the C caller).
    pub unsafe fn from_raw(p: *mut u8, len: usize) -> Vol<'a> {
        Vol { s: Span { p, len: len as u64 }, held: PhantomData }
    }
    #[inline(always)]
    pub fn len(&self) -> u64 {
        self.s.len
    }
    #[inline(always)]
    pub fn sub(&self, off: u64, len: u64) -> Option<Vol<'a>> {
        Some(Vol { s: self.s.sub(off, len)?, held: PhantomData })
    }
    // The host address of the first byte, for armu_mem_host_ptr to hand to its caller (mem.h); never accessed here.
    pub fn host_addr(&self) -> *mut u8 {
        self.s.p
    }
    // Everything from off on.
    #[inline(always)]
    pub fn from(&self, off: u64) -> Option<Vol<'a>> {
        self.sub(off, self.s.len.checked_sub(off)?)
    }
    #[inline(always)]
    fn at(&self, off: u64, n: u64) -> Option<*mut u8> {
        self.s.sub(off, n).map(|s| s.p)
    }
    // One integer at off.
    #[inline(always)]
    pub fn load<T: Scalar>(&self, off: u64) -> Option<T> {
        let p = self.at(off, T::N as u64)?;
        Some(unsafe { (p as *const T).read_unaligned() })
    }
    // The first n bytes of this one into dst, or nothing if either is shorter. The two may overlap (a caller's buffer inside guest memory).
    pub fn copy_to(&self, dst: &Vol<'_>, n: u64) -> bool {
        match (self.at(0, n), dst.at(0, n)) {
            (Some(s), Some(d)) => {
                unsafe { core::ptr::copy(s, d, n as usize) };
                true
            }
            _ => false,
        }
    }
    // The first min(n, 8) bytes as a little-endian integer (what the memory hook reports), or 0 if the span is shorter.
    pub fn peek(&self, n: u32) -> u64 {
        let k = if n < 8 { n } else { 8 };
        let mut b = [0u8; 8];
        if let Some(p) = self.at(0, k as u64) {
            unsafe { core::ptr::copy_nonoverlapping(p, b.as_mut_ptr(), k as usize) };
        }
        u64::from_le_bytes(b)
    }
    // The first n bytes as the target of atomic operations: n is 1, 2, 4, 8 or 16 (two doublewords), and the host address is aligned to the unit.
    #[inline(always)]
    pub fn atom(&self, n: u32) -> Option<Atom<'a>> {
        let p = self.at(0, n as u64)?;
        Atom::new(p, n)
    }
}

// ---- Atom ----

// The read-modify-write operations of FEAT_LSE: add, bit clear, exclusive or, bit set, signed and unsigned maximum and minimum, and swap.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Rmw {
    Add,
    Clr,
    Eor,
    Set,
    Smax,
    Smin,
    Umax,
    Umin,
    Swap,
}

// n bytes of guest memory in the host, valid and aligned for sequentially consistent host atomics of the unit: n for 1, 2, 4 and 8, and 8 for the two
// doublewords of 16.
#[derive(Clone, Copy)]
pub struct Atom<'a> {
    p: *mut u8,
    n: u32,
    held: PhantomData<&'a ()>,
}
macro_rules! each_size {
    ($self:ident, $a:ident, $u:ident, $body:expr) => {
        match $self.n {
            1 => {
                #[allow(dead_code)]
                type $u = u8;
                let $a = unsafe { &*($self.p as *const AtomicU8) };
                $body
            }
            2 => {
                #[allow(dead_code)]
                type $u = u16;
                let $a = unsafe { &*($self.p as *const AtomicU16) };
                $body
            }
            4 => {
                #[allow(dead_code)]
                type $u = u32;
                let $a = unsafe { &*($self.p as *const AtomicU32) };
                $body
            }
            _ => {
                #[allow(dead_code)]
                type $u = u64;
                let $a = unsafe { &*($self.p as *const AtomicU64) };
                $body
            }
        }
    };
}
macro_rules! rmw_of {
    ($self:ident, $op:ident, $v:ident, $unsigned:ty, $signed:ty, $u:ty, $s:ty) => {{
        let (a, sa) = unsafe { (&*($self.p as *const $unsigned), &*($self.p as *const $signed)) };
        let v = $v as $u;
        (match $op {
            Rmw::Add => a.fetch_add(v, SeqCst),
            Rmw::Clr => a.fetch_and(!v, SeqCst),
            Rmw::Eor => a.fetch_xor(v, SeqCst),
            Rmw::Set => a.fetch_or(v, SeqCst),
            Rmw::Smax => sa.fetch_max(v as $s, SeqCst) as $u,
            Rmw::Smin => sa.fetch_min(v as $s, SeqCst) as $u,
            Rmw::Umax => a.fetch_max(v, SeqCst),
            Rmw::Umin => a.fetch_min(v, SeqCst),
            Rmw::Swap => a.swap(v, SeqCst),
        }) as u64
    }};
}
impl<'a> Atom<'a> {
    #[inline(always)]
    fn new(p: *mut u8, n: u32) -> Option<Atom<'a>> {
        let unit = match n {
            1 | 2 | 4 | 8 => n as usize,
            16 => 8,
            _ => return None,
        };
        if p as usize & (unit - 1) != 0 {
            return None;
        }
        Some(Atom { p, n, held: PhantomData })
    }
    // Of two doublewords: the lower (0) or the upper one. Of anything else: itself.
    #[inline(always)]
    pub fn half(&self, k: u32) -> Atom<'a> {
        if self.n != 16 {
            return *self;
        }
        Atom { p: if k == 0 { self.p } else { self.p.wrapping_add(8) }, n: 8, held: PhantomData }
    }
    // The operations below act on the lower doubleword of a 16-byte target; take a half first.
    #[inline(always)]
    #[allow(clippy::unnecessary_cast)] // each_size! expands the body for u64 too
    pub fn load(&self) -> u64 {
        each_size!(self, a, U, a.load(SeqCst) as u64)
    }
    #[inline(always)]
    pub fn store(&self, v: u64) {
        each_size!(self, a, U, a.store(v as U, SeqCst))
    }
    // Compare and swap of the low n bytes of expect and v: the value the memory held, and whether it was replaced.
    #[inline(always)]
    #[allow(clippy::unnecessary_cast)] // each_size! expands the body for u64 too
    pub fn cas(&self, expect: u64, v: u64) -> (u64, bool) {
        each_size!(
            self,
            a,
            U,
            match a.compare_exchange(expect as U, v as U, SeqCst, SeqCst) {
                Ok(x) => (x as u64, true),
                Err(x) => (x as u64, false),
            }
        )
    }
    // One atomic read-modify-write with the low n bytes of v: the value the memory held, zero-extended.
    #[inline(always)]
    pub fn rmw(&self, op: Rmw, v: u64) -> u64 {
        match self.n {
            1 => rmw_of!(self, op, v, AtomicU8, AtomicI8, u8, i8),
            2 => rmw_of!(self, op, v, AtomicU16, AtomicI16, u16, i16),
            4 => rmw_of!(self, op, v, AtomicU32, AtomicI32, u32, i32),
            _ => rmw_of!(self, op, v, AtomicU64, AtomicI64, u64, i64),
        }
    }
}

#[cfg(armuser_test_entries)]
pub(crate) static SCALAR_HELPERS: AtomicU32 = AtomicU32::new(0);

// ---- Mem ----

// The direct region as a running cpu keeps it: size bytes of host memory for the guest addresses [lo, lo + size). No region: size and prot 0.
#[derive(Clone, Copy)]
pub(crate) struct View {
    lo: u64,
    size: u64,
    host: *mut u8,
    prot: u32,
}
impl View {
    pub(crate) const NONE: Self = Self { lo: 0, size: 0, host: core::ptr::null_mut(), prot: 0 };
    // The view of the direct region of l. A direct region whose span is shorter than its size is no region: nothing takes the fast path.
    #[inline(always)]
    pub(crate) fn of(l: &Layout) -> View {
        if l.dhost.len() < l.dsize {
            return View::NONE;
        }
        View { lo: l.dlo, size: l.dsize, host: l.dhost.p, prot: l.dprot }
    }
    // The access of n <= 16 bytes at a does not take the fast path. The region size is >= 4096, so size - n cannot wrap; with no region, prot is 0
    // and the permission test fails.
    #[inline(always)]
    fn miss(&self, a: u64, n: u32, need: u32) -> bool {
        (a.wrapping_sub(self.lo) > self.size.wrapping_sub(n as u64)) | ((self.prot & need) == 0)
    }
    // After !miss(a, n, _) for n <= 16: n bytes inside the region.
    #[inline(always)]
    unsafe fn at(&self, a: u64) -> *mut u8 {
        self.host.add((a - self.lo) as usize)
    }
}

// The frame region as a running cpu keeps it: the table, and the guest addresses [lo, lo + size) it stands for, size = 4096 times the
// pointers of the table. No such region: size 0. The table is the caller's until the engine is freed (Frames), so the view of a layout
// is good for as long as the cpu exists.
#[derive(Clone, Copy)]
pub(crate) struct FrameView {
    lo: u64,
    size: u64,
    table: *const AtomicPtr<u8>,
    clean: usize, // Frames::clean
}
impl FrameView {
    pub(crate) const NONE: FrameView = FrameView { lo: 0, size: 0, table: core::ptr::null(), clean: 0 };
    // The view of the frame region of l. A table that does not have a pointer for every page of the region is no region.
    #[inline(always)]
    pub(crate) fn of(l: &Layout) -> FrameView {
        let f = l.dframes;
        if f.is_none() || (f.n as u64).checked_mul(PAGE) != Some(l.dsize) {
            return FrameView::NONE;
        }
        FrameView { lo: l.dlo, size: l.dsize, table: f.p, clean: f.clean }
    }
    // The host address of the n <= 16 bytes at a, when they lie in one page of the region and the page has a frame, and, for a write, the
    // page is not clean: the slow side clears the bit of a clean page before it writes (Frames::frame_to_write), so a store here never
    // reaches a frame whose bit is set. Whole addresses are compared, as on the fast path of the direct region: the region ends below 2^55,
    // so an address that passes has no tag.
    #[inline(always)]
    fn at(&self, a: u64, n: u32, write: bool) -> Option<*mut u8> {
        let off = a.wrapping_sub(self.lo);
        let within = off & (PAGE - 1);
        if (off >= self.size) | (within > PAGE - n as u64) {
            return None;
        }
        // off < size = 4096 * the pointers of the table: the pointer is inside the table.
        let frame = unsafe { (*self.table.add((off >> 12) as usize)).load(Acquire) };
        let bits = frame.addr();
        if (bits & !self.clean == 0) | (write & (bits & self.clean != 0)) {
            return None;
        }
        // A frame is PAGE bytes, and within + n <= PAGE.
        Some(unsafe { frame.map_addr(|a| a & !self.clean).add(within as usize) })
    }
    // Whether a is an address of the region.
    #[inline(always)]
    fn holds(&self, a: u64) -> bool {
        a.wrapping_sub(self.lo) < self.size
    }
}

// One page of the page map as a running cpu remembers it: the page number (guest address >> 12) and the PAGE bytes of host memory that the
// extent of a layout had for it, with the permission of the table that holds the entry. NO_PAGE: nothing; no address has that page number.
#[derive(Clone, Copy)]
#[repr(C)]
struct NearPage {
    page: u64,
    host: *mut u8,
}
const NO_PAGE: u64 = u64::MAX;
pub(crate) const NEAR: usize = 64;
// jit/: compiled code reads the tables as the interpreter does, an entry of NEAR_ENTRY bytes with the page number at 0 and
// the host address at 8.
#[cfg(feature = "aot")]
pub(crate) const NEAR_ENTRY: usize = core::mem::size_of::<NearPage>();
#[cfg(feature = "aot")]
const _: () = assert!(core::mem::offset_of!(NearPage, page) == 0 && core::mem::offset_of!(NearPage, host) == 8 && NEAR_ENTRY == 16);

// The pages remembered for one kind of access, one slot per page number modulo NEAR.
//
// What makes an entry safe to use is the pin (engine.rs): the memory a layout names stays while a running cpu may hold that layout, which is
// until the cpu's next check point, whichever layout it loaded in between. So Mem fills the table from the layout published last (learn)
// and empties it at every check point (checkpoint). The changes that take a page or a permission away (an unmap, a map over a mapping, a
// protect that removes a right) wait for a check point of every running cpu before they return (memory.rs, edit), so no entry is used
// after such a call has returned; the changes that only add do not wait, and an entry they leave behind names memory and a right that
// the new layout has too.
// The tables belong to the cpu (Remembered, in the Kept of engine.rs) and outlive a run, so that a short run
// does not refill their 2 KiB. A cpu that does not run is not waited for, so a run takes the tables over only if the layout it loads at its
// start (Pin::new, under the running flag) is the one under which they were filled (Remembered::start): no layout was published in
// between, so nothing a table names was freed, and a change published from here on waits for this run as for any other. Any other
// layout empties them, also one that only added: a run does not look at what changed. (The attention word would not do instead: a
// change publishes its layout before it raises the word, and a run that starts in between is not waited for.)
// proofs/core/CoreMap.tla has the tables as th[c].nr and th[c].nw with the generation th[c].ng: SLay keeps or empties them, Check fills
// them, CA2 empties them; the mutations keep_near (tables that survive the check point), kept_any_layout (tables taken over on any
// layout) and near_unwatched (tables taken over by a run with a hook) show what goes wrong otherwise.
#[repr(transparent)]
struct Near([NearPage; NEAR]);
impl Near {
    const EMPTY: Near = Near([NearPage { page: NO_PAGE, host: core::ptr::null_mut() }; NEAR]);
    // The host address of the n <= 16 bytes at a, when the page of a is remembered and the bytes end inside it.
    #[inline(always)]
    fn at(&self, a: u64, n: u32) -> Option<*mut u8> {
        let e = &self.0[(a >> 12) as usize & (NEAR - 1)];
        let off = a & (PAGE - 1);
        if (e.page != a >> 12) | (off > PAGE - n as u64) {
            return None;
        }
        // The entry holds a page: host is PAGE bytes, and off + n <= PAGE.
        Some(unsafe { e.host.add(off as usize) })
    }
    // Remember host, PAGE bytes or more, as the page with the number page. A shorter span is not remembered.
    #[inline(always)]
    fn put(&mut self, page: u64, host: Span) {
        if page == NO_PAGE || host.len() < PAGE {
            return;
        }
        self.0[page as usize & (NEAR - 1)] = NearPage { page, host: host.p };
    }
}

// What a cpu remembers of the page map: the pages for loads and for stores, and the generation of the layout its pin held when a page
// was last added (the head of Near). A table that holds a page was filled under the layout the pin holds now: a check point, the one
// place where the pin moves, empties both. used = a table may hold a page.
pub struct Remembered {
    rd: Near,
    wr: Near,
    gen: u64,
    used: bool,
    #[cfg(feature = "aot")]
    code: JitCode,
    #[cfg(feature = "aot")]
    code_used: bool,
    // jit/: with shared memory, the cpu's counts of its entries into pages without compiled code (jit/heat.rs). Kept from run to run and
    // across check points.
    #[cfg(all(feature = "jit", armuser_shared_memory))]
    heat: crate::jit::Heat,
}

// jit/: the decoded pages of the page map that compiled code may continue in without the run loop, one slot per page number
// modulo JIT_CODE, an entry of NEAR_ENTRY bytes with the page number at 0 and the address of the decoded page at 8. Only the page the cursor
// of the run loop is in enters it (jit/mod.rs, enter), so it holds pages that the code table held when this cpu read them from it, after the
// test of the right to execute (memory.rs, fetch_slow), since its last check point. It is emptied where the cursor's page is given up:
// at every check point, which takes the attention bits that announce a retired page or a lost right to execute, and at the start of a
// run that does not keep the page its last run ended in (engine.rs, Pin::new). So a page it holds is not freed while it holds it, and
// compiled code, which polls the attention word before each transfer, never continues in a page after the change that dropped it
// or took its right to execute away has been noted.
#[cfg(feature = "aot")]
#[derive(Clone, Copy)]
#[repr(C)]
struct CodePage {
    page: u64,
    pg: usize,
}
#[cfg(feature = "aot")]
const _: () =
    assert!(core::mem::offset_of!(CodePage, page) == 0 && core::mem::offset_of!(CodePage, pg) == 8 && core::mem::size_of::<CodePage>() == NEAR_ENTRY);
#[cfg(feature = "aot")]
pub(crate) const JIT_CODE: usize = 1024;
#[cfg(feature = "aot")]
#[repr(transparent)]
struct JitCode([CodePage; JIT_CODE]);
#[cfg(feature = "aot")]
impl JitCode {
    const EMPTY: JitCode = JitCode([CodePage { page: NO_PAGE, pg: 0 }; JIT_CODE]);
}

impl Remembered {
    pub const NONE: Remembered = Remembered {
        rd: Near::EMPTY,
        wr: Near::EMPTY,
        gen: 0,
        used: false,
        #[cfg(feature = "aot")]
        code: JitCode::EMPTY,
        #[cfg(feature = "aot")]
        code_used: false,
        #[cfg(all(feature = "jit", armuser_shared_memory))]
        heat: crate::jit::Heat::EMPTY,
    };
    // jit/: the run gives up the page its cursor was in (Pin::new, and every check point through forget).
    #[cfg(feature = "aot")]
    pub(crate) fn forget_code(&mut self) {
        if self.code_used {
            self.code = JitCode::EMPTY;
            self.code_used = false;
        }
    }
    // A run starts on the layout of generation gen: the tables stay if they were filled under that layout, and a run with a hook
    // starts with none, because the hook is told of every access to the page map.
    #[inline(always)]
    fn start(&mut self, gen: u64, hook: bool) {
        if self.used && (self.gen != gen || hook) {
            self.forget();
        }
    }
    // Out of line: rare.
    #[cold]
    #[inline(never)]
    fn forget(&mut self) {
        if self.used {
            self.rd = Near::EMPTY;
            self.wr = Near::EMPTY;
            self.used = false;
        }
        #[cfg(feature = "aot")]
        self.forget_code();
    }
}

pub struct Mem<'r> {
    pin: Pin<'r>,
    pub cx: &'r mut Ctx,
    d: View,
    f: FrameView,
    #[cfg(feature = "aot")]
    view_gen: u64,
    // jit/: with shared memory, the worker the run is on (jit/mod.rs, Worker): asked of the host at the first entry into compiled code.
    #[cfg(all(feature = "aot", armuser_shared_memory))]
    worker: Option<Option<crate::jit::Worker>>,
}

impl<'r> Mem<'r> {
    // For a cpu whose run has begun: cx.hook is that of the run.
    pub fn new(mut pin: Pin<'r>, cx: &'r mut Ctx) -> Mem<'r> {
        let d = pin.layout().direct_view;
        let gen = pin.layout().gen();
        pin.near().start(gen, cx.hook.is_some());
        let f = pin.layout().frame_view;
        Mem {
            pin,
            cx,
            d,
            f,
            #[cfg(feature = "aot")]
            view_gen: gen,
            #[cfg(all(feature = "aot", armuser_shared_memory))]
            worker: None,
        }
    }
    // A check point of the run loop: the pin moves to the layout published last, and the view follows. It takes the cursor of the run loop,
    // cur, by exclusive reference: no page and no chunk of it is held across (Pin::checkpoint), and the loop goes on with the empty chunk;
    // the result is the attention word the check point took. The remembered pages go first: from here on the memory of a layout that
    // was replaced may be freed.
    #[inline(always)]
    pub fn checkpoint(&mut self, cur: &mut Cursor<'_>) -> u32 {
        self.forget();
        let attn = self.pin.checkpoint(cur);
        #[cfg(feature = "aot")]
        {
            self.view_gen = self.pin.layout().gen();
        }
        self.d = self.pin.layout().direct_view;
        self.f = self.pin.layout().frame_view;
        attn
    }
    // Out of line: a check point is rare, and the run loop stays as small as it is without the tables.
    #[cold]
    #[inline(never)]
    fn forget(&mut self) {
        self.pin.near().forget();
    }
    #[inline(always)]
    fn cached(&mut self, a: u64, n: u32, need: u32) -> Option<*mut u8> {
        let kept = self.pin.near();
        if need == ARMU_PROT_W {
            kept.wr.at(a, n)
        } else {
            kept.rd.at(a, n)
        }
    }
    // The access of n <= 16 bytes at a missed the direct region and the remembered pages: look the page up in the layout published last
    // and remember it, when the access lies in one page of the page map that grants need (ARMU_PROT_R or ARMU_PROT_W). The host address of
    // the bytes, or None: the slow side then makes the access or the fault. A run with a hook remembers nothing, because the hook is
    // told of every access to the page map.
    #[cold]
    #[inline(never)]
    fn learn(&mut self, a: u64, n: u32, need: u32) -> Option<*mut u8> {
        if self.cx.hook.is_some() || (a & (PAGE - 1)) > PAGE - n as u64 {
            return None;
        }
        let host = page_at(self.pin.latest(), a, need)?;
        let gen = self.pin.layout().gen();
        let kept = self.pin.near();
        kept.used = true;
        kept.gen = gen;
        let near = if need == ARMU_PROT_W { &mut kept.wr } else { &mut kept.rd };
        near.put(a >> 12, host);
        near.at(a, n)
    }
    // The host address of the n <= 16 bytes at a, an address outside the direct region, in a remembered page or one that can be remembered.
    #[inline(always)]
    fn near(&mut self, a: u64, n: u32, need: u32) -> Option<*mut u8> {
        match self.cached(a, n, need) {
            None => self.learn(a, n, need),
            p => p,
        }
    }
    // A store of n bytes at a through a remembered page is done: what a store on the slow side does next (memory.rs, invalidate_pages: the
    // store, the fence, then nlive). Decoded code of the page goes, if the page map has any.
    #[inline(always)]
    fn stored(&self, a: u64, n: u32) {
        let e = self.pin.engine();
        fence(SeqCst);
        if e.nlive.load(SeqCst) != 0 {
            mem_wrote(e, a, n);
        }
    }
    // The form of the decoded pages of the engine (engine.rs, Geo::chunk).
    #[inline(always)]
    pub fn geo(&self) -> Geo {
        self.pin.engine().geo()
    }
    // The layout of the last check point.
    #[inline(always)]
    pub fn layout(&self) -> &Layout {
        self.pin.layout()
    }
    // Inside an instruction: the layout published last (layout.load(Acquire)).
    #[inline(always)]
    pub fn latest(&self) -> &Layout {
        self.pin.latest()
    }
    // Inside an instruction: the layout published last, with the view reloaded from it (the direct region may have grown), and the rest of the cpu.
    #[inline(always)]
    pub fn reload(&mut self) -> (&Layout, &mut Ctx, &'r RawEngine) {
        let l = self.pin.latest();
        #[cfg(feature = "aot")]
        {
            self.view_gen = l.gen();
        }
        self.d = l.direct_view;
        self.f = l.frame_view;
        (l, &mut *self.cx, self.pin.engine())
    }
    #[inline(always)]
    pub fn engine(&self) -> &'r RawEngine {
        self.pin.engine()
    }
    #[cfg(feature = "aot")]
    pub(crate) fn view_gen(&self) -> u64 {
        self.view_gen
    }
    // jit/: the view of the direct region as (lo, size, host address, prot), and the address of the attention word.
    #[cfg(feature = "aot")]
    pub fn direct_view(&self) -> (u64, u64, usize, u32) {
        if self.f.size != 0 {
            return (0, 0, 0, 0);
        }
        (self.d.lo, self.d.size, self.d.host as usize, self.d.prot)
    }
    // jit/: the view of the frame region as (lo, size, address of the table, clean bit).
    #[cfg(feature = "aot")]
    pub fn frame_view(&self) -> (u64, u64, usize, usize) {
        (self.f.lo, self.f.size, self.f.table as usize, self.f.clean)
    }
    fn fixed_view(&self, addr: u64) -> Option<View> {
        let f = self.layout().dframes;
        if !f.fixed || (self.f.lo | self.f.size) & 65535 != 0 || !self.f.holds(addr) {
            return None;
        }
        let lo = addr & !65535;
        let host = f.frame((lo - self.f.lo) / PAGE)?.p;
        Some(View { lo, size: 65536, host, prot: self.layout().dprot })
    }
    pub fn stack_view(&mut self, sp: u64) {
        if let Some(stack) = self.fixed_view(sp) {
            self.d = stack;
        }
    }
    #[cfg(feature = "jit")]
    pub fn fixed_piece(&self, addr: u64) -> Option<(u64, usize)> {
        let view = self.fixed_view(addr)?;
        Some((view.lo, view.host.addr().wrapping_sub(view.lo as usize)))
    }
    #[cfg(feature = "aot")]
    pub fn attn_addr(&self) -> usize {
        self.pin.attn_addr()
    }
    // jit/: the addresses of the remembered pages for loads and for stores, and of the engine's count of decoded pages of the page map,
    // which a store through a remembered page tests (stored).
    #[cfg(feature = "aot")]
    pub fn near_addrs(&mut self) -> (usize, usize, usize, usize) {
        let nlive = &self.pin.engine().nlive as *const AtomicU32 as usize;
        let kept = self.pin.near();
        ((&raw mut kept.rd) as usize, (&raw mut kept.wr) as usize, nlive, &kept.code as *const JitCode as usize)
    }
    #[cfg(feature = "aot")]
    pub fn jit_extents(&mut self) -> (usize, u32) {
        let ext = self.pin.layout().extents();
        if cfg!(armuser_shared_memory) || self.cx.hook.is_some() || ext.is_empty() {
            return (0, 0);
        }
        let view = (ext.as_ptr() as usize, ext.len() as u32);
        let gen = self.pin.layout().gen();
        let kept = self.pin.near();
        kept.gen = gen;
        kept.used = true;
        view
    }
    // jit/: the page the cursor of the run loop is in now, a page of the page map with the number page, enters the table of
    // Remembered::code. pg is its address (engine.rs, PageHead::addr).
    #[cfg(feature = "aot")]
    pub fn jit_code_put(&mut self, page: u64, pg: usize) {
        let kept = self.pin.near();
        kept.code_used = true;
        kept.code.0[page as usize & (JIT_CODE - 1)] = CodePage { page, pg };
    }
    // jit/: with shared memory, the cpu's counts of its entries into pages (jit/heat.rs).
    #[cfg(all(feature = "jit", armuser_shared_memory))]
    pub fn jit_heat(&mut self) -> &mut crate::jit::Heat {
        &mut self.pin.near().heat
    }
    // jit/: the worker of the run, None on a worker without compiled code.
    #[cfg(all(feature = "aot", armuser_shared_memory))]
    pub fn jit_worker(&mut self) -> Option<crate::jit::Worker> {
        let pin = &self.pin;
        *self.worker.get_or_insert_with(|| crate::jit::Worker::here(pin.engine()))
    }
    // Whether a check point is due (Pin::attention).
    #[inline(always)]
    pub fn attention(&self) -> bool {
        self.pin.attention()
    }
    // The run answers the stop request that was pending at its start.
    pub(crate) fn take_stop(&self) {
        self.pin.take_stop()
    }

    // The accesses below test the direct region and then, where that misses, the frame region, both inline: a frame region carries a
    // whole guest as a direct region does, so its accesses are as frequent and get the inline test too. The frame arm sits behind the miss of the direct region, so an engine with a direct
    // region runs no instruction of the frame arm up to its access, and an engine with a frame region pays one test that always
    // fails.
    // A store to a frame drops no decoded code, as one to the direct region drops none (mem.h).
    //
    // The integer of n = 1, 2, 4 or 8 bytes at a into v, zero-extended. False with cx.fault set when the access faults.
    #[inline(never)]
    fn far_ld(&mut self, a: u64, n: u32, v: &mut u64) -> bool {
        #[cfg(armuser_test_entries)]
        SCALAR_HELPERS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        if let Some(p) = self.near(a, n, ARMU_PROT_R) {
            *v = unsafe {
                match n {
                    1 => p.read() as u64,
                    2 => (p as *const u16).read_unaligned() as u64,
                    4 => (p as *const u32).read_unaligned() as u64,
                    _ => (p as *const u64).read_unaligned(),
                }
            };
            return true;
        }
        let mut b = [0u8; 16];
        let ok = mem_slow_rd(self, a, n, &mut b);
        *v = first8(&b);
        ok
    }
    // The low n = 1, 2, 4 or 8 bytes of v to a.
    #[inline(never)]
    fn far_st(&mut self, a: u64, n: u32, v: u64) -> bool {
        #[cfg(armuser_test_entries)]
        SCALAR_HELPERS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        if let Some(p) = self.near(a, n, ARMU_PROT_W) {
            unsafe {
                match n {
                    1 => p.write(v as u8),
                    2 => (p as *mut u16).write_unaligned(v as u16),
                    4 => (p as *mut u32).write_unaligned(v as u32),
                    _ => (p as *mut u64).write_unaligned(v),
                }
            }
            self.stored(a, n);
            return true;
        }
        let [b0, b1, b2, b3, b4, b5, b6, b7] = v.to_le_bytes();
        mem_slow_wr(self, a, &[b0, b1, b2, b3, b4, b5, b6, b7, 0, 0, 0, 0, 0, 0, 0, 0], n)
    }
    // n <= 16 bytes at a into the first bytes of out.
    #[inline(never)]
    fn far_rdn(&mut self, a: u64, n: u32, out: &mut [u8; 16]) -> bool {
        if let Some(p) = self.near(a, n, ARMU_PROT_R) {
            unsafe { core::ptr::copy_nonoverlapping(p, out.as_mut_ptr(), n as usize) };
            return true;
        }
        mem_slow_rd(self, a, n, out)
    }
    // The first n <= 16 bytes of src to a.
    #[inline(never)]
    fn far_wrn(&mut self, a: u64, src: &[u8; 16], n: u32) -> bool {
        if let Some(p) = self.near(a, n, ARMU_PROT_W) {
            unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), p, n as usize) };
            self.stored(a, n);
            return true;
        }
        mem_slow_wr(self, a, src, n)
    }
    // A pair of integers of n = 4 or 8 bytes whose 2 n bytes missed as one access (they end outside the region, or lie in two frames):
    // each as an access of its own, the lower address first.
    #[inline(never)]
    fn far_ld2(&mut self, a: u64, n: u32, v: &mut [u64; 2]) -> bool {
        let [x, y] = v;
        self.ld_n(a, n, x) && self.ld_n(a.wrapping_add(n as u64), n, y)
    }
    #[inline(never)]
    fn far_st2(&mut self, a: u64, n: u32, x: u64, y: u64) -> bool {
        self.st_n(a, n, x) && self.st_n(a.wrapping_add(n as u64), n, y)
    }
    // ld and st for far_ld2 and far_st2, with the size, 4 or 8, as a value.
    #[inline(always)]
    fn ld_n(&mut self, a: u64, n: u32, v: &mut u64) -> bool {
        let p = if self.d.miss(a, n, ARMU_PROT_R) {
            let Some(p) = self.f.at(a, n, false) else { return self.far_ld(a, n, v) };
            p
        } else {
            unsafe { self.d.at(a) }
        };
        *v = unsafe {
            match n {
                4 => (p as *const u32).read_unaligned() as u64,
                _ => (p as *const u64).read_unaligned(),
            }
        };
        true
    }
    #[inline(always)]
    fn st_n(&mut self, a: u64, n: u32, v: u64) -> bool {
        let p = if self.d.miss(a, n, ARMU_PROT_W) {
            let Some(p) = self.f.at(a, n, true) else { return self.far_st(a, n, v) };
            p
        } else {
            unsafe { self.d.at(a) }
        };
        unsafe {
            match n {
                4 => (p as *mut u32).write_unaligned(v as u32),
                _ => (p as *mut u64).write_unaligned(v),
            }
        }
        true
    }

    // Load one integer. None with cx.fault set when the access faults.
    #[inline(always)]
    pub fn ld<T: Scalar>(&mut self, a: u64) -> Option<T> {
        let p = if !self.d.miss(a, T::N, ARMU_PROT_R) {
            unsafe { self.d.at(a) }
        } else if let Some(p) = self.f.at(a, T::N, false) {
            p
        } else if let Some(p) = self.cached(a, T::N, ARMU_PROT_R) {
            p
        } else {
            let mut v = 0u64;
            return if self.far_ld(a, T::N, &mut v) { Some(T::from_u64(v)) } else { None };
        };
        Some(unsafe { (p as *const T).read_unaligned() })
    }

    // Store one integer. False with cx.fault set when the access faults; nothing is written then.
    #[inline(always)]
    pub fn st<T: Scalar>(&mut self, a: u64, val: T) -> bool {
        if self.d.miss(a, T::N, ARMU_PROT_W) {
            if let Some(p) = self.f.at(a, T::N, true) {
                unsafe { (p as *mut T).write_unaligned(val) };
                return true;
            }
            if let Some(p) = self.cached(a, T::N, ARMU_PROT_W) {
                unsafe { (p as *mut T).write_unaligned(val) };
                self.stored(a, T::N);
                return true;
            }
            return self.far_st(a, T::N, val.to_u64());
        }
        unsafe { (self.d.at(a) as *mut T).write_unaligned(val) };
        true
    }

    // Load the integers at a and behind it, of 4 or 8 bytes each: one range test and, in a frame region, one frame for the two, where
    // two ld take two of each. None with cx.fault set when one of them faults.
    #[inline(always)]
    pub fn ld2<T: Scalar>(&mut self, a: u64) -> Option<(T, T)> {
        if self.d.miss(a, 2 * T::N, ARMU_PROT_R) {
            if let Some(p) = self.f.at(a, 2 * T::N, false) {
                // 2 N bytes at p.
                return Some(unsafe { ((p as *const T).read_unaligned(), (p.add(T::N as usize) as *const T).read_unaligned()) });
            }
            let mut v = [0u64; 2];
            return if self.far_ld2(a, T::N, &mut v) { Some((T::from_u64(v[0]), T::from_u64(v[1]))) } else { None };
        }
        // After !miss for 2 N bytes.
        Some(unsafe {
            let p = self.d.at(a);
            ((p as *const T).read_unaligned(), (p.add(T::N as usize) as *const T).read_unaligned())
        })
    }

    // Store x at a and y behind it, integers of 4 or 8 bytes. False with cx.fault set when one of them faults: x is written then, if
    // the fault is that of y.
    #[inline(always)]
    pub fn st2<T: Scalar>(&mut self, a: u64, x: T, y: T) -> bool {
        if self.d.miss(a, 2 * T::N, ARMU_PROT_W) {
            if let Some(p) = self.f.at(a, 2 * T::N, true) {
                // 2 N bytes at p.
                unsafe {
                    (p as *mut T).write_unaligned(x);
                    (p.add(T::N as usize) as *mut T).write_unaligned(y);
                }
                return true;
            }
            return self.far_st2(a, T::N, x.to_u64(), y.to_u64());
        }
        // After !miss for 2 N bytes.
        unsafe {
            let p = self.d.at(a);
            (p as *mut T).write_unaligned(x);
            (p.add(T::N as usize) as *mut T).write_unaligned(y);
        }
        true
    }

    // Read n <= 16 bytes; the rest of the result is zero.
    #[inline(always)]
    pub fn rdn(&mut self, a: u64, n: u32) -> Option<[u8; 16]> {
        let n = if n > 16 { 16 } else { n };
        let mut out = [0u8; 16];
        if self.d.miss(a, n, ARMU_PROT_R) {
            if let Some(p) = self.f.at(a, n, false) {
                unsafe { core::ptr::copy_nonoverlapping(p, out.as_mut_ptr(), n as usize) };
                return Some(out);
            }
            return if self.far_rdn(a, n, &mut out) { Some(out) } else { None };
        }
        unsafe { core::ptr::copy_nonoverlapping(self.d.at(a), out.as_mut_ptr(), n as usize) };
        Some(out)
    }

    // Write the first n <= 16 bytes of src.
    #[inline(always)]
    pub fn wrn(&mut self, a: u64, src: &[u8; 16], n: u32) -> bool {
        let n = if n > 16 { 16 } else { n };
        if self.d.miss(a, n, ARMU_PROT_W) {
            if let Some(p) = self.f.at(a, n, true) {
                unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), p, n as usize) };
                return true;
            }
            return self.far_wrn(a, src, n);
        }
        unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), self.d.at(a), n as usize) };
        true
    }

    // The target at p, the host address of the n bytes at a, or None with cx.fault set: host memory that is not aligned where the guest
    // address is cannot take a host atomic.
    #[inline(always)]
    fn atom_at(&mut self, p: *mut u8, a: u64, n: u32) -> Option<Atom<'_>> {
        let t = Atom::new(p, n);
        if t.is_none() {
            self.cx.fault = Fault { code: ARMU_FAULT_ALIGN, addr: a, size: n };
        }
        t
    }

    // The n bytes at a as the target of atomic operations, or None with cx.fault set. n is 1, 2, 4, 8 or 16; the access never crosses a page, since the
    // instructions refuse an address that is not aligned to n. need is ARMU_PROT_R or ARMU_PROT_W. val is the data of a store, which the memory hook
    // reports. Host memory that is not aligned where the guest address is cannot take a host atomic: ARMU_FAULT_ALIGN. After storing, call wrote.
    #[inline(always)]
    pub fn atom(&mut self, a: u64, n: u32, need: u32, val: u64) -> Option<Atom<'_>> {
        self.atom_told(a, n, need, Some(val))
    }
    // As atom, for the check of an access that the instruction then does not make (a store-exclusive whose monitor does not hold the
    // address): the same faults, and the memory hook is not told.
    #[inline(always)]
    pub fn atom_unused(&mut self, a: u64, n: u32, need: u32) -> bool {
        self.atom_told(a, n, need, None).is_some()
    }
    // told: the data the memory hook reports for the access (0 for a load), or None for an access the hook is not told of.
    #[inline(always)]
    fn atom_told(&mut self, a: u64, n: u32, need: u32, told: Option<u64>) -> Option<Atom<'_>> {
        if n > 16 {
            return mem_miss(self, a, n, need, told);
        }
        if self.d.miss(a, n, need) {
            // A frame region grants reads and writes (memory.rs, frames_layout): need is not looked at.
            let Some(p) = self.f.at(a, n, need == ARMU_PROT_W) else { return mem_miss(self, a, n, need, told) };
            return self.atom_at(p, a, n);
        }
        let p = unsafe { self.d.at(a) };
        self.atom_at(p, a, n)
    }

    // The slow side of atom_rw: the memory hook sees a read, then a write.
    #[inline(never)]
    fn far_atom_rw(&mut self, a: u64, n: u32, val: u64) -> Option<Atom<'_>> {
        mem_miss(self, a, n, ARMU_PROT_R, Some(0))?;
        mem_miss(self, a, n, ARMU_PROT_W, Some(val))
    }

    // As atom, for an operation that reads and writes (an atomic read-modify-write, a compare and swap): the memory must grant both.
    // One range test and, in a frame region, one frame, where probe and atom take two of each.
    #[inline(always)]
    pub fn atom_rw(&mut self, a: u64, n: u32, val: u64) -> Option<Atom<'_>> {
        if n > 16 {
            return self.far_atom_rw(a, n, val);
        }
        if self.d.miss(a, n, ARMU_PROT_R) | self.d.miss(a, n, ARMU_PROT_W) {
            let Some(p) = self.f.at(a, n, true) else { return self.far_atom_rw(a, n, val) };
            return self.atom_at(p, a, n);
        }
        let p = unsafe { self.d.at(a) };
        self.atom_at(p, a, n)
    }

    // Whether n <= 16 bytes at a can be accessed, with cx.fault set when not (cache maintenance by address). No access is made, so the
    // memory hook is not told.
    #[inline(always)]
    pub fn probe(&mut self, a: u64, n: u32, need: u32) -> bool {
        if n > 16 || self.d.miss(a, n, need) {
            return (n <= 16 && self.f.at(a, n, false).is_some()) || mem_miss(self, a, n, need, None).is_some();
        }
        true
    }

    // A store through atom(a, n, ARMU_PROT_W, ..) is done: decoded code of the page map that it overlaps goes. After the store, not in atom:
    // a cpu that decodes the page between an earlier invalidation and the store would keep the old instruction.
    #[inline(always)]
    pub fn wrote(&mut self, a: u64, n: u32) {
        // In a frame the store drops no decoded code, as in the direct region.
        if self.d.miss(a, n, ARMU_PROT_W) && !self.f.holds(a) {
            mem_wrote(self.pin.engine(), a, n);
        }
    }
}

// Host memory for the harnesses of the Kani verifier: the last len bytes of an object, so that an access past the end of the span leaves the object,
// which the verifier reports.
#[cfg(kani)]
pub fn model_span<const N: usize>(object: &mut [u8; N], len: u64) -> Span {
    assert!(len <= N as u64);
    Span { p: unsafe { object.as_mut_ptr().add(N - len as usize) }, len }
}

// Harnesses for the Kani verifier (the `rust-proofs` job of `.github/workflows/ci.yml` runs them). Kani checks every pointer offset and access against the object it was derived from, so
// a harness that runs an access over every input proves that the access stays inside the span; the assertions add what the result must be. These are
// the harnesses of the memory boundary: every host pointer the core makes from a guest address is made in this file. memory.rs computes on top of them in safe code
// (which span, which offset), which the C++ unit tests and Miri test. What the harnesses of Near assume and do not prove is that a remembered
// page is still memory: that is the contract of the pin (the head of Near), which proofs/core/CoreMap.tla checks.
#[cfg(kani)]
mod proofs {
    use super::*;
    use crate::engine::{CpuShared, Gate};

    const N: usize = 32;

    // Span::sub and Span::join: a part lies inside the whole at the offset asked, and exists exactly when it fits; two spans join exactly when the
    // second begins where the first ends, into one that covers both.
    #[kani::proof]
    fn a_part_of_a_span_lies_inside_it() {
        let mut object = [0u8; N];
        let whole = model_span(&mut object, kani::any_where(|&len: &u64| len <= N as u64));
        let (off, len): (u64, u64) = (kani::any(), kani::any());
        let fits = off <= whole.len() && len <= whole.len() - off;
        match whole.sub(off, len) {
            Some(part) => {
                assert!(fits && part.len() == len && part.p == unsafe { whole.p.add(off as usize) });
                let rest = whole.sub(off + len, whole.len() - off - len).expect("the rest of the span");
                let both = part.join(&rest).expect("neighbours join");
                assert!(both.p == part.p && both.len() == whole.len() - off);
                kani::cover!(len == N as u64);
            }
            None => assert!(!fits),
        }
    }

    // Vol: every access over a span of any length up to 32 bytes, at any offset and of any size, stays inside the span or is refused, and is refused
    // exactly when it does not fit. Atomics are refused also for a host address that is not aligned to their unit.
    #[kani::proof]
    #[kani::unwind(34)]
    fn an_access_stays_inside_its_span() {
        let (mut object, mut other) = ([0u8; N], [0u8; N]);
        let len: u64 = kani::any_where(|&len: &u64| len <= N as u64);
        let v = Vol { s: model_span(&mut object, len), held: PhantomData };
        let (off, n): (u64, u64) = (kani::any(), kani::any());
        let fits = |n: u64| off <= len && n <= len - off;
        match kani::any::<u8>() {
            0 => assert!(v.load::<u64>(off).is_some() == fits(8)),
            1 => assert!(v.load::<u8>(off).is_some() == fits(1)),
            2 => assert!(v.load::<u32>(off).is_some() == fits(4)),
            3 => assert!(v.load::<u16>(off).is_some() == fits(2)),
            4 => {
                // out of the span and into it; the other end is a buffer of the caller
                let buf = Vol::of_slice(&mut other);
                let ok = if kani::any() { v.copy_to(&buf, n) } else { buf.copy_to(&v, n) };
                assert!(ok == (n <= len));
            }
            5 => drop(v.peek(kani::any())),
            6 => {
                if let Some(part) = v.sub(off, n) {
                    assert!(fits(n) && part.len() == n);
                    assert!(part.from(0).is_some_and(|p| p.len() == n));
                    assert!(n == 0 || part.load::<u8>(n - 1).is_some());
                }
            }
            _ => {
                let n: u32 = kani::any();
                if let Some(t) = v.from(off).and_then(|p| p.atom(n)) {
                    assert!(fits(n as u64) && (n == 1 || n == 2 || n == 4 || n == 8 || n == 16));
                    assert!(t.p == unsafe { v.s.p.add(off as usize) } && t.p as usize % (if n == 16 { 8 } else { n as usize }) == 0);
                    let (lo, hi) = (t.half(0), t.half(1));
                    match kani::any::<u8>() {
                        0 => drop(lo.load()),
                        1 => hi.store(kani::any()),
                        2 => drop(hi.cas(kani::any(), kani::any())),
                        _ => drop(lo.rmw(Rmw::Add, kani::any())),
                    }
                    kani::cover!(n == 16);
                }
            }
        }
    }

    // Any view a cpu can hold: none (size and prot 0), or a region of whole pages that does not wrap (memory.rs, direct_layout, refuses any other).
    fn any_view(host: *mut u8) -> View {
        let d = View { lo: kani::any(), size: kani::any(), host, prot: kani::any() };
        kani::assume(if d.size == 0 { d.prot == 0 } else { d.size >= PAGE && d.prot != 0 && d.prot <= 7 && d.lo.checked_add(d.size).is_some() });
        d
    }

    // View::miss, for a region of any size and an access of n <= 16 bytes at any address, both ways: the access takes the fast path if and only if its n
    // bytes lie wholly inside the region and the region holds the permission asked. With no region nothing takes the fast path.
    #[kani::proof]
    fn fast_path_is_exactly_the_region() {
        let d = any_view(core::ptr::null_mut());
        let (a, n, need): (u64, u32, u32) = (kani::any(), kani::any(), kani::any());
        kani::assume(n <= 16);
        let inside = d.size >= n as u64 && a >= d.lo && a - d.lo <= d.size - n as u64;
        assert!(!d.miss(a, n, need) == (inside && d.prot & need != 0));
        kani::cover!(!d.miss(a, n, ARMU_PROT_R) && n == 16);
        kani::cover!(d.miss(a, n, ARMU_PROT_R) && inside);
    }

    // Top-byte ignore is done on the miss side only (memory.rs, untag). For a region that ends below 2^55 that loses nothing: an address that takes the fast
    // path there has no tag, so both sides translate the same address. A region placed higher is refused (memory.rs, direct_layout).
    #[kani::proof]
    fn fast_path_address_has_no_tag() {
        let d = any_view(core::ptr::null_mut());
        kani::assume(d.size != 0 && d.lo + d.size < 1 << 55);
        let (a, n): (u64, u32) = (kani::any(), kani::any());
        kani::assume(n <= 16);
        if !d.miss(a, n, kani::any()) {
            assert!(a >> 55 == 0);
        }
        kani::cover!(!d.miss(a, n, ARMU_PROT_R));
    }

    // The miss side for the harness below: the access faults. The real one is safe code that the C++ unit tests and Miri test.
    fn miss_rd(_m: &mut Mem, _a: u64, _n: u32, _out: &mut [u8; 16]) -> bool {
        false
    }
    fn miss_wr(_m: &mut Mem, _a: u64, _src: &[u8; 16], _n: u32) -> bool {
        false
    }
    fn miss_atom<'m>(_m: &'m mut Mem, _a: u64, _n: u32, _need: u32, _told: Option<u64>) -> Option<Atom<'m>> {
        None
    }
    // The page map for the harnesses below: no page, so a cpu remembers only what a harness puts into its tables.
    fn miss_page(_l: &Layout, _a: u64, _need: u32) -> Option<Span> {
        None
    }
    fn wrote_nothing(_e: &RawEngine, _a: u64, _n: u32) {}

    // Mem::ld, st, ld2, st2, rdn, wrn, atom, atom_unused, atom_rw and probe on the fast path, over a region that is exactly one page of host memory at any
    // guest address: every byte read or written, and every byte an atomic operation touches, is inside that page. rdn and wrn take any n
    // (they clamp it to 16).
    #[kani::proof]
    #[kani::unwind(4)]
    #[kani::stub(crate::memory::mem_slow_rd, miss_rd)]
    #[kani::stub(crate::memory::mem_slow_wr, miss_wr)]
    #[kani::stub(crate::memory::mem_miss, miss_atom)]
    #[kani::stub(Mem::cached, Mem::empty_page_map)]
    #[kani::stub(Mem::near, Mem::empty_page_map)]
    fn fast_access_stays_in_the_region() {
        let eng = RawEngine::model();
        let (sh, mut cx) = (CpuShared::model(), Ctx::new());
        let Some(mut running) = Gate::model(&sh, eng).enter() else { return };
        let mut m = Mem::new(Pin::new(&mut running).0, &mut cx);
        let mut page = [0u8; PAGE as usize];
        m.d = any_view(page.as_mut_ptr());
        kani::assume(m.d.size == PAGE);
        let (d, a): (View, u64) = (m.d, kani::any());
        match kani::any::<u8>() {
            0 => drop(m.ld::<u64>(a)),
            1 => drop(m.ld::<u8>(a)),
            2 => drop(m.st::<u32>(a, kani::any())),
            3 => drop(m.st::<u16>(a, kani::any())),
            4 => drop(m.rdn(a, kani::any())),
            5 => drop(m.wrn(a, &[0u8; 16], kani::any())),
            // a pair in the region is one access; one that ends outside it is two, and the half outside faults here
            6 => assert!(m.ld2::<u64>(a).is_some() == !d.miss(a, 16, ARMU_PROT_R)),
            7 => assert!(m.st2::<u32>(a, kani::any(), kani::any()) == !d.miss(a, 8, ARMU_PROT_W)),
            _ => {
                let (n, need): (u32, u32) = (kani::any(), kani::any());
                kani::assume(n == 1 || n == 2 || n == 4 || n == 8 || n == 16);
                kani::assume(need == ARMU_PROT_R || need == ARMU_PROT_W);
                assert!(m.probe(a, n, need) == !d.miss(a, n, need));
                let unused = m.atom_unused(a, n, need); // the check alone answers as the access does
                let both = kani::any();
                if let Some(t) = if both { m.atom_rw(a, n, 0) } else { m.atom(a, n, need, 0) } {
                    assert!(both || unused);
                    assert!(!both || d.prot & 3 == 3);
                    assert!(t.p == unsafe { page.as_mut_ptr().add((a - d.lo) as usize) });
                    drop(t.half(0).load());
                    t.half(1).store(kani::any());
                    kani::cover!(n == 16);
                    kani::cover!(both);
                }
            }
        }
    }

    // The direct and frame harnesses set only the running CPU's views; its published layout and both
    // remembered-page tables stay empty. Check the real fallback separately so the verifier need not
    // expand both 64-entry tables at every access.
    impl Mem<'_> {
        fn empty_page_map(&mut self, _a: u64, n: u32, need: u32) -> Option<*mut u8> {
            assert!(self.pin.latest().extents().is_empty() && self.cx.hook.is_none() && !self.pin.near().used);
            assert!(n <= 16 && (need == ARMU_PROT_R || need == ARMU_PROT_W));
            None
        }
    }

    #[kani::proof]
    #[kani::unwind(4)]
    fn an_empty_page_map_cannot_remember_a_page() {
        let eng = RawEngine::model();
        let (sh, mut cx) = (CpuShared::model(), Ctx::new());
        let Some(mut running) = Gate::model(&sh, eng).enter() else { return };
        let mut m = Mem::new(Pin::new(&mut running).0, &mut cx);
        let a = kani::any();
        let n = kani::any_where(|&n: &u32| n <= 16);
        let need = if kani::any() { ARMU_PROT_R } else { ARMU_PROT_W };
        // Both tables stay empty after a miss, including when the other half of a pair looks up another page.
        let slot = kani::any_where(|&i: &usize| i < NEAR);
        let empty = |m: &mut Mem| {
            let kept = m.pin.near();
            let [r, w] = [kept.rd.0[slot], kept.wr.0[slot]];
            !kept.used && r.page == NO_PAGE && r.host.is_null() && w.page == NO_PAGE && w.host.is_null()
        };
        let gen = m.pin.near().gen;
        assert!(empty(&mut m));
        assert!(m.near(a, n, need).is_none());
        assert!(empty(&mut m) && m.pin.near().gen == gen);
        kani::cover!(n == 16 && need == ARMU_PROT_R && a & (PAGE - 1) == PAGE - 16);
        kani::cover!(n == 0 && need == ARMU_PROT_W);
    }

    // FrameView::at, the one place that turns a guest address into a host address through a frame table, and Mem::ld, st, ld2, st2, rdn,
    // wrn, atom, atom_rw and probe through it. Bound: a region of two pages at any page-aligned guest address below 2^55 (memory.rs, frames_layout, refuses any
    // other), with or without the clean bit, each page with a frame of its own (clean or not, where the table has the bit) or with none, and
    // an access of n <= 16 bytes at any address. Assumed: the table has a pointer for every page of the region and a pointer that is not
    // null without its clean bit is to PAGE bytes aligned to 2 (Frames::from_raw, mem.h). Proved: the load of the pointer stays inside the
    // table, a read gets a host address if and only if its bytes lie in one page of the region that has a frame, a write if and only if
    // that page is besides not clean, the address is that of the same offset in the frame without the bit, every byte read or written is
    // inside the frame (the verifier checks each access against the object), a pair that lies in two frames is two accesses, each in its
    // own frame, and an address that passes has no tag, so the slow side, which removes the tag first, finds the same page for it.
    #[kani::proof]
    #[kani::unwind(4)]
    #[kani::stub(crate::memory::mem_slow_rd, miss_rd)]
    #[kani::stub(crate::memory::mem_slow_wr, miss_wr)]
    #[kani::stub(crate::memory::mem_miss, miss_atom)]
    #[kani::stub(Mem::cached, Mem::empty_page_map)]
    #[kani::stub(Mem::near, Mem::empty_page_map)]
    fn frame_access_stays_in_the_frame_of_its_page() {
        let eng = RawEngine::model();
        let (sh, mut cx) = (CpuShared::model(), Ctx::new());
        let Some(mut running) = Gate::model(&sh, eng).enter() else { return };
        let mut m = Mem::new(Pin::new(&mut running).0, &mut cx);
        let (mut first, mut second) = ([0u16; PAGE as usize / 2], [0u16; PAGE as usize / 2]);
        let clean: usize = if kani::any() { 1 } else { 0 };
        // A frame, clean or not where the table has the bit, or none.
        let word = |frame: *mut u8| match kani::any::<u8>() {
            0 => core::ptr::null_mut(),
            1 if clean != 0 => frame.map_addr(|a| a | 1),
            _ => frame,
        };
        let (f0, f1) = (first.as_mut_ptr() as *mut u8, second.as_mut_ptr() as *mut u8);
        let table = [AtomicPtr::new(word(f0)), AtomicPtr::new(word(f1))];
        let lo: u64 = kani::any();
        kani::assume(lo & (PAGE - 1) == 0 && lo < (1 << 55) - 2 * PAGE);
        m.f = FrameView { lo, size: 2 * PAGE, table: table.as_ptr(), clean };
        let f = m.f;
        let (a, n): (u64, u32) = (kani::any(), kani::any());
        kani::assume(n <= 16);
        let off = a.wrapping_sub(lo);
        let word_of = |off: u64| if off < PAGE { table[0].load(Acquire) } else { table[1].load(Acquire) };
        let frame_of = |off: u64| word_of(off).map_addr(|a| a & !clean);
        let frame = frame_of(off);
        // The n bytes at off, an offset from lo, lie in one page of the region that has a frame, and for a write a frame that is not clean.
        let in_frame = |off: u64, n: u64| off < 2 * PAGE && (off & (PAGE - 1)) + n <= PAGE && !frame_of(off).is_null();
        let writable = |off: u64, n: u64| in_frame(off, n) && word_of(off).addr() & clean == 0;
        let inside = in_frame(off, n as u64);
        let write: bool = kani::any();
        match f.at(a, n, write) {
            Some(p) => {
                assert!(inside && (!write || writable(off, n as u64)) && a >> 55 == 0 && p == unsafe { frame.add((off & (PAGE - 1)) as usize) })
            }
            None => assert!(!inside || (write && !writable(off, n as u64))),
        }
        assert!(f.holds(a) == (off < 2 * PAGE));
        match kani::any::<u8>() {
            0 => assert!(m.ld::<u64>(a).is_some() == f.at(a, 8, false).is_some()),
            1 => drop(m.ld::<u8>(a)),
            2 => assert!(m.st::<u32>(a, kani::any()) == f.at(a, 4, true).is_some()),
            3 => drop(m.st::<u16>(a, kani::any())),
            4 => drop(m.rdn(a, kani::any())),
            5 => drop(m.wrn(a, &[0u8; 16], kani::any())),
            6 => {
                assert!(m.ld2::<u64>(a).is_some() == (in_frame(off, 8) && in_frame(off.wrapping_add(8), 8)));
                kani::cover!(off == PAGE - 8 && in_frame(off, 8) && in_frame(PAGE, 8));
            }
            7 => assert!(m.st2::<u32>(a, kani::any(), kani::any()) == (writable(off, 4) && writable(off.wrapping_add(4), 4))),
            _ => {
                let need: u32 = kani::any();
                kani::assume(n == 1 || n == 2 || n == 4 || n == 8 || n == 16);
                kani::assume(need == ARMU_PROT_R || need == ARMU_PROT_W);
                assert!(m.probe(a, n, need) == inside);
                let rw: bool = kani::any();
                if let Some(t) = if rw { m.atom_rw(a, n, 0) } else { m.atom(a, n, need, 0) } {
                    assert!(
                        inside
                            && ((!rw && need == ARMU_PROT_R) || writable(off, n as u64))
                            && t.p == unsafe { frame.add((off & (PAGE - 1)) as usize) }
                    );
                    drop(t.half(0).load());
                    t.half(1).store(kani::any());
                    kani::cover!(n == 16);
                }
            }
        }
        kani::cover!(inside && n == 16 && off == 2 * PAGE - 16);
        kani::cover!(off < 2 * PAGE && frame.is_null());
        kani::cover!(inside && clean != 0 && !writable(off, n as u64));
    }

    // Frames::frame and frame_to_write over a table of two pages with or without the clean bit: both answer the frame without the bit, or
    // None for a page that has none or lies outside the table, and after frame_to_write the pointer is that frame without the bit; frame
    // changes nothing.
    #[kani::proof]
    fn a_write_clears_the_clean_bit_and_keeps_the_frame() {
        let (mut first, mut second) = ([0u16; 4], [0u16; 4]);
        let clean: bool = kani::any();
        let word = |frame: *mut u8| match kani::any::<u8>() {
            0 => core::ptr::null_mut(),
            1 if clean => frame.map_addr(|a| a | 1),
            _ => frame,
        };
        let (f0, f1) = (first.as_mut_ptr() as *mut u8, second.as_mut_ptr() as *mut u8);
        let table = [AtomicPtr::new(word(f0)), AtomicPtr::new(word(f1))];
        let raw = unsafe { Frames::from_raw(table.as_ptr() as *const *mut u8, 2) };
        let frames = if clean { raw.with_clean_bit() } else { raw };
        let k: u64 = kani::any();
        let before = if k < 2 { table[k as usize].load(Acquire) } else { core::ptr::null_mut() };
        let bare = before.map_addr(|a| a & !(clean as usize));
        let read = frames.frame(k);
        assert!(read.map(|s| s.p) == (!bare.is_null()).then_some(bare));
        if k < 2 {
            assert!(table[k as usize].load(Acquire) == before);
        }
        let written = frames.frame_to_write(k);
        assert!(written.map(|s| s.p) == (!bare.is_null()).then_some(bare));
        if k < 2 {
            assert!(table[k as usize].load(Acquire) == bare);
        }
        kani::cover!(clean && k < 2 && before != bare && !bare.is_null());
    }

    // Near::put and Near::at, for a span of any length up to a page under any page number, and an access of n <= 16 bytes at any address:
    // a span shorter than a page is not remembered, and the access gets a host address if and only if its page number is the one remembered
    // and its n bytes end inside the page; the address is then that of the same offset in the page.
    #[kani::proof]
    fn a_remembered_page_answers_for_its_own_addresses_only() {
        let mut object = [0u8; PAGE as usize];
        let len: u64 = kani::any_where(|&len: &u64| len <= PAGE);
        let host = model_span(&mut object, len);
        let (page, a, n): (u64, u64, u32) = (kani::any(), kani::any(), kani::any());
        kani::assume(n <= 16);
        let mut near = Near::EMPTY;
        assert!(near.at(a, n).is_none());
        near.put(page, host);
        let inside = len == PAGE && a >> 12 == page && (a & (PAGE - 1)) + n as u64 <= PAGE;
        match near.at(a, n) {
            Some(p) => assert!(inside && p == unsafe { host.p.add((a & (PAGE - 1)) as usize) }),
            None => assert!(!inside),
        }
        kani::cover!(inside && n == 16 && a & (PAGE - 1) == PAGE - 16);
    }

    // Mem::ld, st, rdn and wrn outside the direct region, for a cpu that remembers one page of host memory under any page number, for loads,
    // for stores or for both: every byte read or written is inside that page (the verifier checks each access against the object), and
    // an access that the page does not answer for goes to the slow side. The page map has no page here, so nothing else is remembered.
    #[kani::proof]
    #[kani::unwind(4)]
    #[kani::stub(crate::memory::mem_slow_rd, miss_rd)]
    #[kani::stub(crate::memory::mem_slow_wr, miss_wr)]
    #[kani::stub(crate::memory::mem_wrote, wrote_nothing)]
    #[kani::stub(crate::memory::page_at, miss_page)]
    fn near_access_stays_in_the_remembered_page() {
        let eng = RawEngine::model();
        let (sh, mut cx) = (CpuShared::model(), Ctx::new());
        let Some(mut running) = Gate::model(&sh, eng).enter() else { return };
        let mut m = Mem::new(Pin::new(&mut running).0, &mut cx);
        let mut page = [0u8; PAGE as usize];
        let (number, a): (u64, u64) = (kani::any(), kani::any());
        if kani::any() {
            m.pin.near().rd.put(number, model_span(&mut page, PAGE));
        }
        if kani::any() {
            m.pin.near().wr.put(number, model_span(&mut page, PAGE));
        }
        let (reads, writes) = (m.pin.near().rd.at(a, 8).is_some(), m.pin.near().wr.at(a, 4).is_some());
        match kani::any::<u8>() {
            0 => assert!(m.ld::<u64>(a).is_some() == reads),
            1 => drop(m.ld::<u8>(a)),
            2 => assert!(m.st::<u32>(a, kani::any()) == writes),
            3 => drop(m.st::<u16>(a, kani::any())),
            4 => drop(m.rdn(a, kani::any())),
            _ => drop(m.wrn(a, &[0u8; 16], kani::any())),
        }
        kani::cover!(reads && a & (PAGE - 1) == PAGE - 8);
    }
}

#[cfg(feature = "aarch32")]
impl Mem<'_> {
    // A single page needs just one ARM rights byte, even for an unaligned
    // transfer. The pinned views alone never grant Linux guest access.
    #[inline(always)]
    pub(crate) fn arm_scalar(&mut self, addr: u32, bytes: &mut [u8], write: bool) -> bool {
        if !matches!(bytes.len(), 1 | 2 | 4) {
            return false;
        }
        let a = u64::from(addr);
        let n = bytes.len() as u32;
        if a & (PAGE - 1) > PAGE - u64::from(n) {
            return false;
        }
        let need = if write { ARMU_PROT_W } else { ARMU_PROT_R };
        let p = if !self.d.miss(a, n, need) {
            unsafe { self.d.at(a) }
        } else if let Some(p) = self.f.at(a, n, write) {
            p
        } else if let Some(p) = self.near(a, n, need) {
            p
        } else {
            return false;
        };
        if self.engine().denied(a, 1, need).is_some() {
            return false;
        }
        // Each view covers all bytes, disjoint from the interpreter's scratch.
        let scratch = bytes.as_mut_ptr();
        let (src, dst) = if write { (scratch, p) } else { (p, scratch) };
        unsafe {
            match n {
                1 => dst.write(src.read()),
                2 => dst.cast::<u16>().write_unaligned(src.cast::<u16>().read_unaligned()),
                _ => dst.cast::<u32>().write_unaligned(src.cast::<u32>().read_unaligned()),
            }
        }
        true
    }
}

#[cfg(all(test, feature = "aarch32"))]
#[test]
fn arm_narrow_transfers_remember_read_and_write_pages_separately() {
    use crate::a32::Access;
    use crate::engine::{ArmEngine, RawCpu};
    use crate::Prot;

    let e = ArmEngine::new_a32().unwrap();
    e.map(0x1000, PAGE, Prot::R | Prot::W).unwrap();
    let cpu = e.new_a32_cpu().unwrap();
    // This test owns the idle cpu for the lifetime of the pin.
    let (_, cx, gate) = unsafe { RawCpu::parts(cpu.as_raw()) };
    let mut running = gate.enter().unwrap();
    let mut m = Mem::new(Pin::new(&mut running).0, cx);
    m.access(0x1fff, &mut [42], Access::Write).unwrap();
    assert!(m.cached(0x1fff, 1, ARMU_PROT_W).is_some());
    assert!(m.cached(0x1fff, 1, ARMU_PROT_R).is_none());
    let mut bytes = [0; 2];
    m.read(0x1ffe, &mut bytes).unwrap();
    assert_eq!(bytes, [0, 42]);
    assert!(m.cached(0x1ffe, 2, ARMU_PROT_R).is_some());
    assert!(m.cached(0x1fff, 2, ARMU_PROT_W).is_none());
}
