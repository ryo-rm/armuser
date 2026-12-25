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

/// Create an AArch32 engine with the default feature set.
#[cfg(feature = "aarch32")]
#[no_mangle]
pub unsafe extern "C" fn armu_engine_new_aarch32(out: *mut *mut RawEngine) -> i32 {
    if out.is_null() {
        return ARMU_ERR_ARG;
    }
    *out = null_mut();
    match crate::a32::Engine::new_a32() {
        Ok(e) => {
            *out = e.as_raw();
            core::mem::forget(e);
            ARMU_OK
        }
        Err(err) => err.code(),
    }
}

#[cfg(feature = "aarch32")]
#[repr(C)]
pub struct ArmState {
    r: [u32; 16],
    d: [u64; 32],
    cpsr: u32,
    fpscr: u32,
    tpidruro: u32,
    reserved: u32,
}

/// Copy the stopped CPU's registers in either direction, validating writes before committing.
#[cfg(feature = "aarch32")]
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_aarch32_state(c: *mut RawCpu, regs: *mut ArmState, write: u32) -> i32 {
    if c.is_null() || regs.is_null() || write > 1 {
        return ARMU_ERR_ARG;
    }
    let Some(_held) = RawCpu::gate(c).enter_call() else { return ARMU_ERR_BUSY };
    let Some(mut s) = crate::a32::Engine::arm_regs(c) else { return ARMU_ERR_ARG };
    if write == 0 {
        regs.write_unaligned(ArmState { r: s.r, d: s.d, cpsr: s.cpsr(), fpscr: s.fpscr(), tpidruro: s.tpidruro, reserved: 0 });
        return ARMU_OK;
    }
    let v = regs.read_unaligned();
    if v.reserved != 0 || s.restore(v.r, v.cpsr).is_err() || s.restore_vfp(v.d, v.fpscr).is_err() {
        return ARMU_ERR_ARG;
    }
    s.tpidruro = v.tpidruro;
    if let Err(code) = crate::a32::Engine::restore_arm(c, s) {
        return code;
    }
    RawCpu::clear_monitor(c);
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
    #[cfg(feature = "aarch32")]
    if RawCpu::state_ptr(c).is_null() {
        return ARMU_ERR_ARG;
    }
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
    #[cfg(feature = "aarch32")]
    if RawCpu::state_ptr(c).is_null() {
        return ARMU_ERR_ARG;
    }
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

/// `armu_cpu_call_chain`: the program counter of a cpu that does not run and the return addresses of its frame records.
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_call_chain(c: *mut RawCpu, out: *mut u64, cap: usize, n: *mut usize) -> i32 {
    if c.is_null() || n.is_null() || (out.is_null() && cap != 0) {
        return ARMU_ERR_ARG;
    }
    *n = 0;
    let gate = RawCpu::gate(c);
    let Some(held) = gate.enter_call() else { return ARMU_ERR_BUSY };
    #[cfg(feature = "aarch32")]
    if RawCpu::state_ptr(c).is_null() {
        return ARMU_ERR_ARG;
    }
    let (pc, fp) = {
        let st = RawCpu::state(c);
        (st.pc, st.x[29])
    };
    let eng = gate.engine();
    let out = if cap == 0 { &mut [][..] } else { core::slice::from_raw_parts_mut(out, cap) };
    *n = crate::chain::call_chain(pc, fp, out, |addr| {
        let mut record = [0u8; 16];
        (memory::read(eng, addr, Vol::of_slice(&mut record)) == ARMU_OK).then_some(record)
    });
    drop(held);
    ARMU_OK
}

/// `armu_engine_set_hostcall_region`: the address range whose fetch is `ARMU_EV_HOSTCALL`.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
#[no_mangle]
pub unsafe extern "C" fn armu_engine_set_hostcall_region(e: *mut RawEngine, lo: u64, size: u64) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    memory::set_hostcall_region(&*e, lo, size)
}

/// `armu_engine_set_breakpoints`: the addresses a run stops at before it executes them.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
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
    match cpu_run_entered(&mut st, cx, gate, running, budget, flags, |event| ev.write_unaligned(event)) {
        Ok(()) => ARMU_OK,
        Err(code) => code,
    }
}

// ---- mem.h ----

/// `armu_mem_map_direct`: the direct region, on memory of the caller.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_map_direct(e: *mut RawEngine, lo: u64, size: u64, host: *mut c_void, prot: u32) -> i32 {
    if e.is_null() || host.is_null() || size > usize::MAX as u64 {
        return ARMU_ERR_ARG;
    }
    memory::direct(&*e, lo, size, Span::from_raw(host as *mut u8, size), prot, None)
}

/// `armu_mem_map_frames`: the frame region, on a table and on frames of the caller.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_map_frames(e: *mut RawEngine, lo: u64, size: u64, frames: *const *mut c_void, prot: u32) -> i32 {
    // The table is one pointer per page and an object of the caller's: a size whose table would not fit the address space names none.
    let Some(n) = usize::try_from(size / PAGE).ok().filter(|n| n.checked_mul(core::mem::size_of::<*mut u8>()).is_some()) else { return ARMU_ERR_ARG };
    if e.is_null() || frames.is_null() {
        return ARMU_ERR_ARG;
    }
    memory::frames(&*e, lo, size, Frames::from_raw(frames as *const *mut u8, n), prot)
}

/// Maps the permanently backed pieces of an owned Linux guest region.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if another layout change holds the lock.
///
/// # Safety
/// The table and its populated frames must outlive the engine. Publish whole
/// 64 KiB pieces (relative to `lo`, clipped at the end). Publish the first
/// page pointer of each piece last. A reader that sees it may use the whole piece.
/// All page pointers in a piece must address consecutive read-write pages of
/// the same allocation. Each published pointer must keep its value until
/// the engine is freed, including across guest exec.
pub unsafe fn map_fixed_frames(e: *mut RawEngine, lo: u64, size: u64, frames: &[core::sync::atomic::AtomicPtr<u8>]) -> i32 {
    let Some(e) = e.as_ref() else { return ARMU_ERR_ARG };
    let mut table = Frames::from_raw(frames.as_ptr().cast(), frames.len());
    table.fixed = true;
    memory::frames(e, lo, size, table, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X)
}

/// Notifies the compiled engines after the first frame of a fixed piece was published.
/// # Safety
/// `e` must be the live engine that owns the frame region.
pub unsafe fn published_fixed_pieces(e: *mut RawEngine, lo: u64, size: u64) {
    #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
    if let Some(e) = e.as_ref() {
        crate::jit::published(e, lo, size);
    }
    let _ = (e, lo, size);
}

/// `armu_mem_region_set_exec`: the executable ranges of a direct region or a frame region mapped without `ARMU_PROT_X`.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_region_set_exec(e: *mut RawEngine, addr: u64, size: u64, exec: u32) -> i32 {
    if e.is_null() || exec > 1 {
        return ARMU_ERR_ARG;
    }
    memory::region_set_exec(&*e, addr, size, exec != 0)
}

/// `armu_mem_map`: pages of the page map, on memory of the caller or of the engine.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_map(e: *mut RawEngine, addr: u64, size: u64, prot: u32, host: *mut c_void) -> i32 {
    if e.is_null() || (!host.is_null() && size > usize::MAX as u64) {
        return ARMU_ERR_ARG;
    }
    memory::edit(&*e, Mode::Map, addr, size, prot, if host.is_null() { None } else { Some(Span::from_raw(host as *mut u8, size)) })
}
/// `armu_mem_unmap`: takes pages out of the page map.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_unmap(e: *mut RawEngine, addr: u64, size: u64) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    memory::edit(&*e, Mode::Unmap, addr, size, 0, None)
}
/// `armu_mem_protect`: changes the permissions of pages of the page map.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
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

/// For Rust callers that map one physical byte at several addresses: the guest's `ic ivau` also drops the decoded code of [lo, hi). Not part of
/// the C API. # Safety: `e` is null or an engine that is not freed.
pub unsafe fn armu_code_alias(e: *mut RawEngine, lo: u64, hi: u64) {
    if let Some(e) = e.as_ref() {
        e.alias_lo.store(lo, core::sync::atomic::Ordering::SeqCst);
        e.alias_hi.store(hi, core::sync::atomic::Ordering::SeqCst);
    }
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
/// `armu_engine_features`: the A64 feature set. Internal A32 handles return an empty set.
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
    #[cfg(feature = "aarch32")]
    let caps = if (*e).aarch32 {
        let (arm, arm2) = features::arm::hwcaps((*e).arm_features);
        [arm, arm2]
    } else {
        caps
    };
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

#[cfg(armuser_test_entries)]
#[no_mangle]
pub extern "C" fn armu_test_scalar_helpers() -> u32 {
    crate::vmem::SCALAR_HELPERS.load(core::sync::atomic::Ordering::Relaxed)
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

#[cfg(all(armuser_test_entries, feature = "aot", armuser_shared_memory))]
static ASKS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
#[cfg(all(armuser_test_entries, feature = "aot", armuser_shared_memory))]
#[no_mangle]
pub extern "C" fn armu_test_jit_asks() -> u32 {
    ASKS.load(core::sync::atomic::Ordering::Relaxed)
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
pub(crate) fn jit_load(e: &RawEngine, w: crate::jit::Worker, slot: u32, count: u32, code: &[u8], module: u32) -> crate::jit::Load {
    if count == 0 || (!code.is_empty() && count > crate::jit::MAX_RUNTIME_SLOTS) {
        return crate::jit::Load::Refused;
    }
    let p = if code.is_empty() { core::ptr::null() } else { code.as_ptr() };
    let result = e.jit.try_load(w, || unsafe { armu_jit_load(e as *const RawEngine as *mut c_void, slot, count, p, code.len(), module) });
    #[cfg(armuser_jit_trace)]
    crate::engine::trace::put(crate::engine::trace::LOAD, &[slot, count, (result == crate::jit::Load::Loaded) as u32]);
    result
}
#[cfg(feature = "aot")]
pub(crate) fn jit_release(e: &RawEngine, slot: u32, count: u32) {
    unsafe { armu_jit_release(e as *const RawEngine as *mut c_void, slot, count) }
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) struct JsWorker<'a>(pub Option<&'a RawEngine>);
#[cfg(all(feature = "aot", armuser_shared_memory, target_os = "emscripten", not(armuser_wasm_workers)))]
extern "C" {
    fn pthread_key_create(key: *mut u32, destructor: Option<unsafe extern "C" fn(*mut c_void)>) -> i32;
    fn pthread_key_delete(key: u32) -> i32;
    fn pthread_getspecific(key: u32) -> *mut c_void;
    fn pthread_setspecific(key: u32, value: *const c_void) -> i32;
}
#[cfg(all(feature = "aot", armuser_shared_memory, target_os = "emscripten", not(armuser_wasm_workers)))]
static KEY_FAILURES: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

#[cfg(feature = "aot")]
pub fn worker_key_failures() -> u64 {
    #[cfg(all(armuser_shared_memory, target_os = "emscripten", not(armuser_wasm_workers)))]
    return KEY_FAILURES.load(core::sync::atomic::Ordering::Relaxed);
    #[cfg(not(all(armuser_shared_memory, target_os = "emscripten", not(armuser_wasm_workers))))]
    0
}

#[cfg(all(feature = "aot", armuser_shared_memory, target_os = "emscripten", not(armuser_wasm_workers)))]
static KEPT_KEYS: [core::sync::atomic::AtomicU32; 3] = [const { core::sync::atomic::AtomicU32::new(0) }; 3];
#[cfg(all(feature = "aot", armuser_shared_memory, target_os = "emscripten", not(armuser_wasm_workers)))]
static KEY_RETRY: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
#[cfg(all(feature = "aot", armuser_shared_memory))]
impl crate::engine::HostWorker for JsWorker<'_> {
    fn ask(&self, first: u32, count: u32, numbers: &[core::sync::atomic::AtomicU32], take: bool) -> u32 {
        #[cfg(armuser_test_entries)]
        ASKS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        let n = unsafe { armu_jit_worker(first, count, numbers.as_ptr().cast::<u32>().cast_mut(), (numbers.len() / 2) as u32, take as u32) };
        if let Some(e) = self.0 {
            if n == u32::MAX - 1 || n == u32::MAX - 2 {
                e.jit.failed(if n == u32::MAX - 1 { 5 } else { 7 });
                return u32::MAX;
            }
        }
        n
    }
    #[cfg(all(target_os = "emscripten", not(armuser_wasm_workers)))]
    fn kept(&self) -> Option<crate::engine::KeptWorker> {
        use crate::engine::{KeptNumber, KeptWorker};
        use core::sync::atomic::Ordering::{Acquire, Relaxed};
        if KEY_RETRY.load(Acquire) != u32::MAX {
            return None;
        }
        let mut v = [0usize; 3];
        for (k, out) in KEPT_KEYS.iter().zip(v.iter_mut()) {
            let key = k.load(Relaxed);
            *out = unsafe { pthread_getspecific(key) } as usize;
        }
        match v.map(|x| x as u32) {
            [u32::MAX, freed, _] => Some(KeptWorker::Refused { freed }),
            [n, lo, hi] if lo != 0 => Some(KeptWorker::Number(KeptNumber { n, lo, hi })),
            _ => None,
        }
    }
    #[cfg(all(target_os = "emscripten", not(armuser_wasm_workers)))]
    fn keep(&self, k: Option<crate::engine::KeptWorker>) {
        use crate::engine::KeptWorker;
        use core::sync::atomic::Ordering::{Relaxed, Release};
        let v = match k {
            Some(KeptWorker::Number(k)) => [k.n, k.lo, k.hi],
            Some(KeptWorker::Refused { freed }) => [u32::MAX, freed, 0],
            None => [0; 3],
        }
        .map(|x| x as usize);
        let skip = KEY_RETRY.load(Relaxed);
        if skip != u32::MAX {
            if k.is_none() {
                return;
            }
            if skip != 0 {
                KEY_RETRY.store(skip - 1, Relaxed);
                return;
            }
            let mut made = [0u32; 3];
            for i in 0..made.len() {
                if unsafe { pthread_key_create(&mut made[i], None) } != 0 {
                    for key in &made[..i] {
                        unsafe { pthread_key_delete(*key) };
                    }
                    KEY_FAILURES.fetch_add(1, Relaxed);
                    KEY_RETRY.store(63, Relaxed);
                    return;
                }
            }
            for (slot, key) in KEPT_KEYS.iter().zip(made) {
                slot.store(key, Relaxed);
            }
            KEY_RETRY.store(u32::MAX, Release);
        }
        for (key, x) in KEPT_KEYS.iter().zip(v) {
            unsafe { pthread_setspecific(key.load(Relaxed), x as *const c_void) };
        }
    }
    #[cfg(any(not(target_os = "emscripten"), armuser_wasm_workers))]
    fn kept(&self) -> Option<crate::engine::KeptWorker> {
        None
    }
    #[cfg(any(not(target_os = "emscripten"), armuser_wasm_workers))]
    fn keep(&self, _k: Option<crate::engine::KeptWorker>) {}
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
macro_rules! jit_caller {
    ($name:ident, $state:ty) => {
        pub(crate) fn $name(idx: u32, st: &mut $state, ctx: &mut JitCtx, k: u32) -> u32 {
            #[cfg(armuser_jit_trace)]
            crate::engine::trace::put(crate::engine::trace::CALL, &[idx]);
            let f = unsafe { core::mem::transmute::<usize, extern "C" fn(*mut $state, *mut JitCtx, u32) -> u32>(idx as usize) };
            f(st as *mut $state, ctx as *mut JitCtx, k)
        }
    };
}
#[cfg(feature = "aot")]
jit_caller!(jit_call, CpuState);
#[cfg(all(feature = "aot", feature = "aarch32"))]
jit_caller!(jit_call_arm, crate::a32::State);

/// `armu_jit_step`: compiled code calls this for one instruction it does not handle, at pc. The page index k counts words for A64 and halfwords for A32.
/// # Safety
/// Only compiled code calls it, with the state and the context of the run that entered it.
#[cfg(feature = "aot")]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_step(st: *mut CpuState, ctx: *mut JitCtx, k: u32, pc: u64) -> u32 {
    let ctx = &mut *ctx;
    let m = &mut *(ctx.mem as *mut crate::vmem::Mem<'static>);
    #[cfg(all(feature = "aot", feature = "aarch32"))]
    if m.engine().aarch32 {
        // enter passed the ARM bank for this engine. Never form a CpuState reference here.
        return (*st.cast::<crate::a32::State>()).compiled_step(m, ctx, k, pc);
    }
    crate::jit::step(k, &mut *st, m, ctx, pc)
}

/// The settings of compiled code for an engine (`armu_jit_config`): a structure the caller fills, which grows at its end (cpu.h, armu_config).
#[cfg(any(feature = "jit", test))]
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RawJitConfig {
    pub size: u32,
    pub threshold: u32,
    pub max_code_bytes: u64,
}
#[cfg(any(feature = "jit", test))]
impl Default for RawJitConfig {
    fn default() -> Self {
        Self { size: 0, threshold: crate::engine::DEFAULT_JIT_THRESHOLD, max_code_bytes: 0 }
    }
}
#[cfg(any(feature = "jit", test))]
/// The sizes a shorter `RawJitConfig` may have: the end of a member.
pub const JIT_CONFIG_MEMBER_ENDS: [usize; 3] = [4, 8, core::mem::size_of::<RawJitConfig>()];

/// A complete configuration, including the optional flags of `armu_jit_group_config`.
#[cfg(any(feature = "jit", test))]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RawJitGroupConfig {
    pub base: RawJitConfig,
    pub flags: u64,
}

#[cfg(any(feature = "jit", test))]
impl RawJitGroupConfig {
    /// Copy the members supplied by the caller and normalize size for reuse by another engine.
    /// # Safety
    /// A non-null cfg must point to a readable size and the number of bytes it declares.
    pub unsafe fn read(cfg: *const RawJitConfig) -> Result<Self, i32> {
        if cfg.is_null() {
            return Err(ARMU_ERR_ARG);
        }
        let size = cfg.cast::<u32>().read_unaligned() as usize;
        let ours = core::mem::size_of::<Self>();
        if size > 65536 || (size < ours && !JIT_CONFIG_MEMBER_ENDS.contains(&size)) {
            return Err(ARMU_ERR_SIZE);
        }
        let mut c = Self::default();
        core::ptr::copy_nonoverlapping(cfg.cast::<u8>(), (&mut c as *mut Self).cast::<u8>(), size.min(ours));
        if c.flags > 1 || (ours..size).any(|at| cfg.cast::<u8>().add(at).read() != 0) {
            return Err(ARMU_ERR_SIZE);
        }
        c.base.size = ours as u32;
        Ok(c)
    }
}

#[test]
fn jit_config_defaults_an_omitted_threshold() {
    let mut cfg = RawJitConfig { size: 4, threshold: 0, max_code_bytes: 0 };
    assert_eq!(unsafe { RawJitGroupConfig::read(&cfg) }.unwrap().base.threshold, 30_000);
    cfg.size = 8;
    assert_eq!(unsafe { RawJitGroupConfig::read(&cfg) }.unwrap().base.threshold, 0);
}

#[test]
fn jit_config_requires_complete_members() {
    let mut cfg = RawJitGroupConfig::default();
    for size in 0..=24 {
        cfg.base.size = size;
        assert_eq!(
            unsafe { RawJitGroupConfig::read(core::ptr::addr_of!(cfg).cast()) }.err(),
            if [4, 8, 16, 24].contains(&size) { None } else { Some(ARMU_ERR_SIZE) }
        );
    }
}

/// `armu_jit_enable`: the engine compiles its hot pages from now on, with the settings of cfg.
#[cfg(feature = "jit")]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_enable(e: *mut RawEngine, cfg: *const RawJitConfig) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    match RawJitGroupConfig::read(cfg) {
        Ok(c) => crate::jit::enable_groups(&*e, c.base.threshold, c.base.max_code_bytes, c.flags == 1),
        Err(r) => r,
    }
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
    #[cfg(feature = "aarch32")]
    if (*e).aarch32 {
        out.write_unaligned(crate::jit::arm_header((*e).arm_features));
        return ARMU_OK;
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
    pub worker_refusals: u64,
    pub load_failures: u64,
    pub last_failure: u64,
    pub failure_serial: u64,
    pub reserved: [u64; 2],
    pub worker_key_failures: u64,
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
        worker_refusals: s.worker_refusals,
        load_failures: s.load_failures,
        last_failure: s.last_failure,
        failure_serial: s.failure_serial,
        reserved: [0; 2],
        worker_key_failures: s.worker_key_failures,
    };
    core::ptr::copy_nonoverlapping(&r as *const RawJitStats as *const u8, out as *mut u8, size.min(ours));
    core::ptr::write_bytes((out as *mut u8).add(size.min(ours)), 0, size - size.min(ours));
    ARMU_OK
}

#[cfg(all(test, feature = "aarch32", feature = "jit"))]
#[test]
fn arm_recording() {
    let engine = crate::a32::Engine::new_a32().unwrap();
    // The engine remains live and stopped throughout the call.
    assert_eq!(unsafe { armu_jit_record(engine.as_raw(), 1) }, ARMU_OK);
    assert_eq!(unsafe { armu_jit_record(engine.as_raw(), 0) }, ARMU_OK);
}

#[cfg(all(test, feature = "aarch32", feature = "aot"))]
#[test]
fn arm_header() {
    let engine = crate::a32::Engine::with_arm_features(1).unwrap();
    let mut arm = AotHeader::default();
    assert_eq!(unsafe { armu_aot_header(engine.as_raw(), &mut arm) }, ARMU_OK);
    let a64 = crate::Engine::new().unwrap().aot_header();
    assert_eq!(a64.version, 20);
    assert_ne!(arm.version, a64.version);
    assert_ne!(arm.layout, a64.layout);
    assert_eq!(arm.features, features::arm::all() & !1);
    assert_eq!(arm.features >> 63, 0);
}
