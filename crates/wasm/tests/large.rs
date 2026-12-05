// The large path of the allocator of the plain module (src/large.rs), on its own: the file is compiled into this test with a memory.grow that hands
// out pieces of a zeroed range of the host, so that every address the blocks use is one a native test can read and write.
#[path = "../src/large.rs"]
#[allow(dead_code)]
mod large;

use large::{Large, PAGE};
use std::cell::Cell;

thread_local! {
    // The next page memory.grow returns, and the page the memory ends at. A test runs on a thread of its own.
    static MEMORY: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

fn memory(pages: usize) {
    let layout = std::alloc::Layout::from_size_align(pages * PAGE, PAGE).unwrap();
    let base = unsafe { std::alloc::alloc_zeroed(layout) } as usize;
    assert!(base != 0);
    MEMORY.set((base / PAGE, base / PAGE + pages));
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
    MEMORY.get().0 * PAGE
}

unsafe fn bytes<'a>(p: *mut u8, n: usize) -> &'a mut [u8] {
    std::slice::from_raw_parts_mut(p, n)
}

#[test]
fn a_block_of_new_pages_is_zero_and_takes_whole_pages() {
    memory(8);
    let mut l = Large::new(grow);
    let before = grown_end();
    let p = unsafe { l.alloc(PAGE + 1, true) };
    assert!(!p.is_null());
    assert_eq!(grown_end() - before, 2 * PAGE);
    assert!(unsafe { bytes(p, PAGE + 1) }.iter().all(|&b| b == 0));
}

#[test]
fn a_block_given_back_is_used_again_without_growing_the_memory_and_is_zero_when_asked_for() {
    memory(8);
    let mut l = Large::new(grow);
    let a = unsafe { l.alloc(2 * PAGE, true) };
    unsafe { bytes(a, 2 * PAGE) }.fill(0xAB);
    unsafe { l.free(a, 2 * PAGE) };
    let grown = grown_end();
    let b = unsafe { l.alloc(2 * PAGE, true) };
    assert_eq!(b, a);
    assert_eq!(grown_end(), grown);
    assert!(unsafe { bytes(b, 2 * PAGE) }.iter().all(|&x| x == 0));
}

#[test]
fn a_smaller_request_takes_the_front_of_a_free_block_and_the_rest_stays_free() {
    memory(8);
    let mut l = Large::new(grow);
    let a = unsafe { l.alloc(3 * PAGE, true) };
    unsafe { l.free(a, 3 * PAGE) };
    let grown = grown_end();
    let front = unsafe { l.alloc(PAGE, true) };
    let rest = unsafe { l.alloc(2 * PAGE, true) };
    assert_eq!(front, a);
    assert_eq!(rest, unsafe { a.add(PAGE) });
    assert_eq!(grown_end(), grown);
}

#[test]
fn a_request_the_memory_cannot_grow_by_is_null() {
    memory(2);
    let mut l = Large::new(grow);
    assert!(unsafe { l.alloc(3 * PAGE, true) }.is_null());
    assert!(unsafe { l.alloc(usize::MAX, true) }.is_null());
}
