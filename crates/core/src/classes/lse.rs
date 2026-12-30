#![forbid(unsafe_code)]

// FEAT_LSE: compare and swap (CAS, CASP), swap (SWP) and the atomic load-and-operate instructions (LDADD, LDCLR, LDEOR, LDSET, LDSMAX, LDSMIN, LDUMAX, LDUMIN),
// byte to doubleword, with every acquire and release variant.
// Each instruction is one sequentially consistent host atomic operation on the guest memory, as the exclusives are (mem_ops.rs), so the acquire and release
// variants need nothing more. CASP of two doublewords takes the lock of the exclusive pairs: WebAssembly has no 128-bit atomic, and a plain store of another
// cpu into the pair is not excluded.
// The address must be aligned to the access (to the whole pair for CASP), as on a CPU without FEAT_LSE2; otherwise ARMU_FAULT_ALIGN. The memory must be readable
// and writable whatever the outcome: a compare that fails still faults on read-only memory, as hardware does.
use crate::bits::{byte, low32, operand, Reg};
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::mem_ops::{aligned, pack_words, Size, PAIR_LOCK};
use crate::state::*;
use crate::vmem::{Atom, Mem, Rmw};

pub const REPORTS: &[Feat] = &[Feat::LSE];
pub const ENDS_BLOCK: bool = true;
pub const TOP: u32 = super::top(&[0x08, 0x18]);

pub(crate) const SWP: u8 = 8;

operand!(
    Operation,
    15,
    Add = 0,
    Clear = 1,
    Xor = 2,
    Set = 3,
    SignedMax = 4,
    SignedMin = 5,
    UnsignedMax = 6,
    UnsignedMin = 7,
    Swap = 8,
    Compare = 9,
    Pair = 10
);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Atomic {
    pub(crate) op: Operation,
    pub(crate) size: Size,
    pub(crate) base: Reg,
    pub(crate) rs: Reg,
    pub(crate) rt: Reg,
}

impl Atomic {
    fn decode(word: u32) -> Option<Result<Self, &'static str>> {
        let rs = Reg::new(byte(word, 16, 5));
        let rt = Reg::new(byte(word, 0, 5));
        let mut size = Size::new(byte(word, 30, 2));
        let op = if word & 0x3fa0_7c00 == 0x08a0_7c00 {
            Operation::Compare
        } else if word & 0xbfa0_7c00 == 0x0820_7c00 {
            if (rs.number() | rt.number()) & 1 != 0 {
                return Some(Err("CASP (odd register: UNDEFINED)\0"));
            }
            size = Size::new(2 + byte(word, 30, 1));
            Operation::Pair
        } else if word & 0x3f20_0c00 == 0x3820_0000 {
            let code = byte(word, 12, 4);
            if code > SWP {
                return None;
            }
            Operation::new(code)
        } else {
            return None;
        };
        Some(Ok(Self { op, size, base: Reg::new(byte(word, 5, 5)), rs, rt }))
    }

    fn store(self) -> Insn {
        Insn { op: Op::LSE, rd: self.rt.number(), rn: self.base.number(), rm: self.rs.number(), a: self.size.code(), b: self.op.code(), ..EMPTY }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { op: Operation::new(i.b), size: Size::new(i.a & 3), base: Reg::new(i.rn), rs: Reg::new(i.rm), rt: Reg::new(i.rd) }
    }

    #[cfg_attr(target_arch = "wasm32", inline(always))]
    fn casp(self, st: &mut CpuState, m: &mut Mem) -> Flow {
        let second = |r: Reg| Reg::new(r.number() + 1);
        let addr = st.x_or_sp(self.base);
        // CASP starts at even registers, so only the second of each pair can be ZR.
        let (s, t) = (Reg::new(self.rs.number() & 30), Reg::new(self.rt.number() & 30));
        let high = |reg: Reg| {
            let hi = second(reg);
            // Branching on ZR avoids a register read on wasm32.
            #[cfg(target_arch = "wasm32")]
            if hi.number() == 31 {
                return 0;
            }
            st.x_or_zero(hi)
        };
        let (c0, c1) = (st.x_or_zero(s), high(s));
        let (n0, n1) = (st.x_or_zero(t), high(t));
        if self.size == Size::WORD {
            let value = pack_words(n0, n1);
            let Some(p) = target(m, addr, 8, value) else { return Flow::MemFault };
            let old = p.half(0).cas(pack_words(c0, c1), value).0;
            m.wrote(addr, 8);
            st.set_x_or_zero(s, u64::from(low32(old)));
            st.set_x_or_zero(second(s), old >> 32);
            return Flow::Next;
        }
        let Some(p) = target(m, addr, 16, n0) else { return Flow::MemFault };
        let (lo, hi) = (p.half(0), p.half(1));
        let (o0, o1) = {
            let _guard = PAIR_LOCK.lock();
            let old = (lo.load(), hi.load());
            if old == (c0, c1) {
                lo.store(n0);
                hi.store(n1);
            }
            old
        };
        m.wrote(addr, 16);
        st.set_x_or_zero(s, o0);
        st.set_x_or_zero(second(s), o1);
        Flow::Next
    }
}

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Some(Atomic::decode(w)?.map(Atomic::store))
}

// Both permissions are required even for a failed compare. The hook sees a read followed by a write.
#[inline(always)]
fn target<'m>(m: &'m mut Mem, addr: u64, n: u32, val: u64) -> Option<Atom<'m>> {
    if !aligned(m, addr, n) {
        return None;
    }
    m.atom_rw(addr, n, val)
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let op = Atomic::of(i);
    if op.op == Operation::Pair {
        return op.casp(st, m);
    }
    let addr = st.x_or_sp(op.base);
    let n = op.size.bytes();
    // CAS returns the old value in Rs and stores Rt. Other updates return it in Rt and combine memory with Rs.
    let (source, result) = if op.op == Operation::Compare { (op.rt, op.rs) } else { (op.rs, op.rt) };
    let value = st.x_or_zero(source);
    let expect = st.x_or_zero(result);
    let Some(t) = target(m, addr, n, value) else {
        return Flow::MemFault;
    };
    let old = match op.op {
        Operation::Add => t.rmw(Rmw::Add, value),
        Operation::Clear => t.rmw(Rmw::Clr, value),
        Operation::Xor => t.rmw(Rmw::Eor, value),
        Operation::Set => t.rmw(Rmw::Set, value),
        Operation::SignedMax => t.rmw(Rmw::Smax, value),
        Operation::SignedMin => t.rmw(Rmw::Smin, value),
        Operation::UnsignedMax => t.rmw(Rmw::Umax, value),
        Operation::UnsignedMin => t.rmw(Rmw::Umin, value),
        Operation::Swap => t.rmw(Rmw::Swap, value),
        Operation::Compare => t.cas(expect, value).0,
        Operation::Pair => return Flow::Undefined,
    };
    m.wrote(addr, n);
    st.set_x_or_zero(result, old);
    Flow::Next
}

#[test]
fn atomic_operands() -> Result<(), &'static str> {
    for word in [0x08a0_7fff, 0x483e_7ffe, 0xf83f_83ff, 0x3820_73ff] {
        let op = Atomic::decode(word).ok_or("LSE")??;
        assert!(op == Atomic::of(&op.store()));
    }
    assert!(matches!(Atomic::decode(0x4821_7c00), Some(Err(_))));
    Ok(())
}
