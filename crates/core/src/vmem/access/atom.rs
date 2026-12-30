use super::*;
use core::sync::atomic::{AtomicI16, AtomicI32, AtomicI64, AtomicI8, AtomicU16, AtomicU64, AtomicU8};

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

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
struct Unit(u32);

impl Unit {
    const DOUBLE: Self = Self(8);
    const PAIR: Self = Self(16);

    #[inline(always)]
    fn aligned(bytes: &Vol<'_>) -> Option<Self> {
        let width = u32::try_from(bytes.len()).ok()?;
        let align = match width {
            1 | 2 | 4 | 8 => index(width),
            16 => 8,
            _ => return None,
        };
        if bytes.host_addr().addr() & (align - 1) != 0 {
            return None;
        }
        Some(Self(width))
    }
}

// A whole, aligned atomic unit within the held memory. A pair has two aligned doublewords.
#[derive(Clone, Copy)]
pub struct Atom<'a> {
    p: *mut u8,
    unit: Unit,
    held: PhantomData<&'a ()>,
}

enum Word<'a> {
    Byte(&'a AtomicU8, &'a AtomicI8),
    Half(&'a AtomicU16, &'a AtomicI16),
    Single(&'a AtomicU32, &'a AtomicI32),
    Double(&'a AtomicU64, &'a AtomicI64),
}

macro_rules! each_size {
    ($self:ident, $a:ident, $signed:ident, $u:ident, $body:expr) => {
        match $self.word() {
            Word::Byte($a, $signed) => {
                type $u = u8;
                $body
            }
            Word::Half($a, $signed) => {
                type $u = u16;
                $body
            }
            Word::Single($a, $signed) => {
                type $u = u32;
                $body
            }
            Word::Double($a, $signed) => {
                type $u = u64;
                $body
            }
        }
    };
}

impl<'a> Atom<'a> {
    #[inline(always)]
    pub(super) fn new(bytes: Vol<'a>) -> Option<Self> {
        Some(Self { p: bytes.host_addr(), unit: Unit::aligned(&bytes)?, held: PhantomData })
    }

    #[cfg(kani)]
    pub(super) fn address(&self) -> *mut u8 {
        self.p
    }

    // The operations on a pair use the first doubleword. half selects either one.
    #[inline(always)]
    fn word(&self) -> Word<'_> {
        // SAFETY: new checked the size and alignment of this held unit. Both signed and
        // unsigned views use same-width atomic accesses for the duration of this operation.
        unsafe {
            match self.unit.0 {
                1 => Word::Byte(&*self.p.cast(), &*self.p.cast()),
                2 => Word::Half(&*self.p.cast(), &*self.p.cast()),
                4 => Word::Single(&*self.p.cast(), &*self.p.cast()),
                _ => Word::Double(&*self.p.cast(), &*self.p.cast()),
            }
        }
    }

    #[inline(always)]
    pub fn half(&self, k: u32) -> Atom<'a> {
        if self.unit != Unit::PAIR {
            return *self;
        }
        let p = if k == 0 { self.p } else { self.p.wrapping_add(8) };
        Atom { p, unit: Unit::DOUBLE, held: PhantomData }
    }

    #[inline(always)]
    pub fn load(&self) -> u64 {
        each_size!(self, a, _signed, U, U::to_u64(a.load(SeqCst)))
    }

    #[inline(always)]
    pub fn store(&self, v: u64) {
        each_size!(self, a, _signed, U, a.store(U::from_u64(v), SeqCst))
    }

    // Return the zero-extended old value whether the comparison succeeds or fails.
    #[inline(always)]
    pub fn cas(&self, expect: u64, v: u64) -> (u64, bool) {
        each_size!(
            self,
            a,
            _signed,
            U,
            match a.compare_exchange(U::from_u64(expect), U::from_u64(v), SeqCst, SeqCst) {
                Ok(x) => (U::to_u64(x), true),
                Err(x) => (U::to_u64(x), false),
            }
        )
    }

    #[inline(always)]
    pub fn rmw(&self, op: Rmw, v: u64) -> u64 {
        each_size!(self, a, signed, U, {
            let v = U::from_u64(v);
            U::to_u64(match op {
                Rmw::Add => a.fetch_add(v, SeqCst),
                Rmw::Clr => a.fetch_and(!v, SeqCst),
                Rmw::Eor => a.fetch_xor(v, SeqCst),
                Rmw::Set => a.fetch_or(v, SeqCst),
                Rmw::Smax => signed.fetch_max(v.cast_signed(), SeqCst).cast_unsigned(),
                Rmw::Smin => signed.fetch_min(v.cast_signed(), SeqCst).cast_unsigned(),
                Rmw::Umax => a.fetch_max(v, SeqCst),
                Rmw::Umin => a.fetch_min(v, SeqCst),
                Rmw::Swap => a.swap(v, SeqCst),
            })
        })
    }
}
