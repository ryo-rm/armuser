// The allocator of the plain WebAssembly module (a build for a target with no operating system and no C library). It is the global allocator of the
// module, so the guest memory of a process (a Rust allocation) and the blocks the core gets from calloc are served by the same code. calloc and free are
// exports of the module: the core calls them, and so does the embedder, which allocates its buffers (the program, the argument strings) with the pair.
// A block of calloc carries its size in the 16 bytes before it, which also keeps the 16-byte alignment the core expects of calloc.
//
// Two paths. A request below LARGE bytes goes to the allocator of the standard library, which clears the block it is asked to clear. A larger one (the
// guest memory of a process, a few hundred MiB) is served here from whole pages of memory.grow, because clearing it costs time in proportion to its size and
// WebAssembly already guarantees that the pages memory.grow returns are zero.
//
// Why skipping the clearing is sound: this path never holds grown pages in reserve. A block of it is either (a) pages that memory.grow returned for this
// very request, which no code has seen yet, so they are zero by the specification, or (b) a block that an earlier request owned and dealloc gave back,
// which is written over with zeros, up to the size asked for, before alloc_zeroed hands it out again. So the high-water mark of the memory this path has
// handed out is the end of the pages it has grown, and what lies below it and is not owned by a live block is in the free list, which clears on the way
// out. Nothing else moves that mark: the standard allocator grows memory too, but its pages are never part of a block of this path. The path is chosen
// by the layout alone (size and alignment), which dealloc gets back, so a block needs no header.
//
// Threads. Built with the cfg armuser_shared_memory, the module runs over a shared memory, and workers (linux.h, armu_linux_worker_run) allocate
// decoded code while the stepping thread runs. Every call here then holds one lock (lock.rs) for as long as it reads or changes the form, the
// areas or the list of large blocks, and never calls another that takes it; the allocator of the standard library has a lock of its own. Without
// the cfg the module has one thread, and the lock is nothing.
//
// The areas. A compact snapshot (linux.h, "Compact snapshot and the page source") stores what the module keeps and neither the guest pages nor
// what can be made again, and its restore is an instance that is no larger than that. For a run that will be asked for one, the embedder calls
// compact_reserve before the module has allocated anything, and from then on, in that instance and in every restore of it, the memory is in
// three kinds:
//   kept     every block of the Rust allocator and of calloc: the state of the layer and of the core. One range of the size reserved, which
//            begins where the memory ended at the call and is filled from its low addresses: a block that was freed is used again before the
//            filled part grows, so that what the peak of the boot left free lies above the end of the filled part or is a free block inside
//            it. The standard allocator is not used then, because it grows the memory itself, between the other kinds.
//   code     the blocks of armu_code_calloc: the decoded code of the core, named by the core and never told by size (mem.h). It lies in pieces
//            grown above the reserve, is empty when the layer has freed its engines (kept_close refuses otherwise), and no byte of it is stored.
//   frames   the memory of guest pages and the blocks of the processes, which crates/linux/src/guest.rs grows by itself, above the reserve too.
//            The layer names a guest page by block and page number and never keeps the address of a frame across kept_close.
// kept_close ends the kept area at the 64 KiB boundary after its filled part, writes zeros over its free blocks (but for the words that link
// them), so that a store without zero pages holds none of them, and forgets the code area: the kept memory is then [0, kept_end()), which
// holds the data and the stack of the module, this allocator's own words and the kept area. A restored instance is exactly that memory; the
// kept area goes on behind its end in pieces it grows, and the code area and the frames begin empty.
// A run without a reserve allocates by the two paths above and no other: the areas cost it one test of the form at a request and no memory,
// and armu_code_calloc is calloc there.
// area.rs holds the areas and their form; this file gives them the memory and is the allocator of the module either way.
use crate::area::Split;
use crate::large::{Large, PAGE};
use std::alloc::{alloc_zeroed, dealloc, GlobalAlloc, Layout, System};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(armuser_shared_memory)]
static LOCK: crate::lock::Lock = crate::lock::Lock::new();
// The lock of the allocator's own state ("Threads"), held until the value is dropped.
#[cfg(armuser_shared_memory)]
#[inline(always)]
fn hold() -> crate::lock::Held<'static> {
    LOCK.hold()
}
#[cfg(not(armuser_shared_memory))]
struct Held;
#[cfg(not(armuser_shared_memory))]
#[inline(always)]
fn hold() -> Held {
    Held
}

const HEADER: usize = 16;
// The size from which a request takes the large path, if its alignment is at most a page.
const LARGE: usize = 1 << 20;

// Set by the embedder around the calls that make the memory of a snapshot smaller (armu_wasm_linux_drop_code_cache): a block freed meanwhile is written over with
// zeros, so that the pages it filled are left out of a snapshot that omits all-zero pages.
pub static ZERO_ON_FREE: AtomicBool = AtomicBool::new(false);

fn large(layout: &Layout) -> bool {
    layout.size() >= LARGE && layout.align() <= PAGE
}

// memory.grow of memory 0, in pages: the index of the first new page, or usize::MAX.
#[cfg(target_arch = "wasm32")]
fn grow(pages: usize) -> usize {
    core::arch::wasm32::memory_grow::<0>(pages)
}
#[cfg(target_arch = "wasm64")]
fn grow(pages: usize) -> usize {
    core::arch::wasm64::memory_grow::<0>(pages)
}

// The form of the allocator and its areas. A call borrows it for its own duration, under the lock ("Threads"), and no call is inside another.
static mut SPLIT: Split = Split::new(grow);
static mut LARGE_BLOCKS: Large = Large::new(grow);
#[inline(always)]
unsafe fn areas() -> &'static mut Split {
    &mut *std::ptr::addr_of_mut!(SPLIT)
}

struct Plain;

unsafe impl GlobalAlloc for Plain {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _held = hold();
        let s = areas();
        if s.split() {
            return s.kept_alloc(layout.size(), layout.align(), false);
        }
        if large(&layout) {
            (*std::ptr::addr_of_mut!(LARGE_BLOCKS)).alloc(layout.size(), false)
        } else {
            System.alloc(layout)
        }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let _held = hold();
        let s = areas();
        if s.split() {
            return s.kept_alloc(layout.size(), layout.align(), true);
        }
        if large(&layout) {
            (*std::ptr::addr_of_mut!(LARGE_BLOCKS)).alloc(layout.size(), true)
        } else {
            System.alloc_zeroed(layout)
        }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        let _held = hold();
        let s = areas();
        if s.split() {
            return s.kept_free(p, layout.size(), layout.align(), ZERO_ON_FREE.load(Ordering::Relaxed));
        }
        if ZERO_ON_FREE.load(Ordering::Relaxed) {
            p.write_bytes(0, layout.size());
        }
        if large(&layout) {
            (*std::ptr::addr_of_mut!(LARGE_BLOCKS)).free(p, layout.size())
        } else {
            System.dealloc(p, layout)
        }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let Ok(new_layout) = Layout::from_size_align(new_size, layout.align()) else { return std::ptr::null_mut() };
        {
            let _held = hold();
            let s = areas();
            if s.split() {
                // The same size class: the block is large enough as it is. Not while freed memory is cleared, as what a shrinking block gives up is not.
                if !ZERO_ON_FREE.load(Ordering::Relaxed) && s.kept_fits(layout.size(), new_size, layout.align()) {
                    return p;
                }
            } else if !large(&layout) && !large(&new_layout) && !ZERO_ON_FREE.load(Ordering::Relaxed) {
                return System.realloc(p, layout, new_size);
            }
        }
        // alloc and dealloc take the lock themselves.
        let q = self.alloc(new_layout);
        if !q.is_null() {
            std::ptr::copy_nonoverlapping(p, q, layout.size().min(new_size));
            self.dealloc(p, layout);
        }
        q
    }
}

#[global_allocator]
static ALLOCATOR: Plain = Plain;

#[no_mangle]
pub unsafe extern "C" fn calloc(n: usize, size: usize) -> *mut c_void {
    let Some(bytes) = n.checked_mul(size).and_then(|b| b.checked_add(HEADER)) else { return std::ptr::null_mut() };
    let Ok(layout) = Layout::from_size_align(bytes, HEADER) else { return std::ptr::null_mut() };
    let base = alloc_zeroed(layout);
    if base.is_null() {
        return std::ptr::null_mut();
    }
    (base as *mut usize).write(bytes);
    base.add(HEADER) as *mut c_void
}

#[no_mangle]
pub unsafe extern "C" fn free(p: *mut c_void) {
    if p.is_null() {
        return;
    }
    let base = (p as *mut u8).sub(HEADER);
    let bytes = (base as *const usize).read();
    dealloc(base, Layout::from_size_align_unchecked(bytes, HEADER));
}

// The blocks of decoded code, which the core asks for by name (mem.h): the contract of calloc and free. Without a reserve they are blocks of calloc;
// with one they are blocks of the code area, with the header of calloc, as armu_code_free is not told the size. The form is asked under the lock
// and the lock let go before calloc, which takes it: once asked, the form answers the same for the rest of the instance (area.rs, Split::split).
#[no_mangle]
pub unsafe extern "C" fn armu_code_calloc(n: usize, size: usize) -> *mut c_void {
    if !split() {
        return calloc(n, size);
    }
    let Some(bytes) = n.checked_mul(size).and_then(|b| b.checked_add(HEADER)) else { return std::ptr::null_mut() };
    let base = {
        let _held = hold();
        areas().code_alloc(bytes)
    };
    if base.is_null() {
        return std::ptr::null_mut();
    }
    (base as *mut usize).write(bytes);
    base.add(HEADER) as *mut c_void
}

#[no_mangle]
pub unsafe extern "C" fn armu_code_free(p: *mut c_void) {
    if !split() {
        return free(p);
    }
    if p.is_null() {
        return;
    }
    let base = (p as *mut u8).sub(HEADER);
    let bytes = (base as *const usize).read();
    let _held = hold();
    areas().code_free(base, bytes, ZERO_ON_FREE.load(Ordering::Relaxed));
}

// Whether the areas serve the module, asked under the lock.
#[inline(always)]
unsafe fn split() -> bool {
    let _held = hold();
    areas().split()
}

// Sets `bytes` of address space aside for the kept area and makes the allocator serve the three kinds from then on ("The areas"). An ARMU_* code:
// ARMU_ERR_ARG for 0, for a second call and when a block was handed out already; ARMU_ERR_NOMEM when the memory cannot grow by it.
pub unsafe fn compact_reserve(bytes: usize) -> i32 {
    let _held = hold();
    areas().reserve(bytes)
}

// Whether kept_close can succeed once the layer has freed its engines: ARMU_OK, ARMU_ERR_ARG without a reserve (and after kept_close, in this
// instance and in its restores: the kept memory is ended once), ARMU_ERR_NOMEM when the kept area outgrew its reserve and continued elsewhere.
// It changes nothing.
pub unsafe fn kept_ready() -> i32 {
    let _held = hold();
    areas().ready()
}

// Ends the kept area for a compact snapshot ("The areas"): ARMU_OK, the codes of kept_ready, or ARMU_ERR_BUSY while a block of the code area is
// alive, with nothing changed.
pub unsafe fn kept_close() -> i32 {
    let _held = hold();
    areas().close()
}

// The address the kept memory ends at after kept_close, a multiple of 65536; 0 before it.
pub unsafe fn kept_end() -> usize {
    let _held = hold();
    areas().kept_end()
}
