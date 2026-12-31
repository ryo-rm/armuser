//! Shared operands for the SIMD classes registered in classes.rs.
//! Each class decodes a typed operation and stores it in the existing Insn fields.
//! The interpreter and emitter must agree on those fields, including unused register bits.
//! Vector register 31 always names V31, including when the destination is also a source.
#![forbid(unsafe_code)]

use crate::bits::{byte, operand, Reg};
use crate::decode::{Insn, Op, EMPTY};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Registers {
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) rm: Reg,
}

impl Registers {
    pub(crate) fn decode(word: u32) -> Self {
        Self { rd: Reg::new(byte(word, 0, 5)), rn: Reg::new(byte(word, 5, 5)), rm: Reg::new(byte(word, 16, 5)) }
    }

    pub(crate) fn store(self, op: Op) -> Insn {
        Insn { op, rd: self.rd.number(), rn: self.rn.number(), rm: self.rm.number(), ..EMPTY }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { rd: Reg::new(i.rd), rn: Reg::new(i.rn), rm: Reg::new(i.rm) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    Scalar,
    D64,
    Q128,
}

impl Shape {
    #[inline]
    pub(crate) fn vector(q: u8) -> Self {
        if q == 0 {
            Self::D64
        } else {
            Self::Q128
        }
    }

    #[inline]
    pub(crate) fn of(scalar: i64, q: u8) -> Self {
        if scalar != 0 {
            Self::Scalar
        } else {
            Self::vector(q)
        }
    }
}

operand!(Rounding, 7, NearestEven = 0, PlusInf = 1, MinusInf = 2, TowardZero = 3, NearestAway = 4, Current = 5);

#[test]
fn vector_register_31() -> Result<(), crate::Error> {
    use crate::{Engine, Event, Prot, RunFlags};
    for (word, v0, v31) in [
        (0xce02_0c3fu32, 0x11, 0x07), // eor3 v31.16b, v1.16b, v2.16b, v3.16b
        (0xce02_0fe0, 0x86, 0x80),    // eor3 v0.16b, v31.16b, v2.16b, v3.16b
        (0xce1f_0c20, 0x85, 0x80),    // eor3 v0.16b, v1.16b, v31.16b, v3.16b
        (0xce02_7c20, 0x83, 0x80),    // eor3 v0.16b, v1.16b, v2.16b, v31.16b
        (0xce1f_7fff, 0x11, 0x80),    // eor3 v31.16b, v31.16b, v31.16b, v31.16b
    ] {
        let engine = Engine::new()?;
        let pc = 0x10000;
        engine.map(pc, 4096, Prot::R | Prot::X)?;
        engine.write(pc, &word.to_le_bytes())?;
        engine.write(pc + 4, &0xd400_0001u32.to_le_bytes())?;
        let mut cpu = engine.new_cpu()?;
        let st = cpu.state();
        st.pc = pc;
        st.fpsr = 0x10;
        for (r, value) in [(0, 0x11), (1, 1), (2, 2), (3, 4), (31, 0x80)] {
            st.set_v(Reg::new(r), [value; 16]);
        }
        assert!(matches!(cpu.run(0, RunFlags::NONE)?, Event::Syscall { .. }));
        let st = cpu.state();
        assert_eq!(st.v(Reg::new(0)), [v0; 16]);
        assert_eq!(st.v(Reg::new(31)), [v31; 16]);
        assert_eq!(st.fpsr, 0x10);
    }
    Ok(())
}
