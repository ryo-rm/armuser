//! The cursor owns the lifetime of decoded instructions. Count straight-line
//! A64 execution by PC distance, and check budgets and attention at taken
//! branches and page boundaries. Exact runs check before every instruction.
#![forbid(unsafe_code)]

use crate::bits::{index, low32};

pub use crate::api::armu_cpu_run;
use crate::api::Hook;
pub(crate) use crate::arch;
use crate::decode::{decode_for, Op};
use crate::dispatch::ends_block;
use crate::engine::{Chunk, Cursor, Gate, Layout, Page, Record, Regs, Running};
use crate::memory::{fetch_slow, page_install, peek_word, NoPage};
use crate::state::*;
use crate::vmem::Mem;
use arch::{Arch, Exec, Fetch, FetchAt, Isa, Machine, Step, Straight, Window, A64};
#[cfg(feature = "aot")]
use arch::{Entered, Entry};

// How a run ends.
pub(crate) enum Exit {
    YieldBudget,
    YieldStopRequest,
    Breakpoint,
    Block,
    SysregTrap,
    Hostcall,
    Syscall,
    Brk,
    MemFault,
    FetchFault,
    // Some: the word a record of Op::BAD was decoded from. None: an instruction found, while it ran, that it is undefined.
    Undefined(Option<u32>),
    Internal,
    #[cfg(all(feature = "aot", feature = "aarch32"))]
    Compiled,
}

fn event(kind: u32, code: u32, addr: u64, (insn, size): (u32, u32)) -> RawEvent {
    RawEvent { kind, code, addr, insn, size, ran: 0, reserved: [0; 4] }
}

// Keep the loop result the size of one event. A host failure has no guest event: kind zero means
// allocation failed unless the compiled A32 replay reports an unavailable instruction in code.
const NO_EVENT: u32 = 0;

fn fault_event(st: &mut CpuState, m: &mut Mem, pc: u64, f: Fault) -> RawEvent {
    let insn = peek_word(m.reload().0, pc);
    fault_event_of(st, m, pc, (f, insn))
}
// The same for a caller that knows the instruction word.
fn fault_event_of(st: &mut CpuState, m: &mut Mem, pc: u64, (Fault { code, addr, size }, insn): (Fault, u32)) -> RawEvent {
    st.pc = pc;
    m.cx.mon_ok = false;
    event(ARMU_EV_FAULT, code, addr, (insn, size))
}

// ARMU_EV_NO_FRAME: the instruction at pc needs a page of the frame region that has no frame. It is no fault of the guest: pc stays at
// the instruction, which the next run executes from its start, and the exclusive monitor stays as it is, so that a guest takes the same
// path whether or not its pages had their frames (a load-exclusive and its store-exclusive on two sides of the event still pair).
fn no_frame_event(st: &mut CpuState, m: &mut Mem, pc: u64, f: Fault) -> RawEvent {
    st.pc = pc;
    event(ARMU_EV_NO_FRAME, f.code & 0xff, f.addr, (peek_word(m.reload().0, pc), f.size))
}

// Instructions from the record i of the page, which holds one, up to and including the one that ends the block, or to the end of the page.
// The records up to there hold instructions: what ends a straight line of decoded records ends a block (memory.rs, fill). Where the
// allocator had no memory for the rest of the line, the block ends before the first empty record.
fn block_len(page: Page<'_, crate::decode::Insn>, i: usize) -> u32 {
    let mut n = 0;
    // the last instruction of the page ends the block whatever it is
    for k in i..PAGE_WORDS {
        let op = page.load(k).op;
        if op == Op::NONE {
            break;
        }
        n += 1;
        if ends_block(op) {
            break;
        }
    }
    n
}

// The chunk of pc, when pc is in the page the cursor is in (Cursor::page) and that page has the record of pc: where the cursor missed, pc
// left a chunk for another one of the page; at the start of a run, the page is the one the last run ended in. None when a fetch must
// find the page or decode the record.
#[inline(always)]
fn next_chunk<'c, A: Isa>(st: &A::State, m: &Mem, cur: &'c Cursor, pc: u64) -> Option<Chunk<'c, A::Insn>> {
    let (page, base) = cur.page_of()?;
    let off = pc.wrapping_sub(base);
    if off >= PAGE || !A::aligned(st, pc) {
        return None;
    }
    A::decoded(st, m, page, pc)
}

fn is_hostcall<A: Isa>(st: &A::State, l: &Layout, pc: u64) -> bool {
    A::aligned(st, pc) && pc.wrapping_sub(l.hlo) < l.hsize
}

pub(crate) fn is_breakpoint(l: &Layout, pc: u64) -> bool {
    let ex = l.breakpoints();
    let (mut lo, mut hi) = (0usize, ex.len());
    while lo < hi {
        let m = lo + (hi - lo) / 2;
        if ex.get(m).is_some_and(|&x| x < pc) {
            lo = m + 1;
        } else {
            hi = m;
        }
    }
    ex.get(lo) == Some(&pc)
}

// Text of a system register or system instruction word: "mrs S3_3_C13_C0_2", "sys #3, C7, C11, #1".
fn name_sysreg(cx: &mut Ctx, w: u32) {
    if (w & 0xffd00000) == 0xd5100000 {
        Text::new(cx)
            .s(if (w >> 21) & 1 != 0 { "mrs" } else { "msr" })
            .s(" S")
            .u((w >> 19) & 3)
            .s("_")
            .u((w >> 16) & 7)
            .s("_C")
            .u((w >> 12) & 15)
            .s("_C")
            .u((w >> 8) & 15)
            .s("_")
            .u((w >> 5) & 7);
    } else {
        Text::new(cx).s("sys #").u((w >> 16) & 7).s(", C").u((w >> 12) & 15).s(", C").u((w >> 8) & 15).s(", #").u((w >> 5) & 7);
    }
}

// What the short way of a miss found.
enum Near<'c, I: Record> {
    Hit(Chunk<'c, I>), // the chunk of pc, in the page that is now the page of the cursor
    Hostcall,          // pc entered the hostcall region
    Far,               // neither: fetch_page finds out what
}

// The cursor misses. The two outcomes that code which calls across its pages, and a guest that calls its host, pay all the time: a pc of
// the direct region whose page is in its slot and has the record of pc, and a pc in the hostcall region. This is a function of its
// own with no call on any path: fetch_page carries the decoder and the allocator (a WebAssembly optimizer inlines its callees into
// it), and an outcome found inside it pays for their frame.
// A slot holds a decoded page only while its page is executable (engine.rs, Slot): a record found here needs no test, and page_install
// makes the test where a record is decoded. The view of the direct region is not reloaded here: a data access that misses it does that.
#[inline(never)]
fn fetch_near<'c, A: Isa>(st: &A::State, m: &mut Mem, cur: &'c Cursor, pc: u64) -> Near<'c, A::Insn> {
    let l = m.latest();
    let off = pc.wrapping_sub(l.dlo);
    if !A::aligned(st, pc) {
        return Near::Far; // a fault, wherever pc points
    }
    if off >= l.dsize {
        // The hostcall region and the direct region never meet (memory.rs, set_hostcall_region, direct_layout).
        if pc.wrapping_sub(l.hlo) < l.hsize {
            return Near::Hostcall;
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(page) = cur.mapped(pc) {
            if let Some(c) = A::decoded(st, m, page, pc) {
                return Near::Hit(cur.enter(page, pc & !(PAGE - 1), c));
            }
        }
        return Near::Far;
    }
    let Some(pg) = usize::try_from(off >> 12).ok().and_then(|k| l.slots().get(k)).and_then(|slot| m.engine().page_of(slot.get())) else {
        return Near::Far;
    };
    match A::decoded(st, m, pg, pc) {
        Some(c) => Near::Hit(cur.enter(pg, pc & !(PAGE - 1), c)), // the region begins at a page
        None => Near::Far,
    }
}

// The cursor misses and fetch_near has no answer: find the decoded page of pc and its base address, and decode the record of pc if it is
// empty (memory.rs, fill): the cursor enters the page, which has the record, so the run loop does not come back for the same pc, and
// the result is the chunk of pc. Err(Hostcall) when pc entered the hostcall region, Err(FetchFault) with cx.fault
// and the text set when the fetch faults. The view of the direct region is reloaded on the way.
#[cold]
#[inline(never)]
fn fetch_page<'c>(m: &mut Mem, cur: &'c Cursor, pc: u64) -> Result<Chunk<'c>, Exit> {
    let geo = m.geo();
    let (l, cx, eng) = m.reload();
    if pc & 3 != 0 {
        cx.fault = Fault { code: ARMU_FAULT_FETCH, addr: pc, size: 0 };
        set_text(cx, "unaligned pc");
        return Err(Exit::FetchFault);
    }
    if pc.wrapping_sub(l.hlo) < l.hsize {
        return Err(Exit::Hostcall);
    }
    if pc.wrapping_sub(l.dlo) >= l.dsize {
        // not in the direct region: the page map
        return match fetch_slow(eng, cx, pc) {
            Ok((page, base)) => {
                #[cfg(target_arch = "wasm32")]
                cur.remember(base, page.head);
                geo.decoded(page, index(low32((pc - base) >> 2))).map(|c| cur.enter(page, base, c)).ok_or(Exit::Internal)
            }
            Err(NoPage::Hostcall) => Err(Exit::Hostcall), // the region came between the load of the layout above and the lock
            Err(NoPage::Fault) => Err(Exit::FetchFault),  // fetch_slow set cx.fault and the text
        };
    }
    // A slot holds a decoded page only while its page is executable (engine.rs, Slot): a record found here needs no test, and page_install
    // makes the test where a record is decoded. fetch_near has just looked at this slot: the look is made again because the layout was
    // loaded again, and another cpu may have decoded the record meanwhile. It costs a load where a record is decoded for the first time.
    let idx = (pc - l.dlo) >> 12;
    let at = index(low32((pc & (PAGE - 1)) >> 2));
    if let Some(pg) = usize::try_from(idx).ok().and_then(|k| l.slots().get(k)).and_then(|slot| eng.page_of(slot.get())) {
        if let Some(c) = geo.decoded(pg, at) {
            return Ok(cur.enter(pg, l.dlo + (idx << 12), c));
        }
    }
    match page_install(eng, cx, pc, idx) {
        // The run loop comes back for as long as the record of pc is empty: a page that still lacks it would be a loop without an end.
        Some(pg) => geo.decoded(pg, at).map(|c| cur.enter(pg, l.dlo + (idx << 12), c)).ok_or(Exit::Internal),
        None => Err(Exit::FetchFault), // page_install set cx.fault and the text
    }
}

// Runs without hooks access memory directly. The exact step shadows this
// macro to expose the register copy to the hook.
macro_rules! access {
    ($e:expr) => {
        $e
    };
    ($when:expr, $e:expr) => {
        $e
    };
}

impl Isa for A64 {
    type State = CpuState;
    type Insn = crate::decode::Insn;
    #[inline(always)]
    fn pc(st: &CpuState) -> u64 {
        st.pc
    }
    #[inline(always)]
    fn aligned(_: &CpuState, pc: u64) -> bool {
        pc & 3 == 0
    }
    #[inline(always)]
    fn load<'c>(chunk: Chunk<'c>, off: u64, _: &CpuState) -> Option<&'c Self::Insn> {
        chunk.at(off).load().insn()
    }
    #[inline(always)]
    fn decoded<'c>(_: &Self::State, m: &Mem, page: Page<'c, Self::Insn>, pc: u64) -> Option<Chunk<'c, Self::Insn>> {
        let k = index(low32((pc & 4095) >> Self::Insn::POSITION_SHIFT));
        m.geo().decoded(page, k)
    }
}
impl Exec for A64 {
    #[inline(always)]
    fn step<const EXACT: bool>(&mut self, ins: &Self::Insn, Machine { st, m }: Machine<Self::State>, Step { pc, next, mut shown }: Step) -> Flow {
        let op = ins.op;
        *next = pc.wrapping_add(4);
        // An instruction that gets the memory side may call the memory hook, which reads the cpu's registers: in a run with the hook they are set
        // from the run's copy first, with the pc of the accessing instruction and every register the instructions before it wrote. Of the
        // classes, those that end a block: an access can fault.
        macro_rules! access {
            ($e:expr) => {
                access!(true, $e)
            };
            ($when:expr, $e:expr) => {{
                if EXACT {
                    if let Some(regs) = shown.as_deref_mut() {
                        if $when {
                            st.pc = pc;
                            regs.set(st);
                        }
                    }
                }
                $e
            }};
        }

        macro_rules! fast {
            ($e:expr) => {
                $e
            };
        }
        a64_arms!(op, ins, st, m, pc, next)
    }
    #[inline(always)]
    fn straight<'c>(
        &mut self,
        Machine { st, m }: Machine<Self::State>,
        Window { chunk, base: cbase }: Window<'c, Self::Insn>,
        Straight { pc, next, n }: Straight,
    ) -> (Option<&'c Self::Insn>, Flow) {
        // Derive the PC from the record instead of advancing it every step (native UMULH 0.74x).
        let records = chunk.remaining(pc.wrapping_sub(cbase));
        let position = |count: usize| pc.wrapping_add(u64::try_from(count).unwrap_or_default() << 2);
        for rec in records {
            let distance = core::ptr::from_ref(rec).addr().wrapping_sub(records.as_ptr().addr()) / core::mem::size_of_val(rec);
            let seen = rec.load();
            let (op, here) = (seen.op, position(distance));
            if op <= Op::BAD {
                // Recomputing the exit PC keeps it out of the hot path (native FMADD 0.91x).
                *pc = position(distance);
                *n = u64::from(distance != 0);
                return (seen.insn(), Flow::Undefined);
            }
            let Some(ins) = seen.insn() else { return (None, Flow::Next) };
            // The common outcome of a run without hooks goes on to the next record of the chunk from its arm instead of through the shared handling in run_loop.
            macro_rules! fast {
                ($e:expr) => {{
                    let f = $e;
                    if f == Flow::Next {
                        continue;
                    }
                    f
                }};
            }

            // Set fall-through before dispatch on WebAssembly (wasm32 immediate CCMP 0.84x).
            #[cfg(target_family = "wasm")]
            {
                *next = here.wrapping_add(4);
            }
            let flow = a64_arms!(op, ins, st, m, here, next);
            #[cfg(not(target_family = "wasm"))]
            if matches!(flow, Flow::Next | Flow::DropCursor) {
                *next = here.wrapping_add(4);
            }
            *pc = here;
            *n = 1;
            return (Some(ins), flow);
        }
        *pc = position(records.len());
        *n = u64::from(!records.is_empty());
        (None, Flow::Next)
    }
}
impl Arch for A64 {
    const VARIABLE: bool = false;
    #[cfg(armuser_a32_replay)]
    const REPLAY_ENTRY: bool = false;
    fn boundary(_: u64, _: u64) -> bool {
        true
    }
    #[inline(always)]
    fn bad(i: &Self::Insn) -> Option<u32> {
        (i.op == Op::BAD).then_some(low32(i.imm.cast_unsigned()))
    }
    fn block_len(page: Page<'_, crate::decode::Insn>, start: usize) -> u32 {
        block_len(page, start)
    }
    fn fetch_far<'c>(&mut self, m: &mut Mem, _: &Self::State, FetchAt { cur, pc, .. }: FetchAt<'c, '_>) -> Result<Fetch<'c, Self::Insn>, Exit> {
        fetch_page(m, cur, pc).map(Fetch::Cached)
    }
    fn hostcall(st: &mut CpuState, _: &mut Mem, pc: u64, ran: u64) -> RawEvent {
        hostcall(st, pc, ran)
    }
    fn finish(self, Machine { st, m }: Machine<Self::State>, pc: u64, exit: Exit) -> RawEvent {
        finish(st, m, pc, exit)
    }
    #[cfg(feature = "aot")]
    // Inlining the entry conversion here slows the wasm64 interpreter loop.
    #[cfg_attr(target_arch = "wasm32", inline(always))]
    #[cfg_attr(not(target_arch = "wasm32"), inline(never))]
    fn compiled(
        &mut self,
        Machine { st, m }: Machine<Self::State>,
        Entry { page, base, pc, used, limit }: Entry<Self::Insn>,
        cache: &mut crate::jit::ContextCache,
    ) -> Entered {
        #[cfg(feature = "aarch32")]
        let st = crate::jit::Bank::A64(st);
        match crate::jit::enter(st, m, page.head, base, pc, used, limit, cache) {
            None => Entered::No,
            Some(true) => Entered::Interp,
            Some(false) => Entered::Boundary,
        }
    }
}

impl<'c, I: Record> Window<'c, I> {
    const EMPTY: Self = Self { chunk: Chunk::NONE, base: 0 };

    #[inline(always)]
    fn at(chunk: Chunk<'c, I>, pc: u64) -> Self {
        Self { chunk, base: chunk.base(pc) }
    }
}

struct Run<'a, 'm, 'r, A: Arch, const EXACT: bool> {
    arch: A,
    st: &'a mut A::State,
    m: &'a mut Mem<'m>,
    shown: Option<&'a mut Regs<'r>>,
    hooks: bool,
    pc: u64,
    used: u64,
    start: u64,
    limit: u64,
    #[cfg(feature = "aot")]
    cache: Option<&'a mut crate::jit::ContextCache>,
    #[cfg(feature = "aot")]
    skip: u64,
}

// Avoid packing and unpacking the branch result on wasm32 (B.cond 0.95x).
#[cfg_attr(target_arch = "wasm32", repr(u32))]
enum Progress {
    #[cfg(not(target_arch = "wasm32"))]
    Miss,
    Next,
    Taken,
}

enum Source {
    Cached,
    #[cfg(feature = "aarch32")]
    Single,
}

// A checkpoint invalidates the caller's window. Keep the assignment at
// the borrow site so a chunk cannot survive a change of layout.
macro_rules! check_attn {
    ($run:ident, $cur:ident, $window:ident) => {
        if $run.m.attention() {
            $run.checkpoint(&mut $cur)?;
            $window = Window::EMPTY;
        }
    };
}

// Re-enter long loops periodically so the WebAssembly engine can switch to optimized code on the next call.
#[cfg(feature = "aot")]
const ACTIVATION_BUDGET: u64 = 1 << 20;

macro_rules! jit_try {
    ($run:ident, $cur:ident, $window:ident) => {{
        #[cfg(feature = "aot")]
        let entered = $run.cache.is_some()
            && $run.pc != $run.skip
            && loop {
                let limit = $run.limit.min($run.used.saturating_add(ACTIVATION_BUDGET));
                match $run.compiled(&$cur, limit) {
                    Entered::No => break false,
                    #[cfg(feature = "aarch32")]
                    Entered::Stop => return Err(Exit::Compiled),
                    #[cfg(armuser_a32_replay)]
                    Entered::Unavailable => return Ok(event(NO_EVENT, ARMU_ERR_UNIMPL.cast_unsigned(), 0, (0, 0))),
                    Entered::Interp => {
                        // The instruction at pc must run once in the interpreter.
                        $run.resume();
                        $run.skip = $run.pc;
                        break true;
                    }
                    Entered::Boundary => {
                        $run.resume();
                        $run.budget()?;
                        check_attn!($run, $cur, $window);
                        if $run.hostcall() {
                            return Ok($run.call());
                        }
                        if $run.used < limit {
                            break true;
                        }
                    }
                }
            };
        #[cfg(not(feature = "aot"))]
        let entered = false;
        entered
    }};
}

macro_rules! jit_enter {
    ($run:ident, $cur:ident, $window:ident) => {
        if jit_try!($run, $cur, $window) {
            continue;
        }
    };
}

#[cfg(target_arch = "wasm32")]
macro_rules! taken {
    ($run:ident, $cur:ident, $window:ident) => {{
        check_attn!($run, $cur, $window);
        if $run.pc.wrapping_sub($window.base) >= PAGE && $run.hostcall() {
            return Ok($run.call());
        }
        jit_enter!($run, $cur, $window);
    }};
}

macro_rules! before_step {
    ($run:ident, $cur:ident, $window:ident) => {
        if EXACT {
            $run.budget()?;
            check_attn!($run, $cur, $window);
            if $run.hooks && is_breakpoint($run.m.layout(), $run.pc) {
                return Err(Exit::Breakpoint);
            }
        }
        #[cfg(armuser_a32_replay)]
        if !EXACT && A::REPLAY_ENTRY {
            jit_enter!($run, $cur, $window);
        }
    };
}

impl<A: Arch, const EXACT: bool> Run<'_, '_, '_, A, EXACT> {
    #[cfg(feature = "aot")]
    #[inline(always)]
    fn compiled(&mut self, cur: &Cursor, limit: u64) -> Entered {
        match (cur.page_of(), self.cache.as_deref_mut()) {
            (Some((page, base)), Some(cache)) if A::aligned(self.st, self.pc) && self.pc.wrapping_sub(base) < PAGE => {
                // Only the count needs an address across the compiled call.
                let mut used = self.used;
                let entry = Entry { page, base, pc: self.pc, used: &mut used, limit };
                let result = self.arch.compiled(Machine { st: self.st, m: self.m }, entry, cache);
                self.used = used;
                result
            }
            _ => Entered::No,
        }
    }

    #[cfg(feature = "aot")]
    #[inline(always)]
    fn resume(&mut self) {
        self.pc = A::pc(self.st);
        self.start = self.pc;
    }

    #[inline(always)]
    fn budget(&self) -> Result<(), Exit> {
        if self.used >= self.limit {
            Err(Exit::YieldBudget)
        } else {
            Ok(())
        }
    }

    #[inline(always)]
    fn checkpoint(&mut self, cur: &mut Cursor) -> Result<(), Exit> {
        self.arch.checkpoint();
        if self.m.checkpoint(cur) & ATTN_STOP != 0 {
            Err(Exit::YieldStopRequest)
        } else {
            Ok(())
        }
    }

    #[inline(always)]
    fn hostcall(&self) -> bool {
        is_hostcall::<A>(self.st, self.m.latest(), self.pc)
    }

    #[inline(always)]
    fn call(&mut self) -> RawEvent {
        A::hostcall(self.st, self.m, self.pc, self.used)
    }

    #[inline(always)]
    fn block_event(&mut self, cur: &Cursor) -> Result<(), Exit> {
        let cx = &mut self.m.cx;
        if cx.flags & ARMU_RUN_BLOCK_EVENTS == 0 || cx.blk_left != 0 && cx.blk_next == self.pc {
            return Ok(());
        }
        cx.blk_left = cur.page_of().map_or(0, |(page, base)| {
            let at = self.pc.wrapping_sub(base) >> A::Insn::POSITION_SHIFT;
            A::block_len(page, index(low32(at)))
        });
        cx.blk_next = self.pc;
        Err(Exit::Block)
    }

    #[inline(always)]
    fn execute<'c>(&mut self, window: Window<'c, A::Insn>, next: &mut u64) -> (Option<&'c A::Insn>, Flow) {
        let mut n = 0;
        let (seen, flow) = if EXACT {
            (A::load(window.chunk, self.pc.wrapping_sub(window.base), self.st), Flow::Next)
        } else {
            let progress = Straight { pc: &mut self.pc, next, n: &mut n };
            self.arch.straight(Machine { st: self.st, m: self.m }, window, progress)
        };
        // A64 counts by address and uses n only to detect progress.
        if A::VARIABLE {
            self.used = self.used.wrapping_add(n);
        }
        #[cfg(feature = "aot")]
        if n != 0 {
            self.skip = u64::MAX;
        }
        (seen, flow)
    }

    #[inline(always)]
    fn step(&mut self, ins: &A::Insn, next: &mut u64) -> Flow {
        let step = Step { pc: self.pc, next, shown: self.shown.as_deref_mut() };
        self.arch.step::<EXACT>(ins, Machine { st: self.st, m: self.m }, step)
    }

    #[inline(always)]
    fn cached(&mut self, cur: &Cursor, window: &mut Window<A::Insn>, (ins, flow, mut next): (&A::Insn, Flow, u64)) -> Result<Progress, Exit> {
        let flow = if EXACT {
            if self.hooks {
                self.block_event(cur)?;
            }
            self.step(ins, &mut next)
        } else {
            flow
        };
        if flow == Flow::DropCursor {
            cur.leave();
            *window = Window::EMPTY;
        }
        self.retire(ins, (flow, next), Source::Cached)
    }

    #[inline(always)]
    fn count_one(&mut self) {
        self.used = self.used.wrapping_add(1);
        if self.hooks && self.m.cx.blk_left != 0 {
            self.m.cx.blk_left -= 1;
            self.m.cx.blk_next = self.pc;
        }
    }

    #[inline(always)]
    fn retire(&mut self, ins: &A::Insn, (flow, next): (Flow, u64), step: Source) -> Result<Progress, Exit> {
        match flow {
            Flow::Next | Flow::DropCursor => {
                self.pc = next;
                if EXACT || !matches!(step, Source::Cached) {
                    self.count_one();
                }
                Ok(Progress::Next)
            }
            Flow::Taken => {
                let pc = self.pc;
                self.pc = next;
                if EXACT {
                    self.count_one();
                    return Ok(Progress::Next);
                }
                self.used = self.used.wrapping_add(A::distance(self.start, pc) + 1);
                self.start = next;
                self.budget()?;
                Ok(Progress::Taken)
            }
            Flow::MemFault => Err(Exit::MemFault),
            Flow::Syscall => Err(Exit::Syscall),
            Flow::Brk => Err(Exit::Brk),
            Flow::SysregTrap => Err(Exit::SysregTrap),
            Flow::Undefined => Err(Exit::Undefined(A::bad(ins))),
        }
    }

    #[inline(always)]
    fn boundary(&mut self, cur: &mut Cursor) -> Result<bool, Exit> {
        if EXACT || !A::boundary(self.start, self.pc) {
            return Ok(false);
        }
        self.used = self.used.wrapping_add(A::distance(self.start, self.pc));
        self.start = self.pc;
        self.budget()?;
        if self.m.attention() {
            self.checkpoint(cur)?;
        }
        Ok(true)
    }

    #[inline(always)]
    fn refill<'c>(&mut self, cur: &'c Cursor) -> Result<Fetch<'c, A::Insn>, Exit> {
        let at = FetchAt {
            cur,
            pc: self.pc,
            #[cfg(all(armuser_a32_replay, feature = "aot"))]
            replay_entry: self.cache.is_some(),
        };
        match fetch_near::<A>(self.st, self.m, cur, self.pc) {
            Near::Hit(c) => Ok(Fetch::Cached(c)),
            Near::Hostcall => Err(Exit::Hostcall),
            Near::Far => self.arch.fetch_far(self.m, self.st, at),
        }
    }

    #[cfg(feature = "aarch32")]
    #[inline(always)]
    fn single(&mut self, cur: &Cursor, ins: &A::Insn) -> Result<Progress, Exit> {
        cur.leave();
        let mut next = self.pc;
        let flow = self.step(ins, &mut next);
        self.retire(ins, (flow, next), Source::Single)
    }

    #[inline(always)]
    fn initial<'c>(&mut self, cur: &'c Cursor, attn: u32) -> Result<Option<Chunk<'c, A::Insn>>, Exit> {
        if attn & ATTN_STOP != 0 {
            self.m.take_stop();
            return Err(Exit::YieldStopRequest);
        }
        Ok(next_chunk::<A>(self.st, self.m, cur, self.pc))
    }

    // Returning a miss to the driver keeps the native inner loop small (MUL 0.95x).
    #[cfg(not(target_arch = "wasm32"))]
    #[inline(always)]
    fn advance<'c>(&mut self, cur: &'c Cursor, window: &mut Window<'c, A::Insn>) -> Result<Progress, Exit> {
        let mut next = self.pc;
        let (seen, flow) = self.execute(*window, &mut next);
        if let Some(ins) = seen {
            self.cached(cur, window, (ins, flow, next))
        } else if let Some(c) = next_chunk::<A>(self.st, self.m, cur, self.pc) {
            *window = Window::at(c, self.pc);
            Ok(Progress::Next)
        } else {
            Ok(Progress::Miss)
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline(always)]
    fn replenish<'c>(&mut self, cur: &'c Cursor) -> Result<(Window<'c, A::Insn>, Progress), Exit> {
        match self.refill(cur)? {
            Fetch::Cached(c) => Ok((Window::at(c, self.pc), Progress::Next)),
            #[cfg(feature = "aarch32")]
            Fetch::Single(i) => Ok((Window::EMPTY, self.single(cur, &i)?)),
        }
    }

    // On a miss the old window is dead before any checkpoint takes the cursor.
    #[cfg(not(target_arch = "wasm32"))]
    #[inline(always)]
    fn drive(&mut self, mut cur: Cursor, attn: u32) -> Result<RawEvent, Exit> {
        let first = self.initial(&cur, attn)?.map(|c| Window::at(c, self.pc));
        let mut window = first.unwrap_or(Window::EMPTY);
        if !EXACT && first.is_some() {
            let _ = jit_try!(self, cur, window);
        }
        loop {
            before_step!(self, cur, window);
            match self.advance(&cur, &mut window)? {
                Progress::Next => continue,
                Progress::Taken => {}
                Progress::Miss => {
                    let boundary = self.boundary(&mut cur)?;
                    let progress;
                    (window, progress) = self.replenish(&cur)?;
                    if matches!(progress, Progress::Next) {
                        if boundary {
                            jit_enter!(self, cur, window);
                        }
                        continue;
                    }
                }
            }
            check_attn!(self, cur, window);
            if self.pc.wrapping_sub(window.base) >= PAGE && self.hostcall() {
                return Ok(self.call());
            }
            jit_enter!(self, cur, window);
        }
    }

    // Keep the chunk and the branch result separate on wasm32 (B.cond 0.90x).
    #[cfg(target_arch = "wasm32")]
    #[inline(always)]
    fn drive(&mut self, mut cur: Cursor, attn: u32) -> Result<RawEvent, Exit> {
        let first = self.initial(&cur, attn)?;
        let mut window = first.map_or(Window::EMPTY, |c| Window::at(c, self.pc));
        if !EXACT && first.is_some() {
            let _ = jit_try!(self, cur, window);
        }
        loop {
            before_step!(self, cur, window);
            let mut next = self.pc;
            let (seen, flow) = self.execute(window, &mut next);
            if let Some(ins) = seen {
                let Progress::Taken = self.cached(&cur, &mut window, (ins, flow, next))? else { continue };
                taken!(self, cur, window);
                // A branch to a different page cannot hit the old window or its page (wasm32 Lua 0.93x).
                if A::VARIABLE || (self.pc ^ window.base) < PAGE {
                    continue;
                }
            } else if let Some(c) = next_chunk::<A>(self.st, self.m, &cur, self.pc) {
                window = Window::at(c, self.pc);
                continue;
            }
            let boundary = self.boundary(&mut cur)?;
            match self.refill(&cur)? {
                Fetch::Cached(c) => {
                    window = Window::at(c, self.pc);
                    if boundary {
                        jit_enter!(self, cur, window);
                    }
                }
                #[cfg(feature = "aarch32")]
                Fetch::Single(i) => {
                    window = Window::EMPTY;
                    if let Progress::Taken = self.single(&cur, &i)? {
                        taken!(self, cur, window);
                    }
                }
            }
        }
    }

    #[inline(always)]
    fn finish(self, exit: Exit) -> RawEvent {
        let tail = if EXACT || self.pc < self.start { 0 } else { A::distance(self.start, self.pc) };
        let ran = self.used.wrapping_add(tail).wrapping_add(u64::from(matches!(exit, Exit::Syscall)));
        let mut ev = self.arch.finish(Machine { st: self.st, m: self.m }, self.pc, exit);
        ev.ran = ran;
        ev
    }
}

#[inline(never)]
#[expect(clippy::too_many_arguments, clippy::fn_params_excessive_bools, reason = "Entry shared with the AArch32 interpreter")]
pub(crate) fn run_loop<A: Arch, const EXACT: bool>(
    st: &mut A::State,
    m: &mut Mem,
    cur: Cursor,
    budget: u64,
    hooks: bool,
    attn: u32,
    shown: Option<&mut Regs>,
    #[cfg(feature = "aot")] cache: &mut crate::jit::ContextCache,
) -> RawEvent {
    let limit = if budget == 0 { u64::MAX } else { budget };
    #[cfg(feature = "aot")]
    let cache = (!EXACT && m.engine().jit.on.load(core::sync::atomic::Ordering::Relaxed)).then_some(cache);
    #[cfg(all(feature = "aot", feature = "aarch32"))]
    let cache = if let Some(cache) = cache {
        cache.run_limit = limit;
        Some(cache)
    } else {
        None
    };
    let pc = A::pc(st);
    let mut run = Run::<A, EXACT> {
        arch: A::default(),
        st,
        m,
        shown,
        hooks,
        pc,
        used: 0,
        start: pc,
        limit,
        #[cfg(feature = "aot")]
        cache,
        #[cfg(feature = "aot")]
        skip: u64::MAX,
    };
    match run.drive(cur, attn) {
        Ok(event) => event,
        Err(exit) => run.finish(exit),
    }
}

fn hostcall(st: &mut CpuState, pc: u64, ran: u64) -> RawEvent {
    st.pc = st.x[30];
    RawEvent { kind: ARMU_EV_HOSTCALL, code: 0, addr: pc, insn: 0, size: 0, ran, reserved: [0; 4] }
}

// The event of the run. pc is the instruction the run stopped at. The instruction word is read from the layout published last, without the lock.
#[inline(never)]
fn finish(st: &mut CpuState, m: &mut Mem, pc: u64, exit: Exit) -> RawEvent {
    match exit {
        Exit::YieldBudget | Exit::YieldStopRequest => {
            st.pc = pc;
            let reason = if matches!(exit, Exit::YieldBudget) { ARMU_YIELD_BUDGET } else { ARMU_YIELD_STOP_REQUEST };
            event(ARMU_EV_YIELD, reason, 0, (0, 0))
        }
        Exit::Breakpoint => {
            st.pc = pc;
            m.cx.mon_ok = false;
            event(ARMU_EV_BREAKPOINT, 0, pc, (0, 0))
        }
        Exit::Block => {
            st.pc = pc;
            event(ARMU_EV_BLOCK, 0, pc, (0, 4 * m.cx.blk_left))
        }
        Exit::SysregTrap => trap_sysreg(st, m, pc),
        Exit::Hostcall => hostcall(st, pc, 0),
        Exit::Syscall => {
            st.pc = pc.wrapping_add(4);
            m.cx.mon_ok = false;
            let w = peek_word(m.latest(), pc);
            event(ARMU_EV_SYSCALL, (w >> 5) & 0xffff, 0, (w, 0))
        }
        Exit::Brk => brk(st, m, pc),
        Exit::MemFault => data_fault(st, m, pc),
        Exit::FetchFault => fetch_fault(st, m, pc),
        Exit::Undefined(decoded) => undefined(st, m, pc, decoded),
        #[cfg(all(feature = "aot", feature = "aarch32"))]
        Exit::Compiled => RawEvent::default(),
        Exit::Internal => {
            set_text(m.cx, "internal error: opcode without a case");
            fault_event(st, m, pc, Fault { code: ARMU_FAULT_UNDEFINED, addr: 0, size: 0 })
        }
    }
}

fn trap_sysreg(st: &mut CpuState, m: &mut Mem, pc: u64) -> RawEvent {
    // ARMU_RUN_TRAP_SYSREG: the instruction stays unexecuted at pc for the caller to emulate
    let w = peek_word(m.reload().0, pc);
    name_sysreg(m.cx, w);
    fault_event(st, m, pc, Fault { code: ARMU_FAULT_SYSREG, addr: 0, size: 0 })
}
fn brk(st: &mut CpuState, m: &mut Mem, pc: u64) -> RawEvent {
    let w = peek_word(m.reload().0, pc);
    Text::new(m.cx).s("brk #").u((w >> 5) & 0xffff);
    fault_event(st, m, pc, Fault { code: ARMU_FAULT_BRK, addr: pc, size: 0 })
}
fn data_fault(st: &mut CpuState, m: &mut Mem, pc: u64) -> RawEvent {
    // cx.fault was set by the failed access
    let f = m.cx.fault;
    if f.code & FAULT_NO_FRAME != 0 {
        return no_frame_event(st, m, pc, f);
    }
    set_text(
        m.cx,
        if f.code == ARMU_FAULT_ALIGN {
            "unaligned exclusive, atomic or acquire/release access"
        } else if (f.code & 0xff) == ARMU_FAULT_WRITE {
            "data write"
        } else {
            "data read"
        },
    );
    fault_event(st, m, pc, f)
}
fn fetch_fault(st: &mut CpuState, m: &mut Mem, pc: u64) -> RawEvent {
    let f = m.cx.fault;
    if f.code & FAULT_NO_FRAME != 0 {
        return no_frame_event(st, m, pc, f);
    }
    if f.code & FAULT_NOMEM != 0 {
        // The state stays as the last instruction left it: pc at the instruction, the exclusive monitor kept, the text of the last fault as it was.
        st.pc = pc;
        return event(NO_EVENT, 0, 0, (0, 0));
    }
    fault_event(st, m, pc, f)
}
fn undefined(st: &mut CpuState, m: &mut Mem, pc: u64, decoded: Option<u32>) -> RawEvent {
    // The event names the word the record was decoded from. The word in memory may be another by now (a guest stores over
    // code of the direct region without ic ivau, or of any page before this cpu's next check point), and the name of that
    // one would be the name of an instruction that did not run.
    let w = decoded.unwrap_or_else(|| peek_word(m.reload().0, pc));
    let off = m.engine().features_off();
    if let Some(text) = crate::features::disabled(w, off) {
        // an instruction of a feature this engine leaves out, a system register of one included
        set_text(m.cx, text);
        return fault_event_of(st, m, pc, (Fault { code: ARMU_FAULT_UNDEFINED, addr: 0, size: 0 }, w));
    }
    if (w & 0xffd00000) == 0xd5100000 {
        // mrs / msr of a register outside the table
        name_sysreg(m.cx, w);
        return fault_event_of(st, m, pc, (Fault { code: ARMU_FAULT_SYSREG, addr: 0, size: 0 }, w));
    }
    set_text(
        m.cx,
        match decode_for(w, pc, off) {
            Err(why) => why,
            // Only without a decoded word: the instruction that found itself undefined has been stored over since.
            Ok(_) => "undecodable (the word changed since it was decoded)",
        },
    );
    fault_event_of(st, m, pc, (Fault { code: ARMU_FAULT_UNDEFINED, addr: 0, size: 0 }, w))
}

// The work of armu_cpu_run: one run of the cpu whose parts these are, until an event. Err is the ARMU_ERR_* code of a run that did not start.
#[expect(clippy::too_many_arguments, reason = "Called by both engine CPU interfaces")]
pub fn cpu_run(regs: &mut Regs, cx: &mut Ctx, gate: Gate, budget: u64, flags: u32) -> Result<RawEvent, i32> {
    let running = enter(&gate, flags)?;
    cpu_run_entered(regs, cx, gate, running, budget, flags, |ev| ev)
}

// The checks of a run that need no access to the registers, and the claim of the running flag. A caller that holds only a raw handle makes its
// Regs and `&mut Ctx` after this succeeds: a second caller on a running cpu must not make them while the first holds its own.
pub fn enter<'a>(gate: &Gate<'a>, flags: u32) -> Result<Running<'a>, i32> {
    if (flags & !(ARMU_RUN_EXACT | ARMU_RUN_BLOCK_EVENTS | ARMU_RUN_TRAP_SYSREG | ARMU_RUN_MEM_HOOK)) != 0 {
        return Err(ARMU_ERR_ARG);
    }
    gate.enter().ok_or(ARMU_ERR_BUSY)
}

/// Whether a cpu of an engine with the features can hold the state, as a run asks before it starts (cpu.h): no FPCR or FPSR bit outside the
/// implemented ones (FZ16 is RES0 in an engine without FEAT_FP16, as for msr, sys.rs), and zero what the state does not define: the pstate bits
/// other than N, Z, C, V and, in an engine with FEAT_DIT, DIT; pad and reserved. A later version gives such a bit a meaning, and must not find
/// one that an embedder left there. The readers of a core file ask it of the registers they read.
pub fn state_defined(features: u64, st: &CpuState) -> bool {
    let fpcr_bits = FPCR_BITS & if features & crate::features::Feat::FP16.id() != 0 { !0 } else { !FPCR_FZ16 };
    let pstate_bits = 0xf000_0000 | if features & crate::features::Feat::DIT.id() != 0 { 1 << 24 } else { 0 };
    let invalid = (st.fpcr & !fpcr_bits) | (st.fpsr & !FPSR_BITS) | (st.pstate & !pstate_bits) | st.pad[0] | st.pad[1] | st.pad[2];
    // Limit the number of live loads when the WebAssembly engine unrolls the reduction.
    invalid == 0 && st.reserved.chunks(8).all(|words| words.iter().fold(0, |bits, word| bits | word) == 0)
}

// The rest of cpu_run, for a cpu whose running flag this thread holds.
// Deliver the event after releasing the cpu, without carrying a second event through the C API.
#[expect(clippy::too_many_arguments, reason = "Shared with the C entry after acquiring the running flag")]
pub fn cpu_run_entered<T>(
    regs: &mut Regs,
    cx: &mut Ctx,
    gate: Gate,
    mut running: Running,
    budget: u64,
    flags: u32,
    deliver: impl FnOnce(RawEvent) -> T,
) -> Result<T, i32> {
    #[cfg(feature = "aarch32")]
    if gate.engine().aarch32 {
        let st = regs.arm_state();
        if flags & !ARMU_RUN_EXACT != 0 {
            set_text(cx, "AArch32 does not support block events, memory hooks or system register traps");
            return Err(ARMU_ERR_UNIMPL);
        }
        if !st.valid() {
            return Err(ARMU_ERR_ARG);
        }
        let ev = crate::a32::run(st, cx, &mut running, (budget, flags));
        return deliver_event(running, ev, deliver);
    }
    // The hook is read as a pair under mu and after the running flag is up: armu_mem_set_hook writes the pair under mu once it has seen
    // no cpu running, so a run never calls one hook with the user pointer of another (proofs/core/CoreMap.tla, racy_watch).
    cx.hook = None;
    if (flags & ARMU_RUN_MEM_HOOK) != 0 {
        cx.hook = gate.engine().lock().hook().map(|w| Hook::bind(w, &gate));
        if cx.hook.is_none() {
            return Err(ARMU_ERR_ARG); // set one with armu_mem_set_hook first
        }
    }
    if !state_defined(gate.engine().features(), regs.get()) {
        return Err(ARMU_ERR_ARG);
    }
    cx.flags = flags;
    if (flags & ARMU_RUN_BLOCK_EVENTS) == 0 {
        cx.blk_left = 0;
    }
    let ev = run_a64(regs, cx, &mut running, (budget, flags));
    deliver_event(running, ev, deliver)
}

// Keep the A64 entry separate for the optimizer of the standalone Wasm modules. In an
// Emscripten library the call itself is visible on short runs through the C API.
#[cfg_attr(all(target_family = "wasm", target_os = "unknown"), inline(never))]
#[cfg_attr(not(all(target_family = "wasm", target_os = "unknown")), inline(always))]
fn run_a64(regs: &mut Regs, cx: &mut Ctx, running: &mut Running, (budget, flags): (u64, u32)) -> RawEvent {
    // layout.load(SeqCst), then seen.store, then attn.load (Pin::new); the breakpoints are read from that layout.
    #[cfg(not(feature = "aot"))]
    let (pin, cur, attn) = crate::engine::Pin::new(running);
    #[cfg(feature = "aot")]
    let ((pin, cur, attn), cache) = running.pin_with_context();
    let mut m = Mem::new(pin, cx);
    m.stack_view(regs.get().x[31]);
    let hooks = (flags & (ARMU_RUN_BLOCK_EVENTS | ARMU_RUN_MEM_HOOK)) != 0 || !m.layout().breakpoints().is_empty();
    if !hooks && flags & ARMU_RUN_EXACT == 0 {
        return run_loop::<A64, false>(
            regs.get(),
            &mut m,
            cur,
            budget,
            false,
            attn,
            None,
            #[cfg(feature = "aot")]
            cache,
        );
    }
    // The hook reads the registers through the cpu's handle while the run is inside an access: the run works on a copy, so that no reference
    // to the registers is live across the call, and sets them from it before each instruction that may call the hook.
    let mut copy = if m.cx.hook.is_some() { Some(regs.copy()) } else { None };
    let (st, shown) = match copy.as_mut() {
        Some(c) => (c, Some(&mut *regs)),
        None => (regs.get(), None),
    };
    let ev = run_loop::<A64, true>(
        st,
        &mut m,
        cur,
        budget,
        hooks,
        attn,
        shown,
        #[cfg(feature = "aot")]
        cache,
    );
    if let Some(c) = &copy {
        regs.set(c);
    }
    ev
}

#[inline(always)]
fn deliver_event<T>(running: Running, ev: RawEvent, deliver: impl FnOnce(RawEvent) -> T) -> Result<T, i32> {
    if ev.kind == NO_EVENT {
        #[cfg(armuser_a32_replay)]
        if ev.code == ARMU_ERR_UNIMPL.cast_unsigned() {
            return Err(ARMU_ERR_UNIMPL);
        }
        return Err(ARMU_ERR_NOMEM);
    }
    drop(running);
    Ok(deliver(ev))
}
