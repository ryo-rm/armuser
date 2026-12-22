//! AArch32 user state and interpreter.
mod alu;
pub(crate) mod classes;
pub(crate) mod control;
mod crc;
mod dsp;
pub(crate) mod dual;
#[cfg(test)]
mod encoding;
pub(crate) mod media;
mod neon;
mod profile;
mod sync;
mod system;
#[cfg(test)]
mod tests;
mod thumb;
mod transfer;
pub(crate) mod vfp;

pub use crate::engine::GuestCpu;
use crate::engine::{Chunk, Cursor, Page, Record, Regs};
#[cfg(feature = "aot")]
use crate::run::arch::Entered;
use crate::run::{
    arch::{Arch, Exec, Fetch, Isa},
    run_loop, Exit,
};
use crate::state::Flow as Outcome;
#[cfg(test)]
use crate::Prot;
use crate::{state::*, vmem::Mem};
pub type Engine = crate::engine::ArmEngine<'static>;
pub(crate) use classes::Instruction;
use classes::{decode, Flow, Insn32, Op};

#[derive(Clone, Default)]
pub struct State {
    /// R15 holds the fetch address. Operand reads go through operand().
    pub r: [u32; 16],
    /// D0-D31. S0-S31 alias the halves of D0-D15.
    pub d: [u64; 32],
    pub tpidruro: u32,
    /// TPIDRURW, the thread register that user mode writes. The snapshot of armu_cpu_aarch32_state does not carry it.
    pub tpidrurw: u32,
    fpscr: u32,
    /// N, Z, C, V, Q in bits 31:27, SSBS in bit 23 and GE in bits 19:16.
    apsr: u32,
    thumb: bool,
    it: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
// Internal decode and execution failures. Budget and SVC only appear in
// test expectations. A running CPU reports either through RawEvent.
pub enum Stop {
    #[cfg(test)]
    Budget,
    Undefined,
    Unpredictable,
    Unsupported,
    Breakpoint,
    // A read of the counter or its frequency, which the host answers.
    Counter,
    Fault {
        address: u32,
        access: Access,
        cause: Cause,
    },
    #[cfg(test)]
    Svc(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Fetch,
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Translation,
    Permission,
    Alignment,
}

impl Stop {
    #[cfg(test)]
    fn fault(address: u32, access: Access, cause: Cause) -> Self {
        Self::Fault { address, access, cause }
    }
}

impl State {
    const APSR: u32 = 0xf88f_0000;

    /// User-mode CPSR with IT[1:0] in 26:25 and IT[7:2] in 15:10.
    pub fn cpsr(&self) -> u32 {
        self.apsr | 0x10 | u32::from(self.thumb) << 5 | u32::from(self.it & 3) << 25 | u32::from(self.it & 0xfc) << 8
    }

    pub fn fpscr(&self) -> u32 {
        self.fpscr
    }

    /// Complete the instruction of len bytes at pc that stopped with ARMU_FAULT_SYSREG: move to the next instruction and advance the IT state.
    pub fn step_over(&mut self, len: u32) {
        self.r[15] = self.r[15].wrapping_add(len);
        let it = self.it;
        advance_it(self, it);
    }

    /// Restore the VFP regset, refusing unimplemented control bits before changing the bank.
    pub fn restore_vfp(&mut self, d: [u64; 32], fpscr: u32) -> Result<(), Stop> {
        Self::validate(&self.r, self.cpsr(), fpscr)?;
        self.d = d;
        self.fpscr = fpscr;
        Ok(())
    }

    /// Validate the entire general-register snapshot before replacing the integer state.
    pub fn restore(&mut self, r: [u32; 16], cpsr: u32) -> Result<(), Stop> {
        let (thumb, it) = Self::validate(&r, cpsr, self.fpscr)?;
        self.r = r;
        self.apsr = cpsr & Self::APSR;
        self.thumb = thumb;
        self.it = it;
        Ok(())
    }

    pub(crate) fn valid(&self) -> bool {
        Self::validate(&self.r, self.cpsr(), self.fpscr).is_ok()
    }

    fn validate(r: &[u32; 16], cpsr: u32, fpscr: u32) -> Result<(bool, u8), Stop> {
        let thumb = cpsr & 0x20 != 0;
        let it = ((cpsr >> 25 & 3) | (cpsr >> 8 & 0xfc)) as u8;
        let invalid_it = it != 0 && (!thumb || it & 15 == 0 || it >> 4 == 15 || it >> 4 == 14 && !(it & 15).is_power_of_two());
        if fpscr & !profile::PROFILE.fpscr_mask != 0
            || cpsr & !(Self::APSR | 0x0600_fc20) != 0x10
            || invalid_it
            || r[15] & if thumb { 1 } else { 3 } != 0
        {
            return Err(Stop::Unpredictable);
        }
        Ok((thumb, it))
    }

    fn set_reg(&mut self, reg: u8, value: u32) {
        self.r[usize::from(reg & 15)] = value;
    }
    fn operand(&self, reg: u8) -> u32 {
        if reg == 15 {
            self.r[15].wrapping_add(if self.thumb { 4 } else { 8 })
        } else {
            self.r[usize::from(reg & 15)]
        }
    }

    fn condition(&self, cond: u8) -> bool {
        let [n, z, c, v] = [31, 30, 29, 28].map(|b| self.apsr >> b & 1 != 0);
        let positive = match cond >> 1 {
            0 => z,
            1 => c,
            2 => n,
            3 => v,
            4 => c && !z,
            5 => n == v,
            6 => !z && n == v,
            _ => return true, // AL and the separate unconditional encoding space
        };
        positive != (cond & 1 != 0)
    }

    fn exchange(&mut self, target: u32) -> Result<u32, Stop> {
        if target & 3 == 2 {
            return Err(Stop::Unpredictable);
        }
        self.thumb = target & 1 != 0;
        Ok(target & !1)
    }
}

pub(crate) fn decode_bytes(insn: u32, thumb: bool) -> Instruction {
    if !thumb {
        decode(insn)
    } else if insn as u16 >= 0xe800 {
        thumb::decode(insn.rotate_left(16), true)
    } else {
        thumb::decode(insn, false)
    }
}

#[inline(never)]
pub(crate) fn run(s: &mut State, cx: &mut Ctx, running: &mut crate::engine::Running, budget: u64, flags: u32) -> RawEvent {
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
        let k = ((pc & 4095) >> Self::Insn::POSITION_SHIFT) as usize;
        let c = m.geo().decoded(page, k)?;
        Self::load(c, pc.wrapping_sub(c.base(pc)), st)?;
        Some(c)
    }
}
impl Exec for A32 {
    #[inline(always)]
    fn straight<'c>(
        &mut self,
        chunk: Chunk<'c, Insn32>,
        cbase: u64,
        pc: &mut u64,
        next: &mut u64,
        s: &mut State,
        m: &mut Mem,
        n: &mut u64,
    ) -> (Option<&'c Insn32>, Outcome) {
        loop {
            let Some(i) = Self::load(chunk, pc.wrapping_sub(cbase), s) else { return (None, Outcome::Next) };
            let it = s.it;
            let Some(to) = s.r[15].checked_add(i.len() as u32) else { return (Some(i), self.step::<false>(i, s, m, *pc, next, &mut None)) };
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
            let result = match i.instruction().passes(s) {
                Ok(false) => go!(),
                Err(e) => Err(e),
                Ok(true) => match i.op {
                    Ok(op) => classes::dispatch32!(op, m, s, fast),
                    Err(e) => Err(e),
                },
            };
            let result = commit(s, it, Some(to), result);
            return (Some(i), self.complete(i, s, m, *pc, next, it, result));
        }
    }
    #[inline(always)]
    fn step<const EXACT: bool>(&mut self, i: &Insn32, s: &mut State, m: &mut Mem, pc: u64, next: &mut u64, _: &mut Option<&mut Regs>) -> Outcome {
        let it = s.it;
        let result = advance(s, m, pc as u32, i.len() as u32, i.instruction());
        self.complete(i, s, m, pc, next, it, result)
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
    fn fetch_far<'c>(&mut self, m: &mut Mem, cur: &'c Cursor, pc: u64, s: &State, _replay_entry: bool) -> Result<Fetch<'c, Insn32>, Exit> {
        if pc.wrapping_sub(m.latest().hlo) < m.latest().hsize {
            return Err(Exit::Hostcall);
        }
        let mut ev = RawEvent { reserved: [pc, 0, 0, 0], ..Default::default() };
        let fetched = m.arm_fill(pc as u32, s.thumb, &mut ev);
        #[cfg(armuser_a32_replay)]
        let fetched = if _replay_entry && pc & 4095 == 4094 && ev.reserved[1] == 4 {
            // Replay requires a compiled entry even when the crossing fetch faults and creates no page.
            m.arm_fill(pc as u32 - 2, true, &mut RawEvent::default())
        } else {
            fetched
        };
        match fetched {
            Ok((Some(page), _)) => {
                let chunk = page.chunk(((pc & 4095) >> 1) as usize).ok_or(Exit::Internal)?;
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
    fn finish(self, s: &mut State, m: &mut Mem, pc: u64, exit: Exit) -> RawEvent {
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
            _ => return self.event,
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
        s: &mut State,
        m: &mut Mem,
        page: Page<'_, Self::Insn>,
        base: u64,
        pc: u64,
        used: &mut u64,
        limit: u64,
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
        if pc & 4095 != 4094 && page.load(((pc & 4095) >> 1) as usize).insn().is_none() {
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

impl A32 {
    // The stop event is in self.event.
    const STOPPED: Outcome = Outcome::MemFault;

    #[inline(always)]
    fn complete(&mut self, i: &Insn32, s: &State, m: &mut Mem, pc: u64, next: &mut u64, it: u8, result: Result<Flow, Stop>) -> Outcome {
        *next = Self::pc(s);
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
    if it != 0 {
        s.it = if it & 7 == 0 { 0 } else { it & 0xe0 | (it << 1 & 31) };
    }
}

fn svc(m: &mut Mem, mut ev: RawEvent, it: u8, imm: u32) -> RawEvent {
    m.cx.mon_ok = false;
    // SVC uses the access slot for the pre-instruction IT state on retry.
    ev.reserved[3] = it.into();
    ev.kind = ARMU_EV_SYSCALL;
    ev.code = imm;
    ev
}

fn fault(m: &mut Mem, mut ev: RawEvent, stop: Stop) -> RawEvent {
    if m.cx.fault.code == FAULT_NOMEM {
        return RawEvent::default();
    }
    ev.kind = ARMU_EV_FAULT;
    if let Stop::Fault { address, access, cause } = stop {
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
    } else {
        ev.code = match stop {
            Stop::Breakpoint => ARMU_FAULT_BRK,
            Stop::Counter => ARMU_FAULT_SYSREG,
            _ => ARMU_FAULT_UNDEFINED,
        };
        m.cx.mon_ok = false;
        let (reason, name) = match stop {
            Stop::Breakpoint => (0, "AArch32 breakpoint"),
            Stop::Counter => (0, "AArch32 counter register"),
            Stop::Unpredictable => (1, "AArch32 unpredictable instruction"),
            Stop::Unsupported => (2, "AArch32 unsupported instruction"),
            _ => (0, "AArch32 undefined instruction"),
        };
        ev.reserved[2] = reason;
        set_text(m.cx, name);
    }

    ev
}

#[cfg(feature = "aot")]
#[inline(always)]
fn retire(s: &mut State, m: &mut Mem, ran: &mut u64, ev: RawEvent, fetched: Result<Instruction, Stop>) -> Option<RawEvent> {
    let pc = s.r[15];
    let it = s.it;
    let result = match fetched {
        Ok(i) => advance(s, m, pc, ev.reserved[1] as u32, i),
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

#[cfg(feature = "aot")]
impl State {
    #[cfg(armuser_a32_replay)]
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
    pub(crate) fn compiled_step(&mut self, m: &mut Mem, ctx: &mut crate::jit::JitCtx, k: u32, pc: u64) -> u32 {
        #[cfg(feature = "jit")]
        if crate::jit::COUNT {
            HELPER_CALLS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        }
        let thumb = self.thumb;
        let mut ev = RawEvent { reserved: [pc, 0, 0, 0], ..Default::default() };
        let record = Page::<Insn32>::at_addr(ctx.page).and_then(|p| p.load(k as usize & 2047).insn()).filter(|i| i.matches(thumb));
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
                m.arm_bytes(pc as u32, thumb, &mut ev).map(|_| decode_bytes(ev.insn, thumb).checked(m.engine().arm_features))
            }
            None => return Self::HELPER_INTERP,
        };
        #[cfg(armuser_a32_replay)]
        let before = ctx.used;
        let view = m.view_gen();
        let result = retire(self, m, &mut ctx.used, ev, fetched);
        if m.view_gen() != view {
            crate::jit::set_view(ctx, m);
        }
        #[cfg(armuser_a32_replay)]
        replay::helper(before, ctx.used);
        if result.is_some() {
            ctx.arm_event = result;
            return Self::HELPER_LEAVE;
        }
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

#[inline(always)]
fn advance(s: &mut State, m: &mut Mem, pc: u32, len: u32, i: Instruction) -> Result<Flow, Stop> {
    let next = pc.checked_add(len);
    let it = s.it;
    let result = i.execute(m, s, next.is_some());
    commit(s, it, next, result)
}
#[inline(always)]
fn commit(s: &mut State, it: u8, next: Option<u32>, result: Result<Flow, Stop>) -> Result<Flow, Stop> {
    let flow = result?;
    s.r[15] = match flow {
        Flow::Branch(t) => t,
        _ => next.ok_or(Stop::Unpredictable)?,
    };
    advance_it(s, it);
    Ok(flow)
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
        self.it_rule == classes::ItRule::Predicated || self.it_rule == classes::ItRule::Last && it & 7 == 0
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

#[cfg(feature = "aot")]
pub(crate) const APSR_OFFSET: u32 = core::mem::offset_of!(State, apsr) as u32;

#[cfg(feature = "aot")]
pub(crate) const THUMB_OFFSET: u32 = core::mem::offset_of!(State, thumb) as u32;

#[cfg(feature = "aot")]
pub(crate) const IT_OFFSET: u32 = core::mem::offset_of!(State, it) as u32;

// The single-CPU replay takes a sample after each observed run. Count
// actual helper calls, including dynamic slow paths and unretired faults.
#[cfg(armuser_a32_replay)]
pub mod replay {
    use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

    static CALLS: AtomicU32 = AtomicU32::new(0);
    static RETIRED: AtomicU32 = AtomicU32::new(0);
    static FIRST: AtomicU32 = AtomicU32::new(0);

    pub(super) fn helper(before: u64, after: u64) {
        CALLS.fetch_add(1, Relaxed);
        RETIRED.fetch_add((after - before) as u32, Relaxed);
        if before == 0 {
            FIRST.store(1, Relaxed);
        }
    }

    pub fn take() -> (u32, u32, bool) {
        (CALLS.swap(0, Relaxed), RETIRED.swap(0, Relaxed), FIRST.swap(0, Relaxed) != 0)
    }
}

#[cfg(feature = "jit")]
static HELPER_CALLS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

#[cfg(feature = "jit")]
pub fn helper_calls() -> Option<u64> {
    crate::jit::COUNT.then(|| HELPER_CALLS.load(core::sync::atomic::Ordering::Relaxed))
}
