//! A compiled block uses the same cached instruction and retirement rules as the interpreter.
#![forbid(unsafe_code)]

use super::execution::{advance, fault, svc};
#[cfg(feature = "jit")]
use super::operands::ItBlock;
use super::operands::ThumbState;
use super::*;
use crate::bits::{index, low32};

struct Fetched {
    event: RawEvent,
    instruction: Result<Instruction, Stop>,
}

#[inline(always)]
fn retire(s: &mut State, m: &mut Mem, ran: &mut u64, Fetched { event: ev, instruction: fetched }: Fetched) -> Option<RawEvent> {
    let pc = s.r[15];
    let it = s.it;
    let result = match fetched {
        Ok(i) => advance(s, m, pc.checked_add(low32(ev.reserved[1])), i),
        Err(stop) => Err(stop),
    };
    match result {
        Ok(flow) => {
            *ran = ran.wrapping_add(1);
            if let Flow::Svc(imm) = flow {
                return Some(svc(m, ev, it, imm));
            }
        }
        Err(stop) => return Some(fault(m, ev, stop)),
    }
    None
}

impl State {
    #[cfg(all(armuser_a32_replay, feature = "jit"))]
    pub(crate) fn replay_it(&self) -> u8 {
        self.it
    }

    pub(crate) fn entry(&self) -> u32 {
        (self.r[15] & 4095) | u32::from(self.thumb)
    }

    // Out-of-page results encode LEAVE and INTERP for arm_check_entry.
    pub(crate) const HELPER_LEAVE: u32 = 4096;
    const HELPER_INTERP: u32 = Self::HELPER_LEAVE + 1;

    // LINK updates ctx.page to the page that supplied the running code.
    // A cold entry or an alias of the other instruction set needs an interpreter fetch.
    pub(crate) fn compiled_step(&mut self, m: &mut Mem, ctx: &mut crate::jit::JitCtx, (k, pc): (u32, u64)) -> u32 {
        #[cfg(feature = "jit")]
        if crate::jit::COUNT {
            HELPER_CALLS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        }
        let thumb = self.thumb;
        let mut ev = RawEvent { reserved: [pc, 0, 0, 0], ..Default::default() };
        let record = Page::<Insn32>::at_addr(ctx.page).and_then(|p| p.load(index(k & 2047)).insn()).filter(|i| i.matches(thumb));
        m.cx.fault = Fault { addr: 0, size: 0, code: 0 };
        let fetched = match record {
            Some(i) => {
                ev.insn = i.bits;
                ev.reserved[1] = i.len();
                Ok(i.instruction())
            }
            // Only replay enters compiled code at a split Thumb fetch.
            #[cfg(armuser_a32_replay)]
            None if thumb && pc & 4095 == 4094 => {
                m.arm_bytes(low32(pc), thumb, &mut ev).map(|_| decode_bytes(ev.insn, thumb).checked(m.engine().arm_features))
            }
            None => return Self::HELPER_INTERP,
        };
        #[cfg(armuser_a32_replay)]
        let before = ctx.used;
        let view = m.view_gen();
        let result = retire(self, m, &mut ctx.used, Fetched { event: ev, instruction: fetched });
        if m.view_gen() != view {
            crate::jit::set_view(ctx, m);
        }
        #[cfg(armuser_a32_replay)]
        replay::helper(before, ctx.used);
        if result.is_some() {
            ctx.arm_event = result;
            return Self::HELPER_LEAVE;
        }
        self.resume(ctx, thumb)
    }

    fn resume(&self, ctx: &mut crate::jit::JitCtx, thumb: ThumbState) -> u32 {
        if self.thumb == thumb && self.it == 0 && u64::from(self.r[15] & !4095) == ctx.base {
            // A different hot loop can enter a page compiled for cheap
            // integer code. Include memory misses in the observed share.
            // Reconsider at a checkpoint or after leaving this page.
            ctx.arm_helpers += 1;
            let span = ctx.used - ctx.arm_window;
            if !cfg!(armuser_a32_replay) && span >= 32 {
                if u64::from(ctx.arm_helpers) * 2 > span {
                    ctx.arm_helpers = u32::MAX;
                    return Self::HELPER_LEAVE;
                }
                ctx.arm_window = ctx.used;
                ctx.arm_helpers = 0;
            }
            self.entry()
        } else {
            Self::HELPER_LEAVE
        }
    }
}

#[cfg(feature = "jit")]
impl Instruction {
    pub(crate) fn ends_block(self) -> bool {
        match self.op {
            Err(_) | Ok(classes::Op::Control(control::Control::Svc(_))) => true,
            Ok(op) => op.writes_pc(),
        }
    }
}

#[cfg(feature = "jit")]
pub(crate) use {
    alu::{Accumulate, Count, Data, Flags, Multiply, Operand, Product},
    classes::Destination,
    transfer::{Direction, Multiple, Transfer},
};

#[cfg(feature = "jit")]
impl Instruction {
    pub(crate) fn it(self) -> Option<u8> {
        match self.op {
            Ok(classes::Op::Thumb(thumb::Special::It(it))) => Some(it),
            _ => None,
        }
    }

    pub(crate) fn predicated(self, it: u8) -> bool {
        self.it_rule == classes::ItRule::Predicated || self.it_rule == classes::ItRule::Last && ItBlock::new(it).last()
    }

    pub(crate) fn compare_branch(self) -> Option<(u8, bool, u32)> {
        match self.op {
            Ok(classes::Op::Thumb(thumb::Special::CompareBranch { rn, nonzero, offset })) => Some((rn, nonzero, offset)),
            _ => None,
        }
    }

    pub(crate) fn table(self) -> Option<(u8, u8, bool)> {
        match self.op {
            Ok(classes::Op::Thumb(thumb::Special::Table { rn, rm, half })) => Some((rn, rm, half)),
            _ => None,
        }
    }

    pub(crate) fn branch(self) -> Option<(u8, u32, bool, bool)> {
        match self.op {
            Ok(classes::Op::Control(control::Control::Branch { offset, link, thumb })) => Some((self.condition, offset, link, thumb)),
            _ => None,
        }
    }

    pub(crate) fn exchange(self) -> Option<(u8, u8, bool)> {
        match self.op {
            Ok(classes::Op::Control(control::Control::Exchange { reg, link })) => Some((self.condition, reg, link)),
            _ => None,
        }
    }

    pub(crate) fn multiply(self) -> Option<(u8, Multiply)> {
        match self.op {
            Ok(classes::Op::Multiply(t)) => Some((self.condition, t)),
            _ => None,
        }
    }

    pub(crate) fn multiple(self) -> Option<(u8, Multiple)> {
        match self.op {
            Ok(classes::Op::Multiple(t)) => Some((self.condition, t)),
            _ => None,
        }
    }

    pub(crate) fn transfer(self) -> Option<(u8, Transfer)> {
        match self.op {
            Ok(classes::Op::Transfer(t)) => Some((self.condition, t)),
            _ => None,
        }
    }

    pub(crate) fn data(self) -> Option<(u8, Data)> {
        match self.op {
            Ok(classes::Op::Data(d)) => Some((self.condition, d)),
            _ => None,
        }
    }
}

const fn state_offset(offset: usize) -> u32 {
    let [a, b, c, d, ..] = offset.to_le_bytes();
    u32::from_le_bytes([a, b, c, d])
}

pub(crate) const APSR_OFFSET: u32 = state_offset(core::mem::offset_of!(State, apsr));

pub(crate) const THUMB_OFFSET: u32 = state_offset(core::mem::offset_of!(State, thumb));

pub(crate) const IT_OFFSET: u32 = state_offset(core::mem::offset_of!(State, it));

#[cfg(feature = "jit")]
static HELPER_CALLS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

#[cfg(feature = "jit")]
pub fn helper_calls() -> Option<u64> {
    crate::jit::COUNT.then(|| HELPER_CALLS.load(core::sync::atomic::Ordering::Relaxed))
}
