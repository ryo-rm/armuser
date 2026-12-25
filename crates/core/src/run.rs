// The run loop: one flat PC loop over a decoded-page cursor, and the work of armu_cpu_run. Safe code: the registers are a &mut CpuState (a copy of them in a run with the memory hook, engine.rs, Regs), the memory a &mut Mem
// (vmem.rs), and a decoded page a shared page that the cursor keeps until the check point that takes it (engine.rs, Cursor). A page is decoded where it is
// executed: a record of it is empty until a cpu runs into it, which is a miss of the cursor like a page crossing (memory.rs, fill).
// The cursor of the loop is a run of records (engine.rs, Chunk: the records of a whole page, or a chunk of a chunked one) and the
// address of its first word, so that an instruction costs one load and one test whatever the form of the engine's pages. Where pc leaves a
// chunk for another chunk of the same page that has its record, the cursor moves there with a load of the page's table and nothing else.
// Each operation lives in the module of its instruction class and is inlined into the one `match` (a64_arms!) that A64::straight and A64::step expand, so the dispatch stays flat (no call per
// instruction). Block boundary = a taken branch or a 4 KiB page crossing: only there are the budget and the attention word (stop request, code
// invalidation) looked at, unless the run is exact.
pub use crate::api::armu_cpu_run;
#[path = "arch.rs"]
pub(crate) mod arch;
use crate::api::Hook;
use crate::decode::{decode_for, Op};
use crate::engine::{Chunk, Cursor, Gate, Layout, Page, Record, Regs, Running};
use crate::memory::{fetch_slow, page_install, peek_word, NoPage};
use crate::state::*;
use crate::vmem::Mem;
use crate::{branch, classes, fp, int, mem_ops, simd, simd_int, sys};
#[cfg(feature = "aot")]
use arch::Entered;
use arch::{Arch, Exec, Fetch, Isa, A64};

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

fn event(kind: u32, code: u32, addr: u64, insn: u32, size: u32) -> RawEvent {
    RawEvent { kind, code, addr, insn, size, ran: 0, reserved: [0; 4] }
}

// Keep the loop result the size of one event. A host failure has no guest event: kind zero means
// allocation failed unless the compiled A32 replay reports an unavailable instruction in code.
const NO_EVENT: u32 = 0;

fn fault_event(st: &mut CpuState, m: &mut Mem, pc: u64, code: u32, addr: u64, size: u32) -> RawEvent {
    let insn = peek_word(m.reload().0, pc);
    fault_event_of(st, m, pc, code, addr, size, insn)
}
// The same for a caller that knows the instruction word.
fn fault_event_of(st: &mut CpuState, m: &mut Mem, pc: u64, code: u32, addr: u64, size: u32, insn: u32) -> RawEvent {
    st.pc = pc;
    m.cx.mon_ok = false;
    event(ARMU_EV_FAULT, code, addr, insn, size)
}

// ARMU_EV_NO_FRAME: the instruction at pc needs a page of the frame region that has no frame. It is no fault of the guest: pc stays at
// the instruction, which the next run executes from its start, and the exclusive monitor stays as it is, so that a guest takes the same
// path whether or not its pages had their frames (a load-exclusive and its store-exclusive on two sides of the event still pair).
fn no_frame_event(st: &mut CpuState, m: &mut Mem, pc: u64, f: Fault) -> RawEvent {
    st.pc = pc;
    event(ARMU_EV_NO_FRAME, f.code & 0xff, f.addr, peek_word(m.reload().0, pc), f.size)
}

// Instructions that end a block for ARMU_RUN_BLOCK_EVENTS: branches and everything that can fault (memory accesses, system instructions, undecodable words).
fn ends_block(op: Op) -> bool {
    matches!(
        op,
        Op::NONE
            | Op::BAD
            | Op::B
            | Op::BL
            | Op::BR
            | Op::BLR
            | Op::RET
            | Op::BCOND
            | Op::CBZ
            | Op::TBZ
            | Op::LDST
            | ldst_offset_ops!()
            | Op::LDSTP
            | Op::LDLIT
            | Op::VLDST
            | Op::VLDSTS
            | Op::EXCL
            | Op::EXCLP
            | Op::DCCVAU
            | Op::ICIVAU
            | Op::SVC
            | Op::BRK
    ) || classes::ends_block(op)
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
        return if pc.wrapping_sub(l.hlo) < l.hsize { Near::Hostcall } else { Near::Far };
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
            Ok((page, base)) => geo.decoded(page, ((pc - base) >> 2) as usize).map(|c| cur.enter(page, base, c)).ok_or(Exit::Internal), // as below
            Err(NoPage::Hostcall) => Err(Exit::Hostcall), // the region came between the load of the layout above and the lock
            Err(NoPage::Fault) => Err(Exit::FetchFault),  // fetch_slow set cx.fault and the text
        };
    }
    // A slot holds a decoded page only while its page is executable (engine.rs, Slot): a record found here needs no test, and page_install
    // makes the test where a record is decoded. fetch_near has just looked at this slot: the look is made again because the layout was
    // loaded again, and another cpu may have decoded the record meanwhile. It costs a load where a record is decoded for the first time.
    let idx = (pc - l.dlo) >> 12;
    let at = ((pc & (PAGE - 1)) >> 2) as usize;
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

// The attention word is set: the check point takes it, gives up the cursor and moves the pin to the layout published last. Evaluates `$stop` when a stop was requested.
// The chunk the loop held is dead at the check point, which borrows the cursor exclusively: the loop goes on with the empty one.
macro_rules! check_attn {
    ($arch:ident,$m:ident, $cur:ident, $chunk:ident, $cbase:ident, $stop:expr) => {
        if $m.attention() {
            $arch.checkpoint();
            let a = $m.checkpoint(&mut $cur);
            $chunk = Chunk::NONE;
            $cbase = 0;
            if a & ATTN_STOP != 0 {
                $stop
            }
        }
    };
}

// Re-enter long loops periodically so the WebAssembly engine can switch to optimized code on the next call.
#[cfg(feature = "aot")]
const ACTIVATION_BUDGET: u64 = 1 << 20;

// With compiled code (jit/): at a block boundary of a run that is not exact, enter the compiled code of the cursor's page, if pc is in it. Then the
// loop goes on at st.pc, after the boundary check when the function left at a boundary, or without it when the instruction at pc is left to
// the interpreter (skip keeps the loop from entering again before it ran).
#[cfg(feature = "aot")]
macro_rules! jit_enter {
    ($arch:ident,$on:ident, $st:ident, $m:ident, $cur:ident, $chunk:ident, $cbase:ident, $pc:ident, $used:ident, $bstart:ident, $limit:ident, $skip:ident, $run:lifetime) => {
        if jit_try!($arch, $on, $st, $m, $cur, $chunk, $cbase, $pc, $used, $bstart, $limit, $skip, $run) {
            continue;
        }
    };
}
#[cfg(feature = "aot")]
macro_rules! jit_try {
    ($arch:ident,$on:ident, $st:ident, $m:ident, $cur:ident, $chunk:ident, $cbase:ident, $pc:ident, $used:ident, $bstart:ident, $limit:ident, $skip:ident, $run:lifetime) => {
        $on.is_some() && $pc != $skip && loop {
            let activation_limit = $limit.min($used.saturating_add(ACTIVATION_BUDGET));
            let hit = match ($cur.page_of(), $on.as_deref_mut()) {
                (Some((page, base)), Some(cache)) if A::aligned($st, $pc) && $pc.wrapping_sub(base) < PAGE => {
                    $arch.compiled($st, $m, page, base, $pc, &mut $used, activation_limit, cache)
                }
                _ => Entered::No,
            };
            #[cfg(feature = "aarch32")]
            if matches!(hit, Entered::Stop) {
                break $run Exit::Compiled;
            }
            #[cfg(armuser_a32_replay)]
            if matches!(hit, Entered::Unavailable) {
                return event(NO_EVENT, ARMU_ERR_UNIMPL as u32, 0, 0, 0);
            }
            if !matches!(hit, Entered::No) {
                $pc = A::pc($st);
                $bstart = $pc;
                if matches!(hit, Entered::Interp) {
                    $skip = $pc;
                } else {
                    if $used >= $limit {
                        break $run Exit::YieldBudget;
                    }
                    check_attn!($arch, $m, $cur, $chunk, $cbase, break $run Exit::YieldStopRequest);
                    if is_hostcall::<A>($st, $m.latest(), $pc) {
                        return A::hostcall($st, $m, $pc, $used);
                    }
                    if $used >= activation_limit {
                        continue;
                    }
                }
            }
            break !matches!(hit, Entered::No);
        }
    };
}
#[cfg(not(feature = "aot"))]
macro_rules! jit_enter {
    ($($t:tt)*) => {};
}
#[cfg(not(feature = "aot"))]
macro_rules! jit_try {
    ($($t:tt)*) => {
        false
    };
}

macro_rules! a64_arms {
    ($op:ident, $ins:ident, $st:ident, $m:ident, $pc:ident, $next:ident) => {
        match $op {
            Op::NONE | Op::BAD => Flow::Undefined,
            // sys.rs
            Op::NOP => fast!(sys::nop()),
            Op::FENCE => fast!(sys::fence_op()),
            Op::CLREX => fast!(access!(sys::clrex($m))),
            Op::DCCVAU => fast!(access!(sys::dccvau($ins, $st, $m))),
            Op::ICIVAU => fast!(access!(sys::icivau($ins, $st, $m))),
            Op::SVC => Flow::Syscall,
            Op::BRK => Flow::Brk,
            // branch.rs
            Op::BCOND => fast!(branch::cond(Op::BCOND, $ins, $st, $next)),
            Op::B => fast!(branch::cond(Op::B, $ins, $st, $next)),
            Op::CBZ => fast!(branch::cond(Op::CBZ, $ins, $st, $next)),
            Op::TBZ => fast!(branch::cond(Op::TBZ, $ins, $st, $next)),
            Op::BL | Op::BLR | Op::BR => fast!(branch::link($op, $ins, $st, $pc, $next)),
            Op::RET => fast!(branch::ret($ins, $st, $next)),
            // int.rs
            Op::ADC => fast!(int::adc($ins, $st)),
            Op::BITS => fast!(int::bits($ins, $st)),
            Op::MOVI => fast!(int::movi($ins, $st)),
            Op::MOVK => fast!(int::movk($ins, $st)),
            Op::ADDI => fast!(int::addi($ins, $st)),
            Op::LOGI => fast!(int::logi($ins, $st)),
            Op::BFM => fast!(int::bfm($ins, $st)),
            Op::EXTR => fast!(int::extr($ins, $st)),
            Op::ADDR => fast!(int::addr($ins, $st)),
            Op::ADDX => fast!(int::addx($ins, $st)),
            Op::LOGR => fast!(int::logr($ins, $st)),
            Op::CCMP => fast!(int::ccmp($ins, $st)),
            Op::CSEL => fast!(int::csel($ins, $st)),
            Op::MADD => fast!(int::madd($ins, $st)),
            Op::MULH => fast!(int::mulh($ins, $st)),
            Op::DIV => fast!(int::div($ins, $st)),
            Op::SHV => fast!(int::shv($ins, $st)),
            Op::REV => fast!(int::rev($ins, $st)),
            // mem_ops.rs
            Op::EXCL => fast!(access!(mem_ops::excl($ins, $st, $m))),
            Op::EXCLP => fast!(access!(mem_ops::exclp($ins, $st, $m))),
            Op::LDLIT => fast!(access!(mem_ops::ldlit($ins, $st, $m))),
            Op::LDST => fast!(access!(mem_ops::ldst($ins, $st, $m))),
            Op::LDRB_OFF => fast!(access!(mem_ops::load_offset::<u8>($ins, $st, $m))),
            Op::LDRH_OFF => fast!(access!(mem_ops::load_offset::<u16>($ins, $st, $m))),
            Op::LDRW_OFF => fast!(access!(mem_ops::load_offset::<u32>($ins, $st, $m))),
            Op::LDRX_OFF => fast!(access!(mem_ops::load_offset::<u64>($ins, $st, $m))),
            Op::STRB_OFF => fast!(access!(mem_ops::store_offset::<u8>($ins, $st, $m))),
            Op::STRH_OFF => fast!(access!(mem_ops::store_offset::<u16>($ins, $st, $m))),
            Op::STRW_OFF => fast!(access!(mem_ops::store_offset::<u32>($ins, $st, $m))),
            Op::STRX_OFF => fast!(access!(mem_ops::store_offset::<u64>($ins, $st, $m))),
            Op::LDSTP => fast!(access!(mem_ops::ldstp($ins, $st, $m))),
            // fp.rs
            Op::FMOVR => fast!(fp::fmovr($ins, $st)),
            Op::FMOVI => fast!(fp::fmovi($ins, $st)),
            Op::FMOV_FG => fast!(fp::fmov_fg($ins, $st)),
            Op::FMOV_GF => fast!(fp::fmov_gf($ins, $st)),
            Op::FMOV_TFG => fast!(fp::fmov_tfg($ins, $st)),
            Op::FMOV_TGF => fast!(fp::fmov_tgf($ins, $st)),
            Op::FARITH => fast!(fp::farith($ins, $st)),
            Op::FUN => fast!(fp::fun($ins, $st)),
            Op::FCMP => fast!(fp::fcmp($ins, $st)),
            Op::FCCMP => fast!(fp::fccmp($ins, $st)),
            Op::FCSEL => fast!(fp::fcsel($ins, $st)),
            Op::FMADD => fast!(fp::fmadd($ins, $st)),
            Op::SCVTF => fast!(fp::scvtf($ins, $st)),
            Op::FCVTZ => fast!(fp::fcvtz($ins, $st)),
            // simd.rs
            Op::VLDST => fast!(access!(simd::vldst($ins, $st, $m))),
            Op::VLDSTS => fast!(access!(simd::vldsts($ins, $st, $m))),
            Op::VMOVI => fast!(simd::vmovi($ins, $st)),
            Op::VLOGI => fast!(simd::vlogi($ins, $st)),
            Op::VDUPG => fast!(simd::vdupg($ins, $st)),
            Op::VDUPE => fast!(simd::vdupe($ins, $st)),
            Op::VDUPS => fast!(simd::vdups($ins, $st)),
            Op::VINSE => fast!(simd::vinse($ins, $st)),
            Op::VINSG => fast!(simd::vinsg($ins, $st)),
            Op::VUMOV => fast!(simd::vumov($ins, $st)),
            Op::VSMOV => fast!(simd::vsmov($ins, $st)),
            Op::VEXT => fast!(simd::vext($ins, $st)),
            Op::VPERM => fast!(simd::vperm($ins, $st)),
            Op::VTBL => fast!(simd::vtbl($ins, $st)),
            Op::VBIN => fast!(simd::vbin($ins, $st)),
            Op::VBIT => fast!(simd::vbit($ins, $st)),
            Op::VADDPS => fast!(simd::vaddps($ins, $st)),
            Op::VFADD => fast!(simd::vfadd($ins, $st)),
            Op::VFSUB => fast!(simd::vfsub($ins, $st)),
            Op::VFMUL => fast!(simd::vfmul($ins, $st)),
            Op::VFMLA => fast!(simd::vfmla($ins, $st)),
            Op::VFMULE => fast!(simd::vfmule($ins, $st)),
            Op::VFCMLT0 => fast!(simd::vfcmlt0($ins, $st)),
            // simd_int.rs
            Op::V3S => fast!(simd_int::v3s($ins, $st)),
            Op::V2M => fast!(simd_int::v2m($ins, $st)),
            Op::VSHIFT => fast!(simd_int::vshift($ins, $st)),
            Op::VACROSS => fast!(simd_int::vacross($ins, $st)),
            Op::VDIFF => fast!(simd_int::vdiff($ins, $st)),
            Op::VELEM => fast!(simd_int::velem($ins, $st)),
            Op::VELEML => fast!(simd_int::veleml($ins, $st)),
            // classes.rs
            class_ops!() => fast!(access!(classes::ends_block($op), classes::exec($ins, $st, $m))),
        }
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
        let k = ((pc & 4095) >> Self::Insn::POSITION_SHIFT) as usize;
        m.geo().decoded(page, k)
    }
}
impl Exec for A64 {
    #[inline(always)]
    fn step<const EXACT: bool>(
        &mut self,
        ins: &Self::Insn,
        st: &mut CpuState,
        m: &mut Mem,
        pc: u64,
        next: &mut u64,
        shown: &mut Option<&mut Regs>,
    ) -> Flow {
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
        chunk: Chunk<'c>,
        cbase: u64,
        pc: &mut u64,
        next: &mut u64,
        st: &mut CpuState,
        m: &mut Mem,
        n: &mut u64,
    ) -> (Option<&'c Self::Insn>, Flow) {
        // On wasm32, looking up the record by pc costs less than rebuilding a slice at every taken branch.
        let mut records = chunk.remaining(pc.wrapping_sub(cbase)).iter();
        loop {
            let rec = if cfg!(target_arch = "wasm32") {
                chunk.at(pc.wrapping_sub(cbase))
            } else if let Some(rec) = records.next() {
                rec
            } else {
                return (None, Flow::Next);
            };
            let seen = rec.load();
            let op = seen.op;
            if op <= Op::BAD {
                return (seen.insn(), Flow::Undefined);
            }
            let Some(ins) = seen.insn() else { return (None, Flow::Next) };
            *n = 1;
            *next = pc.wrapping_add(4);
            macro_rules! access {
                ($e:expr) => {
                    $e
                };
                ($when:expr, $e:expr) => {
                    $e
                };
            }
            // The common outcome of a run without hooks goes on to the next record of the chunk from its arm instead of through the shared handling in run_loop.
            macro_rules! fast {
                ($e:expr) => {{
                    let f = $e;
                    if f == Flow::Next {
                        *pc = *next;
                        continue;
                    }
                    f
                }};
            }

            let pc = *pc;
            let flow = a64_arms!(op, ins, st, m, pc, next);
            return (Some(ins), flow);
        }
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
        (i.op == Op::BAD).then_some(i.imm as u32)
    }
    fn block_len(page: Page<'_, crate::decode::Insn>, start: usize) -> u32 {
        block_len(page, start)
    }
    fn fetch_far<'c>(&mut self, m: &mut Mem, cur: &'c Cursor, pc: u64, _: &CpuState, _: bool) -> Result<Fetch<'c, Self::Insn>, Exit> {
        fetch_page(m, cur, pc).map(Fetch::Cached)
    }
    fn hostcall(st: &mut CpuState, _: &mut Mem, pc: u64, ran: u64) -> RawEvent {
        hostcall(st, pc, ran)
    }
    fn finish(self, st: &mut CpuState, m: &mut Mem, pc: u64, exit: Exit) -> RawEvent {
        finish(st, m, pc, exit)
    }
    #[cfg(feature = "aot")]
    // Inlining the entry conversion here slows the wasm64 interpreter loop.
    #[inline(never)]
    fn compiled(
        &mut self,
        st: &mut CpuState,
        m: &mut Mem,
        page: Page<'_, Self::Insn>,
        base: u64,
        pc: u64,
        used: &mut u64,
        limit: u64,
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

// hooks: the run has a breakpoint, ARMU_RUN_BLOCK_EVENTS or ARMU_RUN_MEM_HOOK. It runs as an exact run with a check per instruction; a run without hooks pays nothing.
// shown: in a run with the memory hook, the cpu's registers, which the hook reads, while st is the run's copy of them (cpu_run_entered).
#[allow(unused_assignments)] // the cursor reset of check_attn is dead where a fetch follows at once
#[inline(never)]
pub(crate) fn run_loop<A: Arch, const EXACT: bool>(
    st: &mut A::State,
    m: &mut Mem,
    mut cur: Cursor,
    budget: u64,
    hooks: bool,
    attn: u32,
    mut shown: Option<&mut Regs>,
    #[cfg(feature = "aot")] cache: &mut crate::jit::ContextCache,
) -> RawEvent {
    let mut arch = A::default();
    let mut pc = A::pc(st);
    let limit = if budget != 0 { budget } else { u64::MAX };
    // instructions executed; start of the current straight-line stretch
    let (mut used, mut bstart) = (0u64, pc);
    // The cursor: the chunk that holds pc, based at cbase, and the page it is a chunk of (Cursor::page). After a check point took the
    // cursor, and at the start of a run that has no page to start in, the chunk is the empty one; the chunk is never one of another
    // page than Cursor::page.
    let mut chunk: Chunk<A::Insn> = Chunk::NONE;
    let mut cbase = 0u64;
    #[cfg(feature = "aot")]
    let mut jit_skip = u64::MAX;
    #[cfg(feature = "aot")]
    let mut jit_on = (!EXACT && m.engine().jit.on.load(core::sync::atomic::Ordering::Relaxed)).then_some(cache);
    #[cfg(all(feature = "aot", feature = "aarch32"))]
    if let Some(cache) = jit_on.as_deref_mut() {
        cache.run_limit = limit;
    }

    let exit = 'run: {
        // A pending stop request is consumed by one YIELD before any instruction runs. attn is the word as the start of the run saw it
        // (Pin::new), where it also decided whether the page the last run of the cpu ended in is the page of the cursor again.
        if attn & ATTN_STOP != 0 {
            m.take_stop();
            break 'run Exit::YieldStopRequest;
        }
        // If it is, and it holds the record of pc, the run starts there: a run that follows a host call or a system call makes no
        // fetch, and its first instruction does not come through the miss below.
        if let Some(c) = next_chunk::<A>(st, m, &cur, pc) {
            chunk = c;
            cbase = c.base(pc);
            if !EXACT {
                let _ = jit_try!(
                    arch,
                    jit_on,
                    st,
                    m,
                    cur,
                    chunk,
                    cbase,
                    pc,
                    used,
                    bstart,
                    limit,
                    jit_skip,
                    'run
                );
            }
        }
        loop {
            if EXACT {
                if used >= limit {
                    break 'run Exit::YieldBudget;
                }
                check_attn!(arch, m, cur, chunk, cbase, break 'run Exit::YieldStopRequest);
                if hooks && is_breakpoint(m.layout(), pc) {
                    break 'run Exit::Breakpoint;
                }
            }
            #[cfg(armuser_a32_replay)]
            if !EXACT && A::REPLAY_ENTRY {
                jit_enter!(
                    arch,
                    jit_on,
                    st,
                    m,
                    cur,
                    chunk,
                    cbase,
                    pc,
                    used,
                    bstart,
                    limit,
                    jit_skip,
                    'run
                );
            }
            // The record under the cursor. A pc that is misaligned or outside the chunk takes the empty record, as every pc does while
            // the cursor has no chunk.
            let mut next = pc;
            // A64 only needs a progress flag here because it counts by address.
            let mut n = 0;
            let (seen, flow) = if EXACT {
                (A::load(chunk, pc.wrapping_sub(cbase), st), Flow::Next)
            } else {
                arch.straight(chunk, cbase, &mut pc, &mut next, st, m, &mut n)
            };
            if A::VARIABLE {
                used = used.wrapping_add(n);
            }
            #[cfg(feature = "aot")]
            if n != 0 {
                jit_skip = u64::MAX;
            }
            if EXACT && hooks && (m.cx.flags & ARMU_RUN_BLOCK_EVENTS) != 0 && seen.is_some() && !(m.cx.blk_left != 0 && m.cx.blk_next == pc) {
                m.cx.blk_left =
                    cur.page_of().map_or(0, |(page, base)| A::block_len(page, (pc.wrapping_sub(base) >> A::Insn::POSITION_SHIFT) as usize)); // a block starts here and has not been reported
                m.cx.blk_next = pc;
                break 'run Exit::Block;
            }
            #[cfg(feature = "aarch32")]
            let single;
            let (ins, uncached) = if let Some(ins) = seen {
                (ins, false)
            } else {
                // The cursor misses. Where pc left the chunk but not the page, and the page has the record of pc, the cursor moves to
                // the chunk of pc: no check point, as none is due inside a page whose records are whole.
                if let Some(c) = next_chunk::<A>(st, m, &cur, pc) {
                    chunk = c;
                    cbase = c.base(pc);
                    continue;
                }
                // A page crossing, a branch out of the page, the first instruction of the run, or a record of the page that is not
                // decoded yet.
                let boundary = !EXACT && A::boundary(bstart, pc);
                if boundary {
                    used = used.wrapping_add(A::distance(bstart, pc));
                    bstart = pc;
                    if used >= limit {
                        break 'run Exit::YieldBudget;
                    }
                    check_attn!(arch, m, cur, chunk, cbase, break 'run Exit::YieldStopRequest);
                }
                #[cfg(feature = "aot")]
                let replay_entry = jit_on.is_some();
                #[cfg(not(feature = "aot"))]
                let replay_entry = false;
                let fetched = match fetch_near::<A>(st, m, &cur, pc) {
                    Near::Hit(c) => Fetch::Cached(c),
                    Near::Hostcall => return A::hostcall(st, m, pc, used),
                    Near::Far => match arch.fetch_far(m, &cur, pc, st, replay_entry) {
                        Ok(f) => f,
                        Err(e) => break 'run e,
                    },
                };
                match fetched {
                    Fetch::Cached(c) => {
                        chunk = c;
                        cbase = c.base(pc);
                        if boundary {
                            jit_enter!(
                                arch,
                                jit_on,
                                st,
                                m,
                                cur,
                                chunk,
                                cbase,
                                pc,
                                used,
                                bstart,
                                limit,
                                jit_skip,
                                'run
                            );
                        }
                        continue;
                    }
                    #[cfg(feature = "aarch32")]
                    Fetch::Single(i) => {
                        single = i;
                        cur.leave();
                        chunk = Chunk::NONE;
                        cbase = 0;
                        (&single, true)
                    }
                }
            };
            let flow = if EXACT || uncached { arch.step::<EXACT>(ins, st, m, pc, &mut next, &mut shown) } else { flow };
            match flow {
                Flow::Next | Flow::DropCursor => {
                    if flow == Flow::DropCursor {
                        cur.leave();
                        chunk = Chunk::NONE;
                        cbase = 0;
                    }
                    pc = next;
                    if EXACT || uncached {
                        used += 1;
                        if hooks && m.cx.blk_left != 0 {
                            m.cx.blk_left -= 1;
                            m.cx.blk_next = pc;
                        }
                    }
                }
                Flow::Taken => {
                    // a taken branch: end of a block
                    let ipc = pc;
                    pc = next;
                    if EXACT {
                        used += 1;
                        if hooks && m.cx.blk_left != 0 {
                            m.cx.blk_left -= 1;
                            m.cx.blk_next = pc;
                        }
                        continue;
                    }
                    used = used.wrapping_add(A::distance(bstart, ipc) + 1);
                    bstart = next;
                    if used >= limit {
                        break 'run Exit::YieldBudget;
                    }
                    check_attn!(arch, m, cur, chunk, cbase, break 'run Exit::YieldStopRequest);
                    if pc.wrapping_sub(cbase) >= PAGE && is_hostcall::<A>(st, m.latest(), pc) {
                        return A::hostcall(st, m, pc, used);
                    }
                    jit_enter!(
                        arch,
                        jit_on,
                        st,
                        m,
                        cur,
                        chunk,
                        cbase,
                        pc,
                        used,
                        bstart,
                        limit,
                        jit_skip,
                        'run
                    );
                }
                Flow::MemFault => break 'run Exit::MemFault,
                Flow::Syscall => break 'run Exit::Syscall,
                Flow::Brk => break 'run Exit::Brk,
                Flow::SysregTrap => break 'run Exit::SysregTrap,
                Flow::Undefined => break 'run Exit::Undefined(A::bad(ins)),
            }
        }
    };
    // The instructions the run executed (cpu.h, armu_event.ran): those counted at the last check point, the straight line since, and the svc.
    let ran =
        used.wrapping_add(if EXACT || pc < bstart { 0 } else { A::distance(bstart, pc) }).wrapping_add(u64::from(matches!(exit, Exit::Syscall)));
    let mut ev = arch.finish(st, m, pc, exit);
    ev.ran = ran;
    ev
}

fn hostcall(st: &mut CpuState, pc: u64, ran: u64) -> RawEvent {
    st.pc = st.x[30];
    RawEvent { kind: ARMU_EV_HOSTCALL, code: 0, addr: pc, insn: 0, size: 0, ran, reserved: [0; 4] }
}

// The event of the run. pc is the instruction the run stopped at. The instruction word is read from the layout published last, without the lock.
#[inline(never)]
fn finish(st: &mut CpuState, m: &mut Mem, pc: u64, exit: Exit) -> RawEvent {
    match exit {
        Exit::YieldBudget => {
            st.pc = pc;
            event(ARMU_EV_YIELD, ARMU_YIELD_BUDGET, 0, 0, 0)
        }
        Exit::YieldStopRequest => {
            st.pc = pc;
            event(ARMU_EV_YIELD, ARMU_YIELD_STOP_REQUEST, 0, 0, 0)
        }
        Exit::Breakpoint => {
            st.pc = pc;
            m.cx.mon_ok = false;
            event(ARMU_EV_BREAKPOINT, 0, pc, 0, 0)
        }
        Exit::Block => {
            st.pc = pc;
            event(ARMU_EV_BLOCK, 0, pc, 0, 4 * m.cx.blk_left)
        }
        Exit::SysregTrap => {
            // ARMU_RUN_TRAP_SYSREG: the instruction stays unexecuted at pc for the caller to emulate
            let w = peek_word(m.reload().0, pc);
            name_sysreg(m.cx, w);
            fault_event(st, m, pc, ARMU_FAULT_SYSREG, 0, 0)
        }
        Exit::Hostcall => hostcall(st, pc, 0),
        Exit::Syscall => {
            st.pc = pc.wrapping_add(4);
            m.cx.mon_ok = false;
            let w = peek_word(m.latest(), pc);
            event(ARMU_EV_SYSCALL, (w >> 5) & 0xffff, 0, w, 0)
        }
        Exit::Brk => {
            let w = peek_word(m.reload().0, pc);
            Text::new(m.cx).s("brk #").u((w >> 5) & 0xffff);
            fault_event(st, m, pc, ARMU_FAULT_BRK, pc, 0)
        }
        Exit::MemFault => {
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
            fault_event(st, m, pc, f.code, f.addr, f.size)
        }
        Exit::FetchFault => {
            let f = m.cx.fault;
            if f.code & FAULT_NO_FRAME != 0 {
                return no_frame_event(st, m, pc, f);
            }
            if f.code & FAULT_NOMEM != 0 {
                // The state stays as the last instruction left it: pc at the instruction, the exclusive monitor kept, the text of the last fault as it was.
                st.pc = pc;
                return event(NO_EVENT, 0, 0, 0, 0);
            }
            fault_event(st, m, pc, f.code, f.addr, f.size)
        }
        Exit::Undefined(decoded) => {
            // The event names the word the record was decoded from. The word in memory may be another by now (a guest stores over
            // code of the direct region without ic ivau, or of any page before this cpu's next check point), and the name of that
            // one would be the name of an instruction that did not run.
            let w = decoded.unwrap_or_else(|| peek_word(m.reload().0, pc));
            let off = m.engine().features_off();
            if let Some(text) = crate::features::disabled(w, off) {
                // an instruction of a feature this engine leaves out, a system register of one included
                set_text(m.cx, text);
                return fault_event_of(st, m, pc, ARMU_FAULT_UNDEFINED, 0, 0, w);
            }
            if (w & 0xffd00000) == 0xd5100000 {
                // mrs / msr of a register outside the table
                name_sysreg(m.cx, w);
                return fault_event_of(st, m, pc, ARMU_FAULT_SYSREG, 0, 0, w);
            }
            set_text(
                m.cx,
                match decode_for(w, pc, off) {
                    Err(why) => why,
                    // Only without a decoded word: the instruction that found itself undefined has been stored over since.
                    Ok(_) => "undecodable (the word changed since it was decoded)",
                },
            );
            fault_event_of(st, m, pc, ARMU_FAULT_UNDEFINED, 0, 0, w)
        }
        #[cfg(all(feature = "aot", feature = "aarch32"))]
        Exit::Compiled => RawEvent::default(),
        Exit::Internal => {
            set_text(m.cx, "internal error: opcode without a case");
            fault_event(st, m, pc, ARMU_FAULT_UNDEFINED, 0, 0)
        }
    }
}

// The work of armu_cpu_run: one run of the cpu whose parts these are, until an event. Err is the ARMU_ERR_* code of a run that did not start.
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
    st.reserved.iter().fold(u64::from(invalid), |bits, word| bits | word) == 0
}

// The rest of cpu_run, for a cpu whose running flag this thread holds.
// Deliver the event after releasing the cpu, without carrying a second event through the C API.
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
        let ev = crate::a32::run(st, cx, &mut running, budget, flags);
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
    let ev = run_a64(regs, cx, &mut running, budget, flags);
    deliver_event(running, ev, deliver)
}

// Keep the A64 entry separate for the optimizer of the standalone Wasm modules. In an
// Emscripten library the call itself is visible on short runs through the C API.
#[cfg_attr(all(target_family = "wasm", target_os = "unknown"), inline(never))]
#[cfg_attr(not(all(target_family = "wasm", target_os = "unknown")), inline(always))]
fn run_a64(regs: &mut Regs, cx: &mut Ctx, running: &mut Running, budget: u64, flags: u32) -> RawEvent {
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
        if ev.code == ARMU_ERR_UNIMPL as u32 {
            return Err(ARMU_ERR_UNIMPL);
        }
        return Err(ARMU_ERR_NOMEM);
    }
    drop(running);
    Ok(deliver(ev))
}
