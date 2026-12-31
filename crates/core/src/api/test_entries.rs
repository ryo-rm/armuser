use super::*;

#[cfg(armuser_test_entries)]
#[no_mangle]
pub extern "C" fn armu_test_scalar_helpers() -> u32 {
    crate::vmem::SCALAR_HELPERS.load(core::sync::atomic::Ordering::Relaxed)
}

// ---- tests/include/core/decode.h ----
// Built only with cfg(armuser_test_entries), which the test build of cmake/tests.cmake sets: the released libraries do not export these two (the entries of wasm-relaxed-simd below add two more).

// The decoder for a C caller that judges it directly (the differential test's corpus filter and reject gate). out receives the 32-byte Insn.
// Returns null on success, else the NUL-terminated name of the unsupported form.
/// # Safety
/// A supplied output must hold one instruction.
#[cfg(armuser_test_entries)]
#[no_mangle]
pub unsafe extern "C" fn armu_core_decode(out: *mut Insn, w: u32, pc: u64) -> *const u8 {
    let (insn, why) = match decode(w, pc) {
        Ok(i) => (i, core::ptr::null()),
        Err(why) => (EMPTY, why.as_ptr()),
    };
    // SAFETY: The decoder test reserves one Insn when requesting output.
    if let Some(out) = unsafe { Output::new(out) } {
        out.write(insn);
    }
    why
}

// A word that needs feature k of armu_feature_name and no feature the core lacks, for a test that takes the feature out: its fixed bits, every other bit zero.
// 0 for a feature that no word needs (the base).
#[cfg(armuser_test_entries)]
#[no_mangle]
pub extern "C" fn armu_core_feature_word(k: u32) -> u32 {
    features::sample_word(index(k)).unwrap_or(0)
}

// For packages/core/test/jit/relaxed.test.ts, with cfg(armuser_test_entries) as well (cmake/compiled_modules.cmake): the checks of wasm-relaxed-simd (jit/relaxed.rs)
// that run from now on compare the results of the engine with the expected ones xored with skew, so that they fail when skew is not 0.
#[cfg(all(armuser_test_entries, feature = "aot", feature = "wasm-relaxed-simd"))]
#[no_mangle]
pub extern "C" fn armu_test_jit_relaxed_skew(skew: u32) {
    crate::jit::relaxed_skew(skew);
}

// Whether the engine has modules installed (armu_aot_install), which armu_jit_after_restore drops where the check of wasm-relaxed-simd fails.
/// # Safety
/// A supplied engine must remain live during the query.
#[cfg(all(armuser_test_entries, feature = "aot", feature = "wasm-relaxed-simd"))]
#[no_mangle]
pub unsafe extern "C" fn armu_test_jit_installed(e: *mut RawEngine) -> u32 {
    // SAFETY: The test keeps the engine live during the query.
    u32::from(unsafe { e.as_ref() }.is_some_and(crate::jit::has_installed))
}

// For tests/unit/test_threads.cpp: n of the numbers of workers (jit.h, armu_jit_worker) are taken, as in the memory of an instance whose workers
// took them.
#[cfg(all(armuser_test_entries, feature = "aot", armuser_shared_memory))]
#[no_mangle]
pub extern "C" fn armu_test_jit_take_numbers(n: u32) {
    crate::engine::numbers_take(n);
}

#[cfg(all(armuser_test_entries, feature = "aot", armuser_shared_memory))]
#[no_mangle]
pub extern "C" fn armu_test_jit_asks() -> u32 {
    ASKS.load(core::sync::atomic::Ordering::Relaxed)
}

// For tests/unit/test_threads.cpp: frees the engine, whose cpus are all freed, and makes a new one of the same feature set and form of pages at
// its address, which keeps the handle. ARMU_ERR_NOMEM, with the engine as it was, when there is no memory for the new one.
/// # Safety
/// The test owns the engine exclusively and has freed all of its CPUs.
#[cfg(all(armuser_test_entries, feature = "aot", armuser_shared_memory))]
#[no_mangle]
pub unsafe extern "C" fn armu_test_engine_renew(e: *mut RawEngine) -> i32 {
    if e.is_null() {
        return ARMU_ERR_ARG;
    }
    // SAFETY: The test owns the stopped engine with no remaining CPUs.
    if unsafe { crate::engine::engine_renew(e) } {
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
/// # Safety
/// A supplied output must hold two count words.
#[cfg(armuser_jit_trace)]
#[no_mangle]
pub unsafe extern "C" fn armu_test_jit_trace(out: *mut u32) -> *const u32 {
    let (p, n, dropped) = crate::engine::trace::dump();
    // SAFETY: The test reserves two adjacent count words.
    if let Some(out) = unsafe { Output::new(out.cast::<[u32; 2]>()) } {
        out.write([n, dropped]);
    }
    p
}
