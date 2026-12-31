use crate::bits::{operand, Reg};
use crate::state::CpuState;

pub(crate) mod arith;
pub(crate) mod binary;
pub(crate) mod bitfield;
pub(crate) mod logical;
pub(crate) mod moves;
mod other;
pub(crate) mod product;
pub(crate) mod select;
pub(crate) mod unary;
pub(crate) use other::{decode_immediate, decode_register};

operand!(Flags, 1, Keep = 0, Set = 1);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reg31 {
    Sp,
    Zero,
}

impl Reg31 {
    // A flag-setting instruction discards Rd 31 even when the form otherwise writes SP.
    #[inline]
    pub(crate) fn destination(self, flags: Flags) -> Self {
        match flags {
            Flags::Keep => self,
            Flags::Set => Self::Zero,
        }
    }

    #[inline]
    pub(crate) fn read(self, st: &CpuState, rn: Reg) -> u64 {
        match self {
            Self::Sp => st.x_or_sp(rn),
            Self::Zero => st.x_or_zero(rn),
        }
    }

    #[inline]
    pub(crate) fn write(self, st: &mut CpuState, rd: Reg, value: u64) {
        match self {
            Self::Sp => st.set_x_or_sp(rd, value),
            Self::Zero => st.set_x_or_zero(rd, value),
        }
    }
}

#[cfg(test)]
fn check_registers(word: u32, x0: u64, sp: u64, nzcv: u32) -> Result<(), crate::Error> {
    use crate::{Engine, Event, Prot, RunFlags};

    let engine = Engine::new()?;
    let pc = 0x10000;
    engine.map(pc, 4096, Prot::R | Prot::X)?;
    engine.write(pc, &word.to_le_bytes())?;
    engine.write(pc + 4, &0xd400_0001u32.to_le_bytes())?;
    let mut cpu = engine.new_cpu()?;
    let st = cpu.state();
    st.pc = pc;
    st.pstate = 0x3000_0000;
    for (r, value) in [(1, 5), (2, 1), (3, 0xffff_ffff_8000_0000), (31, 0x100)] {
        st.set_x_or_sp(Reg::new(r), value);
    }
    assert!(matches!(cpu.run(0, RunFlags::NONE)?, Event::Syscall { .. }));
    let st = cpu.state();
    assert_eq!((st.x_or_sp(Reg::new(0)), st.x_or_sp(Reg::new(31)), st.pstate >> 28), (x0, sp, nzcv), "{word:#x}");
    Ok(())
}
