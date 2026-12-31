use super::*;
use core::sync::atomic::Ordering::AcqRel;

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
    /// # Safety
    /// Keep `n` aligned, atomically accessible pointer slots live while any layout names the table.
    /// Each published pointer, after removing any clean bit, must be null or cover a readable,
    /// writable page. Publish with release ordering. Replace a live frame only when no CPU runs.
    /// A fixed table must back each published 64 KiB piece with contiguous storage.
    pub unsafe fn from_raw(p: *const *mut u8, n: usize) -> Frames {
        // An atomic pointer has the size and the alignment of a pointer.
        Frames { p: p.cast(), n, clean: 0, fixed: false }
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

    #[inline(always)]
    fn word(&self, k: u64) -> Option<&AtomicPtr<u8>> {
        let k = usize::try_from(k).ok()?;
        if k >= self.n {
            return None;
        }
        // SAFETY: from_raw requires a live, aligned table of n atomic pointer slots.
        Some(unsafe { &*self.p.add(k) })
    }

    // A single acquire pairs with the embedder's publication. Only the clean bit can
    // change again while a CPU is running, so a lost CAS needs no retry.
    #[inline(always)]
    fn get(&self, k: u64, access: Access) -> Option<Span> {
        let word = self.word(k)?;
        let frame = word.load(Acquire);
        let bare = frame.map_addr(|a| a & !self.clean);
        if bare.is_null() {
            return None;
        }
        if access == Access::Write && frame != bare {
            let _ = word.compare_exchange(frame, bare, AcqRel, Acquire);
        }
        Some(Span { p: bare, len: PAGE })
    }

    #[inline(always)]
    pub fn frame(&self, k: u64) -> Option<Span> {
        self.get(k, Access::Read)
    }

    #[inline(always)]
    pub fn frame_to_write(&self, k: u64) -> Option<Span> {
        self.get(k, Access::Write)
    }
}

// The direct region as a running cpu keeps it: size bytes of host memory for the guest addresses [lo, lo + size). No region: size and prot 0.
#[derive(Clone, Copy)]
pub(crate) struct View {
    lo: u64,
    size: u64,
    host: *mut u8,
    prot: u32,
}
impl View {
    #[cfg(kani)]
    pub(in super::super) fn model(host: *mut u8) -> Self {
        Self { lo: kani::any(), size: kani::any(), host, prot: kani::any() }
    }

    #[cfg(kani)]
    pub(in super::super) fn bounds(&self) -> (u64, u64, u32) {
        (self.lo, self.size, self.prot)
    }

    pub(crate) const NONE: Self = Self { lo: 0, size: 0, host: core::ptr::null_mut(), prot: 0 };
    // The view of the direct region of l. A direct region whose span is shorter than its size is no region: nothing takes the fast path.
    #[inline(always)]
    pub(crate) fn of(l: &Layout) -> View {
        if l.dsize < PAGE || l.dhost.len() < l.dsize {
            return View::NONE;
        }
        View { lo: l.dlo, size: l.dsize, host: l.dhost.p, prot: l.dprot }
    }
    // The access of n <= 16 bytes at a does not take the fast path. The region size is >= 4096, so size - n cannot wrap; with no region, prot is 0
    // and the permission test fails.
    #[inline(always)]
    pub(in super::super) fn miss(&self, a: u64, n: u32, need: u32) -> bool {
        // Testing bounds first without short-circuiting takes 0.94x the time for direct scalar transfers on wasm32.
        (a.wrapping_sub(self.lo) > self.size.wrapping_sub(u64::from(n))) | (self.prot & need == 0)
    }
    #[inline(always)]
    pub(in super::super) fn read_write(&self, a: u64, n: u32) -> Option<Span> {
        let rw = ARMU_PROT_R | ARMU_PROT_W;
        if (self.prot & rw != rw) | (a.wrapping_sub(self.lo) > self.size.wrapping_sub(u64::from(n))) {
            return None;
        }
        self.range(a, n)
    }

    #[inline(always)]
    pub(in super::super) fn at(&self, a: u64, n: u32, need: u32) -> Option<Span> {
        if self.miss(a, n, need) {
            return None;
        }
        self.range(a, n)
    }

    #[inline(always)]
    fn range(&self, a: u64, n: u32) -> Option<Span> {
        if n > 16 {
            return None;
        }
        let p = self.host.wrapping_add(offset(a.wrapping_sub(self.lo)));
        Some(Span { p, len: u64::from(n) })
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
    #[cfg(kani)]
    pub(in super::super) fn model(lo: u64, table: &[AtomicPtr<u8>; 2], clean: usize) -> Self {
        Self { lo, size: 2 * PAGE, table: table.as_ptr(), clean }
    }

    pub(crate) const NONE: FrameView = FrameView { lo: 0, size: 0, table: core::ptr::null(), clean: 0 };
    // The view of the frame region of l. A table that does not have a pointer for every page of the region is no region.
    #[inline(always)]
    pub(crate) fn of(l: &Layout) -> FrameView {
        let f = l.dframes;
        if f.is_none() || length(f.n).checked_mul(PAGE) != Some(l.dsize) {
            return FrameView::NONE;
        }
        FrameView { lo: l.dlo, size: l.dsize, table: f.p, clean: f.clean }
    }
    // The host address of the n <= 16 bytes at a, when they lie in one page of the region and the page has a frame, and, for a write, the
    // page is not clean: the slow side clears the bit of a clean page before it writes (Frames::frame_to_write), so a store here never
    // reaches a frame whose bit is set. Whole addresses are compared, as on the fast path of the direct region: the region ends below 2^55,
    // so an address that passes has no tag.
    #[inline(always)]
    pub(in super::super) fn at(&self, a: u64, n: u32, access: Access) -> Option<Span> {
        let off = a.wrapping_sub(self.lo);
        let within = off & (PAGE - 1);
        if (off >= self.size) | (within + u64::from(n) > PAGE) {
            return None;
        }
        let page = offset(off >> 12);
        // SAFETY: of checks size against the live frame table. off < size puts page inside it.
        let frame = unsafe { (*self.table.add(page)).load(Acquire) };
        let bare = if access == Access::Write {
            if frame.addr() & self.clean != 0 {
                return None;
            }
            frame
        } else {
            frame.map_addr(|a| a & !self.clean)
        };
        if bare.is_null() {
            return None;
        }
        let p = bare.wrapping_add(offset(within));
        Some(Span { p, len: u64::from(n) })
    }
    // Whether a is an address of the region.
    #[inline(always)]
    pub(in super::super) fn holds(&self, a: u64) -> bool {
        a.wrapping_sub(self.lo) < self.size
    }
}

impl Mem<'_> {
    // Compiled code expects (lo, size, host address, prot) or zeroes for a frame region.
    #[cfg(feature = "aot")]
    pub fn direct_view(&self) -> (u64, u64, usize, u32) {
        if self.f.size != 0 {
            return (0, 0, 0, 0);
        }
        (self.d.lo, self.d.size, self.d.host.expose_provenance(), self.d.prot)
    }
    // jit/: the view of the frame region as (lo, size, address of the table, clean bit).
    #[cfg(feature = "aot")]
    pub fn frame_view(&self) -> (u64, u64, usize, usize) {
        (self.f.lo, self.f.size, self.f.table.expose_provenance(), self.f.clean)
    }
    pub fn stack_view(&mut self, sp: u64) {
        if let Some(stack) = self.fixed_view(sp) {
            self.d = stack;
        }
    }
    #[cfg(feature = "jit")]
    pub fn fixed_piece(&self, addr: u64) -> Option<(u64, usize)> {
        let view = self.fixed_view(addr)?;
        Some((view.lo, view.host.addr().wrapping_sub(offset(view.lo))))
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
}
