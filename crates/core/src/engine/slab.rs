use super::*;

// Where chunks come from. The engine takes the memory of chunks from the allocator in slabs of 1024 records, not chunk by
// chunk: a general allocator keeps its own words beside every block it frees, so that a thousand small blocks freed leave a thousand
// pages that are not zero, where an embedder that drops the decoded code before a snapshot (linux.h, armu_linux_drop_code_cache) wants pages
// it can leave out. A slab goes back to the allocator when its last chunk does, and a chunk that goes back to its slab is zero again:
// what is held and not in use is zero. The slabs that have a free chunk are on the list Shared::slabs; a full one is found again
// through the trailers of its chunks. All of it under mu, or with the engine to oneself (engine_free).
// Behind the header lie Geo::slab_chunks chunks, Geo::stride bytes apart: the records of a chunk, then its trailer, a pointer to the slab.
#[repr(C, align(8))]
pub(super) struct Slab {
    next: *mut Slab, // Shared::slabs, while a chunk of the slab is free
    prev: *mut Slab,
    used: u32, // bit k: the chunk k is a chunk of a page
}

// The slab bookkeeping without the memory: which chunk a slab hands out next, and where a chunk lies. The Kani harnesses check these.
// The chunk a slab with the bits `used` hands out, and its bits after: None if it has no free chunk.
pub(super) fn slab_pick(g: Geo, used: u32) -> Option<(usize, u32)> {
    let k = index((!used).trailing_zeros());
    if k >= g.slab_chunks() {
        return None;
    }
    Some((k, used | 1 << k))
}
// The bytes from the start of a slab to its chunk k.
pub(super) fn slab_at(g: Geo, k: usize) -> usize {
    core::mem::size_of::<Slab>() + k * g.stride()
}
// The chunk that lies `at` bytes behind the start of its slab.
pub(super) fn slab_index(g: Geo, at: usize) -> usize {
    (at.wrapping_sub(core::mem::size_of::<Slab>()) / g.stride()) & g.slab_chunks().wrapping_sub(1)
}

// A chunk that no page has, every record empty, from the first slab of the list or from a new one, and the bytes that took from the
// allocator. None without memory.
pub(super) unsafe fn slab_take(list: &mut *mut Slab, g: Geo) -> Option<(*mut Rec, usize)> {
    // SAFETY: Under mu the free list consists only of linked, non-full slabs of geometry g. The trailer follows the selected records.
    unsafe {
        let mut s = *list;
        let mut bytes = 0;
        if s.is_null() {
            // Zero: no chunk in use, every record of every chunk empty, alone on the list.
            s = armu_code_calloc(1, g.slab_bytes()).cast();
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
        let c = s.cast::<u8>().add(slab_at(g, k)).cast::<Rec>();
        c.add(g.words()).cast::<*mut Slab>().write(s);
        Some((c, bytes))
    }
}

// c, a chunk of slab_take with the same g that nothing can reach any more, goes back to its slab with its records empty again, and the
// slab to the allocator if that was its last chunk in use. The bytes given back to the allocator.
unsafe fn slab_give(list: &mut *mut Slab, g: Geo, c: *mut Rec) -> usize {
    // SAFETY: The withdrawn chunk still has its trailer. Its slab is linked exactly when it had space before this return.
    unsafe {
        let s = c.add(g.words()).cast::<*mut Slab>().read();
        c.cast::<u8>().write_bytes(0, g.words() * REC);
        let k = slab_index(g, c.addr().wrapping_sub(s.addr()));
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
            armu_code_free(s.cast());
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
}

// Only the slab list and compiler accounting are borrowed while code table entries are visited.
pub(super) struct Reclaim<'a> {
    pub slabs: &'a mut *mut Slab,
    #[cfg(feature = "aot")]
    pub engine: &'a RawEngine,
    #[cfg(feature = "aot")]
    pub filter: &'a mut Block<u32>,
    #[cfg(feature = "aot")]
    pub charges: &'a mut Charges,
}

impl Reclaim<'_> {
    // The retired block was detached and all running CPUs passed its stamp.
    pub(super) unsafe fn retired(&mut self, p: *mut Retired) -> usize {
        // SAFETY: The first header distinguishes page allocations from plain slot tables.
        unsafe {
            if (*p).page {
                self.page(p.cast())
            } else {
                free(p.cast());
                0
            }
        }
    }

    // The page belongs to this engine and no cursor or slot can reach it.
    pub(super) unsafe fn page(&mut self, p: *mut PageBox) -> usize {
        #[cfg(armuser_jit_trace)]
        trace::put(trace::FREE_PAGE, &[trace::id(p)]);
        // SAFETY: The page and its body are exclusively held until the final free.
        let page = unsafe { &*p };
        let g = page.geo;
        let mut bytes = g.page_bytes();
        if !g.whole() {
            // SAFETY: A chunked page has exactly entries aligned atomic pointers after its header.
            let table = unsafe { core::slice::from_raw_parts(p.add(1).cast::<AtomicPtr<Rec>>(), g.entries()) };
            for word in table {
                let chunk = word.load(Relaxed);
                if !chunk.is_null() {
                    // SAFETY: Each populated entry owns a distinct chunk from this geometry.
                    bytes += unsafe { slab_give(self.slabs, g, chunk) };
                }
            }
        }
        #[cfg(feature = "aot")]
        self.free_code(page);
        // SAFETY: No owned chunk or compiler allocation remains.
        unsafe { armu_code_free(p.cast()) };
        bytes
    }

    #[cfg(feature = "aot")]
    fn free_code(&mut self, page: &PageBox) {
        #[cfg(not(armuser_shared_memory))]
        {
            crate::jit::freed(self.engine, self.filter, self.charges, page.jit.load(Relaxed), page.mpage.load(Relaxed), page.jit_bytes.load(Relaxed));
            let bank = page.operands.load(Relaxed);
            if bank != crate::jit::EMPTY_OPERANDS.as_ptr().cast_mut() {
                // SAFETY: The withdrawn page is the sole owner of a non-sentinel bank.
                unsafe { free(bank.cast()) };
            }
        }
        #[cfg(armuser_shared_memory)]
        crate::jit::freed(self.engine, self.filter, self.charges, &page.jit, page.mpage.load(Relaxed), &page.jit_bytes);
    }
}

// Which chunk a slab hands out (slab_pick): one that is free, with its bit set after, and none exactly when the slab is full. With
// the bit cleared again (slab_give) the slab is as before. The list of the slabs is pointers read back from allocated memory,
// which the verifier's model of the allocator does not follow (Block above): the Miri run executes it, through every order in
// which slabs fill and empty (crates/core/tests/safe_api.rs).
#[cfg(kani)]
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
