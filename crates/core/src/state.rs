#![forbid(unsafe_code)]

// The guest register state, the part of a cpu that only its run touches, the constants of include/armuser/cpu.h and mem.h, and the register accessors every instruction module uses.
pub use crate::api::{Hook, RawMemHookFn};
use crate::bits::{low8, Nzcv, Reg};
pub use crate::engine::{RawCpu, RawEngine};
use core::sync::atomic::AtomicU32;
use core::sync::atomic::Ordering;
use core::sync::atomic::Ordering::*;

// ARMU_VERSION: major << 16 | minor << 8 | patch, read from the version of the crate, which a packaged crate has (packages/core/test/load.test.ts checks it against packages/core/package.json; CMake checks include/armuser/version.h against the crate version).
const fn version_of(text: &str) -> u32 {
    let mut bytes = text.as_bytes();
    let (mut v, mut part) = (0u32, 0u32);
    while let Some((&ch, rest)) = bytes.split_first() {
        if ch == b'.' {
            v = (v << 8) | part;
            part = 0;
        } else if ch.is_ascii_digit() {
            part = part * 10 + u32::from_le_bytes([ch - b'0', 0, 0, 0]);
        } else {
            break; // a pre-release or build suffix is no part of the number
        }
        bytes = rest;
    }
    (v << 8) | part
}
/// The version of the crate as `major << 16 | minor << 8 | patch` (`armu_version`).
pub const ARMU_VERSION: u32 = version_of(env!("CARGO_PKG_VERSION"));

/// The call succeeded.
pub const ARMU_OK: i32 = 0;
/// An argument is not one the call takes.
pub const ARMU_ERR_ARG: i32 = -4097;
/// The `size` of a structure the caller fills is below the first member, or it has a non-zero tail the library does not know.
pub const ARMU_ERR_SIZE: i32 = -4098;
/// The allocator refused.
pub const ARMU_ERR_NOMEM: i32 = -4099;
/// The cpu runs, or a cpu of the engine does.
pub const ARMU_ERR_BUSY: i32 = -4100;
/// The configuration names a feature the core does not report.
pub const ARMU_ERR_UNIMPL: i32 = -4101;
/// A byte of the address range is not mapped.
pub const ARMU_ERR_UNMAPPED: i32 = -4102;
/// A page of the address range lies in the frame region and has no frame.
pub const ARMU_ERR_NO_FRAME: i32 = -4103;
/// A file or a snapshot is malformed (`elf.h`, `linux.h`).
pub const ARMU_ERR_FORMAT: i32 = -4104;
/// Valid arguments at a moment the call is not allowed (`linux.h`).
pub const ARMU_ERR_STATE: i32 = -4105;
/// A host function failed where no guest call takes its errno (`linux.h`).
pub const ARMU_ERR_HOST: i32 = -4106;

/// [`RawEvent::kind`]: the run gave way, to its budget or to a stop request ([`RawEvent::code`] is an `ARMU_YIELD_*` value).
pub const ARMU_EV_YIELD: u32 = 1;
/// [`RawEvent::kind`]: an `svc` instruction; `pc` is the instruction after it.
pub const ARMU_EV_SYSCALL: u32 = 2;
/// [`RawEvent::kind`]: `pc` entered the hostcall region.
pub const ARMU_EV_HOSTCALL: u32 = 3;
/// [`RawEvent::kind`]: an instruction could not execute ([`RawEvent::code`] is an `ARMU_FAULT_*` value); `pc` is that instruction.
pub const ARMU_EV_FAULT: u32 = 4;
/// [`RawEvent::kind`]: `pc` reached a breakpoint address, before the fetch.
pub const ARMU_EV_BREAKPOINT: u32 = 5;
/// [`RawEvent::kind`]: a block is about to run (runs with [`ARMU_RUN_BLOCK_EVENTS`] only).
pub const ARMU_EV_BLOCK: u32 = 6;
/// [`RawEvent::kind`]: the instruction at pc needs a page of the frame region that has no frame ([`RawEvent::code`] is `ARMU_FAULT_FETCH`, `ARMU_FAULT_READ` or `ARMU_FAULT_WRITE`).
pub const ARMU_EV_NO_FRAME: u32 = 7;
/// [`RawEvent::code`] of a yield: the budget of the run is used up.
pub const ARMU_YIELD_BUDGET: u32 = 1;
/// [`RawEvent::code`] of a yield: a stop was requested.
pub const ARMU_YIELD_STOP_REQUEST: u32 = 2;
/// [`RawEvent::code`] of a fault: the instruction could not be fetched.
pub const ARMU_FAULT_FETCH: u32 = 1;
/// [`RawEvent::code`] of a fault: a load from memory that is not mapped, or with [`ARMU_FAULT_PROT`] not readable.
pub const ARMU_FAULT_READ: u32 = 2;
/// [`RawEvent::code`] of a fault: a store to memory that is not mapped, or with [`ARMU_FAULT_PROT`] not writable.
pub const ARMU_FAULT_WRITE: u32 = 3;
/// [`RawEvent::code`] of a fault: an instruction the engine does not execute.
pub const ARMU_FAULT_UNDEFINED: u32 = 4;
/// [`RawEvent::code`] of a fault: a system register the core does not have, or any with [`ARMU_RUN_TRAP_SYSREG`].
pub const ARMU_FAULT_SYSREG: u32 = 5;
/// [`RawEvent::code`] of a fault: a `brk` instruction.
pub const ARMU_FAULT_BRK: u32 = 6;
/// [`RawEvent::code`] of a fault: an exclusive or atomic access that is not aligned.
pub const ARMU_FAULT_ALIGN: u32 = 7;
/// Added to a fetch, read or write fault: the page is mapped without the permission.
pub const ARMU_FAULT_PROT: u32 = 0x100;
/// `RawEvent::code & ARMU_FAULT_KIND_MASK` is the kind of a fault (`ARMU_FAULT_FETCH` to `ARMU_FAULT_ALIGN`); the bits above it are modifiers.
pub const ARMU_FAULT_KIND_MASK: u32 = 0xff;
// In Fault::code only, never in an event: the access reached a page of the frame region that has no frame, and the run ends with
// ARMU_EV_NO_FRAME, not with a fault (run.rs, finish).
pub const FAULT_NO_FRAME: u32 = 0x8000_0000;
// In Fault::code only, never in an event: the allocator had no memory for the decoded code of the page, and the run returns ARMU_ERR_NOMEM (run.rs, finish).
pub const FAULT_NOMEM: u32 = 0x4000_0000;
/// Run flag: the budget and a stop request take effect at the next instruction.
pub const ARMU_RUN_EXACT: u32 = 1;
/// Run flag: report [`ARMU_EV_BLOCK`] before each block.
pub const ARMU_RUN_BLOCK_EVENTS: u32 = 2;
/// Run flag: `mrs`, `msr` and `sys` instructions fault with [`ARMU_FAULT_SYSREG`] instead of executing.
pub const ARMU_RUN_TRAP_SYSREG: u32 = 4;
/// Run flag: call the memory hook of the engine before each load and store on the page map.
pub const ARMU_RUN_MEM_HOOK: u32 = 8;
/// Page permission: readable.
pub const ARMU_PROT_R: u32 = 1;
/// Page permission: writable.
pub const ARMU_PROT_W: u32 = 2;
/// Page permission: executable.
pub const ARMU_PROT_X: u32 = 4;
/// `armu_mem_map_frames`: bit 0 of a pointer of the frame table marks a clean frame, which the first store to the page makes not clean.
pub const ARMU_FRAMES_CLEAN_BIT: u32 = 8;
/// The `kind` a memory hook gets for a load.
pub const ARMU_MEM_HOOK_READ: u32 = 1;
/// The `kind` a memory hook gets for a store.
pub const ARMU_MEM_HOOK_WRITE: u32 = 2;

pub const PAGE: u64 = 4096;
pub const PAGE_WORDS: usize = 1024;
// Bits of CpuShared::attn: each sends the cpu through a check point, where it gives up its cursor and loads the layout published last.
// ATTN_STOP: the run then ends. ATTN_CODE: decoded pages or a slot table were retired, and the cpu passes them. ATTN_LAYOUT: a layout
// was published without a wait while the cpu ran on an older one, which is freed once the cpu has left it (memory.rs, sweep_behind).
pub const ATTN_STOP: u32 = 1;
pub const ATTN_CODE: u32 = 2;
pub const ATTN_LAYOUT: u32 = 4;

// FPSR: the cumulative exception flags and the saturation flag.
pub const FPSR_IOC: u32 = 1;
pub const FPSR_DZC: u32 = 2;
pub const FPSR_OFC: u32 = 4;
pub const FPSR_UFC: u32 = 8;
pub const FPSR_IXC: u32 = 16;
pub const FPSR_IDC: u32 = 128;
pub const FPSR_QC: u32 = 1 << 27;
pub const FPSR_BITS: u32 = FPSR_IOC | FPSR_DZC | FPSR_OFC | FPSR_UFC | FPSR_IXC | FPSR_IDC | FPSR_QC;
// FPCR: the control bits the arithmetic implements (cpu.h). Every other bit is RES0: a write leaves it zero.
pub const FPCR_FZ16: u32 = 1 << 19;
pub const FPCR_RMODE: u32 = 3 << 22;
pub const FPCR_FZ: u32 = 1 << 24;
pub const FPCR_DN: u32 = 1 << 25;
pub const FPCR_AHP: u32 = 1 << 26;
pub const FPCR_BITS: u32 = FPCR_FZ16 | FPCR_RMODE | FPCR_FZ | FPCR_DN | FPCR_AHP;
// The floating-point kernels take one word, fl: the FPSR flags they raise, and the FPCR controls they read, each at its own bit. No bit belongs to both.
const _: () = assert!(FPCR_BITS & FPSR_BITS == 0);
// fl for an instruction, and the FPSR of the state from it afterwards.
#[inline(always)]
pub fn fp_env(st: &CpuState) -> u32 {
    (st.fpsr & FPSR_BITS) | (st.fpcr & FPCR_BITS)
}
#[inline(always)]
pub fn fp_done(st: &mut CpuState, fl: u32) {
    st.fpsr = fl & FPSR_BITS;
}

/// The registers of a cpu (`armu_cpu_state`): 1024 bytes with a fixed layout and no pointers, valid whenever the cpu does not run.
#[repr(C)]
pub struct CpuState {
    /// X0 to X30, then SP: `x[31]` is the `sp` field of the C struct, so that the instruction forms that name SP index the array without a branch.
    pub x: [u64; 32],
    /// The address of the next instruction.
    pub pc: u64,
    /// TPIDR_EL0, the thread pointer.
    pub tpidr_el0: u64,
    /// TPIDRRO_EL0, which the guest only reads.
    pub tpidrro_el0: u64,
    /// The flags in the bit layout of SPSR_EL1: N, Z, C, V (31:28) and DIT (24); the other bits are 0.
    pub pstate: u32,
    /// FPCR: the bits of `cpu.h`; a run with another bit set does not start.
    pub fpcr: u32,
    /// FPSR: the cumulative exception bits and QC.
    pub fpsr: u32,
    /// Padding of the C struct: zero.
    pub pad: [u32; 3],
    /// V0 to V31 as little-endian bytes.
    pub v: [[u8; 16]; 32],
    /// Zero: room for a later minor version.
    pub reserved: [u64; 26],
}
impl CpuState {
    /// The stack pointer: the `sp` field of the C struct, `x[31]` here.
    pub fn sp(&self) -> u64 {
        self.x[31]
    }
    /// Sets the stack pointer.
    pub fn set_sp(&mut self, sp: u64) {
        self.x[31] = sp;
    }
}
/// `armu_event`: what a run returns, as the C API fills it; `cpu.h` says what each field holds for each kind.
#[repr(C)]
#[derive(Default)]
#[non_exhaustive]
pub struct RawEvent {
    /// An `ARMU_EV_*` value.
    pub kind: u32,
    /// By kind: an `ARMU_YIELD_*` or `ARMU_FAULT_*` value, or the immediate of the `svc`.
    pub code: u32,
    /// The address of the fault, of the hostcall or of the block.
    pub addr: u64,
    /// The instruction word of a fault.
    pub insn: u32,
    /// The size in bytes of the failing access or of the block.
    pub size: u32,
    /// The instructions the run executed, as `armu_event.ran` of cpu.h says for each kind of event.
    pub ran: u64,
    /// Written as 0 by the library: the place of members a later version adds.
    pub reserved: [u64; 4],
}
/// The configuration of a new engine as the C functions take it (`armu_config`): `size` first, then the members; [`RawConfig::default`] is the defaults.
/// Only [`crate::ffi::armu_engine_new`] reads it, and it trusts `features` and `size`: the safe API takes [`Config`](crate::Config) instead.
#[repr(C)]
#[non_exhaustive]
pub struct RawConfig {
    /// The size of the structure as the caller compiled it: the first member in every version.
    pub size: u32,
    /// The instructions of a chunk of decoded code: 32, 64, 128, 256, 512, or 1024 (or 0) for whole pages.
    pub code_chunk_insns: u32,
    /// The feature set of the engine as `feature_words` words, the OR of `feature_mask` values; null is every feature the core reports.
    pub features: *const u64,
    /// The words `features` points to.
    pub feature_words: u32,
    /// 0.
    pub reserved: u32,
}
impl Default for RawConfig {
    /// Every reported feature and decoded code in whole pages.
    fn default() -> RawConfig {
        RawConfig {
            size: u32::try_from(core::mem::size_of::<Self>()).unwrap_or_default(),
            code_chunk_insns: 0,
            features: core::ptr::null(),
            feature_words: 0,
            reserved: 0,
        }
    }
}
// The assertions of cpu.h.
const _: () = assert!(core::mem::offset_of!(CpuState, x) == 0 && core::mem::offset_of!(CpuState, pc) == 256);
const _: () = assert!(
    core::mem::offset_of!(CpuState, tpidr_el0) == 264
        && core::mem::offset_of!(CpuState, tpidrro_el0) == 272
        && core::mem::offset_of!(CpuState, pstate) == 280
);
const _: () = assert!(core::mem::offset_of!(CpuState, fpcr) == 284 && core::mem::offset_of!(CpuState, fpsr) == 288);
const _: () = assert!(core::mem::offset_of!(CpuState, v) == 304 && core::mem::offset_of!(CpuState, reserved) == 816);
const _: () = assert!(core::mem::size_of::<CpuState>() == 1024);
const _: () =
    assert!(core::mem::size_of::<RawEvent>() == 64 && core::mem::offset_of!(RawEvent, ran) == 24 && core::mem::offset_of!(RawEvent, reserved) == 32);
const _: () = assert!(core::mem::size_of::<RawConfig>() == 16 + core::mem::size_of::<usize>());

// Test-and-test-and-set lock. Hold it for a few instructions only. Its word is core's atomic; the Loom tests (engine/sync.rs) build the same lock on
// Loom's, whose spin yields to the other threads of the model.
pub struct Lock<W: LockWord = AtomicU32> {
    word: W,
    // With debug assertions: the number of the hold that took the lock last.
    #[cfg(debug_assertions)]
    owner: AtomicU32,
}
pub struct Guard<'a, W: LockWord = AtomicU32> {
    lock: &'a Lock<W>,
    #[cfg(debug_assertions)]
    hold: u32,
}
// What the lock does with its word.
pub trait LockWord {
    fn swap(&self, v: u32, o: Ordering) -> u32;
    fn load(&self, o: Ordering) -> u32;
    fn store(&self, v: u32, o: Ordering);
    fn spin();
}
impl LockWord for AtomicU32 {
    #[inline(always)]
    fn swap(&self, v: u32, o: Ordering) -> u32 {
        AtomicU32::swap(self, v, o)
    }
    #[inline(always)]
    fn load(&self, o: Ordering) -> u32 {
        AtomicU32::load(self, o)
    }
    #[inline(always)]
    fn store(&self, v: u32, o: Ordering) {
        AtomicU32::store(self, v, o)
    }
    #[inline(always)]
    fn spin() {
        core::hint::spin_loop();
    }
}
#[cfg(debug_assertions)]
static HOLDS: AtomicU32 = AtomicU32::new(0);
impl Lock {
    pub const fn new() -> Lock {
        Lock {
            word: AtomicU32::new(0),
            #[cfg(debug_assertions)]
            owner: AtomicU32::new(0),
        }
    }
}
pub(crate) enum LockMode {
    Wait,
    Try,
}

impl<W: LockWord> Lock<W> {
    // The lock over word, which is 0.
    #[cfg(loom)]
    pub fn over(word: W) -> Lock<W> {
        Lock {
            word,
            #[cfg(debug_assertions)]
            owner: AtomicU32::new(0),
        }
    }
    pub fn lock(&self) -> Guard<'_, W> {
        loop {
            if let Some(g) = self.try_lock() {
                return g;
            }
            while self.word.load(Relaxed) != 0 {
                W::spin();
            }
        }
    }
    pub(crate) fn lock_for_change(&self, mode: LockMode) -> Option<Guard<'_, W>> {
        match mode {
            LockMode::Wait => Some(self.lock()),
            LockMode::Try => self.try_lock(),
        }
    }
    fn try_lock(&self) -> Option<Guard<'_, W>> {
        if self.word.swap(1, Acquire) != 0 {
            return None;
        }
        // Every hold writes a number of its own under the lock (PairMutex of proofs/core/CoreExcl.tla). A second holder would overwrite it, and the
        // release of the first one would find the number of the other.
        #[cfg(debug_assertions)]
        let hold = HOLDS.fetch_add(1, Relaxed);
        #[cfg(debug_assertions)]
        self.owner.store(hold, Relaxed);
        Some(Guard {
            lock: self,
            #[cfg(debug_assertions)]
            hold,
        })
    }
}
impl<W: LockWord> Drop for Guard<'_, W> {
    fn drop(&mut self) {
        #[cfg(debug_assertions)]
        debug_assert!(self.lock.owner.load(Relaxed) == self.hold); // mutual exclusion: nobody took the lock while this hold had it
        self.lock.word.store(0, Release);
    }
}

#[derive(Clone, Copy)]
pub struct Fault {
    pub code: u32,
    pub addr: u64,
    pub size: u32,
}

// The part of a cpu that only the thread that runs it touches, apart from the registers. Valid as zero.
pub struct Ctx {
    // exclusive monitor: the address and the value the load-exclusive saw (a store-exclusive is a compare-and-swap against them)
    pub mon_addr: u64,
    pub mon_val: u64,
    pub mon_val2: u64, // the second doubleword of an exclusive pair
    pub mon_ok: bool,
    pub fault: Fault,
    pub flags: u32,                // ARMU_RUN_* of the current run
    pub(crate) hook: Option<Hook>, // the engine's hook when the run has ARMU_RUN_MEM_HOOK, else None
    pub blk_next: u64,             // ARMU_RUN_BLOCK_EVENTS: the pc the reported block continues at, and the instructions it has left
    pub blk_left: u32,
    pub text: [u8; 128], // name of the last fault, NUL-terminated
}

impl Ctx {
    pub const fn new() -> Ctx {
        Ctx {
            mon_addr: 0,
            mon_val: 0,
            mon_val2: 0,
            mon_ok: false,
            fault: Fault { code: 0, addr: 0, size: 0 },
            flags: 0,
            hook: None,
            blk_next: 0,
            blk_left: 0,
            text: [0; 128],
        }
    }
}

// Fault text without a formatting library: a builder that appends strings and decimal numbers and truncates at the buffer end.
// A string ends at its length or at a NUL byte, so the decoder's reject texts (which carry a NUL for the C caller) pass unchanged.
pub struct Text<'a> {
    b: &'a mut [u8; 128],
    n: usize,
}
impl<'a> Text<'a> {
    pub fn new(cx: &'a mut Ctx) -> Text<'a> {
        cx.text[0] = 0;
        Text { b: &mut cx.text, n: 0 }
    }
    fn push(&mut self, ch: u8) {
        if self.n < self.b.len() - 1 {
            if let Some(x) = self.b.get_mut(self.n) {
                *x = ch;
            }
            self.n += 1;
            if let Some(x) = self.b.get_mut(self.n) {
                *x = 0;
            }
        }
    }
    pub fn s(mut self, x: &str) -> Text<'a> {
        for &ch in x.as_bytes() {
            if ch == 0 {
                break;
            }
            self.push(ch);
        }
        self
    }
    pub fn u(mut self, mut v: u32) -> Text<'a> {
        let mut t = [0u8; 10];
        let mut k = 0usize;
        loop {
            if let Some(x) = t.get_mut(k) {
                *x = b'0' + low8(u64::from(v % 10));
            }
            k += 1;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        while k > 0 {
            k -= 1;
            self.push(t.get(k).copied().unwrap_or(b'?'));
        }
        self
    }
}
pub fn set_text(cx: &mut Ctx, text: &str) {
    Text::new(cx).s(text);
}

pub const M32: u64 = 0xffff_ffff;

// The mask keeps the register index in bounds even across an inlining boundary.
impl Reg {
    #[inline(always)]
    fn index(self) -> usize {
        usize::from(self.number() & 31)
    }
}

impl CpuState {
    #[inline(always)]
    #[expect(clippy::indexing_slicing, reason = "Reg::index masks to the 32 entries in the register bank")]
    pub(crate) fn v(&self, r: Reg) -> [u8; 16] {
        self.v[r.index()]
    }

    #[inline(always)]
    #[expect(clippy::indexing_slicing, reason = "Reg::index masks to the 32 entries in the register bank")]
    pub(crate) fn set_v(&mut self, r: Reg, bytes: [u8; 16]) {
        self.v[r.index()] = bytes;
    }

    #[inline(always)]
    pub(crate) fn v_pair(&self, r: Reg) -> (u64, u64) {
        crate::simd_lanes::split(&self.v(r))
    }

    #[inline(always)]
    pub(crate) fn set_v_pair(&mut self, r: Reg, pair: (u64, u64)) {
        self.set_v(r, crate::simd_lanes::join(pair));
    }
}

// PSTATE.NZCV lives in bits 31:28; the other bits belong to the caller and are kept.
#[inline(always)]
pub fn set_nzcv(st: &mut CpuState, f: u32) {
    st.pstate = (st.pstate & !0xf000_0000) | (f & 0xf000_0000);
}

pub use crate::bits::cond_holds;

impl CpuState {
    #[inline]
    pub(crate) fn x_or_zero(&self, r: Reg) -> u64 {
        // With mixed register and ZR reads, branching took 1.34x as long on wasm32 ADC.
        core::hint::select_unpredictable(r.number() == 31, 0, self.x_or_sp(r))
    }
    #[inline]
    #[expect(clippy::indexing_slicing, reason = "Reg::index masks to the 32 entries in the register bank")]
    pub(crate) fn x_or_sp(&self, r: Reg) -> u64 {
        self.x[r.index()]
    }
    #[inline]
    pub(crate) fn set_x_or_zero(&mut self, r: Reg, value: u64) {
        if r.number() != 31 {
            self.set_x_or_sp(r, value);
        }
    }
    #[inline]
    #[expect(clippy::indexing_slicing, reason = "Reg::index masks to the 32 entries in the register bank")]
    pub(crate) fn set_x_or_sp(&mut self, r: Reg, value: u64) {
        self.x[r.index()] = value;
    }
    #[inline]
    pub(crate) fn set_flags(&mut self, flags: Nzcv) {
        set_nzcv(self, flags.get());
    }
    #[inline]
    pub(crate) fn carry(&self) -> bool {
        self.pstate & (1 << 29) != 0
    }
}

// What one instruction did. The run loop turns everything but Next, Taken and DropCursor into the event of the run.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Flow {
    Next,       // continue at pc + 4
    Taken,      // a taken branch: the instruction wrote its target to `next`
    DropCursor, // continue at pc + 4 after the decoded pages changed under this cpu (ic ivau)
    MemFault,   // a data access failed: Ctx::fault holds the fault and no register was written
    Syscall,    // svc
    Brk,        // brk
    SysregTrap, // ARMU_RUN_TRAP_SYSREG: the instruction stays unexecuted for the caller
    Undefined,  // the instruction refuses its operands (an msr value the core does not implement): the fault of an undecodable word
}

#[test]
fn vector_registers_keep_both_halves_in_little_endian_order() -> Result<(), crate::Error> {
    let engine = crate::Engine::new()?;
    let mut cpu = engine.new_cpu()?;
    let st = cpu.state();
    let last = Reg::new(31);
    let first = Reg::new(32);
    let pair = (0x0706_0504_0302_0100, 0x0f0e_0d0c_0b0a_0908);
    st.set_v_pair(last, pair);
    st.set_v(first, [0x55; 16]);
    assert_eq!(st.v(last), [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]);
    assert_eq!(st.v_pair(Reg::new(63)), pair);
    assert_eq!(st.v(Reg::new(0)), [0x55; 16]);
    Ok(())
}
