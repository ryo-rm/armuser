#![forbid(unsafe_code)]

use super::*;
use crate::bits::{index, low32};

#[derive(Clone, Copy)]
struct Site<'a> {
    page: PageHead<'a>,
    base: u64,
    w: Worker,
}

#[cfg(armuser_jit_trace)]
fn page_id(page: PageHead<'_>) -> u32 {
    u32::try_from(page.addr()).unwrap_or_default()
}

#[cfg(all(feature = "jit", feature = "aarch32"))]
fn compile_page(m: &mut Mem, (page, base, w): (PageHead, u64, Worker), replacing: Option<u32>, bank: &Bank) -> Option<(u32, u32)> {
    match bank {
        Bank::A64(st) => container::compile_page(m, (page, base, w), replacing, st),
        Bank::Arm(s) => arm::compile_arm(m, (page, base, w), s, replacing),
    }
}

// What compiled code and armu_jit_step share with the run loop. The generated code addresses the fields by offset_of (ctx), so the
// layout follows the pointer width; the offsets given are those of wasm32.
#[repr(C)]
#[derive(Default)]
pub struct JitCtx {
    pub used: u64,       // 0: instructions executed in the run
    pub limit: u64,      // 8
    pub dlo: u64,        // 16: the direct view (vmem.rs, View); without one, the layout's base, for LINK
    pub dsize: u64,      // 24
    pub host: usize,     // 32
    pub rd_ok: u32,      // 36
    pub wr_ok: u32,      // 40
    pub attn: usize,     // 44: address of the attention word
    pub mem: usize,      // 48: the Mem of the run, for armu_jit_step
    pub slots: usize,    // 52: the slots of the direct region in the layout of the run (engine.rs, Slot), for links to other pages
    pub nslots: u32,     // 56
    pub links: u64,      // 64: transfers to another page's compiled code without the run loop
    pub near_rd: usize,  // 72: the pages of the page map the run remembers for loads and for stores (vmem.rs, Near)
    pub near_wr: usize,  // 76
    pub nlive: usize,    // 80: address of the engine's count of decoded pages of the page map (compiled stores test the filter instead)
    pub trap: u32,       // 84: the run traps mrs and msr (ARMU_RUN_TRAP_SYSREG)
    pub code: usize,     // 88: the pages of the page map compiled code may continue in (vmem.rs, JitCode)
    pub page: usize,     // 92: the decoded page of the running compiled code, whose records armu_jit_step reads
    pub jit_off: u32,    // 96: where a decoded page holds the table index of its compiled code (engine.rs, JIT_OFF)
    pub code_map: usize, // 100: the filter of the code table (engine.rs, Table::filter; FILTER below)
    // Counted by compiled code only in a build with ARMU_JIT_COUNT set (COUNT): tests of the floating-point guard, the tests that
    // failed, vector FP instructions completed inline, those a lane's class sent to the helper, those a sum on a midpoint sent to it, and
    // fused ones completed inline after the full test of their operands (fused_bad).
    pub fp_tests: u64,    // 104
    pub fp_fails: u64,    // 112
    pub fp_inline: u64,   // 120
    pub fp_fallback: u64, // 128
    pub fp_mid: u64,      // 136
    pub fp_zero: u64,     // 144
    pub base: u64,        // 152: the guest address of the running compiled page
    // The caller's instruction limit less `limit`, that of one activation; saturated.
    pub slack: usize,  // 160
    pub flo: u64,      // 168: the frame view (vmem.rs, FrameView): the region, its table and the clean bit
    pub fsize: u64,    // 176
    pub ftable: usize, // 184
    pub fclean: usize, // 188
    pub extents: usize,
    pub nextents: u32,
    pub read_extent: usize,
    pub write_extent: usize,
    pub mon_addr: usize,
    pub mon_val: usize,
    pub mon_ok: usize,
    pub spans: usize,
    pub span_mask: usize,
    pub empty_operands: usize,
    pub operand_gen: u64,
    #[cfg(feature = "aarch32")]
    pub arm_event: Option<RawEvent>,
    #[cfg(feature = "aarch32")]
    pub arm_rights: usize,
    #[cfg(feature = "aarch32")]
    pub arm_window: u64,
    #[cfg(feature = "aarch32")]
    pub arm_helpers: u32,
}
pub(crate) struct ContextCache {
    ctx: Option<JitCtx>,
    layout_gen: u64,
    view_gen: u64,
    #[cfg(feature = "aarch32")]
    pub(crate) run_limit: u64,
}
impl ContextCache {
    pub(crate) const EMPTY: Self = Self {
        ctx: None,
        layout_gen: 0,
        view_gen: 0,
        #[cfg(feature = "aarch32")]
        run_limit: 0,
    };
}
#[cfg(target_pointer_width = "32")]
const _: () = assert!(
    core::mem::offset_of!(JitCtx, slots) == 52
        && core::mem::offset_of!(JitCtx, nslots) == 56
        && core::mem::offset_of!(JitCtx, links) == 64
        && core::mem::offset_of!(JitCtx, near_rd) == 72
        && core::mem::offset_of!(JitCtx, near_wr) == 76
        && core::mem::offset_of!(JitCtx, nlive) == 80
        && core::mem::offset_of!(JitCtx, trap) == 84
        && core::mem::offset_of!(JitCtx, code) == 88
        && core::mem::offset_of!(JitCtx, page) == 92
        && core::mem::offset_of!(JitCtx, jit_off) == 96
        && core::mem::offset_of!(JitCtx, code_map) == 100
        && core::mem::offset_of!(JitCtx, fp_tests) == 104
        && core::mem::offset_of!(JitCtx, fp_fallback) == 128
        && core::mem::offset_of!(JitCtx, fp_mid) == 136
        && core::mem::offset_of!(JitCtx, fp_zero) == 144
        && core::mem::offset_of!(JitCtx, base) == 152
        && core::mem::offset_of!(JitCtx, slack) == 160
        && core::mem::offset_of!(JitCtx, flo) == 168
        && core::mem::offset_of!(JitCtx, fsize) == 176
        && core::mem::offset_of!(JitCtx, ftable) == 184
        && core::mem::offset_of!(JitCtx, fclean) == 188
);
#[cfg(feature = "jit")]
const REDO: u32 = 256;
#[cfg(feature = "jit")]
const REDO_MAX: u32 = 1024;
// A recording gets an entry that is not static from a recompile alone: it keeps the batches short, for the entries it covers.
#[cfg(feature = "jit")]
const RECORD_REDO: u32 = 16;
#[cfg(feature = "jit")]
const RECORD_REDO_MAX: u32 = 64;
#[cfg(feature = "jit")]
pub(super) const REFUSED_REDO: u32 = 1 << 15;
#[cfg(feature = "jit")]
pub(super) const PUBLISH: u32 = 1024;
#[cfg(feature = "jit")]
const _: () = assert!(PAGE_WORDS == 1024);

pub(super) const MISS: i64 = 2; // like INTERP, at a word that is not an entry
pub(super) const STALE: i64 = 3;

// The turns a call that forgets compiled code waits after it found no cpu running, an entry waits after it read the slot of a page with
// compiled code, and a page being compiled waits after its test against max_code_bytes (api.rs, armu_test_jit_pause).
#[cfg(all(armuser_test_entries, armuser_shared_memory))]
pub(crate) static PAUSE: AtomicU32 = AtomicU32::new(0);
#[cfg(all(armuser_test_entries, armuser_shared_memory))]
pub(crate) fn test_pause() {
    for i in 0..PAUSE.load(Relaxed) {
        core::hint::black_box(i);
        core::hint::spin_loop();
    }
}

#[cfg(armuser_jit_trace)]
use crate::engine::trace;
#[cfg(armuser_shared_memory)]
pub(crate) use crate::engine::WORKERS;

// cfg(armuser_jit_trace): a store or a swap of a word of a page's compiled code and its event, in one hold of the trace lock (engine/trace.rs).
#[cfg(armuser_jit_trace)]
fn traced_store(kind: u32, (page, w): (PageHead<'_>, Worker), a: &AtomicU32, v: u32) {
    let t = trace::Hold::new();
    a.store(v, Relaxed);
    t.put(kind, &[page_id(page), w.number(), v]);
}
// What a decoded page holds of compiled code once, or with shared memory once for each worker.
#[cfg(not(armuser_shared_memory))]
pub type PerWorker<T> = T;
#[cfg(armuser_shared_memory)]
pub type PerWorker<T> = [T; WORKERS];

// The worker whose function table compiled code is in: with shared memory its number, below WORKERS (engine/slots.rs, Slots::worker); without,
// the one worker there is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Worker(#[cfg(armuser_shared_memory)] u32);
impl Worker {
    #[cfg(not(armuser_shared_memory))]
    pub(crate) const ONE: Worker = Worker();
    #[inline(always)]
    pub(crate) fn of<T>(self, x: &PerWorker<T>) -> &T {
        #[cfg(armuser_shared_memory)]
        return x.get(index(self.0) % WORKERS).unwrap_or(&x[0]);
        #[cfg(not(armuser_shared_memory))]
        x
    }
    #[inline(always)]
    pub(crate) fn of_mut<T>(self, x: &mut PerWorker<T>) -> &mut T {
        #[cfg(armuser_shared_memory)]
        {
            let [first, rest @ ..] = x;
            rest.get_mut((index(self.0) % WORKERS).wrapping_sub(1)).unwrap_or(first)
        }
        #[cfg(not(armuser_shared_memory))]
        x
    }
    #[cfg(armuser_shared_memory)]
    pub(crate) fn number(self) -> u32 {
        self.0
    }
    // The worker numbered n, below WORKERS (Slots::worker gave it).
    #[cfg(armuser_shared_memory)]
    pub(crate) fn numbered(n: u32) -> Worker {
        Worker(n)
    }
    #[cfg(armuser_shared_memory)]
    pub(crate) fn here(e: &RawEngine) -> Option<Worker> {
        let (w, refused) = crate::engine::slots_worker_asked(true, e);
        if refused {
            e.jit.bump(stats::WORKER_REFUSALS, 1);
        }
        w.map(Worker)
    }
    // The worker that calls if it has a number, which a thread that runs no cpu does not take.
    #[cfg(armuser_shared_memory)]
    pub(crate) fn known() -> Option<Worker> {
        crate::engine::slots_worker(false).map(Worker)
    }
    // f for every worker.
    #[cfg(armuser_shared_memory)]
    pub(crate) fn each(mut f: impl FnMut(Worker)) {
        for w in 0..u32::try_from(WORKERS).unwrap_or_default() {
            f(Worker(w));
        }
    }
    #[cfg(not(armuser_shared_memory))]
    #[inline(always)]
    pub(crate) fn each(mut f: impl FnMut(Worker)) {
        f(Worker::ONE)
    }
}

pub(super) struct Loading<'a>(&'a AtomicBool, bool);
impl<'a> Loading<'a> {
    pub(super) fn begin(e: &'a RawEngine, w: Worker) -> Self {
        let flag = w.of(&e.jit.loading);
        Self(flag, flag.swap(true, Relaxed))
    }
}
impl Drop for Loading<'_> {
    fn drop(&mut self) {
        self.0.store(self.1, Relaxed);
    }
}

pub(crate) fn loading_here(e: &RawEngine) -> bool {
    #[cfg(armuser_shared_memory)]
    {
        e.jit.loading.iter().any(|flag| flag.load(Relaxed)) && Worker::known().is_some_and(|w| w.of(&e.jit.loading).load(Relaxed))
    }
    #[cfg(not(armuser_shared_memory))]
    e.jit.loading.load(Relaxed)
}

pub(crate) fn set_view(ctx: &mut JitCtx, m: &Mem) {
    let (lo, size, host, prot) = m.direct_view();
    let ok = size >= 32;
    // The slots are indexed from the layout's base. An empty view (a frame region) fails every direct access whatever its lo.
    ctx.dlo = if size == 0 { m.layout().dlo } else { lo };
    ctx.dsize = size;
    ctx.host = host;
    ctx.rd_ok = u32::from(ok && prot & ARMU_PROT_R != 0);
    ctx.wr_ok = u32::from(ok && prot & ARMU_PROT_W != 0);
    (ctx.flo, ctx.fsize, ctx.ftable, ctx.fclean) = m.frame_view();
    let slots = m.layout().slots();
    ctx.slots = slots.as_ptr().expose_provenance();
    ctx.nslots = u32::try_from(slots.len()).unwrap_or_default();
}

#[cfg(feature = "jit")]
pub(super) const PROBE: u32 = 1 << 30;
#[cfg(any(feature = "jit", not(armuser_shared_memory)))]
// WebAssembly loads these fields unaligned. Each site fixes the access width
// and direction. Slot zero holds the generation shared by the whole bank.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub(crate) struct OperandSpan {
    pub page: u64,
    pub bias: usize,
}
#[cfg(not(armuser_shared_memory))]
pub(crate) static EMPTY_OPERANDS: [OperandSpan; PAGE_WORDS + 1] = [OperandSpan { page: u64::MAX, bias: 0 }; PAGE_WORDS + 1];
#[cfg(any(feature = "jit", not(armuser_shared_memory)))]
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct BoundSpan {
    pub first: u32,
    pub limit: u32,
    pub bias: usize,
}
#[cfg(not(armuser_shared_memory))]
static EMPTY_SPAN: BoundSpan = BoundSpan { first: 0, limit: 0, bias: 0 };

// FILTER: for the stores of compiled code to the page map, the code table and AArch32 direct slots counted by page number modulo
// CODE_MAP_SIZE (engine.rs, Table::filter). A page is counted from publication until
// it is freed (engine.rs, free_page), which is after every cpu was told that it went. A compiled store to a page whose count is 0 needs no
// invalidation (memory.rs, invalidate_pages, would find no decoded page there), so it is made inline; any other goes to the helper, which
// makes it as the interpreter does. Without shared memory no other thread decodes between the test and the store. With it, a cpu that
// decodes the page between them reads the old bytes and keeps them: a store to code with no cache maintenance, after which jit.h promises no
// more (a guest that cleans the line and invalidates it, ic ivau, drops the page whatever the filter says). The engine has the filter from
// the first time it may enter compiled code (control.rs, filter), counted then from the page headers.
pub(super) const CODE_MAP_SIZE: usize = 1 << 16;

pub(crate) fn code_map_add(t: &mut Table, page: u64) {
    if let Some(c) = t.filter.get_mut(index(low32(page)) & (CODE_MAP_SIZE - 1)) {
        *c = c.wrapping_add(1);
    }
}

// A decoded page is freed (engine.rs, free_page), with its slot of compiled code, the emitted bytes of its own code (0 for none or the code of
// an installed module, whose slots live with the module) and, for a filtered page, its page number + 1: no cpu can enter the code
// any more, so the host releases the slot, and the page leaves the filter.
#[cfg(not(armuser_shared_memory))]
#[expect(clippy::too_many_arguments, reason = "Page retirement in the engine")]
pub(crate) fn freed(e: &RawEngine, filter: &mut Block<u32>, charges: &mut Charges, idx: u32, mpage: u64, bytes: u32) {
    if bytes != 0 && idx != 0 && idx != u32::MAX {
        release(e, idx, 1);
        e.jit.unhold(charges.retire(bytes));
    }
    if mpage != 0 {
        if let Some(c) = filter.get_mut(index(low32(mpage - 1)) & (CODE_MAP_SIZE - 1)) {
            *c = c.saturating_sub(1);
        }
    }
}
// With shared memory: the slot and the bytes of each worker.
#[cfg(armuser_shared_memory)]
#[expect(clippy::too_many_arguments, reason = "Page retirement in the engine")]
pub(crate) fn freed(
    e: &RawEngine,
    filter: &mut Block<u32>,
    charges: &mut Charges,
    idx: &PerWorker<AtomicU32>,
    mpage: u64,
    bytes: &PerWorker<AtomicU32>,
) {
    Worker::each(|w| {
        let (idx, bytes) = (w.of(idx).load(Relaxed), w.of(bytes).load(Relaxed));
        if bytes != 0 && idx != 0 && idx != u32::MAX {
            release(e, idx, 1);
            e.jit.unhold(charges.retire(bytes));
        }
    });
    if mpage != 0 {
        if let Some(c) = filter.get_mut(index(low32(mpage - 1)) & (CODE_MAP_SIZE - 1)) {
            *c = c.saturating_sub(1);
        }
    }
}

// The host releases n slots from slot (jit.h, armu_jit_release), and they are free again. With shared memory, the worker that owns them
// releases them: at once when it calls, else at its next entry into compiled code (drain), and they are free for the other workers at once.
#[cfg(not(armuser_shared_memory))]
pub(super) fn release(e: &RawEngine, slot: u32, n: u32) {
    if crate::engine::slots_contain(slot, n) {
        crate::api::jit_release(e, slot, n);
        slots_give(slot, n);
    }
}
#[cfg(armuser_shared_memory)]
pub(super) fn release(e: &RawEngine, slot: u32, n: u32) {
    crate::engine::slots_release(slot, n, |s, n| crate::api::jit_release(e, s, n));
}
// With shared memory: the slots of the worker w that other threads released.
#[cfg(armuser_shared_memory)]
fn drain(e: &RawEngine, w: Worker) {
    crate::engine::slots_drain(w, |s| crate::api::jit_release(e, s, 1));
}

// Whether a page without installed code goes on to be compiled.
#[cfg(feature = "jit")]
fn compiling(e: &RawEngine) -> bool {
    e.jit.compile.load(Relaxed)
}
#[cfg(not(feature = "jit"))]
fn compiling(_e: &RawEngine) -> bool {
    false
}

enum Lookup {
    Slot(u32),
    Deferred,
}

fn installed_key(e: &RawEngine, (page, base): (PageHead<'_>, u64), frames: key::Frames, words: &mut [u32; PAGE_WORDS]) -> Option<(u64, u64)> {
    #[cfg(all(feature = "aot", feature = "aarch32"))]
    if e.aarch32 {
        if e.arm_page(base, Some(words))?.addr() != page.addr() {
            return None;
        }
        e.jit.bump(AOT_LOOKUPS, 1);
        return Some(key::arm_key(words, e.arm_features, frames));
    }
    let (_, keyed) = crate::memory::fill_whole(e, page.view()?, base, Some(words))?;
    e.jit.bump(AOT_LOOKUPS, 1);
    keyed.then(|| key(words, e.features_off(), frames))
}

// The slot of the installed code of the decoded page at base, or None. The page's words are read once, here, when the run first enters the
// page; the page then keeps what was found (its slot) until it is freed or the engine's compiled code is cleared (control.rs, sweep). A key
// found is not trusted alone: the host compares the words with those recorded for the code (jit.h, armu_aot_compare), which it keeps outside
// the module's memory, and a page whose words differ is not entered there. The instance of the module that holds the code is made the first
// time a page of it is found, into slots the core names.
fn installed(m: &mut Mem, page: PageHead<'_>, base: u64, w: Worker) -> Option<Lookup> {
    let e = m.engine();
    #[cfg(not(armuser_jit_trace))]
    if e.lock().jit_parts().1.is_empty() {
        return None;
    }
    #[cfg(armuser_jit_trace)]
    {
        let mut g = e.lock();
        if g.jit_parts().1.is_empty() {
            trace::put(trace::FIND, &[trace::id(e), 0, 0]);
            return None;
        }
    }
    let mut words = [0u32; PAGE_WORDS];
    let (k0, k1) = installed_key(e, (page, base), key::Frames(m.frame_view().1 != 0), &mut words)?;
    #[cfg(not(armuser_jit_trace))]
    let (module, function, Module { slot, count }) = e.lock().jit_parts().1.find(k0, k1)?;
    #[cfg(armuser_jit_trace)]
    let (module, function, Module { slot, count }) = {
        let mut g = e.lock();
        let f = g.jit_parts().1.find(k0, k1);
        trace::put(trace::FIND, &[trace::id(e), u32::from(f.is_some()), f.map_or(0, |(_, _, m)| *w.of(&m.slot))]);
        f
    }?;
    let _loading = Loading::begin(e, w);
    compare(e, (module, function), &words)?;
    let slot = *w.of(&slot);
    if slot != 0 {
        return Some(Lookup::Slot(slot + function));
    }
    load_module(e, w, (module, function), count)
}

fn compare(e: &RawEngine, (module, function): (u32, u32), words: &[u32; PAGE_WORDS]) -> Option<()> {
    match crate::api::aot_compare(e, module, function, words) {
        ARMU_OK => {}
        // A worker that has not installed the modules yet: the page is looked up again once it has (control.rs, install).
        #[cfg(armuser_shared_memory)]
        ARMU_ERR_STATE => return None,
        8 => {
            e.jit.failed(8);
            return None;
        }
        _ => {
            e.jit.bump(AOT_MISMATCHES, 1);
            return None;
        }
    }
    e.jit.bump(AOT_MATCHES, 1);
    Some(())
}

#[cfg(not(armuser_shared_memory))]
fn bind_installed(m: &Mem, page: PageHead<'_>, slot: u32) {
    #[cfg(feature = "aarch32")]
    if m.engine().aarch32 {
        return;
    }
    bind_frames(m);
    page.bind_operands(slot);
}

#[cfg(not(armuser_shared_memory))]
pub(super) fn bind_frames(m: &Mem) {
    let e = m.engine();
    if m.layout().dframes.fixed && e.jit.spans.load(Relaxed) == 0 {
        control::bind(&mut e.lock(), e);
    }
}

fn load_module(e: &RawEngine, w: Worker, (module, function): (u32, u32), count: u32) -> Option<Lookup> {
    let Some(first) = slots_take(count, w) else {
        // A page that compiling goes on to try is counted there (container.rs, compile_page), once.
        if !compiling(e) {
            e.jit.bump(NO_SLOT, 1);
        }
        return None;
    };
    let result = crate::api::jit_load(e, w, first, count, &[], module);
    if result != Load::Loaded {
        slots_give(first, count);
        e.jit.bump(REFUSED, 1);
        return (result == Load::Deferred).then_some(Lookup::Deferred);
    }
    e.jit.bump(AOT_LOADS, 1);
    #[cfg(not(armuser_jit_trace))]
    let at = e.lock().jit_parts().1.loaded(module, first, w);
    #[cfg(armuser_jit_trace)]
    let at = {
        let mut g = e.lock();
        let at = g.jit_parts().1.loaded(module, first, w);
        trace::put(trace::LOADED, &[trace::id(e), first, at]);
        at
    };
    if at != first {
        // A cpu entered a page of the module while the host loaded it: the module has its instance already, and this one goes.
        release(e, first, count);
    }
    Some(Lookup::Slot(at + function))
}

fn worker_bit(w: Worker) -> u64 {
    #[cfg(not(armuser_shared_memory))]
    let bit = {
        let _ = w;
        1
    };
    #[cfg(armuser_shared_memory)]
    let bit = 1u64 << w.number();
    bit
}

fn look(page: PageHead<'_>, w: Worker) -> bool {
    let bit = worker_bit(w);
    // Tested before it is set: a read-modify-write at every entry of a page without compiled code is costly where other threads run, as every
    // atomic access of a shared WebAssembly memory is sequentially consistent.
    #[cfg(not(armuser_jit_trace))]
    return page.jit_looked().load(Relaxed) & bit == 0 && page.jit_looked().fetch_or(bit, Relaxed) & bit == 0;
    #[cfg(armuser_jit_trace)]
    {
        let t = trace::Hold::new();
        let first = page.jit_looked().fetch_or(bit, Relaxed) & bit == 0;
        t.put(trace::LOOK, &[page_id(page), w.number(), u32::from(first)]);
        first
    }
}

// Where compiled code of the worker w reads the slot of a page (JitCtx::jit_off).
#[inline(always)]
fn jit_off(w: Worker) -> u32 {
    #[cfg(armuser_shared_memory)]
    return crate::engine::JIT_OFF + 4 * w.number();
    #[cfg(not(armuser_shared_memory))]
    {
        let _ = w;
        crate::engine::JIT_OFF
    }
}

#[cfg(feature = "jit")]
fn mark(want: &[AtomicU32; PAGE_WORDS / 32], k: usize) {
    if let Some(w) = want.get(k / 32) {
        let v = w.load(Relaxed);
        if v & 1 << (k % 32) == 0 {
            w.fetch_or(1 << (k % 32), Relaxed);
        }
    }
}

#[cfg(not(all(feature = "aot", feature = "aarch32")))]
type Bank<'a> = &'a mut CpuState;

#[cfg(all(feature = "aot", feature = "aarch32"))]
pub(crate) enum Bank<'a> {
    A64(&'a mut CpuState),
    Arm(&'a mut crate::a32::State),
}

#[cfg(all(feature = "aot", feature = "aarch32"))]
pub(crate) enum ArmExit {
    Leave(bool),
    Refused,
    Stop(RawEvent),
}

#[cfg(all(feature = "aot", feature = "aarch32"))]
#[expect(clippy::too_many_arguments, reason = "AArch32 run loop")]
pub(crate) fn enter_arm(
    st: &mut crate::a32::State,
    m: &mut Mem,
    used: &mut u64,
    limit: u64,
    page: PageHead<'_>,
    cache: &mut ContextCache,
) -> ArmExit {
    let pc = u64::from(st.r[15]);
    let base = pc & !4095;
    if let Some(interp) = enter(Bank::Arm(st), m, page, base, pc, used, limit, cache) {
        if let Some(ctx) = &mut cache.ctx {
            if let Some(ev) = ctx.arm_event.take() {
                return ArmExit::Stop(ev);
            }
            if ctx.arm_helpers == u32::MAX {
                return ArmExit::Refused;
            }
        }
        return ArmExit::Leave(interp);
    }
    #[cfg(not(armuser_shared_memory))]
    let worker = Some(Worker::ONE);
    #[cfg(armuser_shared_memory)]
    let worker = m.jit_worker();
    if worker.is_some_and(|w| page.jit(w).0.load(Relaxed) == u32::MAX) {
        ArmExit::Refused
    } else {
        ArmExit::Leave(false)
    }
}

// The run loop at a block boundary with pc in page (based at base), which the cursor holds. None: not entered. Some(interp): entered; st.pc is
// where the run goes on, and interp says that the instruction there must run in the interpreter first.
#[inline(never)]
#[expect(clippy::too_many_arguments, reason = "Both run loops")]
pub(crate) fn enter(
    st: Bank,
    m: &mut Mem,
    page: PageHead<'_>,
    base: u64,
    pc: u64,
    used: &mut u64,
    limit: u64,
    cache: &mut ContextCache,
) -> Option<bool> {
    #[cfg(not(armuser_shared_memory))]
    let w = Worker::ONE;
    #[cfg(armuser_shared_memory)]
    let w = m.jit_worker()?;
    let site = Site { page, base, w };
    let (idx, entry) = resolve(m, site, pc, &st)?;
    #[cfg(feature = "aarch32")]
    let run_limit = cache.run_limit;
    let (ctx, view_gen) = prepare(m, site, cache);
    ctx.begin(site, *used, limit);
    #[cfg(all(feature = "aot", feature = "aarch32"))]
    {
        ctx.arm_event = None;
        ctx.arm_rights = m.engine().arm_rights_addr();
        ctx.arm_window = *used;
        ctx.arm_helpers = 0;
        ctx.slack = usize::try_from(run_limit.saturating_sub(limit)).unwrap_or(usize::MAX);
    }
    let j = &m.engine().jit;
    j.bump_by(w, ENTRIES, 1);
    #[cfg(not(all(feature = "aot", feature = "aarch32")))]
    let r = crate::api::jit_call(idx, st, ctx, entry);
    #[cfg(all(feature = "aot", feature = "aarch32"))]
    let mut st = st;
    #[cfg(all(feature = "aot", feature = "aarch32"))]
    let r = match &mut st {
        Bank::A64(st) => crate::api::jit_call(idx, st, ctx, entry),
        Bank::Arm(st) => crate::api::jit_call_arm(idx, st, ctx, st.entry()),
    };
    *view_gen = m.view_gen();
    j.bump_by(w, INSNS, ctx.used.wrapping_sub(*used));
    if ctx.links != 0 {
        j.bump_by(w, LINKS, ctx.links);
    }
    *used = ctx.used;
    if is_miss(m, ctx, (w, r), &st) {
        return Some(true);
    }
    Some(r != 0)
}

impl JitCtx {
    #[inline(always)]
    fn begin(&mut self, site: Site, used: u64, limit: u64) {
        self.used = used;
        self.limit = limit;
        self.links = 0;
        self.page = site.page.addr();
        self.base = site.base;
    }
}
#[inline(always)]
fn is_miss(m: &mut Mem, ctx: &JitCtx, (w, r): (Worker, u32), st: &Bank) -> bool {
    let _ = (ctx, w, st);
    let j = &m.engine().jit;
    let stale = cfg!(all(feature = "jit", not(armuser_shared_memory))) && i64::from(r) == STALE;
    if i64::from(r) == MISS || stale {
        if !stale {
            j.bump(MISSES, 1);
        }
        #[cfg(feature = "jit")]
        if let Some(destination) = m.engine().jit_header(ctx.page) {
            redo(m, st, Site { page: destination, base: ctx.base, w });
        }
        #[cfg(all(armuser_jit_trace, not(feature = "jit")))]
        trace::put(trace::MISS, &[0, 0]);
        return true;
    }
    false
}

#[inline(always)]
fn resolve(m: &mut Mem, site: Site, pc: u64, st: &Bank) -> Option<(u32, u32)> {
    let Site { page, base, w } = site;
    let _ = st;
    let (slot, _, _) = page.jit(w);
    #[cfg(armuser_jit_trace)]
    let t = trace::Hold::new();
    let idx = slot.load(Relaxed);
    #[cfg(armuser_jit_trace)]
    {
        t.put(trace::ENTER, &[page_id(page), w.number(), idx]);
        drop(t);
    }
    #[cfg(feature = "jit")]
    if idx == 0 && w.of(&m.engine().jit.loading).load(Relaxed) {
        return None;
    }
    if idx == u32::MAX {
        return None;
    }
    #[cfg(all(armuser_test_entries, armuser_shared_memory))]
    if idx != 0 {
        test_pause();
    }
    #[cfg(armuser_shared_memory)]
    drain(m.engine(), w);
    let k = low32((pc - base) >> 2);
    let (idx, entry) = lookup(m, site, idx, k)?;
    if idx != 0 {
        return Some((idx, entry));
    }
    #[cfg(not(feature = "jit"))]
    {
        slot.store(u32::MAX, Relaxed);
        None
    }
    #[cfg(feature = "jit")]
    compile(m, site, k, st).map(|i| (i, entry))
}

#[inline(always)]
fn lookup(m: &mut Mem, Site { page, base, w }: Site, mut idx: u32, k: u32) -> Option<(u32, u32)> {
    let slot = page.jit(w).0;
    #[cfg(feature = "jit")]
    let mut entry = k;
    #[cfg(not(feature = "jit"))]
    let entry = k;
    if idx == 0 && look(page, w) {
        if let Some(found) = installed(m, page, base, w) {
            let Lookup::Slot(i) = found else {
                page.jit_looked().fetch_and(!worker_bit(w), Relaxed);
                return None;
            };
            #[cfg(not(armuser_shared_memory))]
            bind_installed(m, page, i);
            #[cfg(armuser_jit_trace)]
            traced_store(trace::STORE_SLOT, (page, w), slot, i);
            #[cfg(not(armuser_jit_trace))]
            slot.store(i, Relaxed);
            idx = i;
            #[cfg(feature = "jit")]
            if compiling(m.engine()) {
                entry |= PUBLISH;
            }
        }
    }
    Some((idx, entry))
}

#[cfg(feature = "jit")]
fn warmed(m: &mut Mem, page: PageHead<'_>, w: Worker) -> Option<()> {
    let heat = page.jit(w).1;
    let j = &m.engine().jit;
    #[cfg(not(armuser_shared_memory))]
    {
        let h = heat.load(Relaxed);
        if h < j.heat_needed() {
            heat.store(h + 1, Relaxed);
            return None;
        }
    }
    #[cfg(armuser_shared_memory)]
    {
        let s = page.jit_serial().load(Relaxed);
        if m.jit_heat().warming(s, heat, j.threshold.load(Relaxed)) {
            return None;
        }
        m.jit_heat().done(s);
    }

    Some(())
}
#[cfg(feature = "jit")]
fn compile(m: &mut Mem, Site { page, base, w }: Site, k: u32, st: &Bank) -> Option<u32> {
    let (slot, _, want) = page.jit(w);
    let j = &m.engine().jit;
    if !j.compile.load(Relaxed) {
        #[cfg(armuser_jit_trace)]
        traced_store(trace::STORE_SLOT, (page, w), slot, u32::MAX);
        #[cfg(not(armuser_jit_trace))]
        slot.store(u32::MAX, Relaxed);
        return None;
    }
    mark(want, index(k));
    warmed(m, page, w)?;
    let Some((i, bytes)) = compile_page(m, (page, base, w), None, st) else {
        #[cfg(armuser_jit_trace)]
        traced_store(trace::STORE_SLOT, (page, w), slot, u32::MAX);
        #[cfg(not(armuser_jit_trace))]
        slot.store(u32::MAX, Relaxed);
        return None;
    };
    #[cfg(armuser_jit_trace)]
    {
        traced_store(trace::BYTES, (page, w), page.jit_bytes(w), bytes);
        traced_store(trace::STORE_SLOT, (page, w), slot, i);
    }
    #[cfg(not(armuser_jit_trace))]
    {
        page.jit_bytes(w).store(bytes, Relaxed);
        slot.store(i, Relaxed);
    }
    Some(i)
}

#[inline(always)]
fn prepare<'a>(m: &mut Mem, Site { page, base, w }: Site, cache: &'a mut ContextCache) -> (&'a mut JitCtx, &'a mut u64) {
    // A page of the page map: compiled code may continue in it from here to the next check point (vmem.rs, JitCode).
    if base.wrapping_sub(m.layout().dlo) >= m.layout().dsize {
        m.jit_code_put(base >> 12, page.addr());
    }
    let refresh = cache.ctx.is_none() || cache.layout_gen != m.layout().gen() || cache.view_gen != m.view_gen();
    let ctx = cache.ctx.get_or_insert_with(JitCtx::default);
    if refresh {
        set_view(ctx, m);
        // The context belongs to one CPU and the filter lives with its engine.
        ctx.attn = m.attn_addr();
        ctx.code_map = m.engine().jit.filter.load(Relaxed);
        (ctx.near_rd, ctx.near_wr, ctx.nlive, ctx.code) = m.near_addrs();
        cache.layout_gen = m.layout().gen();
    }
    addresses(ctx, m, w);
    ctx.read_extent = 0;
    ctx.write_extent = 0;
    if stats::COUNT {
        ctx.fp_tests = 0;
        ctx.fp_fails = 0;
        ctx.fp_inline = 0;
        ctx.fp_fallback = 0;
        ctx.fp_mid = 0;
        ctx.fp_zero = 0;
    }
    ctx.mem = core::ptr::from_mut(m).expose_provenance();
    (ctx, &mut cache.view_gen)
}
#[inline(always)]
fn addresses(ctx: &mut JitCtx, m: &mut Mem, w: Worker) {
    ctx.trap = u32::from(m.cx.flags & ARMU_RUN_TRAP_SYSREG != 0);
    ctx.jit_off = jit_off(w);
    (ctx.extents, ctx.nextents) = m.jit_extents();
    ctx.mon_addr = (&raw mut m.cx.mon_addr).expose_provenance();
    ctx.mon_val = (&raw mut m.cx.mon_val).expose_provenance();
    ctx.mon_ok = (&raw mut m.cx.mon_ok).expose_provenance();
    #[cfg(not(armuser_shared_memory))]
    {
        let j = &m.engine().jit;
        let bound = if m.cx.hook.is_some() { 0 } else { j.spans.load(Relaxed) };
        ctx.spans = if bound == 0 { core::ptr::from_ref(&EMPTY_SPAN).expose_provenance() } else { bound };
        ctx.span_mask = if bound == 0 { 0 } else { j.span_mask.load(Relaxed) };
        // Like Remembered, page-owned spans expire on layout changes, checkpoints and runs with a hook.
        ctx.operand_gen = m.layout().gen().wrapping_add(j.operand_epoch.load(Relaxed));
        ctx.empty_operands = EMPTY_OPERANDS.as_ptr().expose_provenance();
    }
}
#[cfg(feature = "jit")]
fn redo(m: &mut Mem, st: &Bank, Site { page, base, w }: Site) {
    let e = m.engine();
    #[cfg(feature = "aarch32")]
    let offset = match st {
        Bank::A64(s) => s.pc,
        Bank::Arm(s) => u64::from(s.r[15]),
    }
    .wrapping_sub(base);
    #[cfg(not(feature = "aarch32"))]
    let offset = st.pc.wrapping_sub(base);
    if offset >= PAGE || !e.jit.compile.load(Relaxed) || !crate::memory::holds(e, page, base) {
        #[cfg(armuser_jit_trace)]
        trace::put(trace::MISS, &[page_id(page), 0]);
        return;
    }
    let (_, _, want) = page.jit(w);
    mark(want, index(low32(offset >> 2)));
    if w.of(&e.jit.loading).load(Relaxed) {
        return;
    }
    let rebuild = page.rebuild(w);
    let h = rebuild.fetch_add(1, Relaxed) + 1;
    let attempts = h >> 16;
    let (step, most) = if e.jit.record.load(Relaxed) { (RECORD_REDO, RECORD_REDO_MAX) } else { (REDO, REDO_MAX) };
    let threshold = if h & REFUSED_REDO != 0 { 0xffff } else { (step * (attempts + 1)).min(most) };
    let again = h & 0xffff >= threshold;
    #[cfg(armuser_jit_trace)]
    trace::put(trace::MISS, &[page_id(page), u32::from(again)]);
    if again {
        rebuild.store((attempts + 1).min(3) << 16, Relaxed);
        replace_page(m, st, Site { page, base, w });
    }
}
#[cfg(feature = "jit")]
fn replace_page(m: &mut Mem, st: &Bank, Site { page, base, w }: Site) {
    let e = m.engine();
    let slot = page.jit(w).0;
    let rebuild = page.rebuild(w);
    let old_bytes = page.jit_bytes(w).load(Relaxed);
    if let Some((n, bytes)) = compile_page(m, (page, base, w), Some(old_bytes), st) {
        #[cfg(armuser_jit_trace)]
        let t = trace::Hold::new();
        let old = slot.swap(n, Relaxed);
        #[cfg(armuser_jit_trace)]
        {
            t.put(trace::SWAP_SLOT, &[page_id(page), w.number(), n, old]);
            drop(t);
            traced_store(trace::BYTES, (page, w), page.jit_bytes(w), bytes);
        }
        #[cfg(not(armuser_jit_trace))]
        page.jit_bytes(w).store(bytes, Relaxed);
        if old_bytes != 0 && old != 0 && old != u32::MAX {
            release(e, old, 1);
            e.jit.unhold(e.lock().jit_parts().0.charges.retire(old_bytes));
        }
    } else {
        rebuild.fetch_or(REFUSED_REDO, Relaxed);
    }
}

// armu_jit_step: one instruction through the interpreter, the word k of the running code's page. 0 when it went on to pc + 4.
#[expect(clippy::too_many_arguments, reason = "The compiled step import")]
pub(crate) fn step(k: u32, st: &mut CpuState, m: &mut Mem, ctx: &mut JitCtx, pc: u64) -> u32 {
    let mut next = pc.wrapping_add(4);
    // The page is the one the code was made from, which the run holds as it holds the page it entered or continued in.
    let Some(i) = crate::engine::Page::<crate::decode::Insn>::at_addr(ctx.page).and_then(|p| p.load(index(k) & (PAGE_WORDS - 1)).insn()) else {
        return 1;
    };
    let gen = m.view_gen();
    let f = exec_one(i, st, m, (pc, &mut next));
    if m.view_gen() != gen {
        set_view(ctx, m);
    }
    u32::from(f != Flow::Next)
}
