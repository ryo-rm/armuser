use super::*;

// The embedder's allocator. In the standalone WebAssembly module of the core alone the two functions are imports of the module "env"; a crate that
// links the core and defines them (the plain module of the wasm crate) gets them resolved inside the module.
#[cfg_attr(all(target_arch = "wasm32", target_os = "unknown", armuser_freestanding), link(wasm_import_module = "env"))]
extern "C" {
    pub(super) fn calloc(n: usize, size: usize) -> *mut c_void;
    pub(super) fn free(p: *mut c_void);
}
// The blocks of decoded code, which are the blocks armu_code_cache_bytes counts (the decoded pages and the slabs of chunks), and no other block.
// With cfg(armuser_code_allocator) the embedder serves them by a pair of its own (mem.h, armu_code_calloc), so that it can keep what can be
// decoded again apart from what cannot, without telling the blocks by their size; without it they are blocks of calloc like the rest.
#[cfg(armuser_code_allocator)]
extern "C" {
    pub(super) fn armu_code_calloc(n: usize, size: usize) -> *mut c_void;
    pub(super) fn armu_code_free(p: *mut c_void);
}
#[cfg(not(armuser_code_allocator))]
pub(super) use self::{calloc as armu_code_calloc, free as armu_code_free};

/// # Safety
/// All-zero storage must be a valid value of this type. Blocks require alignment at most eight.
pub unsafe trait Zeroed: Copy {}
#[cfg(all(feature = "aot", not(armuser_shared_memory)))]
// SAFETY: BoundSpan is integer metadata and nullable pointers.
unsafe impl Zeroed for crate::jit::BoundSpan {}
// SAFETY: Zero is a byte.
unsafe impl Zeroed for u8 {}
// SAFETY: Zero is a valid word.
unsafe impl Zeroed for u64 {}
// SAFETY: Extent uses integers and nullable storage tokens.
unsafe impl Zeroed for Extent {}
// SAFETY: An empty entry has page zero and a null PageRef.
unsafe impl Zeroed for CodeEntry {}
#[cfg(feature = "aot")]
// SAFETY: Zero is a valid word.
unsafe impl Zeroed for u32 {}
#[cfg(feature = "aot")]
// SAFETY: AotEntry contains only integer fields.
unsafe impl Zeroed for crate::jit::AotEntry {}
#[cfg(feature = "aot")]
// SAFETY: The zero module has no loaded slots.
unsafe impl Zeroed for crate::jit::Module {}
#[cfg(any(feature = "jit", test))]
// SAFETY: Both counters accept zero.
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
        // SAFETY: Zeroed permits zero in each element of the model.
        Block { a: unsafe { core::mem::zeroed() }, n: 0 }
    }
    pub fn zeroed(n: usize) -> Option<Block<T>> {
        if n > KANI_ROOM {
            return None;
        }
        // SAFETY: Zeroed permits zero in each element of the model.
        Some(Block { a: unsafe { core::mem::zeroed() }, n })
    }
    pub(super) fn shorten(&mut self, n: usize) {
        self.n = self.n.min(n);
    }
}
#[cfg(kani)]
impl<T: Zeroed> Deref for Block<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        self.a.get(..self.n).unwrap_or_default()
    }
}
#[cfg(kani)]
impl<T: Zeroed> DerefMut for Block<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        self.a.get_mut(..self.n).unwrap_or_default()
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
        let p = allocate::<T>(n);
        if p.is_null() {
            None
        } else {
            Some(Block { p, n })
        }
    }
    // Keep the first n elements; the block is freed by its pointer.
    pub(super) fn shorten(&mut self, n: usize) {
        self.n = self.n.min(n);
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
            // SAFETY: allocate checked the size, Zeroed permits the contents, and shorten only shrinks.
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
            // SAFETY: The exclusive owner lends at most the allocated elements.
            unsafe { core::slice::from_raw_parts_mut(self.p, self.n) }
        }
    }
}
#[cfg(not(kani))]
impl<T: Zeroed> Drop for Block<T> {
    fn drop(&mut self) {
        // SAFETY: The block owns this allocation or holds a null pointer.
        unsafe { free(self.p.cast()) }
    }
}

// Guest backing stays a raw Span, even when it exceeds isize::MAX on wasm32.
pub(super) fn allocate_host(bytes: usize) -> *mut u8 {
    // SAFETY: The byte count fits size_t and a single element cannot overflow the product.
    unsafe { calloc(1, bytes).cast() }
}

// Block::deref, Block::deref_mut and Layout::slots form slices limited to isize::MAX bytes.
pub(super) fn allocate<T>(count: usize) -> *mut T {
    const { assert!(core::mem::align_of::<T>() <= 8 && core::mem::size_of::<T>() != 0) };
    if core::alloc::Layout::array::<T>(count).is_err() {
        return null_mut();
    }
    // SAFETY: The checked layout fits the allocator's size and alignment contract.
    unsafe { calloc(count, core::mem::size_of::<T>()).cast() }
}

// Memory for one T, not initialized, or null.
#[cfg(not(kani))]
pub(super) fn alloc_one<T>() -> *mut T {
    allocate(1)
}
// For the Kani verifier: a typed object (see Block).
#[cfg(kani)]
pub(super) fn alloc_one<T>() -> *mut T {
    extern crate std;
    std::boxed::Box::leak(std::boxed::Box::<core::mem::MaybeUninit<T>>::new(core::mem::MaybeUninit::uninit())).as_mut_ptr()
}
