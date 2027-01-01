use super::*;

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
#[expect(clippy::too_many_arguments, reason = "Shared JIT host interface")]
pub(crate) fn jit_load(e: &RawEngine, w: crate::jit::Worker, slot: u32, count: u32, code: &[u8], module: u32) -> crate::jit::Load {
    if count == 0 || (!code.is_empty() && count > crate::jit::MAX_RUNTIME_SLOTS) {
        return crate::jit::Load::Refused;
    }
    let p = if code.is_empty() { core::ptr::null() } else { code.as_ptr() };
    // SAFETY: The loader holds the reserved range and the borrowed module bytes throughout the host call.
    let result = e.jit.try_load(w, || unsafe { armu_jit_load(core::ptr::from_ref(e).cast_mut().cast(), slot, count, p, code.len(), module) });
    #[cfg(armuser_jit_trace)]
    crate::engine::trace::put(crate::engine::trace::LOAD, &[slot, count, u32::from(result == crate::jit::Load::Loaded)]);
    result
}
#[cfg(feature = "aot")]
pub(crate) fn jit_release(e: &RawEngine, slot: u32, count: u32) {
    // SAFETY: The slot manager still owns the range in this worker’s host table.
    unsafe { armu_jit_release(core::ptr::from_ref(e).cast_mut().cast(), slot, count) }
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
#[cfg(all(feature = "aot", armuser_shared_memory, target_os = "emscripten", not(armuser_wasm_workers)))]
fn make_keys() -> Option<[u32; 3]> {
    let mut made = [0; 3];
    for i in 0..made.len() {
        // SAFETY: A fresh key is written into the selected local word.
        if unsafe { pthread_key_create(made.get_mut(i)?, None) } != 0 {
            for key in made.iter().take(i) {
                // SAFETY: Only keys successfully created here and still unpublished are removed.
                unsafe { pthread_key_delete(*key) };
            }
            return None;
        }
    }
    Some(made)
}

#[cfg(all(feature = "aot", armuser_shared_memory))]
impl crate::engine::HostWorker for JsWorker<'_> {
    fn ask(&self, slots: crate::engine::Reservation, numbers: &[core::sync::atomic::AtomicU32], claim: crate::engine::Claim) -> u32 {
        let crate::engine::Reservation { first, count } = slots;
        let take = claim == crate::engine::Claim::Acquire;
        #[cfg(armuser_test_entries)]
        ASKS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        let workers = u32::try_from(numbers.len() / 2).unwrap_or_default();
        // SAFETY: The host receives one atomic pair per worker under the slot lock.
        let n = unsafe { armu_jit_worker(first, count, numbers.as_ptr().cast::<u32>().cast_mut(), workers, u32::from(take)) };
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
            // SAFETY: The acquire above observed all three permanently allocated keys.
            *out = unsafe { pthread_getspecific(key) }.addr();
        }
        match v.map(|x| u32::try_from(x).unwrap_or_default()) {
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
        .map(index);
        let skip = KEY_RETRY.load(Relaxed);
        if skip != u32::MAX {
            if k.is_none() {
                return;
            }
            if skip != 0 {
                KEY_RETRY.store(skip - 1, Relaxed);
                return;
            }
            let Some(made) = make_keys() else {
                KEY_FAILURES.fetch_add(1, Relaxed);
                KEY_RETRY.store(63, Relaxed);
                return;
            };
            for (slot, key) in KEPT_KEYS.iter().zip(made) {
                slot.store(key, Relaxed);
            }
            KEY_RETRY.store(u32::MAX, Release);
        }
        for (key, x) in KEPT_KEYS.iter().zip(v) {
            // SAFETY: Published keys have no destructor. Their opaque values are never dereferenced.
            unsafe { pthread_setspecific(key.load(Relaxed), core::ptr::without_provenance(x)) };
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
    // SAFETY: The borrowed page has exactly PAGE_WORDS and remains live throughout comparison.
    let result = unsafe { armu_aot_compare(core::ptr::from_ref(e).cast_mut().cast(), module, function, words.as_ptr()) };
    #[cfg(armuser_jit_trace)]
    crate::engine::trace::put(crate::engine::trace::CMP, &[result.cast_unsigned()]);
    result
}
#[cfg(feature = "jit")]
#[expect(clippy::too_many_arguments, reason = "Shared JIT host interface")]
pub(crate) fn jit_recorded(e: &RawEngine, key0: u64, key1: u64, base: u64, code: &[u8], words: &[u32; PAGE_WORDS]) {
    // SAFETY: The host only borrows the code bytes and page words during this call.
    unsafe { armu_jit_recorded(core::ptr::from_ref(e).cast_mut().cast(), key0, key1, base, code.as_ptr(), code.len(), words.as_ptr()) }
}

// The compiled function in the slot idx, entered at the word k of its page.
#[cfg(feature = "aot")]
macro_rules! jit_caller {
    ($name:ident, $state:ty) => {
        pub(crate) fn $name(idx: u32, st: &mut $state, ctx: &mut JitCtx, k: u32) -> u32 {
            #[cfg(armuser_jit_trace)]
            crate::engine::trace::put(crate::engine::trace::CALL, &[idx]);
            // SAFETY: The installed slot holds this bank’s compiled entry with the declared WebAssembly ABI.
            let f = unsafe { core::mem::transmute::<usize, extern "C" fn(*mut $state, *mut JitCtx, u32) -> u32>(index(idx)) };
            f(st, ctx, k)
        }
    };
}
#[cfg(feature = "aot")]
jit_caller!(jit_call, CpuState);
// An A64 page queried for its site count reads neither state nor context.
#[cfg(all(feature = "aot", not(armuser_shared_memory)))]
jit_caller!(jit_sites, ());
#[cfg(all(feature = "aot", feature = "aarch32"))]
jit_caller!(jit_call_arm, crate::a32::State);

/// `armu_jit_step`: compiled code calls this for one instruction it does not handle, at pc. The page index k counts words for A64 and halfwords for A32.
/// # Safety
/// Only compiled code calls it, with the state and the context of the run that entered it.
#[cfg(feature = "aot")]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_step(st: *mut CpuState, ctx: *mut JitCtx, k: u32, pc: u64) -> u32 {
    // SAFETY: The compiled entry passes its exclusive context and the Mem installed for this run.
    let ctx = unsafe { &mut *ctx };
    // SAFETY: The address came from this run and is distinct from its context and state.
    let m = unsafe { &mut *core::ptr::with_exposed_provenance_mut::<crate::vmem::Mem<'_>>(ctx.mem) };
    #[cfg(feature = "aarch32")]
    if m.engine().aarch32 {
        // SAFETY: The immutable engine tag identifies the active ARM bank.
        let arm = unsafe { &mut *st.cast::<crate::a32::State>() };
        return arm.compiled_step(m, ctx, (k, pc));
    }
    // SAFETY: The run lends its A64 bank only for this step.
    crate::jit::step(k, unsafe { &mut *st }, m, ctx, pc)
}
