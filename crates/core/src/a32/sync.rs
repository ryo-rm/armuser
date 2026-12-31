//! Exclusive transfers validate alignment and operand overlap before changing the monitor or either register.
#![forbid(unsafe_code)]

use super::{
    classes::{Flow, Word},
    Access, Cause, Mem, State, Stop,
};
use crate::bits::{byte, high32, index, low32};
use crate::mem_ops::Size;
use crate::state::{ARMU_FAULT_PROT, ARMU_FAULT_WRITE, ARMU_PROT_R, ARMU_PROT_W};
use crate::vmem::Rmw;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sync {
    Barrier,
    Clear,
    Swap(Swap),
    Ordered(Ordered),
    Exclusive(Exclusive),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Swap {
    rn: u8,
    rt: u8,
    rm: u8,
    byte: bool,
}

// LDA and STL have the same ordering here as a barrier followed by an aligned transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ordered {
    rn: u8,
    rt: u8,
    size: Size,
    load: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Exclusive {
    rn: u8,
    rt: u8,
    second: u8,
    status: u8,
    size: Size,
    offset: u16,
    load: bool,
}

impl Sync {
    pub(super) fn decode(w: Word) -> Option<Result<Self, Stop>> {
        if w.reg(28) == 15 {
            return match w.0 {
                0xf57ff01f => Some(Ok(Self::Clear)),
                0xf57ff040..=0xf57ff06f => Some(Ok(Self::Barrier)),
                _ => None,
            };
        }
        if legacy_barrier(w) {
            return Some(Ok(Self::Barrier));
        }
        if w.0 & 0x0fb000f0 == 0x01000090 {
            if w.0 & 0xf00 != 0 {
                return Some(Err(Stop::Undefined));
            }
            return Some(Ok(Self::Swap(Swap { rn: w.reg(16), rt: w.reg(12), rm: w.reg(0), byte: w.bit(22) })));
        }
        if w.0 & 0x0f80_0f00 == 0x0180_0c00 {
            let size = (w.reg(21) & 3) ^ 2;
            // The processor ignores the should-be-one fields.
            return (w.0 & 0xf0 == 0x90 && size != 3).then(|| Self::ordered(w, w.reg(if w.bit(20) { 12 } else { 0 }), size));
        }
        // LDAEX and STLEX differ from LDREX and STREX only in the ordering, which bit 8 selects.
        if w.0 & 0x0f800ef0 != 0x01800e90 || w.bit(20) && w.reg(0) != 15 {
            return None;
        }
        let size = (w.reg(21) & 3) ^ 2;
        let rt = w.reg(if w.bit(20) { 12 } else { 0 });
        if size == 3 && rt & 1 != 0 {
            return Some(Err(Stop::Unpredictable));
        }
        Some(Self::exclusive(w, (rt, rt + 1, w.reg(12)), size, 0))
    }
    pub(super) fn thumb(w: Word) -> Option<Result<Self, Stop>> {
        if w.reg(28) == 14 && legacy_barrier(w) {
            return Some(Ok(Self::Barrier));
        }
        let rt = w.reg(12);
        let t2 = w.reg(8);
        match w.0 {
            0xf3bf8f2f => return Some(Ok(Self::Clear)),
            0xf3bf8f40..=0xf3bf8f6f => return Some(Ok(Self::Barrier)),
            _ => (),
        }
        if w.0 >> 21 == 0xe8400000 >> 21 && (!w.bit(20) || t2 == 15) {
            return Some(Self::exclusive(w, (rt, 0, t2), 2, u16::from(byte(w.0, 0, 8)) * 4));
        }
        if w.0 >> 21 != 0xe8c00000 >> 21 {
            return None;
        }
        if matches!(w.reg(4), 8..=10) {
            return Some(Self::ordered(w, rt, w.reg(4) - 8));
        }
        if w.bit(20) && w.reg(0) != 15 {
            return None;
        }
        let size = match w.reg(4) {
            4 | 5 if t2 == 15 => w.reg(4) - 4,
            12..=14 if t2 == 15 => w.reg(4) - 12,
            7 | 15 => 3,
            _ => return None,
        };
        Some(Self::exclusive(w, (rt, t2, w.reg(0)), size, 0))
    }
    fn ordered(w: Word, rt: u8, size: u8) -> Result<Self, Stop> {
        let rn = w.reg(16);
        if rn == 15 || rt == 15 {
            return Err(Stop::Unpredictable);
        }
        Ok(Self::Ordered(Ordered { rn, rt, size: Size::new(size), load: w.bit(20) }))
    }
    fn exclusive(w: Word, (rt, second, status): (u8, u8, u8), size: u8, offset: u16) -> Result<Self, Stop> {
        let rn = w.reg(16);
        let load = w.bit(20);
        if rn == 15
            || rt == 15
            || size == 3 && (second == 15 || second == rt)
            || !load && (status == 15 || status == rn || status == rt || size == 3 && status == second)
        {
            return Err(Stop::Unpredictable);
        }
        Ok(Self::Exclusive(Exclusive { rn, rt, second, status, size: Size::new(size), offset, load }))
    }

    // Inlining the dispatch took 0.80x for DMB on native.
    #[inline(always)]
    pub(super) fn execute(self, m: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        match self {
            Self::Barrier => (),
            Self::Clear => m.cx.mon_ok = false,
            Self::Swap(op) => op.execute(m, s)?,
            Self::Ordered(op) => op.execute(m, s)?,
            Self::Exclusive(op) => op.execute(m, s)?,
        }
        Ok(Flow::Next)
    }
}

impl Ordered {
    // Inlining the ordered transfer took 0.89x for LDA and STL on wasm32.
    #[cfg_attr(target_arch = "wasm32", inline(always))]
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn execute(self, m: &mut Mem, s: &mut State) -> Result<(), Stop> {
        let Self { rn, rt, size, load } = self;
        let address = s.register(rn);
        let bytes = size.bytes();
        if address & (bytes - 1) != 0 {
            return Err(m.alignment(address, if load { Access::Read } else { Access::Write }, bytes));
        }
        let mut data = if load { [0; 4] } else { s.register(rt).to_le_bytes() };
        let buf = data.get_mut(..index(bytes)).ok_or(Stop::Undefined)?;
        if load {
            m.read(address, buf)?;
            s.set_reg(rt, u32::from_le_bytes(data));
        } else {
            m.access(address, buf, Access::Write)?;
        }

        Ok(())
    }
}

impl Exclusive {
    #[inline]
    fn execute(self, m: &mut Mem, s: &mut State) -> Result<(), Stop> {
        let Self { rn, offset, load, size, .. } = self;
        let address = s.register(rn).wrapping_add(u32::from(offset));
        let access = if load { Access::Read } else { Access::Write };
        let bytes = size.bytes();
        if address & (bytes - 1) != 0 {
            return Err(m.alignment(address, access, bytes));
        }
        // Linux can restrict a mapped frame independently of the backing
        // layout. An aligned 1, 2, 4 or 8 byte access stays in one A32 page.
        let need = if load { ARMU_PROT_R } else { ARMU_PROT_W };
        if m.engine().denied(u64::from(address), u64::from(bytes), need).is_some() {
            m.cx.fault.size = bytes;
            return Err(Stop::Fault { address, access, cause: Cause::Permission });
        }
        let addr = u64::from(address);

        if load {
            self.read(m, s, addr)
        } else {
            self.write(m, s, addr)
        }
    }

    fn fault(m: &Mem, addr: u64, access: Access) -> Stop {
        let cause = if m.cx.fault.code & ARMU_FAULT_PROT != 0 { Cause::Permission } else { Cause::Translation };
        Stop::Fault { address: low32(addr), access, cause }
    }

    #[inline]
    fn read(self, m: &mut Mem, s: &mut State, addr: u64) -> Result<(), Stop> {
        let Self { rt, second, size, .. } = self;
        let bytes = size.bytes();

        let Some(target) = m.atom(addr, bytes, ARMU_PROT_R, 0) else { return Err(Self::fault(m, addr, Access::Read)) };
        let value = target.load();
        m.cx.mon_addr = addr;
        m.cx.mon_val = value;
        // A32 has no 128-bit exclusive pair. Use the second slot for the
        // length of the observed value, including across budget stops.
        m.cx.mon_val2 = u64::from(bytes);
        m.cx.mon_ok = true;
        s.set_reg(rt, low32(value));
        if size == Size::DOUBLE {
            s.set_reg(second, high32(value));
        }

        Ok(())
    }

    #[inline]
    fn write(self, m: &mut Mem, s: &mut State, addr: u64) -> Result<(), Stop> {
        let Self { rt, second, status, size, .. } = self;
        let bytes = size.bytes();

        let ok = if m.cx.mon_ok && m.cx.mon_addr == addr {
            let mut value = u64::from(s.register(rt));
            if size == Size::DOUBLE {
                value |= u64::from(s.register(second)) << 32;
            }
            // Mixed widths are UNPREDICTABLE. On the recorded Cortex-A76
            // the same address suffices. For a wider CAS, compare only
            // the loaded prefix and take the other bytes from the target.
            let (expected, len) = (m.cx.mon_val, m.cx.mon_val2);
            let Some(target) = m.atom(addr, bytes, ARMU_PROT_W, value) else { return Err(Self::fault(m, addr, Access::Write)) };
            let expected = if len < u64::from(bytes) { expected | (target.load() & (u64::MAX << (len * 8))) } else { expected };
            target.cas(expected, value).1
        } else {
            if !m.atom_unused(addr, bytes, ARMU_PROT_W) {
                return Err(Self::fault(m, addr, Access::Write));
            }
            false
        };
        m.cx.mon_ok = false;
        s.set_reg(status, u32::from(!ok));
        if ok {
            m.wrote(addr, bytes);
            crate::memory::code_invalidate_running(m.engine(), addr, u64::from(bytes));
        }

        Ok(())
    }
}

impl Swap {
    // A Linux kernel with abi.swp = 1 emulates SWP and SWPB. Its register slot for R15 is written only by SWP with Rt = 15 and this layer
    // never writes it, so R15 reads as zero and a load into it is dropped. A faulting instruction changes nothing. A fault is a permission
    // fault, except for an address that is not mapped: the layer may give a lazy page its memory and run the instruction again.
    // Inlining the borrowed swap took 0.80x for SWP and SWPB on wasm32.
    #[cfg_attr(target_arch = "wasm32", inline(always))]
    fn execute(&self, m: &mut Mem, s: &mut State) -> Result<(), Stop> {
        let Self { rn, rt, rm, byte } = *self;
        let read = |s: &State, r: u8| if r == 15 { 0 } else { s.operand(r) };
        let (address, data) = (read(s, rn), read(s, rm));
        let bytes = if byte { 1 } else { 4 };
        let fault = |m: &mut Mem, access, cause| {
            m.cx.fault.size = bytes;
            Stop::Fault { address, access, cause }
        };
        let addr = u64::from(address);
        if address & (bytes - 1) != 0 || m.engine().denied(addr, u64::from(bytes), ARMU_PROT_R).is_some() {
            return Err(fault(m, Access::Read, Cause::Permission));
        }
        if m.engine().denied(addr, u64::from(bytes), ARMU_PROT_W).is_some() {
            return Err(fault(m, Access::Write, Cause::Permission));
        }
        let Some(target) = m.atom_rw(addr, bytes, u64::from(data)) else {
            let access = if m.cx.fault.code & !ARMU_FAULT_PROT == ARMU_FAULT_WRITE { Access::Write } else { Access::Read };
            let cause = if m.cx.fault.code & ARMU_FAULT_PROT != 0 { Cause::Permission } else { Cause::Translation };
            return Err(fault(m, access, cause));
        };
        let old = low32(target.rmw(Rmw::Swap, u64::from(data)));
        m.wrote(addr, bytes);
        crate::memory::code_invalidate_running(m.engine(), addr, u64::from(bytes));
        m.cx.mon_ok = false;
        if rt != 15 {
            s.set_reg(rt, old);
        }
        Ok(())
    }
}

// Deprecated CP15 encodings of DMB, DSB and ISB.
fn legacy_barrier(w: Word) -> bool {
    matches!(w.0 & 0x0fff0fff, 0x0e070fba | 0x0e070f9a | 0x0e070f95)
}
