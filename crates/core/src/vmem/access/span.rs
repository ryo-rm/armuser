use super::*;

#[path = "views.rs"]
pub(super) mod views;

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

// An integer the guest loads or stores whole. Guest memory is little-endian, as is every host this builds for. Sealed: every bit pattern of an
// implementor is a value.
pub trait Scalar: Copy + sealed::Sealed {
    const N: u32;
    fn to_u64(self) -> u64;
    fn from_u64(v: u64) -> Self;
}

macro_rules! scalar {
    ($ty:ty, $extend:expr, $truncate:expr) => {
        impl sealed::Sealed for $ty {}
        impl Scalar for $ty {
            const N: u32 = <$ty>::BITS / u8::BITS;
            #[inline(always)]
            fn to_u64(self) -> u64 {
                ($extend)(self)
            }
            #[inline(always)]
            fn from_u64(v: u64) -> Self {
                ($truncate)(v)
            }
        }
    };
}
scalar!(u8, u64::from, low8);
scalar!(u16, u64::from, low16);
scalar!(u32, u64::from, low32);
scalar!(u64, core::convert::identity, core::convert::identity);
scalar!(i8, |v| i64::from(v).cast_unsigned(), |v| low8(v).cast_signed());
scalar!(i16, |v| i64::from(v).cast_unsigned(), |v| low16(v).cast_signed());
scalar!(i32, |v| i64::from(v).cast_unsigned(), |v| low32(v).cast_signed());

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
    pub(crate) const POINTER_OFFSET: u32 = {
        const { assert!(core::mem::offset_of!(Span, p) == 0) };
        0
    };
    pub const NONE: Span = Span { p: core::ptr::null_mut(), len: 0 };
    /// # Safety
    /// The host range must fit in one allocation and remain readable and writable while any
    /// pinned layout names it. Adjacent guest mappings with adjacent host ranges must belong
    /// to the same allocation, as required by mem.h for joins.
    pub unsafe fn from_raw(p: *mut u8, len: u64) -> Span {
        Span { p, len }
    }
    #[inline(always)]
    pub fn len(&self) -> u64 {
        self.len
    }
    #[cfg(kani)]
    pub(super) fn address(&self) -> *mut u8 {
        self.p
    }
    // The host address, to compare two spans; never to access.
    #[inline(always)]
    pub fn addr(&self) -> usize {
        self.p.addr()
    }
    // The len bytes at off, if they lie inside.
    #[inline(always)]
    pub fn sub(&self, off: u64, len: u64) -> Option<Span> {
        if off > self.len || len > self.len - off {
            return None;
        }
        // The containing allocation fits usize and the checked offset is at most its length.
        Some(Span { p: self.p.wrapping_add(offset(off)), len })
    }
    // Both as one, when next begins where this one ends.
    pub fn join(&self, next: &Span) -> Option<Span> {
        let len = self.len.checked_add(next.len)?;
        if usize::try_from(len).is_err() || self.p.wrapping_add(usize::try_from(self.len).ok()?) != next.p {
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

// Host bytes that may change under the reader: a Span of a held layout, or a caller's buffer.
#[derive(Clone, Copy)]
pub struct Vol<'a> {
    s: Span,
    held: PhantomData<&'a ()>,
}
impl<'a> Vol<'a> {
    #[cfg(kani)]
    pub(super) fn model<const N: usize>(object: &'a mut [u8; N], len: u64) -> Self {
        Self { s: model_span(object, len), held: PhantomData }
    }

    // A buffer of the caller as the other end of a copy.
    pub fn of_slice(b: &'a mut [u8]) -> Vol<'a> {
        Vol { s: Span { p: b.as_mut_ptr(), len: length(b.len()) }, held: PhantomData }
    }
    /// # Safety
    /// During `'a`, the caller must keep `len` bytes valid for the requested copy. A read-only
    /// buffer may only be used as a source. A null pointer requires zero length.
    pub unsafe fn from_raw(p: *mut u8, len: usize) -> Vol<'a> {
        Vol { s: Span { p, len: length(len) }, held: PhantomData }
    }
    #[inline(always)]
    pub fn len(&self) -> u64 {
        self.s.len
    }
    #[inline(always)]
    pub fn sub(&self, off: u64, len: u64) -> Option<Vol<'a>> {
        Some(Vol { s: self.s.sub(off, len)?, held: PhantomData })
    }
    // The first host byte, valid only while the backing memory is held.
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
        let p = self.at(off, u64::from(T::N))?;
        #[cfg(all(test, feature = "aarch32"))]
        tests::arm::record(p, Access::Read, T::N);
        // SAFETY: at covers a whole sealed scalar for this borrow. Every bit pattern is valid.
        Some(unsafe { p.cast::<T>().read_unaligned() })
    }

    #[inline(always)]
    pub(super) fn store<T: Scalar>(&self, off: u64, value: T) -> bool {
        let Some(p) = self.at(off, u64::from(T::N)) else { return false };
        #[cfg(all(test, feature = "aarch32"))]
        tests::arm::record(p, Access::Write, T::N);
        // SAFETY: at checked the entire scalar in the held span. Guest alignment is unrestricted.
        unsafe { p.cast::<T>().write_unaligned(value) };
        true
    }
    #[inline(always)]
    pub(super) fn load_pair<T: Scalar>(&self) -> Option<(T, T)> {
        Some((self.load(0)?, self.load(u64::from(T::N))?))
    }

    #[inline(always)]
    pub(super) fn store_pair<T: Scalar>(&self, x: T, y: T) -> bool {
        self.store(0, x) && self.store(u64::from(T::N), y)
    }

    // The first n bytes of this one into dst, or nothing if either is shorter. The two may overlap (a caller's buffer inside guest memory).
    pub fn copy_to(&self, dst: &Vol<'_>, n: u64) -> bool {
        if n > self.len() || n > dst.len() {
            return false;
        }
        if n != 0 {
            // SAFETY: Both held allocations cover n bytes. The count fits usize and copy permits overlap.
            unsafe { core::ptr::copy(self.s.p, dst.s.p, offset(n)) };
        }
        true
    }
    // The first min(n, 8) bytes as a little-endian integer (what the memory hook reports), or 0 if the span is shorter.
    pub fn peek(&self, n: u32) -> u64 {
        let k = if n < 8 { n } else { 8 };
        let mut b = [0u8; 8];
        self.read_bytes(&mut b, k);
        u64::from_le_bytes(b)
    }
    // The first n bytes as the target of atomic operations: n is 1, 2, 4, 8 or 16 (two doublewords), and the host address is aligned to the unit.
    #[inline(always)]
    pub fn atom(&self, n: u32) -> Option<Atom<'a>> {
        Atom::new(self.sub(0, u64::from(n))?)
    }

    #[inline(always)]
    pub(super) fn read_bytes(&self, dst: &mut [u8], n: u32) -> bool {
        let Some(p) = self.at(0, u64::from(n)) else { return false };
        if index(n) > dst.len() {
            return false;
        }
        // SAFETY: both ranges cover n bytes and the exclusive destination is disjoint from guest memory.
        unsafe { core::ptr::copy_nonoverlapping(p, dst.as_mut_ptr(), index(n)) };
        true
    }

    #[inline(always)]
    pub(super) fn write_bytes(&self, src: &[u8], n: u32) -> bool {
        let Some(p) = self.at(0, u64::from(n)) else { return false };
        if index(n) > src.len() {
            return false;
        }
        // SAFETY: both ranges cover n bytes and the borrowed source is disjoint from guest memory.
        unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), p, index(n)) };
        true
    }
}

// Host memory for the harnesses of the Kani verifier: the last len bytes of an object, so that an access past the end of the span leaves the object,
// which the verifier reports.
#[cfg(kani)]
pub fn model_span<const N: usize>(object: &mut [u8; N], len: u64) -> Span {
    assert!(len <= length(N));
    Span { p: object.as_mut_ptr().wrapping_add(N - usize::try_from(len).unwrap_or_default()), len }
}

// One page of the page map as a running cpu remembers it: the page number (guest address >> 12) and the PAGE bytes of host memory that the
// extent of a layout had for it, with the permission of the table that holds the entry. NO_PAGE: nothing; no address has that page number.
#[derive(Clone, Copy)]
#[repr(C)]
pub(super) struct NearPage {
    page: u64,
    host: *mut u8,
}
// jit/: compiled code reads the tables as the interpreter does, an entry of NEAR_ENTRY bytes with the page number at 0 and
// the host address at 8.
#[cfg(feature = "aot")]
pub(crate) const NEAR_ENTRY: usize = core::mem::size_of::<NearPage>();
#[cfg(feature = "aot")]
const _: () = assert!(core::mem::offset_of!(NearPage, page) == 0 && core::mem::offset_of!(NearPage, host) == 8 && NEAR_ENTRY == 16);

impl NearPage {
    pub(super) const EMPTY: Self = Self { page: NO_PAGE, host: core::ptr::null_mut() };

    #[cfg(kani)]
    pub(super) fn is_empty(&self) -> bool {
        self.page == NO_PAGE && self.host.is_null()
    }

    #[inline(always)]
    pub(super) fn new(page: u64, host: Span) -> Option<Self> {
        if page == NO_PAGE || host.len() < PAGE {
            return None;
        }
        Some(Self { page, host: host.p })
    }

    #[inline(always)]
    pub(super) fn at(&self, a: u64, n: u32) -> Option<Span> {
        let off = a & (PAGE - 1);
        if (self.page != a >> 12) | (off + u64::from(n) > PAGE) {
            return None;
        }
        let p = self.host.wrapping_add(offset(off));
        Some(Span { p, len: u64::from(n) })
    }
}
