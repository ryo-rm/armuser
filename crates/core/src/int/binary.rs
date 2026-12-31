#![forbid(unsafe_code)]

use crate::bits::{byte, field, low32, operand, Reg, Shift, Width};
use crate::decode::{Insn, Op, EMPTY};
use crate::state::{CpuState, Flow};

operand!(Sign, 1, Unsigned = 0, Signed = 1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Divide(Sign),
    Shift(Shift),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Binary {
    pub(crate) width: Width,
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) rm: Reg,
    pub(crate) operation: Operation,
}

impl Binary {
    pub(super) fn decode(word: u32) -> Result<Self, &'static str> {
        let operation = match field(word, 10, 6) {
            2 | 3 => Operation::Divide(Sign::new(byte(word, 10, 1))),
            8..=11 => Operation::Shift(Shift::new(byte(word, 10, 2))),
            _ => return Err("2-source (crc/pacga/other)\0"),
        };
        Ok(Self {
            width: Width::new(byte(word, 31, 1)),
            rd: Reg::new(byte(word, 0, 5)),
            rn: Reg::new(byte(word, 5, 5)),
            rm: Reg::new(byte(word, 16, 5)),
            operation,
        })
    }

    pub(super) fn store(self) -> Insn {
        let (op, a) = match self.operation {
            Operation::Divide(sign) => (Op::DIV, sign.code()),
            Operation::Shift(shift) => (Op::SHV, shift.code()),
        };
        Insn { op, a, rd: self.rd.number(), rn: self.rn.number(), rm: self.rm.number(), sf: self.width.code(), ..EMPTY }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn, op: Op) -> Self {
        let operation = if op == Op::DIV { Operation::Divide(Sign::new(i.a)) } else { Operation::Shift(Shift::new(i.a)) };
        Self { width: Width::new(i.sf), rd: Reg::new(i.rd), rn: Reg::new(i.rn), rm: Reg::new(i.rm), operation }
    }
}

// Zero divisors give zero. Signed overflow returns the most negative value.
#[inline(always)]
fn divide(width: Width, sign: Sign, a: u64, b: u64) -> u64 {
    match (width, sign) {
        (Width::X64, Sign::Unsigned) => a.checked_div(b).unwrap_or_default(),
        (Width::W32, Sign::Unsigned) => u64::from(low32(a).checked_div(low32(b)).unwrap_or(0)),
        (Width::X64, Sign::Signed) => a.cast_signed().checked_div(b.cast_signed()).unwrap_or(if b == 0 { 0 } else { i64::MIN }).cast_unsigned(),
        (Width::W32, Sign::Signed) => {
            let (x, y) = (low32(a).cast_signed(), low32(b).cast_signed());
            u64::from(x.checked_div(y).unwrap_or(if y == 0 { 0 } else { i32::MIN }).cast_unsigned())
        }
    }
}

#[inline(always)]
pub(crate) fn execute(i: &Insn, st: &mut CpuState, tag: Op) -> Flow {
    let Binary { width, rd, rn, rm, operation } = Binary::of(i, tag);
    let b = st.x_or_zero(rm);
    let a = st.x_or_zero(rn);
    match operation {
        Operation::Divide(sign) => st.set_x_or_zero(rd, divide(width, sign, a, b)),
        Operation::Shift(shift) => {
            let amount = low32(b);
            // Selecting results took 0.89x for mixed native shifts and 0.76x on wasm32.
            match width {
                Width::X64 => {
                    let l = core::hint::select_unpredictable(shift == Shift::Lsl, a.wrapping_shl(amount), a.wrapping_shr(amount));
                    let r = core::hint::select_unpredictable(
                        shift == Shift::Asr,
                        a.cast_signed().wrapping_shr(amount).cast_unsigned(),
                        a.rotate_right(amount),
                    );
                    let value = core::hint::select_unpredictable(matches!(shift, Shift::Lsl | Shift::Lsr), l, r);
                    st.set_x_or_zero(rd, value);
                }
                Width::W32 => {
                    let word = low32(a);
                    let l = core::hint::select_unpredictable(shift == Shift::Lsl, word.wrapping_shl(amount), word.wrapping_shr(amount));
                    let r = core::hint::select_unpredictable(
                        shift == Shift::Asr,
                        word.cast_signed().wrapping_shr(amount).cast_unsigned(),
                        word.rotate_right(amount),
                    );
                    let value = core::hint::select_unpredictable(matches!(shift, Shift::Lsl | Shift::Lsr), l, r);
                    st.set_x_or_zero(rd, u64::from(value));
                }
            }
        }
    }
    Flow::Next
}

#[test]
fn binary_registers() -> Result<(), crate::Error> {
    for (word, value) in
        [(0x9adf_0820, 0), (0x9ac2_0fe0, 0), (0x9ac2_0c3f, 0), (0x9ac2_2020, 10), (0x9adf_2420, 5), (0x1ac2_2be0, 0), (0x9ac2_2c3f, 0)]
    {
        super::check_registers(word, value, 0x100, 3)?;
    }
    assert_eq!(divide(Width::X64, Sign::Signed, 1 << 63, u64::MAX), 1 << 63);
    assert_eq!(divide(Width::W32, Sign::Signed, 1 << 31, u64::MAX), 1 << 31);
    Ok(())
}
