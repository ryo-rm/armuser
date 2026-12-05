// The areas of the allocator of the plain module (src/area.rs), on their own: the file is compiled into this test with a memory.grow that hands
// out pieces of a zeroed range of the host, so that every address the areas use is one a native test can read and write.
#[path = "../src/area.rs"]
#[allow(dead_code)]
mod area;

use area::{class, Split, PIECE, UNIT};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_NOMEM, ARMU_OK};
use std::cell::Cell;

thread_local! {
    // The memory of the test: the next page memory.grow returns, and the page it ends at. A test runs on a thread of its own.
    static MEMORY: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

// A memory of `mib` MiB, zero as that of a new instance, never given back.
fn memory(mib: usize) {
    let layout = std::alloc::Layout::from_size_align(mib << 20, UNIT).unwrap();
    let base = unsafe { std::alloc::alloc_zeroed(layout) } as usize;
    assert!(base != 0);
    MEMORY.set((base / UNIT, (base + (mib << 20)) / UNIT));
}

fn grow(pages: usize) -> usize {
    let (next, end) = MEMORY.get();
    if pages > end - next {
        return usize::MAX;
    }
    MEMORY.set((next + pages, end));
    next
}

fn grown_end() -> usize {
    MEMORY.get().0 * UNIT
}

fn reserved(memory_mib: usize, reserve: usize) -> Split {
    memory(memory_mib);
    let mut s = Split::new(grow);
    assert_eq!(unsafe { s.reserve(reserve) }, ARMU_OK);
    assert!(s.split());
    s
}

unsafe fn bytes<'a>(p: *mut u8, n: usize) -> &'a mut [u8] {
    std::slice::from_raw_parts_mut(p, n)
}

const WORD: usize = std::mem::size_of::<usize>();

#[test]
fn a_run_that_never_reserves_stays_on_the_standard_paths_and_has_no_compact_form() {
    memory(1);
    let mut s = Split::new(grow);
    assert_eq!(unsafe { s.ready() }, ARMU_ERR_ARG);
    // The first allocation fixes the allocator the module began with.
    assert!(!s.split());
    assert_eq!(unsafe { s.reserve(1 << 20) }, ARMU_ERR_ARG);
    assert!(!s.split());
    assert_eq!(unsafe { s.ready() }, ARMU_ERR_ARG);
    assert_eq!(unsafe { s.close() }, ARMU_ERR_ARG);
    assert_eq!(s.kept_end(), 0);
    // Nothing of the areas took memory.
    assert_eq!(MEMORY.get().1 * UNIT - grown_end(), 1 << 20);
}

#[test]
fn the_reserve_is_taken_once_before_the_first_block_and_names_why_it_is_not() {
    memory(2);
    let mut s = Split::new(grow);
    assert_eq!(unsafe { s.reserve(0) }, ARMU_ERR_ARG);
    // More than the memory can grow by: nothing is reserved, and the module may still begin either way.
    assert_eq!(unsafe { s.reserve(3 << 20) }, ARMU_ERR_NOMEM);
    assert_eq!(unsafe { s.reserve(usize::MAX) }, ARMU_ERR_NOMEM);
    let before = grown_end();
    assert_eq!(unsafe { s.reserve((1 << 20) + 1) }, ARMU_OK);
    // Whole pages of the memory, right where it ended.
    assert_eq!(grown_end() - before, (1 << 20) + UNIT);
    assert_eq!(unsafe { s.reserve(1 << 20) }, ARMU_ERR_ARG);
    assert!(s.split());
    assert_eq!(unsafe { s.ready() }, ARMU_OK);
    assert_eq!(s.kept_end(), 0);
}

#[test]
fn the_kept_area_fills_from_its_low_end_and_uses_a_freed_block_before_it_moves_its_end() {
    let mut s = reserved(4, 1 << 20);
    let lo = grown_end() - (1 << 20);
    unsafe {
        let a = s.kept_alloc(100, 8, false);
        let b = s.kept_alloc(100, 8, false);
        let c = s.kept_alloc(5000, 8, true);
        assert_eq!(a as usize, lo);
        assert!(a < b && b < c);
        assert_eq!(s.kept.cur, c as usize + class(5000).unwrap().1);
        let end = s.kept.cur;
        bytes(b, 100).fill(0xa5);
        s.kept_free(b, 100, 8, false);
        // The same size class: the freed block, zero when zeros were asked for.
        let again = s.kept_alloc(97, 4, true);
        assert_eq!(again, b);
        assert!(bytes(again, 97).iter().all(|&x| x == 0));
        assert_eq!(s.kept.cur, end);
        // A block of new memory is zero without being written.
        assert!(bytes(c, 5000).iter().all(|&x| x == 0));
        assert_eq!(s.kept.live, 3);
        // Nothing grew: the reserve served it all.
        assert_eq!(grown_end(), lo + (1 << 20));
    }
}

#[test]
fn a_block_keeps_the_alignment_asked_for_and_grows_in_place_inside_its_size_class() {
    let mut s = reserved(8, 4 << 20);
    unsafe {
        for align in [1usize, 8, 16, 64, 4096, 65536] {
            for size in [1usize, 24, 300, 70000] {
                let p = s.kept_alloc(size, align, true);
                assert!(!p.is_null());
                assert_eq!(p as usize % align.max(16), 0, "{size} bytes aligned to {align}");
                bytes(p, size).fill(0x5a);
                s.kept_free(p, size, align, false);
                // The block comes back for the same request, whatever its alignment made of it.
                assert_eq!(s.kept_alloc(size, align, false), p);
                s.kept_free(p, size, align, false);
            }
        }
        assert_eq!(s.kept.live, 0);
        assert!(s.kept_fits(130, 160, 8));
        assert!(!s.kept_fits(130, 161, 8));
        assert!(!s.kept_fits(130, 160, 64));
    }
}

#[test]
fn every_size_has_a_class_that_holds_it_and_wastes_at_most_a_quarter() {
    let mut last = (0, 0);
    for n in (1..70000usize).chain([1 << 20, (1 << 20) + 1, 300 << 20, isize::MAX as usize]) {
        let (bin, size) = class(n).unwrap();
        assert!(size >= n && size % 16 == 0, "{n}");
        assert!(n <= 128 || size - n < size / 4 + 1, "{n} in {size}");
        assert_eq!(area::bin_size(bin), size);
        assert!(bin >= last.0 && size >= last.1);
        last = (bin, size);
    }
    assert!(class(isize::MAX as usize + 1).is_none());
}

#[test]
fn a_kept_area_that_outgrows_its_reserve_goes_on_and_has_no_compact_form() {
    let mut s = reserved(8, UNIT);
    unsafe {
        let a = s.kept_alloc(40000, 8, true);
        assert_eq!(s.ready(), ARMU_OK);
        let b = s.kept_alloc(40000, 8, true);
        assert!(!a.is_null() && !b.is_null());
        bytes(b, 40000).fill(1);
        assert_eq!(s.ready(), ARMU_ERR_NOMEM);
        assert_eq!(s.close(), ARMU_ERR_NOMEM);
        assert_eq!(s.kept_end(), 0);
        // The memory is spent: null, as an allocator answers.
        assert!(s.kept_alloc(16 << 20, 8, true).is_null());
        assert!(s.code_alloc(16 << 20).is_null());
    }
}

#[test]
fn the_close_waits_for_the_code_area_to_be_empty_and_then_ends_the_kept_area_at_a_page() {
    let mut s = reserved(16, 4 << 20);
    let lo = grown_end() - (4 << 20);
    unsafe {
        let keep = s.kept_alloc(3000, 8, true);
        let gone = s.kept_alloc(3000, 8, true);
        let top = s.kept_alloc(100_000, 8, true);
        bytes(keep, 3000).fill(7);
        bytes(gone, 3000).fill(8);
        bytes(top, 100_000).fill(9);
        s.kept_free(gone, 3000, 8, false);
        let code = s.code_alloc(33048);
        assert!(code as usize >= lo + (4 << 20), "the code area lies above the reserve");
        assert!(bytes(code, 33048).iter().all(|&x| x == 0));
        bytes(code, 33048).fill(0xc0);
        let filled = s.kept.cur;
        assert_eq!(s.close(), ARMU_ERR_BUSY);
        assert_eq!((s.kept_end(), s.kept.cur, s.ready()), (0, filled, ARMU_OK));
        assert_eq!(bytes(gone, 3000)[WORD], 8, "a refused close changes nothing");
        s.code_free(code, 33048, false);
        assert_eq!(s.close(), ARMU_OK);
        let end = s.kept_end();
        assert_eq!(end % UNIT, 0);
        assert!(end >= filled && end - filled < UNIT);
        // The free block is zero but for the word that links it, and the blocks in use are as they were.
        assert!(bytes(gone, class(3000).unwrap().1)[WORD..].iter().all(|&x| x == 0));
        assert!(bytes(keep, 3000).iter().all(|&x| x == 7) && bytes(top, 100_000).iter().all(|&x| x == 9));
        // Closed once: the run has its page source.
        assert_eq!(s.ready(), ARMU_ERR_ARG);
        assert_eq!(s.close(), ARMU_ERR_ARG);
        assert_eq!(s.kept_end(), end);
        // The kept area goes on: first the freed block, then what is left below its end, then pieces it grows.
        assert_eq!(s.kept_alloc(3000, 8, true), gone);
        let mut below = 0;
        loop {
            let p = s.kept_alloc(1000, 8, true) as usize;
            assert!(p != 0);
            if p >= end {
                assert!(p >= grown_end() - PIECE, "a piece grown now");
                break;
            }
            below += 1;
            assert!(p >= filled);
        }
        assert_eq!(below, (end - filled) / class(1000).unwrap().1);
        // The code area begins empty: its old block is not handed out again, as a restored instance does not have that memory.
        let fresh = s.code_alloc(33048);
        assert!(fresh != code && fresh as usize >= end);
        assert!(bytes(fresh, 33048).iter().all(|&x| x == 0));
    }
}

#[test]
fn a_block_freed_while_the_memory_is_made_small_is_zero_but_for_its_link() {
    let mut s = reserved(8, 1 << 20);
    unsafe {
        let a = s.kept_alloc(500, 8, false);
        let c = s.code_alloc(2072);
        bytes(a, 500).fill(0xee);
        bytes(c, 2072).fill(0xee);
        s.kept_free(a, 500, 8, true);
        s.code_free(c, 2072, true);
        assert!(bytes(a, 500)[WORD..].iter().all(|&x| x == 0));
        assert!(bytes(c, 2072)[WORD..].iter().all(|&x| x == 0));
        // And zero when it is handed out again.
        assert_eq!(s.code_alloc(2072), c);
        assert!(bytes(c, 2072).iter().all(|&x| x == 0));
    }
}

// A deterministic sequence, so that a failure names the same step every time.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

// The decoded code of a long run: the slabs of chunks and the pages of the core, of the two sizes one engine configuration has, taken and given
// back in no order for a few hundred thousand steps, with the invalidation of everything now and then. A freed block serves the next request
// of its size, so the area never holds more than the most blocks of each size that were alive at a time, plus the tail of each piece.
#[test]
fn the_code_area_stays_at_its_peak_over_a_long_run_of_slabs_and_pages() {
    const SLAB: usize = 33048 + 16;
    const TABLE: usize = 312 + 16;
    let mut s = reserved(96, 1 << 20);
    let above = grown_end();
    let mut rng = Rng(0x9e3779b97f4a7c15);
    let (mut slabs, mut tables): (Vec<*mut u8>, Vec<*mut u8>) = (Vec::new(), Vec::new());
    let (mut peak_slabs, mut peak_tables) = (0, 0);
    let bound = |peak_slabs: usize, peak_tables: usize| {
        let need = peak_slabs * SLAB + peak_tables * TABLE;
        // Each piece may end in a tail smaller than a slab.
        let pieces = need.div_ceil(PIECE - SLAB) + 1;
        pieces * PIECE
    };
    unsafe {
        for step in 0..400_000u32 {
            let r = rng.next();
            // The load swings between a few blocks and a few hundred, as processes come and go.
            let target = 40 + 600 * ((step / 20_000) % 2) as usize;
            let (list, size) = if r & 1 == 0 { (&mut slabs, SLAB) } else { (&mut tables, TABLE) };
            if step % 50_000 == 49_999 {
                // armu_code_invalidate of everything: every block goes back.
                for p in slabs.drain(..) {
                    s.code_free(p, SLAB, false);
                }
                for p in tables.drain(..) {
                    s.code_free(p, TABLE, false);
                }
                assert_eq!(s.code.live, 0);
            } else if list.len() < target && !(r >> 1).is_multiple_of(3) || list.is_empty() {
                let p = s.code_alloc(size);
                assert!(!p.is_null(), "step {step}");
                assert!(p as usize >= above && (p as usize).is_multiple_of(16));
                // Zero, as the core expects of calloc, although the block held something before.
                assert!(bytes(p, size).iter().step_by(509).all(|&x| x == 0), "step {step}");
                bytes(p, size).fill(step as u8 | 1);
                list.push(p);
            } else {
                let at = (r >> 8) as usize % list.len();
                let p = list.swap_remove(at);
                assert_eq!(*p, *p.add(size - 1), "the block was its owner's alone");
                s.code_free(p, size, false);
            }
            peak_slabs = peak_slabs.max(slabs.len());
            peak_tables = peak_tables.max(tables.len());
            assert!(
                grown_end() - above <= bound(peak_slabs, peak_tables),
                "step {step}: {} bytes for {peak_slabs} slabs and {peak_tables} tables",
                grown_end() - above
            );
        }
        assert!(peak_slabs > 300 && peak_tables > 300);
        // The kept area was not touched by any of it.
        assert_eq!((s.kept.live, s.kept.cur), (0, above - (1 << 20)));
        assert_eq!(s.ready(), ARMU_OK);
    }
}

#[test]
fn more_sizes_of_code_than_the_area_keeps_exact_lists_for_still_come_back() {
    let mut s = reserved(16, 1 << 20);
    unsafe {
        let sizes: Vec<usize> = (0..20).map(|k| 1000 + 48 * k).collect();
        let first: Vec<*mut u8> = sizes.iter().map(|&n| s.code_alloc(n)).collect();
        for (k, &p) in first.iter().enumerate() {
            bytes(p, sizes[k]).fill(k as u8 + 1);
        }
        for (k, &p) in first.iter().enumerate() {
            assert!(bytes(p, sizes[k]).iter().all(|&x| x == k as u8 + 1), "blocks do not overlap");
            s.code_free(p, sizes[k], false);
        }
        let end = grown_end();
        for (k, &n) in sizes.iter().enumerate().rev() {
            let p = s.code_alloc(n);
            assert!(first.contains(&p), "size {n} takes a freed block");
            assert!(bytes(p, n).iter().all(|&x| x == 0));
            let _ = k;
        }
        assert_eq!(grown_end(), end);
    }
}
