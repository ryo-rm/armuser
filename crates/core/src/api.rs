// Unsafe place 3 of 3 (lib.rs): the C entry. Every function of include/armuser/cpu.h and mem.h (and the decoder entry of tests/include/core/decode.h)
// checks its pointers, turns them into the safe handles of engine.rs and vmem.rs, and calls the safe function that does the work. The call of the
// embedder's memory hook, the only call out of the core, is here too.
#[cfg(armuser_test_entries)]
use crate::decode::{decode, Insn, EMPTY};
use crate::engine::{cpu_free, cpu_new, engine_free, engine_new, Gate, Geo, RawCpu, RawEngine};
use crate::features::{self, Level, FEATURES, LEVELS};
use crate::memory::{self, Mode};
use crate::run::{cpu_run_entered, enter};
use crate::state::*;
use crate::sys::{sysreg_read, sysreg_write};
use crate::vmem::{Frames, Span, Vol};
use core::ffi::c_void;
use core::ptr::null_mut;

// What the panic handler of a freestanding link does: no unwinding and no message.
pub fn abort() -> ! {
    #[cfg(target_arch = "wasm32")]
    core::arch::wasm32::unreachable();
    #[cfg(not(target_arch = "wasm32"))]
    {
        extern "C" {
            fn abort() -> !;
        }
        unsafe { abort() }
    }
}
#[cfg(all(armuser_freestanding, not(test)))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    abort()
}

// The prebuilt core library refers to this symbol from its unwind tables even with panic = "abort"; a no_std static library must define it for a native link.
#[cfg(all(armuser_freestanding, not(test), not(target_family = "wasm")))]
#[no_mangle]
pub extern "C" fn rust_eh_personality() {}

// ---- the memory hook ----

/// The memory hook as the C API takes it (`armu_mem_hook_fn`): unsafe to call, because a C function may rely on what its `user` points to.
pub type RawMemHookFn = unsafe extern "C" fn(user: *mut c_void, c: *mut RawCpu, kind: u32, addr: u64, size: u32, value: u64);
/// A memory hook written in Rust (`armu_mem_hook_fn` without a precondition, so that safe code may set it): called with the `user` pointer of its
/// [`MemHook`], the running cpu, `ARMU_MEM_HOOK_READ` or `ARMU_MEM_HOOK_WRITE`, the guest address, the size in bytes and the first 8 bytes of the value.
pub type MemHookFn = extern "C" fn(user: *mut c_void, c: *mut RawCpu, kind: u32, addr: u64, size: u32, value: u64);

/// The memory hook of an engine: the function and its user pointer, set and read as one.
#[derive(Clone, Copy)]
pub struct MemHook {
    f: RawMemHookFn,
    user: *mut c_void,
}
impl MemHook {
    // f may be called with user from any thread that runs a cpu of the engine, as mem.h says, until the hook is replaced.
    pub(crate) unsafe fn from_c(f: RawMemHookFn, user: *mut c_void) -> MemHook {
        MemHook { f, user }
    }
    /// A hook that calls `f` with `user`, from every thread that runs a cpu of the engine with [`RunFlags::MEM_HOOK`](crate::RunFlags::MEM_HOOK).
    pub fn new(f: MemHookFn, user: *mut c_void) -> MemHook {
        MemHook { f, user }
    }
}

// The hook of one run.
#[derive(Clone, Copy)]
pub struct Hook {
    set: MemHook,
    cpu: *mut RawCpu,
}
impl Hook {
    pub(crate) fn bind(set: MemHook, gate: &Gate) -> Hook {
        Hook { set, cpu: gate.handle() }
    }
    // Before a page-path access executes (mem.h). The callback may read the cpu state and call armu_mem_read and armu_cpu_request_stop.
    // It reads the state through the handle: the run holds no reference to it meanwhile (engine.rs, Regs).
    pub(crate) fn call(&self, kind: u32, addr: u64, size: u32, value: u64) {
        unsafe { (self.set.f)(self.set.user, self.cpu, kind, addr, size, value) }
    }
}

// ---- cpu.h ----

/// `armu_version`: [`ARMU_VERSION`] of the linked library.
#[no_mangle]
pub extern "C" fn armu_version() -> u32 {
    ARMU_VERSION
}

// The text of an ARMU_ERR_* code, NUL-terminated for C.
fn error_text(err: i32) -> &'static str {
    match err {
        ARMU_OK => "ok\0",
        ARMU_ERR_ARG => "bad argument\0",
        ARMU_ERR_SIZE => "structure size not accepted\0",
        ARMU_ERR_NOMEM => "out of memory\0",
        ARMU_ERR_BUSY => "busy\0",
        ARMU_ERR_UNIMPL => "not implemented\0",
        ARMU_ERR_UNMAPPED => "address range not mapped\0",
        ARMU_ERR_NO_FRAME => "a page of the address range has no frame\0",
        ARMU_ERR_FORMAT => "malformed file or snapshot\0",
        ARMU_ERR_STATE => "not allowed in this state\0",
        ARMU_ERR_HOST => "a host function failed\0",
        _ => "unknown error\0",
    }
}
/// `armu_strerror`: the NUL-terminated English text of an `ARMU_ERR_*` code.
#[no_mangle]
pub extern "C" fn armu_strerror(err: i32) -> *const u8 {
    error_text(err).as_ptr()
}
/// `armu_strerror`: the English text of an `ARMU_ERR_*` code.
pub fn strerror(err: i32) -> &'static str {
    without_nul(error_text(err))
}
// A text the core keeps NUL-terminated for C, as a Rust string.
pub(crate) fn without_nul(s: &'static str) -> &'static str {
    s.strip_suffix('\0').unwrap_or(s)
}

// Where each member of the configuration ends: a size below the whole structure is one of these, or it ends inside a member (cpu.h, armu_config).
const CONFIG_MEMBER_ENDS: [usize; 5] = [
    core::mem::offset_of!(RawConfig, code_chunk_insns),
    core::mem::offset_of!(RawConfig, features),
    core::mem::offset_of!(RawConfig, feature_words),
    core::mem::offset_of!(RawConfig, reserved),
    core::mem::size_of::<RawConfig>(),
];

/// `armu_engine_new`: a new engine for the configuration.
#[no_mangle]
pub unsafe extern "C" fn armu_engine_new(cfg: *const RawConfig, out: *mut *mut RawEngine) -> i32 {
    if out.is_null() {
        return ARMU_ERR_ARG;
    }
    *out = null_mut();
    if cfg.is_null() {
        return ARMU_ERR_ARG;
    }
    // The size is the first word of the configuration in every version, and nothing behind it is read before it is looked at: a caller built
    // for another version may have a configuration of another size (cpu.h). A shorter one has its missing members as 0, a longer one is
    // accepted if the bytes past this library's own members are 0.
    let size = (cfg as *const u32).read_unaligned() as usize;
    let ours = core::mem::size_of::<RawConfig>();
    if size < core::mem::size_of::<u32>() || size > 65536 || (size < ours && !CONFIG_MEMBER_ENDS.contains(&size)) {
        return ARMU_ERR_SIZE;
    }
    let mut c = RawConfig { size: 0, code_chunk_insns: 0, features: core::ptr::null(), feature_words: 0, reserved: 0 };
    core::ptr::copy_nonoverlapping(cfg as *const u8, &mut c as *mut RawConfig as *mut u8, size.min(ours));
    for at in ours..size {
        if (cfg as *const u8).add(at).read() != 0 {
            return ARMU_ERR_SIZE;
        }
    }
    if c.reserved != 0 {
        return ARMU_ERR_ARG;
    }
    let Some(geo) = Geo::new(c.code_chunk_insns) else { return ARMU_ERR_ARG };
    let set = if c.features.is_null() {
        features::all()
    } else {
        // Word 0 holds every feature this version has (SET_WORDS): a bit in another word names a feature it does not report.
        let mut word0 = 0;
        for i in 0..c.feature_words as usize {
            let w = c.features.add(i).read_unaligned();
            if i == 0 {
                word0 = w;
            } else if w != 0 {
                return ARMU_ERR_UNIMPL;
            }
        }
        match features::select(word0) {
            Ok(set) => set,
            Err(true) => return ARMU_ERR_UNIMPL, // a feature the core does not report
            Err(false) => return ARMU_ERR_ARG,   // not a set an engine can have
        }
    };
    let e = engine_new(set, geo);
    if e.is_null() {
        return ARMU_ERR_NOMEM;
    }
    *out = e;
    ARMU_OK
}

/// `armu_engine_free`: frees an engine whose cpus are all freed.
#[no_mangle]
pub unsafe extern "C" fn armu_engine_free(e: *mut RawEngine) {
    engine_free(e)
}

/// `armu_cpu_new`: a new cpu of the engine.
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_new(e: *mut RawEngine, out: *mut *mut RawCpu) -> i32 {
    if out.is_null() {
        return ARMU_ERR_ARG;
    }
    *out = null_mut();
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    let c = cpu_new(&*e);
    *out = c;
    if c.is_null() {
        ARMU_ERR_NOMEM
    } else {
        ARMU_OK
    }
}

/// `armu_cpu_free`: frees a cpu that does not run.
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_free(c: *mut RawCpu) {
    cpu_free(c)
}

/// `armu_cpu_state_ptr`: the registers of the cpu; null for a null handle.
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_state_ptr(c: *mut RawCpu) -> *mut CpuState {
    if c.is_null() {
        return null_mut();
    }
    RawCpu::state_ptr(c)
}

/// `armu_cpu_request_stop`: ends the run of the cpu, or its next one, at a check point; from any thread.
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_request_stop(c: *mut RawCpu) {
    if c.is_null() {
        return;
    }
    RawCpu::shared(c).request_stop();
}

/// `armu_cpu_clear_exclusive`: forgets the address a load-exclusive marked.
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_clear_exclusive(c: *mut RawCpu) {
    // The monitor of a cpu that runs is the run's (its hook callback is inside the run too): the call does nothing (cpu.h). The running flag is held
    // for the write, so a run that another thread starts meanwhile waits for none of it: it finds the cpu busy. A call that forgets compiled code
    // holds the cpu too, without running it: this waits for it (engine.rs, Gate::enter_call).
    if c.is_null() {
        return;
    }
    let Some(_held) = RawCpu::gate(c).enter_call() else { return };
    RawCpu::clear_monitor(c);
}

/// `armu_sysreg_read`: the value an `mrs` of the system register reads.
#[no_mangle]
pub unsafe extern "C" fn armu_sysreg_read(c: *mut RawCpu, enc: u32, val: *mut u64) -> i32 {
    if c.is_null() || val.is_null() {
        return ARMU_ERR_ARG;
    }
    // Held for the read, as for armu_cpu_clear_exclusive.
    let Some(_held) = RawCpu::gate(c).enter_call() else { return ARMU_ERR_BUSY };
    match sysreg_read(RawCpu::state(c), enc, RawCpu::features(c)) {
        Some(v) => {
            val.write_unaligned(v);
            ARMU_OK
        }
        None => ARMU_ERR_ARG,
    }
}

/// `armu_sysreg_write`: what an `msr` to the system register does.
#[no_mangle]
pub unsafe extern "C" fn armu_sysreg_write(c: *mut RawCpu, enc: u32, val: u64) -> i32 {
    if c.is_null() {
        return ARMU_ERR_ARG;
    }
    let Some(_held) = RawCpu::gate(c).enter_call() else { return ARMU_ERR_BUSY };
    if sysreg_write(RawCpu::state(c), enc, val, RawCpu::features(c)) {
        ARMU_OK
    } else {
        ARMU_ERR_ARG
    }
}

/// `armu_event_text`: copies the name of the last fault and returns its full length.
#[no_mangle]
pub unsafe extern "C" fn armu_event_text(c: *const RawCpu, buf: *mut u8, n: usize) -> usize {
    // A null handle has no fault: the empty text. The text of a cpu that runs is the run's to write: the empty text too (cpu.h). The running flag is
    // held for the copy, as for armu_cpu_clear_exclusive; the gate only reaches the shared part, so the const handle is not written through.
    let held = if c.is_null() { None } else { RawCpu::gate(c as *mut RawCpu).enter_call() };
    let text = if held.is_some() { RawCpu::text(c) } else { [0u8; 128] };
    drop(held);
    let len = text.iter().position(|&b| b == 0).unwrap_or(text.len());
    if !buf.is_null() && n != 0 {
        let k = len.min(n - 1);
        core::ptr::copy_nonoverlapping(text.as_ptr(), buf, k);
        *buf.add(k) = 0;
    }
    len
}

/// `armu_engine_set_hostcall_region`: the address range whose fetch is `ARMU_EV_HOSTCALL`.
#[no_mangle]
pub unsafe extern "C" fn armu_engine_set_hostcall_region(e: *mut RawEngine, lo: u64, size: u64) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    memory::set_hostcall_region(&*e, lo, size)
}

/// `armu_engine_set_breakpoints`: the addresses a run stops at before it executes them.
#[no_mangle]
pub unsafe extern "C" fn armu_engine_set_breakpoints(e: *mut RawEngine, addrs: *const u64, n: usize) -> i32 {
    if e.is_null() || (addrs.is_null() && n != 0) {
        return ARMU_ERR_ARG;
    }
    memory::set_breakpoints(&*e, if n == 0 { &[] } else { core::slice::from_raw_parts(addrs, n) })
}

/// `armu_cpu_run`: runs the cpu until an event.
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_run(c: *mut RawCpu, budget: u64, flags: u32, ev: *mut RawEvent) -> i32 {
    if c.is_null() || ev.is_null() {
        return ARMU_ERR_ARG;
    }
    let gate = RawCpu::gate(c);
    let running = match enter(&gate, flags) {
        Ok(r) => r,
        Err(code) => return code,
    };
    let (mut st, cx, _) = RawCpu::parts(c);
    match cpu_run_entered(&mut st, cx, gate, running, budget, flags) {
        Ok(event) => {
            ev.write_unaligned(event);
            ARMU_OK
        }
        Err(code) => code,
    }
}

// ---- mem.h ----

/// `armu_mem_map_direct`: the direct region, on memory of the caller.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_map_direct(e: *mut RawEngine, lo: u64, size: u64, host: *mut c_void, prot: u32) -> i32 {
    if e.is_null() || host.is_null() || size > usize::MAX as u64 {
        return ARMU_ERR_ARG;
    }
    memory::direct(&*e, lo, size, Span::from_raw(host as *mut u8, size), prot, None)
}

/// `armu_mem_map_frames`: the frame region, on a table and on frames of the caller.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_map_frames(e: *mut RawEngine, lo: u64, size: u64, frames: *const *mut c_void, prot: u32) -> i32 {
    // The table is one pointer per page and an object of the caller's: a size whose table would not fit the address space names none.
    let Some(n) = usize::try_from(size / PAGE).ok().filter(|n| n.checked_mul(core::mem::size_of::<*mut u8>()).is_some()) else { return ARMU_ERR_ARG };
    if e.is_null() || frames.is_null() {
        return ARMU_ERR_ARG;
    }
    memory::frames(&*e, lo, size, Frames::from_raw(frames as *const *mut u8, n), prot)
}

/// `armu_mem_region_set_exec`: the executable ranges of a direct region or a frame region mapped without `ARMU_PROT_X`.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_region_set_exec(e: *mut RawEngine, addr: u64, size: u64, exec: u32) -> i32 {
    if e.is_null() || exec > 1 {
        return ARMU_ERR_ARG;
    }
    memory::region_set_exec(&*e, addr, size, exec != 0)
}

/// `armu_mem_map`: pages of the page map, on memory of the caller or of the engine.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_map(e: *mut RawEngine, addr: u64, size: u64, prot: u32, host: *mut c_void) -> i32 {
    if e.is_null() || (!host.is_null() && size > usize::MAX as u64) {
        return ARMU_ERR_ARG;
    }
    memory::edit(&*e, Mode::Map, addr, size, prot, if host.is_null() { None } else { Some(Span::from_raw(host as *mut u8, size)) })
}
/// `armu_mem_unmap`: takes pages out of the page map.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_unmap(e: *mut RawEngine, addr: u64, size: u64) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    memory::edit(&*e, Mode::Unmap, addr, size, 0, None)
}
/// `armu_mem_protect`: changes the permissions of pages of the page map.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_protect(e: *mut RawEngine, addr: u64, size: u64, prot: u32) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    memory::edit(&*e, Mode::Prot, addr, size, prot, None)
}

/// `armu_mem_set_hook`: sets or clears the memory hook of the engine.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_set_hook(e: *mut RawEngine, f: Option<RawMemHookFn>, user: *mut c_void) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    memory::set_hook(&*e, f.map(|f| MemHook::from_c(f, user)))
}

/// `armu_mem_read`: copies guest memory out, whatever its protection.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_read(e: *mut RawEngine, addr: u64, buf: *mut c_void, n: usize) -> i32 {
    if e.is_null() || (buf.is_null() && n != 0) {
        return ARMU_ERR_ARG;
    }
    memory::read(&*e, addr, Vol::from_raw(buf as *mut u8, n))
}

// buf is only read.
/// `armu_mem_write`: copies into guest memory, whatever its protection, and invalidates the code it overlaps.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_write(e: *mut RawEngine, addr: u64, buf: *const c_void, n: usize) -> i32 {
    if e.is_null() || (buf.is_null() && n != 0) {
        return ARMU_ERR_ARG;
    }
    memory::write(&*e, addr, Vol::from_raw(buf as *mut u8, n))
}

/// `armu_mem_host_ptr`: the host address of guest memory that lies in one range of host memory.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_host_ptr(e: *mut RawEngine, addr: u64, size: u64, host: *mut *mut c_void) -> i32 {
    if host.is_null() {
        return ARMU_ERR_ARG;
    }
    *host = null_mut();
    if e.is_null() || size == 0 {
        return ARMU_ERR_ARG;
    }
    match memory::host_ptr(&*e, addr, size) {
        Ok(p) => {
            *host = p as *mut c_void;
            ARMU_OK
        }
        Err(code) => code,
    }
}

/// `armu_code_invalidate`: drops the decoded code of an address range.
#[no_mangle]
pub unsafe extern "C" fn armu_code_invalidate(e: *mut RawEngine, addr: u64, size: u64) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    memory::code_invalidate(&*e, addr, size);
    ARMU_OK
}

/// `armu_code_cache_bytes`: the host memory the decoded code of the engine holds.
#[no_mangle]
pub unsafe extern "C" fn armu_code_cache_bytes(e: *const RawEngine) -> u64 {
    if e.is_null() {
        return 0;
    }
    (*e).code_cache_bytes()
}

// ---- the features (cpu.h) ----

/// `armu_feature_count`: the number of architecture features the core lists.
#[no_mangle]
pub extern "C" fn armu_feature_count() -> u32 {
    FEATURES.len() as u32
}
/// `armu_feature_name`: the NUL-terminated Arm name of feature `k`, or null.
#[no_mangle]
pub extern "C" fn armu_feature_name(k: u32) -> *const u8 {
    FEATURES.get(k as usize).map_or(core::ptr::null(), |f| f.name.as_ptr())
}
/// `armu_feature_bit`: the bit of feature `k` in a feature set, or `u32::MAX`.
#[no_mangle]
pub extern "C" fn armu_feature_bit(k: u32) -> u32 {
    FEATURES.get(k as usize).map_or(u32::MAX, |f| f.bit)
}
// The words of a feature set in this version: the one that holds every feature bit of features.rs.
pub(crate) const SET_WORDS: usize = 1;
/// `armu_feature_words`: the words of a feature set.
#[no_mangle]
pub extern "C" fn armu_feature_words() -> usize {
    SET_WORDS
}
// Fills the `words` words at out with the words of a set, the first for the u64 this version keeps and the rest 0, and writes nothing if
// the set has a bit in a word the caller did not give. The set is passed as its SET_WORDS words.
unsafe fn put_words(out: *mut u64, words: usize, set: [u64; SET_WORDS]) -> i32 {
    if out.is_null() {
        return ARMU_ERR_ARG;
    }
    if words < SET_WORDS && set[words..].iter().any(|&w| w != 0) {
        return ARMU_ERR_SIZE;
    }
    for i in 0..words {
        out.add(i).write_unaligned(set.get(i).copied().unwrap_or(0));
    }
    ARMU_OK
}
/// `armu_feature_mask`: the set of feature `k` alone.
#[no_mangle]
pub unsafe extern "C" fn armu_feature_mask(k: u32, set: *mut u64, words: usize) -> i32 {
    let Some(f) = FEATURES.get(k as usize) else { return ARMU_ERR_ARG };
    put_words(set, words, [1 << f.bit])
}
/// `armu_feature_requires`: the features that feature `k` cannot be reported without, as a set.
#[no_mangle]
pub unsafe extern "C" fn armu_feature_requires(k: u32, set: *mut u64, words: usize) -> i32 {
    if FEATURES.get(k as usize).is_none() {
        return ARMU_ERR_ARG;
    }
    put_words(set, words, [features::requires(k as usize)])
}
/// `armu_features_default`: the set of every feature the core reports.
#[no_mangle]
pub unsafe extern "C" fn armu_features_default(set: *mut u64, words: usize) -> i32 {
    put_words(set, words, [features::all()])
}
/// `armu_features_base`: the set of the features no engine is without.
#[no_mangle]
pub unsafe extern "C" fn armu_features_base(set: *mut u64, words: usize) -> i32 {
    put_words(set, words, [features::floor()])
}
// The level that a NUL-terminated name C string names. Reads no byte after the first one that differs.
unsafe fn level_named(name: *const u8) -> Option<&'static Level> {
    if name.is_null() {
        return None;
    }
    LEVELS.iter().find(|l| {
        let want = l.name.as_bytes();
        (0..want.len()).all(|i| *name.add(i) == want[i])
    })
}
/// `armu_level_count`: the number of architecture levels an embedder can name.
#[no_mangle]
pub extern "C" fn armu_level_count() -> u32 {
    LEVELS.len() as u32
}
/// `armu_level_name`: the NUL-terminated name of level `k` (`"v8.2"`), or null.
#[no_mangle]
pub extern "C" fn armu_level_name(k: u32) -> *const u8 {
    LEVELS.get(k as usize).map_or(core::ptr::null(), |l| l.name.as_ptr())
}
/// `armu_level_features`: the feature set of a level, and how many of its mandatory features the core lacks.
#[no_mangle]
pub unsafe extern "C" fn armu_level_features(name: *const u8, set: *mut u64, words: usize, missing: *mut u32) -> i32 {
    let Some(l) = level_named(name) else { return ARMU_ERR_ARG };
    let r = put_words(set, words, [features::level_set(l)]);
    if r != ARMU_OK {
        return r;
    }
    if !missing.is_null() {
        let mut n = 0u32;
        while features::level_missing(l, n as usize).is_some() {
            n += 1;
        }
        missing.write_unaligned(n);
    }
    ARMU_OK
}
/// `armu_level_missing`: the name of the `i`-th mandatory feature of a level that the core lacks, or null.
#[no_mangle]
pub unsafe extern "C" fn armu_level_missing(name: *const u8, i: u32) -> *const u8 {
    let Some(l) = level_named(name) else { return core::ptr::null() };
    features::level_missing(l, i as usize).map_or(core::ptr::null(), |s| s.as_ptr())
}
/// `armu_engine_features`: the feature set of the engine.
#[no_mangle]
pub unsafe extern "C" fn armu_engine_features(e: *const RawEngine, set: *mut u64, words: usize) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    put_words(set, words, [(*e).features()])
}
// HWCAP_CPUID of the Linux arm64 uapi: an mrs of the ID registers answers at EL0 (sys.rs), in every engine.
const HWCAP_CPUID: u64 = 1 << 11;
/// `armu_engine_hwcaps`: the `AT_HWCAP` and `AT_HWCAP2` bits of Linux arm64 for the engine's features, as words.
#[no_mangle]
pub unsafe extern "C" fn armu_engine_hwcaps(e: *const RawEngine, words: *mut u64, n: usize) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    let (h, h2) = features::hwcaps((*e).features());
    let caps = [h | HWCAP_CPUID, h2];
    if words.is_null() {
        return ARMU_ERR_ARG;
    }
    if n < caps.len() && caps[n..].iter().any(|&w| w != 0) {
        return ARMU_ERR_SIZE;
    }
    for i in 0..n {
        words.add(i).write_unaligned(caps.get(i).copied().unwrap_or(0));
    }
    ARMU_OK
}

// ---- tests/include/core/decode.h ----
// Built only with cfg(armuser_test_entries), which the test build of cmake/tests.cmake sets: the released libraries do not export these two (the entries of wasm-relaxed-simd below add two more).

// The decoder for a C caller that judges it directly (the differential test's corpus filter and reject gate). out receives the 32-byte Insn.
// Returns null on success, else the NUL-terminated name of the unsupported form.
#[cfg(armuser_test_entries)]
#[no_mangle]
pub unsafe extern "C" fn armu_core_decode(out: *mut Insn, w: u32, pc: u64) -> *const u8 {
    match decode(w, pc) {
        Ok(i) => {
            if !out.is_null() {
                out.write(i);
            }
            core::ptr::null()
        }
        Err(why) => {
            if !out.is_null() {
                out.write(EMPTY);
            }
            why.as_ptr()
        }
    }
}

// A word that needs feature k of armu_feature_name and no feature the core lacks, for a test that takes the feature out: its fixed bits, every other bit zero.
// 0 for a feature that no word needs (the base).
#[cfg(armuser_test_entries)]
#[no_mangle]
pub extern "C" fn armu_core_feature_word(k: u32) -> u32 {
    features::sample_word(k as usize).unwrap_or(0)
}

// For packages/core/test/jit/relaxed.test.ts, with cfg(armuser_test_entries) as well (cmake/compiled_modules.cmake): the checks of wasm-relaxed-simd (jit/relaxed.rs)
// that run from now on compare the results of the engine with the expected ones xored with skew, so that they fail when skew is not 0.
#[cfg(all(armuser_test_entries, feature = "aot", feature = "wasm-relaxed-simd"))]
#[no_mangle]
pub extern "C" fn armu_test_jit_relaxed_skew(skew: u32) {
    crate::jit::relaxed_skew(skew);
}

// Whether the engine has modules installed (armu_aot_install), which armu_jit_after_restore drops where the check of wasm-relaxed-simd fails.
#[cfg(all(armuser_test_entries, feature = "aot", feature = "wasm-relaxed-simd"))]
#[no_mangle]
pub unsafe extern "C" fn armu_test_jit_installed(e: *mut RawEngine) -> u32 {
    crate::jit::has_installed(&*e) as u32
}

// For tests/unit/test_threads.cpp: n of the numbers of workers (jit.h, armu_jit_worker) are taken, as in the memory of an instance whose workers
// took them.
#[cfg(all(armuser_test_entries, feature = "aot", armuser_shared_memory))]
#[no_mangle]
pub extern "C" fn armu_test_jit_take_numbers(n: u32) {
    crate::engine::numbers_take(n);
}

// For tests/unit/test_threads.cpp: frees the engine, whose cpus are all freed, and makes a new one of the same feature set and form of pages at
// its address, which keeps the handle. ARMU_ERR_NOMEM, with the engine as it was, when there is no memory for the new one.
#[cfg(all(armuser_test_entries, feature = "aot", armuser_shared_memory))]
#[no_mangle]
pub unsafe extern "C" fn armu_test_engine_renew(e: *mut RawEngine) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    if crate::engine::engine_renew(e) {
        ARMU_OK
    } else {
        ARMU_ERR_NOMEM
    }
}

// For tests/unit/test_threads.cpp: armu_aot_build.layout of a build of this core with the given ARMUSER_JIT_WORKERS.
#[cfg(all(armuser_test_entries, feature = "aot", armuser_shared_memory))]
#[no_mangle]
pub extern "C" fn armu_test_aot_layout(workers: u32) -> u64 {
    crate::jit::layout_of(workers)
}

// For tests/unit/test_threads.cpp: from now on, a call that forgets compiled code (jit/control.rs, quiet) waits spins turns after it found no cpu
// of the engine running, and an entry into a page that holds compiled code of the worker waits as long after it read the slot, so that a run
// that starts meanwhile meets the forgetting between the read and the call; a page being compiled waits as long after its test against
// max_code_bytes (jit/container.rs, compile_page), so that a page another worker compiles meanwhile meets the bytes it counted.
#[cfg(all(armuser_test_entries, feature = "aot", armuser_shared_memory))]
#[no_mangle]
pub extern "C" fn armu_test_jit_pause(spins: u32) {
    crate::jit::PAUSE.store(spins, core::sync::atomic::Ordering::Relaxed);
}

// For the traced build of tests/unit/test_threads.cpp (cfg(armuser_jit_trace), engine/trace.rs): the first word of the record of events, and in
// out[0] the events it holds, in out[1] those dropped past its end.
#[cfg(armuser_jit_trace)]
#[no_mangle]
pub unsafe extern "C" fn armu_test_jit_trace(out: *mut u32) -> *const u32 {
    let (p, n, dropped) = crate::engine::trace::dump();
    if !out.is_null() {
        out.write(n);
        out.add(1).write(dropped);
    }
    p
}

// ---- compiled code (include/armuser/jit.h) ----

#[cfg(feature = "aot")]
use crate::jit::{AotEntry, AotHeader, JitCtx};

// The host functions of jit.h, which the program defines. The engine is the handle the program has (armu_engine *).
#[cfg(feature = "aot")]
#[link(wasm_import_module = "env")]
extern "C" {
    fn armu_jit_load(e: *mut c_void, slot: u32, count: u32, code: *const u8, size: usize, module: u32) -> i32;
    fn armu_jit_release(e: *mut c_void, slot: u32, count: u32);
    fn armu_aot_compare(e: *mut c_void, module: u32, function: u32, words: *const u32) -> i32;
}
// With shared memory: the number of the calling worker (jit.h, armu_jit_worker).
#[cfg(all(feature = "aot", armuser_shared_memory))]
#[link(wasm_import_module = "env")]
extern "C" {
    fn armu_jit_worker(first: u32, count: u32, numbers: *mut u32, workers: u32, take: u32) -> u32;
}
#[cfg(feature = "jit")]
#[link(wasm_import_module = "env")]
extern "C" {
    fn armu_jit_recorded(e: *mut c_void, key0: u64, key1: u64, base: u64, code: *const u8, size: usize, words: *const u32);
}

// The host fills count slots from slot with the module of code (a page's), or with the instance of the installed module `module` when code is
// empty: whether it did.
#[cfg(feature = "aot")]
pub(crate) fn jit_load(e: &RawEngine, slot: u32, count: u32, code: &[u8], module: u32) -> bool {
    let p = if code.is_empty() { core::ptr::null() } else { code.as_ptr() };
    #[cfg(not(armuser_jit_trace))]
    unsafe {
        armu_jit_load(e as *const RawEngine as *mut c_void, slot, count, p, code.len(), module) == ARMU_OK
    }
    #[cfg(armuser_jit_trace)]
    {
        let ok = unsafe { armu_jit_load(e as *const RawEngine as *mut c_void, slot, count, p, code.len(), module) == ARMU_OK };
        crate::engine::trace::put(crate::engine::trace::LOAD, &[slot, count, ok as u32]);
        ok
    }
}
#[cfg(feature = "aot")]
pub(crate) fn jit_release(e: &RawEngine, slot: u32, count: u32) {
    unsafe { armu_jit_release(e as *const RawEngine as *mut c_void, slot, count) }
}
// The number the host gives the calling worker, which reserved the slots [first, first + count) in its table; numbers are the words the host
// claims numbers in, two for each of the workers, and take says whether a worker without one claims one. u32::MAX for none.
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) fn jit_worker(first: u32, count: u32, numbers: &[core::sync::atomic::AtomicU32], take: bool) -> u32 {
    unsafe { armu_jit_worker(first, count, numbers.as_ptr().cast::<u32>().cast_mut(), (numbers.len() / 2) as u32, take as u32) }
}
// ARMU_OK when the words of a page are those the host recorded for the function `function` of the installed module `module` (jit.h,
// armu_aot_compare).
#[cfg(feature = "aot")]
pub(crate) fn aot_compare(e: &RawEngine, module: u32, function: u32, words: &[u32; PAGE_WORDS]) -> i32 {
    #[cfg(not(armuser_jit_trace))]
    unsafe {
        armu_aot_compare(e as *const RawEngine as *mut c_void, module, function, words.as_ptr())
    }
    #[cfg(armuser_jit_trace)]
    {
        let r = unsafe { armu_aot_compare(e as *const RawEngine as *mut c_void, module, function, words.as_ptr()) };
        crate::engine::trace::put(crate::engine::trace::CMP, &[r as u32]);
        r
    }
}
#[cfg(feature = "jit")]
pub(crate) fn jit_recorded(e: &RawEngine, key0: u64, key1: u64, base: u64, code: &[u8], words: &[u32; PAGE_WORDS]) {
    unsafe { armu_jit_recorded(e as *const RawEngine as *mut c_void, key0, key1, base, code.as_ptr(), code.len(), words.as_ptr()) }
}

// The compiled function in the slot idx, entered at the word k of its page.
#[cfg(feature = "aot")]
pub(crate) fn jit_call(idx: u32, st: &mut CpuState, ctx: &mut JitCtx, k: u32) -> u32 {
    #[cfg(armuser_jit_trace)]
    crate::engine::trace::put(crate::engine::trace::CALL, &[idx]);
    let f = unsafe { core::mem::transmute::<usize, extern "C" fn(*mut CpuState, *mut JitCtx, u32) -> u32>(idx as usize) };
    f(st as *mut CpuState, ctx as *mut JitCtx, k)
}

/// `armu_jit_step`: compiled code calls this for one instruction it does not handle, the word k of its page at the address pc.
/// # Safety
/// Only compiled code calls it, with the state and the context of the run that entered it.
#[cfg(feature = "aot")]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_step(st: *mut CpuState, ctx: *mut JitCtx, k: u32, pc: u64) -> u32 {
    let ctx = &mut *ctx;
    let m = &mut *(ctx.mem as *mut crate::vmem::Mem<'static>);
    crate::jit::step(k, &mut *st, m, ctx, pc)
}

/// The settings of compiled code for an engine (`armu_jit_config`): a structure the caller fills, which grows at its end (cpu.h, armu_config).
#[cfg(feature = "jit")]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RawJitConfig {
    pub size: u32,
    pub threshold: u32,
    pub max_code_bytes: u64,
}
#[cfg(feature = "jit")]
/// The sizes a shorter `RawJitConfig` may have: the end of a member.
pub const JIT_CONFIG_MEMBER_ENDS: [usize; 3] = [4, 8, core::mem::size_of::<RawJitConfig>()];

/// `armu_jit_enable`: the engine compiles its hot pages from now on, with the settings of cfg.
#[cfg(feature = "jit")]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_enable(e: *mut RawEngine, cfg: *const RawJitConfig) -> i32 {
    if e.is_null() || cfg.is_null() {
        return ARMU_ERR_ARG;
    }
    // As armu_engine_new reads armu_config: the size first, the members a shorter structure lacks as 0, a longer one only with zeros past ours.
    let size = (cfg as *const u32).read_unaligned() as usize;
    let ours = core::mem::size_of::<RawJitConfig>();
    if size < core::mem::size_of::<u32>() || size > 65536 || (size < ours && !JIT_CONFIG_MEMBER_ENDS.contains(&size)) {
        return ARMU_ERR_SIZE;
    }
    let mut c = RawJitConfig::default();
    core::ptr::copy_nonoverlapping(cfg as *const u8, &mut c as *mut RawJitConfig as *mut u8, size.min(ours));
    for at in ours..size {
        if (cfg as *const u8).add(at).read() != 0 {
            return ARMU_ERR_SIZE;
        }
    }
    crate::jit::enable(&*e, c.threshold, c.max_code_bytes)
}

/// `armu_jit_disable`: the engine compiles no more pages and forgets the pages it compiled.
#[cfg(feature = "jit")]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_disable(e: *mut RawEngine) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    crate::jit::disable(&*e)
}

/// `armu_jit_record`: on = 1 hands the host each page the engine compiles, with its key (armu_jit_recorded); 0 stops.
#[cfg(feature = "jit")]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_record(e: *mut RawEngine, on: u32) -> i32 {
    if e.is_null() || on > 1 {
        return ARMU_ERR_ARG;
    }
    crate::jit::record(&*e, on != 0);
    ARMU_OK
}

/// `armu_aot_install`: the index of the modules made ahead of time that the engine runs, n entries, copied.
#[cfg(feature = "aot")]
#[no_mangle]
pub unsafe extern "C" fn armu_aot_install(e: *mut RawEngine, entries: *const AotEntry, n: u32) -> i32 {
    if e.is_null() || (entries.is_null() && n != 0) {
        return ARMU_ERR_ARG;
    }
    crate::jit::install(&*e, (0..n as usize).map(|k| entries.add(k).read_unaligned()))
}

/// `armu_aot_header`: what the key of a page of the engine holds besides its words and the frame region, into out.
#[cfg(feature = "aot")]
#[no_mangle]
pub unsafe extern "C" fn armu_aot_header(e: *const RawEngine, out: *mut AotHeader) -> i32 {
    if e.is_null() || out.is_null() {
        return ARMU_ERR_ARG;
    }
    out.write_unaligned(crate::jit::header((*e).features_off()));
    ARMU_OK
}

/// `armu_jit_engine_serial`: with shared memory, the number of the engine that no other engine of the instance has had.
#[cfg(all(feature = "aot", armuser_shared_memory))]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_engine_serial(e: *const RawEngine) -> u64 {
    if e.is_null() {
        return 0;
    }
    (*e).jit.serial
}

/// `armu_jit_worker_end`: with shared memory, the calling worker gives its number back before it ends.
#[cfg(all(feature = "aot", armuser_shared_memory))]
#[no_mangle]
pub extern "C" fn armu_jit_worker_end() {
    crate::jit::worker_end();
}

/// `armu_aot_clear`: the engine runs no installed module any more.
#[cfg(feature = "aot")]
#[no_mangle]
pub unsafe extern "C" fn armu_aot_clear(e: *mut RawEngine) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    crate::jit::clear(&*e)
}

/// `armu_jit_after_restore`: the engine was written back into a new instance of the module; it forgets every slot of the one that wrote it,
/// and the instance its range.
#[cfg(feature = "aot")]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_after_restore(e: *mut RawEngine) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    crate::jit::after_restore(&*e)
}

/// `armu_jit_slots`: the range of the function table the host reserved for the slots of compiled code, for every engine of the instance.
#[cfg(feature = "aot")]
#[no_mangle]
pub extern "C" fn armu_jit_slots(first: u32, count: u32) -> i32 {
    crate::jit::slots(first, count)
}

/// `armu_jit_forget_slots`: the instance forgets the range of slots it holds, which after a restore is the writer's.
#[cfg(feature = "aot")]
#[no_mangle]
pub extern "C" fn armu_jit_forget_slots() {
    crate::jit::forget_slots();
}

/// The counters of an engine's compiled code (`armu_jit_stats`): a structure the library fills, which begins with its size.
#[cfg(feature = "aot")]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RawJitStats {
    pub size: u32,
    pub reserved0: u32,
    pub pages_compiled: u64,
    pub pages_refused: u64,
    pub pages_over_budget: u64,
    pub pages_released: u64,
    pub live_pages: u64,
    pub code_bytes: u64,
    pub entries: u64,
    pub insns: u64,
    pub links: u64,
    pub misses: u64,
    pub aot_lookups: u64,
    pub aot_matches: u64,
    pub aot_loads: u64,
    pub aot_mismatches: u64,
    pub pages_no_slot: u64,
    pub reserved: [u64; 6],
}

/// `armu_jit_stats`: the counters of the engine into out, whose size member the caller set.
#[cfg(feature = "aot")]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_stats(e: *const RawEngine, out: *mut RawJitStats) -> i32 {
    if e.is_null() || out.is_null() {
        return ARMU_ERR_ARG;
    }
    let size = (out as *const u32).read_unaligned() as usize;
    let ours = core::mem::size_of::<RawJitStats>();
    if !(8..=65536).contains(&size) || !size.is_multiple_of(8) {
        return ARMU_ERR_SIZE;
    }
    let s = crate::jit::stats(&*e);
    let r = RawJitStats {
        size: size as u32,
        reserved0: 0,
        pages_compiled: s.pages_compiled,
        pages_refused: s.pages_refused,
        pages_over_budget: s.pages_over_budget,
        pages_released: s.pages_released,
        live_pages: s.live_pages,
        code_bytes: s.code_bytes,
        entries: s.entries,
        insns: s.insns,
        links: s.links,
        misses: s.misses,
        aot_lookups: s.aot_lookups,
        aot_matches: s.aot_matches,
        aot_loads: s.aot_loads,
        aot_mismatches: s.aot_mismatches,
        pages_no_slot: s.pages_no_slot,
        reserved: [0; 6],
    };
    core::ptr::copy_nonoverlapping(&r as *const RawJitStats as *const u8, out as *mut u8, size.min(ours));
    core::ptr::write_bytes((out as *mut u8).add(size.min(ours)), 0, size - size.min(ours));
    ARMU_OK
}
