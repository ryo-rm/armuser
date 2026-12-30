#![forbid(unsafe_code)]

use crate::bits::{bit, byte, cond_holds, Cond, Reg, Width};
use crate::decode::{Insn, Op, EMPTY};
use crate::state::{CpuState, Flow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Select {
    pub(crate) width: Width,
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) rm: Reg,
    pub(crate) cond: Cond,
    pub(crate) invert: bool,
    pub(crate) increment: u8,
}

impl Select {
    pub(crate) fn decode(word: u32) -> Self {
        Self {
            width: Width::new(byte(word, 31, 1)),
            rd: Reg::new(byte(word, 0, 5)),
            rn: Reg::new(byte(word, 5, 5)),
            rm: Reg::new(byte(word, 16, 5)),
            cond: Cond::new(byte(word, 12, 4)),
            invert: bit(word, 30),
            increment: byte(word, 10, 1),
        }
    }

    pub(crate) fn store(self) -> Insn {
        Insn {
            op: Op::CSEL,
            sf: self.width.code(),
            rd: self.rd.number(),
            rn: self.rn.number(),
            rm: self.rm.number(),
            a: self.cond.code(),
            b: u8::from(self.invert),
            c: self.increment,
            ..EMPTY
        }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self {
            width: Width::new(i.sf),
            rd: Reg::new(i.rd),
            rn: Reg::new(i.rn),
            rm: Reg::new(i.rm),
            cond: Cond::new(i.a),
            invert: i.b != 0,
            increment: i.c,
        }
    }

    #[inline]
    fn alternative(self, value: u64) -> u64 {
        // CSNEG combines the complement of CSINV with the increment of CSINC.
        let value = if self.invert { !value } else { value };
        value.wrapping_add(u64::from(self.increment))
    }
}

#[inline]
pub fn execute(i: &Insn, st: &mut CpuState) -> Flow {
    let op = Select::of(i);
    let take_first = cond_holds(st.pstate, op.cond.code());
    // Selecting the register before reading it took 0.82x on mixed wasm32 selects.
    let source = if take_first { op.rn } else { op.rm };
    let value = st.x_or_zero(source);
    let value = if take_first { value } else { op.alternative(value) };
    st.set_x_or_zero(op.rd, op.width.truncate(value));
    Flow::Next
}

#[test]
fn alternatives_and_zero_register() -> Result<(), crate::Error> {
    for (word, value) in [
        (0x9a82_1020, 5),
        (0x9a82_0020, 1),
        (0x9a82_0420, 2),
        (0xda82_0020, !1),
        (0xda82_0420, u64::MAX),
        (0x5a82_0420, 0xffff_ffff),
        (0x9a82_13e0, 0),
        (0x9a9f_0420, 1),
        (0x9a82_103f, 0),
        (0x1a82_e060, 0x8000_0000),
    ] {
        let op = Select::decode(word);
        assert_eq!(Select::of(&op.store()), op);
        super::check_registers(word, value, 0x100, 3)?;
    }
    Ok(())
}
