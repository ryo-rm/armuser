use super::*;

// A detached page or slot table joins the retirement queue under mu with the next
// epoch as its stamp. ATTN_CODE makes each running CPU drop its cursor and
// layout at the next checkpoint, then announce that it passed this epoch.
// A stopped CPU pins nothing. The SeqCst running claim and the startup check
// in Pin::new keep a restarted CPU from reusing a page missed by collection.
// Collect after retirements outside runs, after a pass and when a run ends
// with retirements pending. A CPU retiring a page mid-instruction has yet to
// pass its stamp, so collection cannot free the page under its cursor.
// Reclaim::retired releases the chunks with the page.
// Model: proofs/core/CoreMap.tla (PageLive, SlotsLive, PagesFreed; skip_self, no_end_collect and late_pass are what goes wrong otherwise).
//
// Nothing here walks a slot table: a table has a slot per 4 KiB of the direct region, which an embedder may make as large as its address
// space, and the allocator hands the table out untouched. The decoded pages that slots hold are on the list Shared::live, each with the
// index of its slot, for what would otherwise look at every slot: an invalidation of a wide range, a region that grows, the end of the engine.

// The decoded pages and the slot tables of the engine, under mu.
pub struct Pages<'g>(pub(super) *mut Shared, pub(super) &'g RawEngine);
impl<'g> Pages<'g> {
    // Allocate an unsealed page in this engine's geometry with empty records or null chunk pointers.
    // The caller must populate it only with the matching record type and seal it before publication.
    pub fn new_page(&self) -> Option<PageBuf<'g>> {
        let g = self.1.geo;
        // SAFETY: The fixed geometry includes room for the header and body.
        let p = unsafe { armu_code_calloc(1, g.page_bytes()).cast::<PageBox>() };
        if p.is_null() {
            return None;
        }
        // SAFETY: The aligned zeroed page is exclusively owned until sealed.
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
        // SAFETY: Pages holds mu and the page uses the engine’s slab geometry.
        let (c, bytes) = unsafe { slab_take(&mut (*self.0).slabs, g) }?;
        self.1.code_cache_bytes.fetch_add(bytes, Relaxed);
        // mu keeps other writers out, and the entry was empty: the page owns the chunk from here on (Reclaim::page).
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
            // SAFETY: The table surrendered the page and its first field is the retirement link.
            unsafe { self.push(r.0.cast()) }
        }
    }
    // r, the header of a block that nothing new can reach, joins the retired ones with the next epoch.
    unsafe fn push(&self, r: *mut Retired) {
        // SAFETY: The detached header and the retirement list are exclusive under mu.
        unsafe {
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
    }
    // p leaves Shared::live.
    unsafe fn unlink(&self, p: *mut PageBox) {
        // SAFETY: The page is a live member and the guard owns its links and both neighbors.
        unsafe {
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
    }
    // The empty slot k of l, the current layout, gets the page r. Without such a slot the page is freed and the result is none.
    pub fn fill(&self, l: &Layout, k: usize, r: PageBuf<'g>) -> PageRef {
        let Some(slot) = l.slots().get(k) else { return PageRef::NONE };
        let p = r.seal().0;
        // SAFETY: The sealed buffer transfers to the live list under mu before slot publication.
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
        // SAFETY: mu stabilizes both lists. Each slot is taken exactly once before unlinking its page.
        unsafe {
            let sh = self.0;
            if to.saturating_sub(from) < length((*sh).nlive) {
                for k in from..=to {
                    let Some(slot) = usize::try_from(k).ok().and_then(|k| slots.get(k)) else { break };
                    let p = slot.take();
                    if !p.is_null() {
                        self.unlink(p);
                        self.push(p.cast());
                        went = true;
                    }
                }
                return went;
            }
            let mut p = (*sh).live;
            while !p.is_null() {
                let next = (*p).next;
                if (from..=to).contains(&length((*p).at)) {
                    if let Some(slot) = slots.get((*p).at) {
                        slot.take();
                    }
                    self.unlink(p);
                    self.push(p.cast());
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
        let r = allocate::<u8>(bytes).cast::<Retired>();
        if r.is_null() {
            return None;
        }
        Some(SlotsRef { p: r.wrapping_add(1).cast(), n })
    }
    // The direct region grows: new, which this hold of mu then installs, has a table of its own (new_slots, set_slots) that is no smaller
    // than the table of old, the current layout. The pages move to it, so that a page has one owner, and the table of old, which a cpu
    // may still read and which holds nothing now, is retired. The caller raises ATTN_CODE for every cpu before it releases mu.
    pub fn regrow(&self, old: &Layout, new: &NewLayout) {
        if old.slots.p == new.slots.p {
            return;
        }
        // SAFETY: The guard owns both tables and the live links. Only the detached old table is retired.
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
                        self.push(p.cast());
                    }
                }
                p = next;
            }
            if !old.slots.p.is_null() {
                self.push(old.slots.p.cast_mut().cast::<Retired>().sub(1));
            }
        }
    }
}
