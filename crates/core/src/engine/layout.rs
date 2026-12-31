use super::*;

// ---- layouts ----

// An immutable snapshot of the address space. Every change builds a new one (NewLayout) and publishes it (MuGuard::install).
pub struct Layout {
    pub(crate) direct_view: View,
    pub(crate) frame_view: FrameView,
    pub(super) gen: u64, // publication number, rises by one per layout
    pub dlo: u64,        // direct region [dlo, dlo + dsize); dsize = 0 when none
    pub dsize: u64,
    pub(crate) dhost: Span,     // dsize bytes; empty when the region is a frame region
    pub(crate) dframes: Frames, // the frame table of a frame region (armu_mem_map_frames): a pointer for each of its dsize / 4096 pages; none for a direct region
    pub dprot: u32,             // 0 when none: the access check fails on the prot test before the range test matters
    pub hlo: u64,               // hostcall region (HOSTCALL)
    pub hsize: u64,
    pub(super) slots: SlotsRef, // one decoded page per 4 KiB of the direct region
    ext: Block<Extent>,         // the page map: the first `next` are sorted by lo and do not overlap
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
        self.ext.get(..index(self.next)).unwrap_or(&[])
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
            // SAFETY: The layout keeps its entire initialized slot table until the reader passes the layout.
            unsafe { core::slice::from_raw_parts(self.slots.p, self.slots.n) }
        }
    }
}

// A layout and the one it replaced. Readers hold &Layout only, so the link can change under them.
pub(super) struct Node {
    pub(super) prev: *mut Node, // owned by the engine's change lock
    pub(super) l: Layout,
}

// A layout under construction: its one owner fills it. Dropped unpublished, it is freed.
pub struct NewLayout(pub(super) *mut Node);
impl NewLayout {
    // Room for cap extents (none in use yet) and nbreakpoints breakpoints (zero), the rest copied from base.
    pub(crate) fn like(base: &Layout, cap: u32, nbreakpoints: usize) -> Option<NewLayout> {
        let ext = Block::zeroed(index(cap))?;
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
        // SAFETY: alloc_one returned a fresh aligned Node.
        unsafe { n.write(Node { prev: null_mut(), l }) };
        Some(NewLayout(n))
    }
    // Every extent there is room for; set_count says how many of them count.
    pub fn room(&mut self) -> &mut [Extent] {
        &mut self.ext
    }
    pub fn set_count(&mut self, n: u32) {
        self.next = n.min(u32::try_from(self.ext.len()).unwrap_or(u32::MAX));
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
        // SAFETY: The unpublished node is owned by this NewLayout.
        unsafe { &(*self.0).l }
    }
}
impl DerefMut for NewLayout {
    fn deref_mut(&mut self) -> &mut Layout {
        // SAFETY: The exclusive owner is the only accessor before publication.
        unsafe { &mut (*self.0).l }
    }
}
impl Drop for NewLayout {
    fn drop(&mut self) {
        // SAFETY: An unpublished node has no other owners or readers.
        unsafe { free_node(self.0) }
    }
}

// The caller owns the detached node and has excluded all readers.
pub(super) unsafe fn free_node(n: *mut Node) {
    // SAFETY: The detached node is uniquely owned and allocated by alloc_one. Kani retains model storage.
    unsafe {
        core::ptr::drop_in_place(n);
        #[cfg(not(kani))]
        free(n.cast());
    }
}

// ---- host memory the engine allocated for a page map (armu_mem_map with host NULL) ----

pub(super) struct Alloc {
    pub(super) next: *mut Alloc,
    pub(super) p: *mut u8,
    pub(super) refs: u32,  // scratch of the sweep: an extent of a layout that stays names it
    pub(super) keep: bool, // not an extent's: stays until the engine is freed
}

// The extent's memory is the engine's (the token of its allocation) or the caller's.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Owner(pub(super) *mut Alloc);
impl Owner {
    pub const CALLER: Owner = Owner(null_mut());
}

// Zeroed host memory that no layout names yet. Dropped unpublished, it is freed; MuGuard::install hands it to the engine.
pub struct HostAlloc {
    pub(super) a: *mut Alloc,
    p: *mut u8,
    size: u64,
}
impl HostAlloc {
    pub(crate) fn zeroed(size: u64) -> Option<HostAlloc> {
        let n = usize::try_from(size).ok()?;
        let a = allocate::<Alloc>(1);
        let p = allocate_host(n);
        if a.is_null() || p.is_null() {
            // SAFETY: Both pointers are fresh allocations or null.
            unsafe {
                free(a.cast());
                free(p.cast());
            }
            return None;
        }
        // SAFETY: a is fresh and large enough for one Alloc.
        unsafe { a.write(Alloc { next: null_mut(), p, refs: 0, keep: false }) };
        Some(HostAlloc { a, p, size })
    }
    // For the layout that is published together with this allocation (MuGuard::install), and for nothing that outlives it.
    pub(crate) fn span(&self) -> Span {
        // SAFETY: zeroed allocated exactly size bytes, transferred together with the layout.
        unsafe { Span::from_raw(self.p, self.size) }
    }
    pub fn owner(&self) -> Owner {
        Owner(self.a)
    }
    // The memory is not an extent's (a direct region): the engine keeps it until it is freed.
    pub fn kept(self) -> HostAlloc {
        // SAFETY: The owner has not yet handed its allocation to the engine.
        unsafe { (*self.a).keep = true };
        self
    }
}
impl Drop for HostAlloc {
    fn drop(&mut self) {
        // SAFETY: The unpublished allocation and its backing store are both owned here.
        unsafe {
            free((*self.a).p.cast());
            free(self.a.cast());
        }
    }
}

// A harness for the Kani verifier (the `rust-proofs` job of `.github/workflows/ci.yml` runs it); vmem.rs has those of the memory boundary. Block and alloc_one
// are replaced by typed models there, so their calls of the allocator are not under the verifier: the Miri run of the `rust-proofs` job of `.github/workflows/ci.yml` executes them.

// NewLayout::like: room for cap extents with none in use, nbreakpoints breakpoints, the regions of the base; set_count, set_breakpoints and set_exec never count more than the room.
#[cfg(kani)]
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
