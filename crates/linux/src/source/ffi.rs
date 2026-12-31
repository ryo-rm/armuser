use super::*;
// Whether the entry points of the change take the run: it has a program, has not ended, and has no page source yet.
fn takes(k: &ArmuLinux) -> bool {
    k.result == 0 && k.procs.first().is_some_and(|p| p.has_program()) && !k.state.source.on()
}

// The new form of one process, made beside the old one: the memory of frames, the engine over it and a cpu for every thread.
struct Twin {
    machine: Machine,               // declared before mem: the engine goes before the table it reads
    cores: Vec<crate::guest::Core>, // of the current thread, then of the others in the order of Proc::rest
    mem: GuestMem,
}

fn twin_of(p: &Proc, host: crate::host::Host, block: u32) -> Result<Twin, i32> {
    let mut mem = p.mem.frames_twin(host, block).ok_or(ARMU_ERR_NOMEM)?;
    let mut machine =
        crate::arm_only!(p.twin_machine(&mut mem), Machine::new(&mut mem, p.code_chunk_insns, host.state().hostcall_region_size.get()))?;
    let mut cores = vec![crate::jit::made(&mut machine, host.state())?.core()];
    for _ in 0..p.rest.len() {
        cores.push(machine.new_cpu()?);
    }
    Ok(Twin { machine, cores, mem })
}

fn block_pages(k: &ArmuLinux, block: u32, page: u32, count: u32) -> Option<(&GuestMem, core::ops::Range<usize>)> {
    let mem = &k.procs.get(usize::try_from(block).ok()?)?.mem;
    let end = u64::from(page).checked_add(u64::from(count))?;
    if end > mem.size() / PAGE || u64::from(count) > byte_count(isize::MAX.cast_unsigned()) / PAGE {
        return None;
    }
    Some((mem, usize::try_from(page).ok()?..usize::try_from(end).ok()?))
}

/// `armu_linux_block_read`: copies pages out of the guest memory of a process, for the store of a compact snapshot.
///
/// # Safety
/// The pointers are as `include/armuser/paging.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_block_read(p: *const ArmuLinux, block: u32, page: u32, count: u32, dst: *mut c_void, pages_out: *mut u32) -> i32 {
    if p.is_null() || dst.is_null() || pages_out.is_null() || count == 0 {
        return ARMU_ERR_ARG;
    }
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    let k = &*p;
    if !takes(k) {
        return ARMU_ERR_STATE;
    }

    let Some((mem, pages)) = block_pages(k, block, page, count) else { return ARMU_ERR_ARG };
    let mut held = 0i32;
    for (i, page) in pages.enumerate() {
        // The caller provides count writable pages. Copy initialized bytes without borrowing uninitialized output.
        let mut out = [0; PAGE_BYTES];
        if mem.block_page(page, &mut out) {
            held = held.saturating_add(1);
        }
        core::ptr::copy_nonoverlapping(out.as_ptr(), dst.cast::<u8>().add(i.saturating_mul(PAGE_BYTES)), PAGE_BYTES);
    }
    pages_out.write(held.cast_unsigned());
    ARMU_OK
}

// Only the FFI entries can pair a callback with the user pointer it accepts for the life of the run.
pub(crate) struct Hook<F> {
    function: F,
    user: *mut c_void,
}

/// `armu_linux_set_page_source`: gives the run its page source and changes the guest memory of every process to frames.
///
/// # Safety
/// The pointers are as `include/armuser/paging.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_set_page_source(p: *mut ArmuLinux, source: Option<ArmuPageSourceFn>, user: *mut c_void) -> i32 {
    let Some(function) = source.filter(|_| !p.is_null()) else { return ARMU_ERR_ARG };
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    (*p).inbound(Inbound::SetPageSource { source: Hook { function, user } })
}

fn prepare(k: &ArmuLinux) -> Result<Vec<Twin>, i32> {
    if !takes(k) {
        return Err(ARMU_ERR_STATE);
    }
    if k.procs.iter().any(|q| q.mem.recording()) {
        return Err(ARMU_ERR_UNIMPL);
    }
    if u32::try_from(k.procs.len()).is_err() {
        return Err(ARMU_ERR_NOMEM);
    }
    // Everything that can fail is made first, beside the run: the tables, the engines and the cpus. Until the loop below the run is as it
    // was, and an error drops what was made.
    let host = k.state.host();
    let mut twins = Vec::new();
    if twins.try_reserve_exact(k.procs.len()).is_err() {
        return Err(ARMU_ERR_NOMEM);
    }
    for (block, q) in k.procs.iter().enumerate() {
        match twin_of(q, host, u32::try_from(block).map_err(|_| ARMU_ERR_NOMEM)?) {
            Ok(t) => twins.push(t),
            Err(r) => return Err(if r == ARMU_ERR_BUSY { ARMU_ERR_BUSY } else { ARMU_ERR_NOMEM }),
        }
    }

    Ok(twins)
}
pub(crate) fn set_page_source(k: &mut ArmuLinux, source: Hook<ArmuPageSourceFn>) -> i32 {
    let twins = match prepare(k) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let st = &k.state.source;
    st.func.set(Some(source.function));
    st.user.set(source.user);
    st.blocks.set(byte_count(k.procs.len()));
    for (q, twin) in k.procs.iter_mut().zip(twins) {
        let Twin { machine, cores, mut mem } = twin;
        // A thread keeps its registers on its new cpu, which has no exclusive monitor, as after a switch of threads.
        let mut cores = cores.into_iter();
        for t in q.each_thread_mut() {
            if let Some(core) = cores.next() {
                core.copy_registers(&t.core);
                t.core = core;
            }
        }
        q.core = q.th.core;
        mem.adopt(&mut q.mem, machine.core().engine());
        // The old engine goes first, with its decoded code, then the block it pointed at.
        drop(core::mem::replace(&mut q.machine, machine));
        drop(core::mem::replace(&mut q.mem, mem));
    }
    GuestMem::forget_spare();
    // The handles a C caller reads are those of the initial process (tests/include/linux/process.h).
    if let Some(first) = k.procs.first() {
        (k.eng, k.cpu, k.st) = first.machine.handles();
    }
    ARMU_OK
}

/// `armu_linux_set_resident_limit`: the bytes of resident pages above which the layer evicts pages that equal their stored contents.
///
/// # Safety
/// The pointers are as `include/armuser/paging.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_set_resident_limit(p: *mut ArmuLinux, bytes: u64) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    (*p).inbound(Inbound::SetResidentLimit { bytes })
}

pub(crate) fn set_resident_limit(k: &mut ArmuLinux, bytes: u64) -> i32 {
    if !bytes.is_multiple_of(PAGE) {
        return ARMU_ERR_ARG;
    }
    if !k.state.source.on() {
        return ARMU_ERR_STATE;
    }
    k.state.source.limit.set(bytes / PAGE);
    k.state.source.fetch.keeps.set(bytes != 0);
    // The source is called as inside a step (to compare the pages of the lazy areas): a function of it that calls the layer on this run
    // finds the run taken.
    k.state.running.set(true);
    k.evict_at(eviction::End::Normal);
    k.state.running.set(false);
    ARMU_OK
}

/// `armu_linux_set_swap_out`: gives the run a place to write pages to, so that eviction also takes the pages that were stored to.
///
/// # Safety
/// The pointers are as `include/armuser/paging.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_set_swap_out(p: *mut ArmuLinux, swap_out: Option<ArmuSwapOutFn>, user: *mut c_void) -> i32 {
    let Some(function) = swap_out.filter(|_| !p.is_null()) else { return ARMU_ERR_ARG };
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    (*p).inbound(Inbound::SetSwapOut { swap_out: Hook { function, user } })
}

pub(crate) fn set_swap_out(k: &ArmuLinux, swap_out: Hook<ArmuSwapOutFn>) -> i32 {
    let st = &k.state.source;
    // The source of a run started from a core serves the core and no store of the embedder's.
    if !st.on() || st.has_core() {
        return ARMU_ERR_STATE;
    }
    st.swap_func.set(Some(swap_out.function));
    st.swap_user.set(swap_out.user);
    ARMU_OK
}

/// `armu_linux_page_source_totals`: what the page source of the run has done.
///
/// # Safety
/// The pointers are as `include/armuser/paging.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_page_source_totals(p: *const ArmuLinux, out: *mut ArmuPageSourceTotals) -> i32 {
    if p.is_null() || out.is_null() {
        return ARMU_ERR_ARG;
    }
    // The counts are Cells of the state the run shares with its host: reading them takes nothing of the run.
    let st = &shared_of(p).source;
    let bytes = |pages: &Cell<u64>| pages.get().saturating_mul(PAGE);
    out.write(ArmuPageSourceTotals {
        blocks: st.blocks.get(),
        resident_bytes: bytes(&st.resident),
        resident_peak_bytes: bytes(&st.peak),
        resident_limit_bytes: bytes(&st.limit),
        source_bytes: bytes(&st.away),
        pages_brought_in: st.brought_in.get(),
        pages_evicted: st.evicted.get(),
        source_calls: st.calls.get(),
        evictions_above_limit: st.above.get(),
        swap_bytes: bytes(&st.swap_away),
        pages_swapped_out: st.swapped_out.get(),
        swap_out_failures: st.swap_failures.get(),
        reserved: [0; 4],
    });
    ARMU_OK
}
