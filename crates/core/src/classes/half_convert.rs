//! Integer, fixed-point and bitwise transfers between a half and a general register.
#![forbid(unsafe_code)]

use crate::bits::{bit, byte, low16, low32, Reg, Width};
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::fp::scalar::{Fixed, Rounding, Signedness};
use crate::half;
use crate::state::{fp_done, CpuState, Flow, FPCR_BITS, FPSR_BITS};
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x1e]);

const TO_INT: u8 = 0;
const FROM_INT: u8 = 1;
pub(crate) const FMOV_TO: u8 = 2;
pub(crate) const FMOV_FROM: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Transfer {
    ToInt(Rounding),
    ToHalf,
    MoveToInt,
    MoveToHalf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Convert {
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) width: Width,
    pub(crate) transfer: Transfer,
    pub(crate) sign: Signedness,
    pub(crate) fraction: u32,
}

impl Convert {
    fn decode(word: u32) -> Option<Result<Self, &'static str>> {
        if word & 0x7fc0_0000 != 0x1ec0_0000 {
            return None;
        }
        let integer = bit(word, 21);
        let scale = byte(word, 10, 6);
        if integer && scale != 0 {
            return None;
        }
        let (mode, op) = (byte(word, 19, 2), byte(word, 16, 3));
        let transfer = match (integer, mode, op) {
            (_, 3, 0 | 1) => Transfer::ToInt(Rounding::ZERO),
            (_, 0, 2 | 3) => Transfer::ToHalf,
            (true, 0..=2, 0 | 1) => Transfer::ToInt(Rounding::new(mode)),
            (true, 0, 4 | 5) => Transfer::ToInt(Rounding::AWAY),
            (true, 0, 6) => Transfer::MoveToInt,
            (true, 0, 7) => Transfer::MoveToHalf,
            _ => return None,
        };
        let width = Width::new(byte(word, 31, 1));
        let fraction = if integer { 0 } else { 64 - u32::from(scale) };
        if fraction > width.bits() {
            return Some(Err("half fixed-point conversion (32-bit register, scale below 32: UNDEFINED)\0"));
        }
        Some(Ok(Self { rd: Reg::new(byte(word, 0, 5)), rn: Reg::new(byte(word, 5, 5)), width, transfer, sign: Signedness::new(op), fraction }))
    }

    fn store(self) -> Insn {
        let (a, b) = match self.transfer {
            Transfer::ToInt(mode) => (TO_INT, mode.code()),
            Transfer::ToHalf => (FROM_INT, 0),
            Transfer::MoveToInt => (FMOV_TO, 0),
            Transfer::MoveToHalf => (FMOV_FROM, 0),
        };
        Insn {
            op: Op::HALF_CONVERT,
            rd: self.rd.number(),
            rn: self.rn.number(),
            sf: self.width.code(),
            a,
            b,
            c: self.sign.code(),
            imm: i64::from(self.fraction),
            ..EMPTY
        }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        let transfer = match i.a {
            TO_INT => Transfer::ToInt(Rounding::new(i.b)),
            FROM_INT => Transfer::ToHalf,
            FMOV_TO => Transfer::MoveToInt,
            _ => Transfer::MoveToHalf,
        };
        Self {
            rd: Reg::new(i.rd),
            rn: Reg::new(i.rn),
            width: Width::new(i.sf),
            transfer,
            sign: Signedness::new(i.c),
            fraction: low32(i.imm.cast_unsigned()),
        }
    }

    #[inline(always)]
    fn execute(self, st: &mut CpuState) {
        let Self { rd, rn, transfer, width, sign, fraction } = self;
        match transfer {
            Transfer::ToInt(rounding) => {
                let mut fl = st.fpcr & FPCR_BITS;
                let value = half::integer(low16(st.v_pair(rn).0), Fixed { fraction, mode: rounding, sign, width: width.bits() }, &mut fl);
                st.set_x_or_zero(rd, value);
                fp_done(st, st.fpsr | fl);
            }
            Transfer::ToHalf => {
                let mut fl = st.fpcr & FPCR_BITS;
                let value = sign.extend(width, st.x_or_zero(rn));
                let result = half::from_integer(value, fraction, sign, &mut fl);
                st.set_v_pair(rd, (u64::from(result), 0));
                fp_done(st, st.fpsr | fl);
            }
            Transfer::MoveToInt => {
                st.fpsr &= FPSR_BITS;
                st.set_x_or_zero(rd, u64::from(low16(st.v_pair(rn).0)));
            }
            Transfer::MoveToHalf => {
                st.fpsr &= FPSR_BITS;
                st.set_v_pair(rd, (u64::from(low16(st.x_or_zero(rn))), 0));
            }
        }
    }
}

pub fn decode(word: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Some(Convert::decode(word)?.map(Convert::store))
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    Convert::of(i).execute(st);
    Flow::Next
}

#[test]
fn half_transfers() -> Result<(), &'static str> {
    for word in [0x1ee4_03ff, 0x9ed8_003f, 0x1ec3_83e0, 0x9ee6_03e0, 0x1ee7_03ff] {
        let x = Convert::decode(word).ok_or("half transfer")??;
        assert_eq!(Convert::of(&x.store()), x);
    }
    Ok(())
}

#[test]
fn half_register_31() -> Result<(), &'static str> {
    let engine = crate::Engine::new().map_err(|_| "engine")?;
    let mut cpu = engine.new_cpu().map_err(|_| "cpu")?;
    let st = cpu.state();
    let last = Reg::new(31);
    st.set_x_or_sp(last, 0x1234);
    st.set_v_pair(last, (0x3e00, u64::MAX));
    for word in [0x1ee0_03ff, 0x1ee6_03e0, 0x1ee7_03ff] {
        let x = Convert::decode(word).ok_or("transfer")??;
        st.fpsr |= !FPSR_BITS;
        x.execute(st);
    }
    assert_eq!(st.x_or_sp(last), 0x1234);
    assert_eq!(st.x_or_zero(Reg::new(0)), 0x3e00);
    assert_eq!(st.v_pair(last), (0, 0));
    assert_eq!(st.fpsr, crate::state::FPSR_IXC);
    Ok(())
}
