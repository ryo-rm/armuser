#![forbid(unsafe_code)]

use super::arith::Arith;
use super::binary::Sign;
use crate::bits::{byte, field, low32, sign_extend32, Reg, Width};
use crate::decode::{Insn, Op, EMPTY};
use crate::state::{CpuState, Flow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Factors(u8);

impl Factors {
    pub(crate) const FULL: Self = Self(0);
    pub(crate) const SIGNED: Self = Self(1);
    pub(crate) const UNSIGNED: Self = Self(2);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Accumulate(Arith, Factors),
    High(Sign),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Product {
    pub(crate) width: Width,
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) rm: Reg,
    pub(crate) ra: Reg,
    pub(crate) operation: Operation,
}

impl Product {
    pub(super) fn decode(word: u32) -> Result<Self, &'static str> {
        let arith = Arith::new(byte(word, 15, 1));
        let operation = match field(word, 21, 3) {
            0 => Operation::Accumulate(arith, Factors::FULL),
            1 => Operation::Accumulate(arith, Factors::SIGNED),
            5 => Operation::Accumulate(arith, Factors::UNSIGNED),
            2 => Operation::High(Sign::Signed),
            6 => Operation::High(Sign::Unsigned),
            _ => return Err("3-source (SMNEGL/MSUBL variants or reserved)\0"),
        };
        Ok(Self {
            width: Width::new(byte(word, 31, 1)),
            rd: Reg::new(byte(word, 0, 5)),
            rn: Reg::new(byte(word, 5, 5)),
            rm: Reg::new(byte(word, 16, 5)),
            ra: Reg::new(byte(word, 10, 5)),
            operation,
        })
    }

    pub(super) fn store(self) -> Insn {
        let (op, a, b) = match self.operation {
            Operation::Accumulate(arith, factors) => (Op::MADD, arith.code(), factors.0),
            Operation::High(sign) => (Op::MULH, sign.code(), 0),
        };
        Insn { op, a, b, rd: self.rd.number(), rn: self.rn.number(), rm: self.rm.number(), ra: self.ra.number(), sf: self.width.code(), ..EMPTY }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn, tag: Op) -> Self {
        let operation = if tag == Op::MULH { Operation::High(Sign::new(i.a)) } else { Operation::Accumulate(Arith::new(i.a), Factors(i.b)) };
        Self { width: Width::new(i.sf), rd: Reg::new(i.rd), rn: Reg::new(i.rn), rm: Reg::new(i.rm), ra: Reg::new(i.ra), operation }
    }
}

#[inline(always)]
fn high(sign: Sign, a: u64, b: u64) -> u64 {
    #[cfg(target_arch = "wasm32")]
    let upper = crate::bits::umulh(a, b);
    #[cfg(not(target_arch = "wasm32"))]
    let upper = a.carrying_mul(b, 0).1;
    match sign {
        Sign::Unsigned => upper,
        Sign::Signed => upper.wrapping_sub(if a.cast_signed() < 0 { b } else { 0 }).wrapping_sub(if b.cast_signed() < 0 { a } else { 0 }),
    }
}

#[inline(always)]
pub(crate) fn execute(i: &Insn, st: &mut CpuState, tag: Op) -> Flow {
    let Product { width, rd, rn, rm, ra, operation } = Product::of(i, tag);
    let (a, b) = (st.x_or_zero(rn), st.x_or_zero(rm));
    let result = match operation {
        Operation::High(sign) => high(sign, a, b),
        Operation::Accumulate(arith, factors) => {
            let acc = st.x_or_zero(ra);
            let (product, width) = match factors {
                Factors::FULL => (a.wrapping_mul(b), width),
                Factors::SIGNED => (sign_extend32(a).wrapping_mul(sign_extend32(b)), Width::X64),
                _ => (u64::from(low32(a)) * u64::from(low32(b)), Width::X64),
            };
            width.truncate(match arith {
                Arith::Add => acc.wrapping_add(product),
                Arith::Sub => acc.wrapping_sub(product),
            })
        }
    };
    st.set_x_or_zero(rd, result);
    Flow::Next
}

#[test]
fn product_registers() -> Result<(), crate::Error> {
    for (word, value) in [
        (0x9b02_7c20, 5),
        (0x9b02_07e0, 5),
        (0x9b1f_0820, 1),
        (0x9b02_0c3f, 0),
        (0x9b23_7c20, 0xffff_fffd_8000_0000),
        (0x9ba3_7c20, 0x2_8000_0000),
        (0x9b43_7c20, u64::MAX),
        (0x9bdf_7c20, 0),
    ] {
        super::check_registers(word, value, 0x100, 3)?;
    }
    Ok(())
}

#[test]
fn upper_half() {
    for a in [0, 1, 1 << 63, u64::MAX] {
        for b in [0, 1, 1 << 63, u64::MAX] {
            let signed = i128::from(a.cast_signed()) * i128::from(b.cast_signed());
            assert_eq!(i128::from(high(Sign::Signed, a, b).cast_signed()), signed >> 64);
            assert_eq!(u128::from(high(Sign::Unsigned, a, b)), (u128::from(a) * u128::from(b)) >> 64);
        }
    }
}
