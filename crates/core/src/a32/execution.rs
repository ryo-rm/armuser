//! The cursor and R15 agree at each instruction boundary. Only a successful
//! retirement advances IT, including a failed predicate and excluding a fault.
#![forbid(unsafe_code)]

use super::operands::{ItBlock, ThumbState};
use crate::bits::{index, low16, low32};

use super::*;
#[cfg(feature = "aot")]
use crate::arch::Entry;
use crate::arch::{FetchAt, Machine, Step, Straight, Window};

pub(crate) fn decode_bytes(insn: u32, thumb: ThumbState) -> Instruction {
    if !thumb {
        decode(insn)
    } else if low16(u64::from(insn)) >= 0xe800 {
        thumb::decode(insn.rotate_left(16), thumb::Encoding::Wide)
    } else {
        thumb::decode(insn, thumb::Encoding::Narrow)
    }
}

#[inline(never)]
pub(crate) fn run(s: &mut State, cx: &mut Ctx, running: &mut crate::engine::Running, (budget, flags): (u64, u32)) -> RawEvent {
    #[cfg(not(feature = "aot"))]
    let (pin, cur, attn) = crate::engine::Pin::new(running);
    #[cfg(feature = "aot")]
    let ((pin, cur, attn), cache) = running.pin_with_context();
    cx.fault = Fault { addr: 0, size: 0, code: 0 };
    let mut m = Mem::new(pin, cx);
    let hooks = !m.layout().breakpoints().is_empty();
    if hooks || flags & ARMU_RUN_EXACT != 0 {
        run_loop::<A32, true>(
            s,
            &mut m,
            cur,
            budget,
            hooks,
            attn,
            None,
            #[cfg(feature = "aot")]
            cache,
        )
    } else {
        run_loop::<A32, false>(
            s,
            &mut m,
            cur,
            budget,
            false,
            attn,
            None,
            #[cfg(feature = "aot")]
            cache,
        )
    }
}

#[derive(Default)]
struct A32 {
    // A32-only metadata in RawEvent.reserved: instruction PC, byte length,
    // refusal reason (0 undefined, 1 unpredictable, 2 unsupported), access kind.
    // insn is in little-endian memory order, first Thumb halfword in bits 15:0.
    event: RawEvent,
    #[cfg(feature = "aot")]
    refused: Option<u64>,
}

impl Isa for A32 {
    type State = State;
    type Insn = Insn32;
    fn pc(s: &State) -> u64 {
        s.r[15].into()
    }
    fn aligned(s: &State, pc: u64) -> bool {
        pc & if s.thumb { 1 } else { 3 } == 0
    }
    #[inline(always)]
    fn load<'c>(chunk: Chunk<'c, Insn32>, off: u64, s: &State) -> Option<&'c Insn32> {
        chunk.at(off).load().insn().filter(|i| i.matches(s.thumb))
    }
    #[inline(always)]
    fn decoded<'c>(st: &Self::State, m: &Mem, page: Page<'c, Self::Insn>, pc: u64) -> Option<Chunk<'c, Self::Insn>> {
        let k = index(low32(pc & 4095) >> Self::Insn::POSITION_SHIFT);
        let c = m.geo().decoded(page, k)?;
        Self::load(c, pc.wrapping_sub(c.base(pc)), st)?;
        Some(c)
    }
}
impl Exec for A32 {
    #[inline(always)]
    fn straight<'c>(
        &mut self,
        Machine { st: s, m }: Machine<Self::State>,
        Window { chunk, base: cbase }: Window<'c, Self::Insn>,
        Straight { pc, next, n }: Straight,
    ) -> (Option<&'c Insn32>, Outcome) {
        loop {
            let Some(i) = Self::load(chunk, pc.wrapping_sub(cbase), s) else { return (None, Outcome::Next) };
            let it = s.it;
            let Some(to) = low32(*pc).checked_add(i.bytes()) else {
                return (Some(i), self.step::<false>(i, Machine { st: s, m }, Step { pc: *pc, next, shown: None }));
            };
            macro_rules! go {
                () => {{
                    s.r[15] = to;
                    advance_it(s, it);
                    *n += 1;
                    *pc = to.into();
                    continue;
                }};
            }
            macro_rules! fast {
                ($e:expr) => {{
                    match $e {
                        Ok(Flow::Next) => go!(),
                        r => r,
                    }
                }};
            }
            let result = match i.passes(s) {
                Ok(false) => go!(),
                Err(e) => Err(e),
                Ok(true) => match &i.op {
                    Ok(op) => classes::dispatch32!(op, m, s, fast),
                    Err(e) => Err(*e),
                },
            };
            let result = commit(s, it, Some(to), result);
            *next = Self::pc(s);
            let retired = Retirement { i, pc: *pc, it };
            return (Some(i), self.complete(retired, m, result));
        }
    }
    #[inline(always)]
    fn step<const EXACT: bool>(&mut self, i: &Self::Insn, Machine { st: s, m }: Machine<Self::State>, Step { pc, next, .. }: Step) -> Outcome {
        let it = s.it;
        let result = advance(s, m, low32(pc).checked_add(i.bytes()), i.instruction());
        *next = Self::pc(s);
        self.complete(Retirement { i, pc, it }, m, result)
    }
}
impl Arch for A32 {
    const VARIABLE: bool = true;
    #[cfg(armuser_a32_replay)]
    const REPLAY_ENTRY: bool = true;
    fn boundary(bstart: u64, pc: u64) -> bool {
        pc == bstart || (pc ^ bstart) >= PAGE
    }
    fn bad(_: &Insn32) -> Option<u32> {
        None
    }
    fn block_len(_: Page<'_, Insn32>, _: usize) -> u32 {
        0
    }

    #[inline(never)]
    fn fetch_far<'c>(&mut self, m: &mut Mem, s: &Self::State, at: FetchAt<'c, '_>) -> Result<Fetch<'c, Insn32>, Exit> {
        let FetchAt { cur, pc, .. } = at;
        if pc.wrapping_sub(m.latest().hlo) < m.latest().hsize {
            return Err(Exit::Hostcall);
        }
        let mut ev = RawEvent { reserved: [pc, 0, 0, 0], ..Default::default() };
        let fetched = m.arm_fill(low32(pc), s.thumb, &mut ev);
        #[cfg(all(armuser_a32_replay, feature = "aot"))]
        let fetched = if at.replay_entry && pc & 4095 == 4094 && ev.reserved[1] == 4 {
            // Replay requires a compiled entry even when the crossing fetch faults and creates no page.
            m.arm_fill(low32(pc).wrapping_sub(2), true, &mut RawEvent::default())
        } else {
            fetched
        };
        match fetched {
            Ok((Some(page), _)) => {
                let chunk = page.chunk(index(low32(pc & 4095) >> 1)).ok_or(Exit::Internal)?;
                Ok(Fetch::Cached(cur.enter(page, pc & !4095, chunk)))
            }
            Ok((None, i)) => Ok(Fetch::Single(i)),
            Err(stop) => {
                self.event = fault(m, ev, stop);
                Err(Exit::FetchFault)
            }
        }
    }
    fn hostcall(s: &mut State, m: &mut Mem, pc: u64, ran: u64) -> RawEvent {
        let mut ev = RawEvent { ran, reserved: [pc, 0, 0, 0], ..Default::default() };
        if let Ok(target) = s.exchange(s.r[14]) {
            s.r[15] = target;
            s.it = 0;
            ev.kind = ARMU_EV_HOSTCALL;
            ev.addr = pc;
        } else {
            ev.kind = ARMU_EV_FAULT;
            ev.code = ARMU_FAULT_UNDEFINED;
            ev.reserved[2] = 1;
            m.cx.mon_ok = false;
            set_text(m.cx, "AArch32 unpredictable hostcall return address");
        }

        ev
    }
    fn finish(self, Machine { st: s, m }: Machine<Self::State>, pc: u64, exit: Exit) -> RawEvent {
        let mut ev = RawEvent { reserved: [pc, 0, 0, 0], ..Default::default() };
        match exit {
            Exit::Hostcall => return Self::hostcall(s, m, pc, 0),
            Exit::YieldBudget | Exit::YieldStopRequest => {
                ev.kind = ARMU_EV_YIELD;
                ev.code = if matches!(exit, Exit::YieldBudget) { ARMU_YIELD_BUDGET } else { ARMU_YIELD_STOP_REQUEST };
            }
            Exit::Breakpoint => {
                ev.kind = ARMU_EV_BREAKPOINT;
                ev.addr = pc;
            }
            Exit::Block | Exit::SysregTrap | Exit::Syscall | Exit::Brk | Exit::MemFault | Exit::FetchFault | Exit::Undefined(_) | Exit::Internal => {
                return self.event
            }
            #[cfg(feature = "aot")]
            Exit::Compiled => return self.event,
        }
        ev
    }
    #[cfg(feature = "aot")]
    fn checkpoint(&mut self) {
        self.refused = None;
    }
    #[cfg(feature = "aot")]
    fn compiled(
        &mut self,
        Machine { st: s, m }: Machine<Self::State>,
        Entry { page, base, pc, used, limit }: Entry<Self::Insn>,
        cache: &mut crate::jit::ContextCache,
    ) -> Entered {
        use crate::jit::ArmExit;
        if self.refused == Some(base) {
            return Entered::No;
        }
        self.refused = None;
        if !cfg!(armuser_a32_replay) && (s.it != 0 || pc & 4095 == 4094 && page.load(2047).insn().is_none()) {
            return Entered::No;
        }
        // Replay enters at every successor, even before a cursor miss has filled its record.
        #[cfg(armuser_a32_replay)]
        if pc & 4095 != 4094 && page.load(index(low32(pc & 4095) >> 1)).insn().is_none() {
            return Entered::No;
        }
        let before = *used;
        match crate::jit::enter_arm(s, m, used, limit, page.head, cache) {
            ArmExit::Stop(ev) => {
                self.event = ev;
                return Entered::Stop;
            }
            ArmExit::Refused => self.refused = Some(u64::from(s.r[15] & !4095)),
            ArmExit::Leave(true) if !cfg!(armuser_a32_replay) && before != *used && *used < limit && !m.attention() => {
                return Entered::Interp;
            }
            ArmExit::Leave(_) => {}
        }
        if before != *used || m.attention() {
            return Entered::Boundary;
        }
        #[cfg(armuser_a32_replay)]
        return Entered::Unavailable;
        #[cfg(not(armuser_a32_replay))]
        Entered::No
    }
}

struct Retirement<'a> {
    i: &'a Insn32,
    pc: u64,
    it: u8,
}

impl A32 {
    // The stop event is in self.event.
    const STOPPED: Outcome = Outcome::MemFault;

    #[inline(always)]
    fn complete(&mut self, Retirement { i, pc, it }: Retirement<'_>, m: &mut Mem, result: Result<Flow, Stop>) -> Outcome {
        let ev = || RawEvent { insn: i.bits, reserved: [pc, i.len(), 0, 0], ..Default::default() };
        match result {
            Ok(Flow::Next) => Outcome::Next,
            Ok(Flow::Branch(_)) => Outcome::Taken,
            Ok(Flow::Svc(imm)) => {
                self.event = svc(m, ev(), it, imm);
                Outcome::Syscall
            }
            Err(stop) => {
                self.event = fault(m, ev(), stop);
                Self::STOPPED
            }
        }
    }
}

#[inline(always)]
fn advance_it(s: &mut State, it: u8) {
    ItBlock::new(it).advance(s);
}

pub(super) fn svc(m: &mut Mem, mut ev: RawEvent, it: u8, imm: u32) -> RawEvent {
    m.cx.mon_ok = false;
    // SVC uses the access slot for the pre-instruction IT state on retry.
    ev.reserved[3] = it.into();
    ev.kind = ARMU_EV_SYSCALL;
    ev.code = imm;
    ev
}

pub(super) fn fault(m: &mut Mem, mut ev: RawEvent, stop: Stop) -> RawEvent {
    if m.cx.fault.code == FAULT_NOMEM {
        return RawEvent::default();
    }
    ev.kind = ARMU_EV_FAULT;
    let (code, reason, name) = match stop {
        Stop::Fault { address, access, cause } => return memory_fault(m, ev, (address, access, cause)),
        Stop::Breakpoint => (ARMU_FAULT_BRK, 0, "AArch32 breakpoint"),
        Stop::Counter => (ARMU_FAULT_SYSREG, 0, "AArch32 counter register"),
        Stop::Unpredictable => (ARMU_FAULT_UNDEFINED, 1, "AArch32 unpredictable instruction"),
        Stop::Unsupported => (ARMU_FAULT_UNDEFINED, 2, "AArch32 unsupported instruction"),
        Stop::Undefined => (ARMU_FAULT_UNDEFINED, 0, "AArch32 undefined instruction"),
        #[cfg(test)]
        Stop::Budget | Stop::Svc(_) => (ARMU_FAULT_UNDEFINED, 0, "AArch32 undefined instruction"),
    };
    m.cx.mon_ok = false;
    ev.code = code;
    ev.reserved[2] = reason;
    set_text(m.cx, name);
    ev
}

fn memory_fault(m: &mut Mem, mut ev: RawEvent, (address, access, cause): (u32, Access, Cause)) -> RawEvent {
    let kind = match access {
        Access::Fetch => ARMU_FAULT_FETCH,
        Access::Read => ARMU_FAULT_READ,
        Access::Write => ARMU_FAULT_WRITE,
    };
    ev.reserved[3] = kind.into();
    ev.addr = address.into();
    ev.size = m.cx.fault.size;
    ev.code = match cause {
        Cause::Alignment => ARMU_FAULT_ALIGN,
        Cause::Permission => kind | ARMU_FAULT_PROT,
        Cause::Translation => kind,
    };
    if m.cx.fault.code & FAULT_NO_FRAME != 0 {
        ev.kind = ARMU_EV_NO_FRAME;
    } else {
        m.cx.mon_ok = false;
    }
    set_text(m.cx, "AArch32 memory access");
    ev
}

#[inline(always)]
pub(super) fn advance(s: &mut State, m: &mut Mem, next: Option<u32>, i: Instruction) -> Result<Flow, Stop> {
    let it = s.it;
    let result = i.execute(m, s, next);
    commit(s, it, next, result)
}
#[inline(always)]
fn commit(s: &mut State, it: u8, next: Option<u32>, result: Result<Flow, Stop>) -> Result<Flow, Stop> {
    let flow = result?;
    s.r[15] = match flow {
        Flow::Branch(t) => t,
        Flow::Next | Flow::Svc(_) => next.ok_or(Stop::Unpredictable)?,
    };
    advance_it(s, it);
    Ok(flow)
}
