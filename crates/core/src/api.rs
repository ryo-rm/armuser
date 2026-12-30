//! C handles are checked at entry. A Call holds the CPU while borrowing registers.
//! Use Output for uninitialized caller storage and config for sized prefix records.
//! Mapping operations pass spans and frame tables to the layout validator in memory.
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

use crate::bits::index;
#[cfg(armuser_test_entries)]
use crate::decode::{decode, Insn, EMPTY};
use crate::engine::{cpu_free, cpu_new, engine_free, Gate, Geo, RawCpu, RawEngine};
use crate::features::{self, Level, FEATURES, LEVELS};
use crate::memory::{self, Mode};
use crate::run::{cpu_run_entered, enter};
use crate::state::*;
use crate::sys::{sysreg_read, sysreg_write};
use crate::vmem::{Frames, Span, Vol};
use core::ffi::c_void;
use core::ptr::null_mut;

#[cfg(feature = "aot")]
use crate::jit::{AotEntry, AotHeader, JitCtx};

mod capabilities;
pub use capabilities::*;
mod cpu;
pub use cpu::*;
mod mapping;
pub use mapping::*;
#[cfg(any(feature = "aot", test))]
mod compiled;
#[cfg(feature = "aot")]
pub use compiled::*;
#[cfg(feature = "aot")]
mod host;
#[cfg(feature = "aot")]
pub use host::*;
#[cfg(any(armuser_test_entries, armuser_jit_trace))]
mod test_entries;
#[cfg(all(armuser_test_entries, feature = "aot", armuser_shared_memory))]
static ASKS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

// A writable C output may be uninitialized and need not be aligned. Never borrow its contents.
struct Output<'a, T> {
    ptr: core::ptr::NonNull<T>,
    _borrow: core::marker::PhantomData<&'a mut T>,
}

impl<'a, T> Output<'a, T> {
    // A non-null output must be writable for one T for the duration of the call.
    unsafe fn new(ptr: *mut T) -> Option<Self> {
        Some(Self { ptr: core::ptr::NonNull::new(ptr)?, _borrow: core::marker::PhantomData })
    }
    fn write(&self, value: T) {
        // SAFETY: Construction reserves one output, without assuming alignment or prior contents.
        unsafe { self.ptr.as_ptr().write_unaligned(value) };
    }
}

// The size word is readable even for a shorter prefix. The caller supplies that
// many bytes, with valid values at the complete member boundaries of T.
unsafe fn config<T: Default>(p: *const u8, ends: &[usize]) -> Result<T, i32> {
    if p.is_null() {
        return Err(ARMU_ERR_ARG);
    }
    // SAFETY: Every version starts with a readable size word.
    let size = index(unsafe { p.cast::<u32>().read_unaligned() });
    let ours = core::mem::size_of::<T>();
    if !(4..=65536).contains(&size) || (size < ours && !ends.contains(&size)) {
        return Err(ARMU_ERR_SIZE);
    }
    let mut value = T::default();
    // SAFETY: Only complete members are copied into fresh storage. Padding is copied as bytes.
    unsafe { core::ptr::copy_nonoverlapping(p, core::ptr::from_mut(&mut value).cast(), size.min(ours)) };
    // SAFETY: The declared extension is readable, and the prefix may include uninitialized padding.
    if (ours..size).any(|at| unsafe { p.add(at).read() } != 0) {
        return Err(ARMU_ERR_SIZE);
    }
    Ok(value)
}

// A nonempty array must contain n readable T values throughout iteration.
unsafe fn inputs<'a, T: Copy + 'a>(p: *const T, n: usize) -> Option<impl ExactSizeIterator<Item = T> + 'a> {
    if n != 0 && p.is_null() {
        return None;
    }
    core::alloc::Layout::array::<T>(n).ok()?;
    // SAFETY: The validated byte length fits pointer arithmetic. C entries may be unaligned.
    Some((0..n).map(move |i| unsafe { p.add(i).read_unaligned() }))
}

fn status(result: Result<(), i32>) -> i32 {
    result.err().unwrap_or(ARMU_OK)
}
// What the panic handler of a freestanding link does: no unwinding and no message.
pub fn abort() -> ! {
    #[cfg(target_arch = "wasm32")]
    core::arch::wasm32::unreachable();
    #[cfg(not(target_arch = "wasm32"))]
    {
        extern "C" {
            fn abort() -> !;
        }
        // SAFETY: The host abort entry takes no arguments and never returns.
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
    #[expect(clippy::too_many_arguments, reason = "Shared memory-hook interface")]
    pub(crate) fn call(&self, kind: u32, addr: u64, size: u32, value: u64) {
        // SAFETY: The registered hook and user data are valid for every running CPU until replacement.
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

// The sized configuration and its optional feature words are readable for this call.
unsafe fn engine_config(cfg: *const RawConfig) -> Result<(Option<u64>, Geo), i32> {
    // SAFETY: The member ends cover complete RawConfig fields, all other fields default to zero.
    let c = unsafe { config::<RawConfig>(cfg.cast(), &CONFIG_MEMBER_ENDS) }?;
    if c.reserved != 0 {
        return Err(ARMU_ERR_ARG);
    }
    let geo = Geo::new(c.code_chunk_insns).ok_or(ARMU_ERR_ARG)?;
    if c.features.is_null() {
        return Ok((None, geo));
    }
    // SAFETY: The configuration supplies the readable count. Only word zero holds known features.
    let mut words = unsafe { inputs(c.features, index(c.feature_words)) }.ok_or(ARMU_ERR_ARG)?;
    let first = words.next().unwrap_or_default();
    if words.any(|w| w != 0) {
        return Err(ARMU_ERR_UNIMPL);
    }
    Ok((Some(crate::engine::select_features(first)?), geo))
}

/// `armu_engine_new`: a new engine for the configuration.
///
/// # Safety
/// Non-null inputs must contain the declared configuration and feature words. A non-null output must be writable.
#[no_mangle]
pub unsafe extern "C" fn armu_engine_new(cfg: *const RawConfig, out: *mut *mut RawEngine) -> i32 {
    // SAFETY: The caller provides one output handle, reset before examining cfg.
    let Some(out) = (unsafe { Output::new(out) }) else { return ARMU_ERR_ARG };
    out.write(null_mut());
    // SAFETY: The configuration and optional feature words remain readable until return.
    let (features, geo) = match unsafe { engine_config(cfg) } {
        Ok(v) => v,
        Err(code) => return code,
    };
    let engine = crate::engine::configured_engine(features, geo);
    if engine.is_null() {
        return ARMU_ERR_NOMEM;
    }
    out.write(engine);
    ARMU_OK
}

/// Create an AArch32 engine with the default feature set.
///
/// # Safety
/// A non-null output must be writable for one engine handle.
#[cfg(feature = "aarch32")]
#[no_mangle]
pub unsafe extern "C" fn armu_engine_new_aarch32(out: *mut *mut RawEngine) -> i32 {
    // SAFETY: The caller reserves the output word for this handle.
    let Some(out) = (unsafe { Output::new(out) }) else { return ARMU_ERR_ARG };
    out.write(null_mut());
    match crate::a32::Engine::new_a32() {
        Ok(e) => {
            out.write(e.as_raw());
            core::mem::forget(e);
            ARMU_OK
        }
        Err(err) => err.code(),
    }
}

/// `armu_engine_free`: frees an engine whose cpus are all freed.
///
/// # Safety
/// A non-null engine must be owned by the caller, with no live CPUs or other users.
#[no_mangle]
pub unsafe extern "C" fn armu_engine_free(e: *mut RawEngine) {
    // SAFETY: The caller surrenders the engine and all its storage.
    unsafe { engine_free(e) }
}

/// `armu_cpu_new`: a new cpu of the engine.
///
/// # Safety
/// A non-null engine must remain live until the CPU is freed. A non-null output must be writable.
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_new(e: *mut RawEngine, out: *mut *mut RawCpu) -> i32 {
    // SAFETY: The caller provides one writable CPU handle.
    let Some(out) = (unsafe { Output::new(out) }) else { return ARMU_ERR_ARG };
    out.write(null_mut());
    // SAFETY: A supplied engine outlives its CPUs.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    let c = cpu_new(e);
    if c.is_null() {
        return ARMU_ERR_NOMEM;
    }
    out.write(c);
    ARMU_OK
}

#[cfg(all(test, not(loom)))]
mod tests;
