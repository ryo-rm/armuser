#![forbid(unsafe_code)]

use crate::bits::{byte, field, sign_extend, Reg, Width};
use crate::decode::{Insn, Op, EMPTY};
use crate::mem_ops::{DOUBLEWORD, LOAD, POST_INDEX};
use crate::state::{CpuState, Flow};
use crate::vmem::Mem;

pub(crate) struct LoadPost {
    base: Reg,
    target: Reg,
    offset: i64,
}

impl LoadPost {
    pub(crate) fn decode(word: u32) -> Self {
        Self { base: Reg::new(byte(word, 5, 5)), target: Reg::new(byte(word, 0, 5)), offset: sign_extend(u64::from(field(word, 12, 9)), 9) }
    }

    pub(crate) fn store(self) -> Insn {
        Insn {
            op: Op::LDRX_POST,
            rd: self.target.number(),
            rn: self.base.number(),
            sf: Width::X64.code(),
            a: DOUBLEWORD,
            b: LOAD,
            c: POST_INDEX,
            imm: self.offset,
            ..EMPTY
        }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { base: Reg::new(i.rn), target: Reg::new(i.rd), offset: i.imm }
    }
}

#[inline]
pub(crate) fn execute(i: &Insn, st: &mut CpuState, mem: &mut Mem) -> Flow {
    let LoadPost { base, target, offset } = LoadPost::of(i);
    let addr = st.x_or_sp(base);
    let Some(value) = mem.ld::<u64>(addr) else {
        return Flow::MemFault;
    };
    // Writeback follows a successful access. If the registers alias, the load wins.
    st.set_x_or_sp(base, addr.wrapping_add_signed(offset));
    st.set_x_or_zero(target, value);
    Flow::Next
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Engine, Error, Event, FaultKind, Prot, RunFlags};

    #[test]
    fn load_wins_on_alias() -> Result<(), Error> {
        let engine = Engine::new()?;
        let pc = 0x10000;
        engine.map(pc, 4096, Prot::R | Prot::X)?;
        engine.write(pc, &0xf840_8421u32.to_le_bytes())?; // ldr x1, [x1], #8
        engine.write(pc + 4, &0xd400_0001u32.to_le_bytes())?;
        engine.write(pc + 8, &42u64.to_le_bytes())?;
        let mut cpu = engine.new_cpu()?;
        let base = Reg::new(1);
        cpu.state().pc = pc;
        cpu.state().set_x_or_sp(base, pc + 8);
        assert!(matches!(cpu.run(0, RunFlags::NONE)?, Event::Syscall { .. }));
        assert_eq!(cpu.state().x_or_sp(base), 42);
        Ok(())
    }

    #[test]
    fn register_31() -> Result<(), Error> {
        let engine = Engine::new()?;
        let pc = 0x10000;
        let data = 0x20000;
        engine.map(pc, 4096, Prot::R | Prot::X)?;
        engine.map(data, 4096, Prot::R | Prot::W)?;
        engine.write(pc, &0xf840_87ffu32.to_le_bytes())?; // ldr xzr, [sp], #8
        engine.write(pc + 4, &0xf800_87ffu32.to_le_bytes())?; // str xzr, [sp], #8
        engine.write(pc + 8, &0xd400_0001u32.to_le_bytes())?;
        engine.write(data, &[0xff; 16])?;
        let mut cpu = engine.new_cpu()?;
        let sp = Reg::new(31);
        cpu.state().pc = pc;
        cpu.state().set_x_or_sp(sp, data);
        assert!(matches!(cpu.run(0, RunFlags::NONE)?, Event::Syscall { .. }));
        assert_eq!(cpu.state().x_or_sp(sp), data + 16);
        let mut bytes = [0xff; 8];
        engine.read(data + 8, &mut bytes)?;
        assert_eq!(bytes, [0; 8]);
        Ok(())
    }

    #[test]
    fn fault_then_retry() -> Result<(), Error> {
        let engine = Engine::new()?;
        let pc = 0x10000;
        let data = 0x20000;
        engine.map(pc, 4096, Prot::R | Prot::X)?;
        engine.write(pc, &0xf85f_87e0u32.to_le_bytes())?;
        engine.write(pc + 4, &0xd400_0001u32.to_le_bytes())?;
        let mut cpu = engine.new_cpu()?;
        let sp = Reg::new(31);
        let target = Reg::new(0);
        cpu.state().pc = pc;
        cpu.state().set_x_or_sp(sp, data);
        cpu.state().set_x_or_zero(target, 17);
        let event = cpu.run(0, RunFlags::NONE)?;
        assert!(matches!(event, Event::Fault { fault: FaultKind::Read, addr, size: 8, .. } if addr == data));
        assert_eq!(cpu.state().pc, pc);
        assert_eq!(cpu.state().x_or_sp(sp), data);
        assert_eq!(cpu.state().x_or_zero(target), 17);
        engine.map(data, 4096, Prot::R)?;
        engine.write(data, &u64::MAX.to_le_bytes())?;
        assert!(matches!(cpu.run(0, RunFlags::NONE)?, Event::Syscall { .. }));
        assert_eq!(cpu.state().x_or_sp(sp), data - 8);
        assert_eq!(cpu.state().x_or_zero(target), u64::MAX);
        Ok(())
    }
}
