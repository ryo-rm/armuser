//! One memory access per SIMD register. Narrow loads clear the upper bits.
//! A quadword must stay one access even across a page boundary, for both faults and hooks.
#![forbid(unsafe_code)]

use crate::bits::Reg;
use crate::state::CpuState;
use crate::vmem::{Mem, Scalar};

pub(crate) trait Vector: Sized {
    const BYTES: u32;
    fn load(m: &mut Mem, addr: u64) -> Option<Self>;
    fn store(self, m: &mut Mem, addr: u64) -> bool;
    #[inline(always)]
    fn load_pair(m: &mut Mem, addr: u64) -> Option<(Self, Self)> {
        Some((Self::load(m, addr)?, Self::load(m, addr.wrapping_add(u64::from(Self::BYTES)))?))
    }
    #[inline(always)]
    fn store_pair(m: &mut Mem, addr: u64, first: Self, second: Self) -> bool {
        first.store(m, addr) && second.store(m, addr.wrapping_add(u64::from(Self::BYTES)))
    }
    fn read(st: &CpuState, reg: Reg) -> Self;
    fn write(self, st: &mut CpuState, reg: Reg);
}

impl<T: Scalar> Vector for T {
    const BYTES: u32 = T::N;

    // Two scalar registers can share one page check and one store invalidation (0.77x native LDP S, 0.53x STP S).
    #[inline(always)]
    fn load_pair(m: &mut Mem, addr: u64) -> Option<(Self, Self)> {
        m.ld2(addr)
    }

    #[inline(always)]
    fn store_pair(m: &mut Mem, addr: u64, first: Self, second: Self) -> bool {
        m.st2(addr, first, second)
    }

    #[inline(always)]
    fn load(m: &mut Mem, addr: u64) -> Option<Self> {
        m.ld(addr)
    }

    #[inline(always)]
    fn store(self, m: &mut Mem, addr: u64) -> bool {
        m.st(addr, self)
    }

    #[inline(always)]
    fn read(st: &CpuState, reg: Reg) -> Self {
        T::from_u64(st.v_pair(reg).0)
    }

    #[inline(always)]
    fn write(self, st: &mut CpuState, reg: Reg) {
        st.set_v_pair(reg, (self.to_u64(), 0));
    }
}

pub(crate) type Quad = [u8; 16];

// Keeping rdn and wrn fixed at 16 bytes avoids a variable copy (wasm32 LDP Q 0.66x, STP Q 0.78x).
impl Vector for Quad {
    const BYTES: u32 = 16;

    #[inline(always)]
    fn load(m: &mut Mem, addr: u64) -> Option<Self> {
        m.rdn(addr, 16)
    }

    #[inline(always)]
    fn store(self, m: &mut Mem, addr: u64) -> bool {
        m.wrn(addr, &self, 16)
    }

    #[inline(always)]
    fn read(st: &CpuState, reg: Reg) -> Self {
        st.v(reg)
    }

    #[inline(always)]
    fn write(self, st: &mut CpuState, reg: Reg) {
        st.set_v(reg, self);
    }
}

impl Mem<'_> {
    #[inline(always)]
    pub(crate) fn read_piece(&mut self, addr: u64, bytes: u32) -> Option<Quad> {
        let value = match bytes {
            16 => return Quad::load(self, addr),
            8 => self.ld::<u64>(addr)?,
            4 => u64::from(self.ld::<u32>(addr)?),
            2 => u64::from(self.ld::<u16>(addr)?),
            1 => u64::from(self.ld::<u8>(addr)?),
            3 => return self.load_three::<3>(addr),
            6 => return self.load_three::<6>(addr),
            12 => return self.load_three::<12>(addr),
            _ => {
                let mut value = [0; 16];
                return super::mem_slow_rd(self, addr, bytes, &mut value).then_some(value);
            }
        };
        Some(crate::simd_lanes::join((value, 0)))
    }

    #[inline(always)]
    pub(crate) fn write_piece(&mut self, addr: u64, value: &Quad, bytes: u32) -> bool {
        use crate::bits::{low16, low32, low8};
        let lo = crate::simd_lanes::split(value).0;
        match bytes {
            16 => value.store(self, addr),
            8 => self.st(addr, lo),
            4 => self.st(addr, low32(lo)),
            2 => self.st(addr, low16(lo)),
            1 => self.st(addr, low8(lo)),
            3 => self.store_three::<3>(addr, *value),
            6 => self.store_three::<6>(addr, *value),
            12 => self.store_three::<12>(addr, *value),
            _ => super::mem_slow_wr(self, addr, value, bytes),
        }
    }
}
