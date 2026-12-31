#![forbid(unsafe_code)]

// Taken branches end a block so the run loop can check the budget and the attention word.
use crate::bits::{bit, byte, cond_holds, field, sign_extend, Cond, Reg, Width};
use crate::decode::{Insn, Op};
use crate::state::{CpuState, Flow};

// Testing for ZR before the register read took 0.92x on native register branches.
#[inline]
fn operand(st: &CpuState, reg: Reg) -> u64 {
    if reg.number() == 31 {
        0
    } else {
        st.x_or_zero(reg)
    }
}

fn relative(pc: u64, offset: u32, bits: u32) -> u64 {
    pc.wrapping_add_signed(sign_extend(u64::from(offset), bits) << 2)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Predicate {
    Always,
    Flags(Cond),
    Compare { width: Width, reg: Reg, nonzero: bool },
    Test { reg: Reg, position: u8, nonzero: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Relative {
    pub(crate) predicate: Predicate,
    pub(crate) target: u64,
    pub(crate) link: bool,
}

impl Relative {
    fn decode(word: u32, pc: u64) -> Option<Self> {
        let reg = Reg::new(byte(word, 0, 5));
        let nonzero = bit(word, 24);
        let (predicate, target) = match field(word, 25, 6) {
            0x0a | 0x0b => (Predicate::Always, relative(pc, field(word, 0, 26), 26)),
            0x1a => (Predicate::Compare { width: Width::new(byte(word, 31, 1)), reg, nonzero }, relative(pc, field(word, 5, 19), 19)),
            0x1b => {
                let position = byte(word, 31, 1) << 5 | byte(word, 19, 5);
                (Predicate::Test { reg, position, nonzero }, relative(pc, field(word, 5, 14), 14))
            }
            _ if word & 0xff00_0010 == 0x5400_0000 => (Predicate::Flags(Cond::new(byte(word, 0, 4))), relative(pc, field(word, 5, 19), 19)),
            _ => return None,
        };
        Some(Self { predicate, target, link: predicate == Predicate::Always && bit(word, 31) })
    }

    fn store(self, word: u32) -> Insn {
        let fields = Insn { imm: self.target.cast_signed(), ..Insn::fields(word) };
        match self.predicate {
            Predicate::Always => Insn { op: if self.link { Op::BL } else { Op::B }, ..fields },
            Predicate::Flags(cond) => Insn { op: Op::BCOND, a: cond.code(), ..fields },
            Predicate::Compare { width, reg, nonzero } => Insn { op: Op::CBZ, sf: width.code(), rd: reg.number(), a: u8::from(nonzero), ..fields },
            Predicate::Test { reg, position, nonzero } => Insn { op: Op::TBZ, rd: reg.number(), a: position, b: u8::from(nonzero), ..fields },
        }
    }

    #[inline]
    pub(crate) fn of(i: &Insn, form: Form) -> Self {
        let predicate = match form {
            Form::Direct => Predicate::Always,
            Form::Flags => Predicate::Flags(Cond::new(i.a)),
            Form::Compare => Predicate::Compare { width: Width::new(i.sf), reg: Reg::new(i.rd), nonzero: i.a != 0 },
            Form::Test => Predicate::Test { reg: Reg::new(i.rd), position: i.a, nonzero: i.b != 0 },
        };
        Self { predicate, target: i.imm.cast_unsigned(), link: i.op == Op::BL }
    }

    #[inline]
    pub(crate) fn execute(self, st: &CpuState, next: &mut u64) -> Flow {
        let taken = match self.predicate {
            Predicate::Always => true,
            Predicate::Flags(cond) => cond_holds(st.pstate, cond.code()),
            Predicate::Compare { width, reg, nonzero } => (width.truncate(st.x_or_zero(reg)) != 0) == nonzero,
            Predicate::Test { reg, position, nonzero } => (operand(st, reg) & 1u64.wrapping_shl(u32::from(position)) != 0) == nonzero,
        };
        if !taken {
            return Flow::Next;
        }
        *next = self.target;
        Flow::Taken
    }
}

pub(crate) enum Form {
    Direct,
    Flags,
    Compare,
    Test,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Register {
    pub(crate) rn: Reg,
    pub(crate) op: Op,
}

impl Register {
    fn decode(word: u32) -> Option<Self> {
        let op = match word & 0xffff_fc1f {
            0xd61f_0000 => Op::BR,
            0xd63f_0000 => Op::BLR,
            0xd65f_0000 => Op::RET,
            _ => return None,
        };
        Some(Self { rn: Reg::new(byte(word, 5, 5)), op })
    }

    fn store(self, word: u32) -> Insn {
        Insn { op: self.op, rn: self.rn.number(), ..Insn::fields(word) }
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        Self { rn: Reg::new(i.rn), op: i.op }
    }

    #[inline]
    pub(crate) fn execute(self, st: &mut CpuState, pc: u64, next: &mut u64) -> Flow {
        // BLR X30 branches to the old link value.
        *next = operand(st, self.rn);
        if self.op == Op::BLR {
            st.set_x_or_zero(Reg::new(30), pc.wrapping_add(4));
        }
        Flow::Taken
    }
}

pub(crate) fn decode(w: u32, pc: u64) -> Result<Insn, &'static str> {
    if let Some(branch) = Relative::decode(w, pc) {
        return Ok(branch.store(w));
    }
    if let Some(branch) = Register::decode(w) {
        return Ok(branch.store(w));
    }
    crate::sys::decode(w)
}

#[inline]
pub(crate) fn direct(i: &Insn, st: &mut CpuState, pc: u64, next: &mut u64) -> Flow {
    let branch = Relative::of(i, Form::Direct);
    *next = branch.target;
    if branch.link {
        st.set_x_or_zero(Reg::new(30), pc.wrapping_add(4));
    }
    Flow::Taken
}

#[test]
fn stored_branches() -> Result<(), &'static str> {
    for (word, form, target) in [
        (0x17ff_ffff, Form::Direct, u64::MAX - 3),
        (0x9400_0001, Form::Direct, 4),
        (0x5400_0021, Form::Flags, 4),
        (0x35ff_ffff, Form::Compare, u64::MAX - 3),
        (0xb7f8_003f, Form::Test, 4),
    ] {
        let op = Relative::decode(word, 0).ok_or("relative branch")?;
        assert_eq!(op.target, target);
        assert_eq!(Relative::of(&op.store(word), form), op);
    }
    Ok(())
}

#[test]
fn link_and_fallthrough() -> Result<(), crate::Error> {
    use crate::{Engine, Event, Prot, RunFlags};
    let engine = Engine::new()?;
    let pc = 0x10000;
    engine.map(pc, 4096, Prot::R | Prot::X)?;
    for (offset, word) in [(0, 0xb500_001fu32), (4, 0xd63f_03c0), (8, 0xd420_0000), (12, 0xd400_0001)] {
        engine.write(pc + offset, &word.to_le_bytes())?;
    }
    let mut cpu = engine.new_cpu()?;
    let lr = Reg::new(30);
    cpu.state().pc = pc;
    cpu.state().set_x_or_sp(Reg::new(31), 1);
    cpu.state().set_x_or_zero(lr, pc + 12);
    assert!(matches!(cpu.run(5, RunFlags::NONE)?, Event::Syscall { .. }));
    assert_eq!(cpu.state().x_or_zero(lr), pc + 8);
    Ok(())
}
