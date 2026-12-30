use super::*;

/// `armu_engine_set_hostcall_region`: the address range whose fetch is `ARMU_EV_HOSTCALL`.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
///
/// # Safety
/// A non-null engine must remain live for this call.
#[no_mangle]
pub unsafe extern "C" fn armu_engine_set_hostcall_region(e: *mut RawEngine, lo: u64, size: u64) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    memory::set_hostcall_region(e, lo, size)
}

/// `armu_engine_set_breakpoints`: the addresses a run stops at before it executes them.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
///
/// # Safety
/// A non-null engine must remain live for this call. For nonzero n, supply n readable, aligned addresses.
#[no_mangle]
pub unsafe extern "C" fn armu_engine_set_breakpoints(e: *mut RawEngine, addrs: *const u64, n: usize) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    let addrs = if n == 0 {
        &[]
    } else {
        if addrs.is_null() || !addrs.is_aligned() || core::alloc::Layout::array::<u64>(n).is_err() || u32::try_from(n).is_err() {
            return ARMU_ERR_ARG;
        }
        // SAFETY: The checked, aligned array is borrowed only while the core copies it.
        unsafe { core::slice::from_raw_parts(addrs, n) }
    };
    memory::set_breakpoints(e, addrs)
}

// ---- mem.h ----

// Non-null host storage must cover size bytes and stay live until unmapped.
unsafe fn backing(host: *mut c_void, size: u64) -> Option<Span> {
    if host.is_null() || usize::try_from(size).is_err() {
        return None;
    }
    // SAFETY: The checked length fits the caller-owned mapping.
    Some(unsafe { Span::from_raw(host.cast(), size) })
}

/// `armu_mem_map_direct`: the direct region, on memory of the caller.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
///
/// # Safety
/// A non-null engine must remain live for this call. Supply size bytes of direct backing for the engine lifetime under mem.h.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_map_direct(e: *mut RawEngine, lo: u64, size: u64, host: *mut c_void, prot: u32) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    // SAFETY: The caller keeps the supplied backing for the engine lifetime.
    let Some(span) = (unsafe { backing(host, size) }) else { return ARMU_ERR_ARG };
    memory::direct(e, lo, size, span, prot, None)
}

/// `armu_mem_map_frames`: the frame region, on a table and on frames of the caller.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
///
/// # Safety
/// A non-null engine must remain live for this call. The table and published frames must follow the lifetime and atomic access rules in mem.h.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_map_frames(e: *mut RawEngine, lo: u64, size: u64, frames: *const *mut c_void, prot: u32) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    let Ok(n) = usize::try_from(size / PAGE) else { return ARMU_ERR_ARG };
    if frames.is_null() || !frames.is_aligned() || core::alloc::Layout::array::<*mut u8>(n).is_err() {
        return ARMU_ERR_ARG;
    }
    // SAFETY: The caller keeps one atomic word per page and publishes frames under mem.h.
    let table = unsafe { Frames::from_raw(frames.cast(), n) };
    memory::frames(e, lo, size, table, prot)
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
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    // SAFETY: The fixed-piece contract retains the supplied table and its published frames.
    let mut table = unsafe { Frames::from_raw(frames.as_ptr().cast(), frames.len()) };
    table.fixed = true;
    memory::frames(e, lo, size, table, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X)
}

/// Notifies the compiled engines after the first frame of a fixed piece was published.
/// # Safety
/// `e` must be the live engine that owns the frame region.
pub unsafe fn published_fixed_pieces(e: *mut RawEngine, lo: u64, size: u64) {
    #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
    // SAFETY: Publication names the live owner of this frame region.
    if let Some(e) = unsafe { e.as_ref() } {
        crate::jit::published(e, lo, size);
    }
    let _ = (e, lo, size);
}

/// `armu_mem_region_set_exec`: the executable ranges of a direct region or a frame region mapped without `ARMU_PROT_X`.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
///
/// # Safety
/// A non-null engine must remain live for this call.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_region_set_exec(e: *mut RawEngine, addr: u64, size: u64, exec: u32) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    let exec = match exec {
        0 => false,
        1 => true,
        _ => return ARMU_ERR_ARG,
    };
    memory::region_set_exec(e, addr, size, exec)
}

/// `armu_mem_map`: pages of the page map, on memory of the caller or of the engine.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
///
/// # Safety
/// A non-null engine must remain live for this call. Non-null host storage must back size bytes while mapped under mem.h.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_map(e: *mut RawEngine, addr: u64, size: u64, prot: u32, host: *mut c_void) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    let span = if host.is_null() {
        None
    } else {
        // SAFETY: The caller keeps the mapped bytes live until replacement or unmap.
        let Some(span) = (unsafe { backing(host, size) }) else { return ARMU_ERR_ARG };
        Some(span)
    };
    memory::edit(e, Mode::Map, addr, size, prot, span)
}
/// `armu_mem_unmap`: takes pages out of the page map.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
///
/// # Safety
/// A non-null engine must remain live for this call.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_unmap(e: *mut RawEngine, addr: u64, size: u64) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    memory::unmap(e, addr, size)
}
/// `armu_mem_protect`: changes the permissions of pages of the page map.
/// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
///
/// # Safety
/// A non-null engine must remain live for this call.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_protect(e: *mut RawEngine, addr: u64, size: u64, prot: u32) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    memory::protect(e, addr, size, prot)
}

/// `armu_mem_set_hook`: sets or clears the memory hook of the engine.
///
/// # Safety
/// A non-null engine must remain live for this call. A supplied callback must accept user on every running thread until replaced.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_set_hook(e: *mut RawEngine, f: Option<RawMemHookFn>, user: *mut c_void) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    // SAFETY: The caller retains the callback and user data until replacement.
    let hook = f.map(|f| unsafe { MemHook::from_c(f, user) });
    memory::set_hook(e, hook)
}

/// `armu_mem_read`: copies guest memory out, whatever its protection.
///
/// # Safety
/// A non-null engine must remain live for this call. The buffer must provide n writable bytes without racing guest accesses.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_read(e: *mut RawEngine, addr: u64, buf: *mut c_void, n: usize) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    if buf.is_null() && n != 0 {
        return ARMU_ERR_ARG;
    }
    // SAFETY: The caller provides n writable bytes for the duration of the transfer.
    let bytes = unsafe { Vol::from_raw(buf.cast(), n) };
    memory::read(e, addr, bytes)
}

// buf is only read.
/// `armu_mem_write`: copies into guest memory, whatever its protection, and invalidates the code it overlaps.
///
/// # Safety
/// A non-null engine must remain live for this call. The buffer must provide n readable bytes without racing guest accesses.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_write(e: *mut RawEngine, addr: u64, buf: *const c_void, n: usize) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    if buf.is_null() && n != 0 {
        return ARMU_ERR_ARG;
    }
    // SAFETY: The caller provides n readable bytes for the duration of the transfer.
    let bytes = unsafe { Vol::from_raw(buf.cast_mut().cast(), n) };
    memory::write(e, addr, bytes)
}

/// `armu_mem_host_ptr`: the host address of guest memory that lies in one range of host memory.
///
/// # Safety
/// A non-null engine must remain live for this call. Supply one output pointer and observe the returned mapping lifetime in mem.h.
#[no_mangle]
pub unsafe extern "C" fn armu_mem_host_ptr(e: *mut RawEngine, addr: u64, size: u64, host: *mut *mut c_void) -> i32 {
    // SAFETY: The output slot is writable even on failure.
    let Some(out) = (unsafe { Output::new(host) }) else { return ARMU_ERR_ARG };
    out.write(null_mut());
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    if size == 0 {
        return ARMU_ERR_ARG;
    }
    match memory::host_ptr(e, addr, size) {
        Ok(p) => {
            out.write(p.cast());
            ARMU_OK
        }
        Err(code) => code,
    }
}

/// `armu_code_invalidate`: drops the decoded code of an address range.
///
/// # Safety
/// A non-null engine must remain live for this call.
#[no_mangle]
pub unsafe extern "C" fn armu_code_invalidate(e: *mut RawEngine, addr: u64, size: u64) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    memory::code_invalidate(e, addr, size);
    ARMU_OK
}

/// For Rust callers that map one physical byte at several addresses: the guest's `ic ivau` also drops the decoded code of [lo, hi). Not part of
/// the C API.
/// # Safety
/// A non-null engine must remain live for this call.
pub unsafe fn armu_code_alias(e: *mut RawEngine, lo: u64, hi: u64) {
    // SAFETY: A supplied engine remains live while publishing the bounds.
    if let Some(e) = unsafe { e.as_ref() } {
        e.alias_lo.store(lo, core::sync::atomic::Ordering::SeqCst);
        e.alias_hi.store(hi, core::sync::atomic::Ordering::SeqCst);
    }
}

/// `armu_code_cache_bytes`: the host memory the decoded code of the engine holds.
///
/// # Safety
/// A non-null engine must remain live for this call.
#[no_mangle]
pub unsafe extern "C" fn armu_code_cache_bytes(e: *const RawEngine) -> u64 {
    // SAFETY: A supplied engine remains live while reading its counter.
    unsafe { e.as_ref() }.map_or(0, RawEngine::code_cache_bytes)
}
