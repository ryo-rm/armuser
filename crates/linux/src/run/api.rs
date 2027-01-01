use super::*;

/// Selects low placement for future eligible anonymous mappings (linux.h).
///
/// # Safety
/// The handle follows the contract of `armu_linux_set_direct_mmap` in linux.h.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_set_direct_mmap(p: *mut ArmuLinux, enabled: u32) -> i32 {
    if p.is_null() || enabled > 1 {
        return ARMU_ERR_ARG;
    }
    let state = shared_of(p);
    if state.running.get() {
        return ARMU_ERR_BUSY;
    }
    (*p).inbound(Inbound::SetDirectMmap { enabled: enabled != 0 })
}
/// `armu_linux_charged`: what the last `armu_linux_step` was charged, with `ARMU_LINUX_CALL_COST` for the host call that ended it; 0 for null.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_charged(p: *const ArmuLinux) -> u64 {
    // While the run is in progress (a host function asks) it is held by armu_linux_step, and the step has no charge yet.
    if p.is_null() || shared_of(p).running.get() {
        return 0;
    }
    (*p).charged
}

/// `armu_linux_step`: runs the guest for about `budget` instructions and fills `out` with what ended the step.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_step(p: *mut ArmuLinux, budget: u64, out: *mut ArmuLinuxOutcome) -> i32 {
    if p.is_null() || out.is_null() {
        return ARMU_ERR_ARG;
    }
    // A host function that calls this on the run it was called from finds the run taken.
    let shared = shared_of(p);
    if shared.running.replace(true) {
        return ARMU_ERR_BUSY;
    }
    // A run that has no program is not stepped (linux.h): there is no outcome of what did not begin.
    if (*p).result == 0 && (*p).procs.first().is_some_and(|q| !q.has_program()) {
        shared.running.set(false);
        return ARMU_ERR_STATE;
    }
    if let Some(after) = (*p).step_after {
        (*p).inbound(Inbound::StepAgain { after, budget });
    }
    shared.startup.set(Startup::Unavailable);
    // The list of the last return is gone (linux.h, "Fetch").
    shared.source.fetch.begin_run();
    shared.source.begin_run();
    let kind = (*p).run(budget);
    let timeout = if kind == ARMU_LINUX_WAIT { core::mem::take(&mut (*p).continuation).timeout() } else { 0 };
    (*p).step_after = StepEnd::outcome(kind);
    if let Some(first) = (*p).procs.first() {
        ((*p).eng, (*p).cpu, (*p).st) = first.machine.handles();
    }
    // With a resident limit the pages that can go are evicted here, between two steps (linux.h, "Eviction"). A step that ended asking for
    // contents keeps what it needs: what a round brought stays until the step has run.
    if shared.source.limit.get() != 0 && !shared.source.just_evicted.replace(false) {
        (*p).evict_at(if kind == ARMU_LINUX_FETCH { crate::source::End::Fetch } else { crate::source::End::Normal });
    }
    shared.running.set(false);
    out.write(outcome(&*p, kind, timeout));
    ARMU_OK
}
fn outcome(k: &ArmuLinux, kind: u32, timeout: i64) -> ArmuLinuxOutcome {
    let mut o = ArmuLinuxOutcome { kind, ..ArmuLinuxOutcome::default() };
    match kind {
        ARMU_LINUX_EXIT => o.code = k.status,
        ARMU_LINUX_SIGNAL => {
            o.signal = k.signal;
            o.pid = k.ended_pid;
            o.flags = if k.core_dumped { ARMU_LINUX_CORE_DUMPED } else { 0 };
        }
        ARMU_LINUX_STOP => {
            o.reason = k.reason;
            o.pid = k.ended_pid;
        }
        ARMU_LINUX_WAIT => o.timeout_ns = timeout,
        ARMU_LINUX_HOSTCALL => o.pid = k.hostcall.map_or(0, |e| e.pid),
        ARMU_LINUX_FETCH => {
            o.fetches = u32::try_from(k.state.source.fetch.listed_count()).unwrap_or(u32::MAX);
            o.pid = k.procs.get(k.cur).map_or(0, |p| p.pid);
        }
        _ => {}
    }
    if matches!(kind, ARMU_LINUX_EXIT | ARMU_LINUX_SIGNAL | ARMU_LINUX_STOP) {
        o.flags |= ARMU_LINUX_ENDED;
    }
    o
}

// The first call after the memory of a snapshot was written back into an instance of the same build (linux.h, "Snapshot and restore").
/// `armu_linux_after_restore`: tells a run restored from a snapshot that its host is a new one.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_after_restore(p: *mut ArmuLinux) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    // The clocks and stat of the host are called below: the run is held as armu_linux_step holds it.
    let shared = shared_of(p);
    if shared.running.replace(true) {
        return ARMU_ERR_BUSY;
    }
    (*p).inbound(Inbound::AfterRestore);
    #[cfg(target_family = "wasm")]
    if shared.replay_restore.replace(false) {
        let r = jit::restoring(p, jit::after_restore);
        shared.running.set(false);
        return r;
    }
    let r = jit::restoring(p, after_restore_held);
    shared.running.set(false);
    if r == ARMU_OK {
        // The host is another one: what the threads that wait for it were told is not what it would tell them.
        shared.notified.set(true);
    }
    r
}

#[allow(unsafe_code)]
unsafe fn after_restore_held(p: *mut ArmuLinux) -> i32 {
    if !(*p).valid_task_ids() {
        return ARMU_ERR_FORMAT;
    }
    let state = &*(*p).state;
    let Some(h) = (*p).procs.first().map(|f| f.h) else { return ARMU_ERR_ARG };
    let raw = h.clock_raw(ARMU_HOST_CLOCK_MONOTONIC);
    if raw < 0 {
        return ARMU_ERR_ARG;
    }
    if !state.monotonic_passthrough {
        state.mono_offset.set(state.mono_last.get().saturating_sub(raw));
    }
    state.epoch.set(state.epoch.get().wrapping_add(1));
    // To the guest a restore sets the clock of real time: what waits for an absolute time of that clock waits for it on the new host's.
    let (wall, mono) = (h.clock_raw(host::ARMU_HOST_CLOCK_REALTIME), h.clock(ARMU_HOST_CLOCK_MONOTONIC));
    if wall >= 0 && mono >= 0 {
        for q in (*p).procs.iter_mut() {
            timers_state::after_restore(q, wall, mono);
            for t in q.each_thread_mut() {
                if let (Some(w), Some(_)) = (t.wall, t.deadline) {
                    t.deadline = Some(mono.saturating_add(w.saturating_sub(wall)));
                }
            }
        }
    }
    // A path name of a socket is its file's inode number: a file that holds another number now is not the name any more, and one that holds the
    // number by chance would be taken for it. The run stops at the end of the next call, as for a file that cannot be opened again.
    let standing = state.sockets.try_borrow().is_ok_and(|g| {
        g.all_named_files_stand(|path| {
            let mut s = ArmuHostStat::default();
            (h.stat(path, host::ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut s) >= 0).then_some(s.ino)
        })
    });
    if !standing {
        state.stale.set(Some(RESTORE_FILE_CHANGED));
    }
    // The clients of the connections from outside are not restored with the run.
    sockets_state::inbound_state::after_restore(state);
    jit::after_restore(p)
}

// Drops the decoded code of every process (linux.h, "Snapshot and restore"): armu_code_invalidate over the guest memory of each, the host's call that
// mem.h defines, so the cpus are waited for as it waits. Nothing runs between two calls of armu_linux_step, so the code is freed at once.
/// `armu_linux_drop_code_cache`: drops the decoded code of every process, before a snapshot.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_drop_code_cache(p: *mut ArmuLinux) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    for q in (*p).procs.iter() {
        q.core.invalidate(q.mem.lo(), q.mem.size());
        // The decoded code of a lazy area is named by its own addresses, which the direct region does not cover.
        for (first, second) in q.mem.lazy_areas() {
            q.core.invalidate(first, second.abs_diff(first));
        }
    }
    ARMU_OK
}

// The host has something new for a thread that waits for it (linux.h). The count of waiting turns starts again: every thread is asked again before
// the step reports that all wait (FixNotify of proofs/sched). The call leaves a mark, which ArmuLinux::pass takes before it counts a turn.
/// `armu_linux_notify`: tells the run that the host has news for a waiting thread.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_notify(p: *mut ArmuLinux) {
    if !p.is_null() {
        shared_of(p).during_call(DuringCall::Notify);
    }
}

/// Requests the same stop as a failed page source, before the next guest turn.
///
/// # Safety
/// Called by a Wasm host import on the stepping thread with the live handle of its step.
#[cfg(target_family = "wasm")]
#[doc(hidden)]
#[allow(unsafe_code)]
pub unsafe fn host_failed(p: *mut ArmuLinux) {
    shared_of(p).during_call(DuringCall::HostFailed);
}

// The state a run shares with its host, from the handle alone: nothing of the run is read or written, so armu_linux_step may be running it (Handle).
// p is a handle of armu_linux_new that has not been freed.
#[allow(unsafe_code)]
pub(crate) unsafe fn shared_of<'a>(p: *const ArmuLinux) -> &'a HostState {
    &*core::ptr::addr_of!((*p.cast::<Handle>()).shared).read()
}

// The board of the run, from the handle alone, as shared_of reaches the state: a worker reads nothing of the run. None in a build without workers.
#[allow(unsafe_code)]
pub(super) unsafe fn board_of<'a>(p: *const ArmuLinux) -> Option<&'a RunBoard> {
    core::ptr::addr_of!((*p.cast::<Handle>()).board).read().as_ref()
}

impl ArmuLinux {
    // The board of the run, for the stepping thread (workers.rs). None in a build without workers.
    #[allow(unsafe_code)]
    pub(crate) fn board(&self) -> Option<&RunBoard> {
        // SAFETY: armu_linux_new made the board, or left it null, with the run, and armu_linux_free frees it after the run.
        unsafe { self.board.as_ref() }
    }
}

/// `armu_linux_test_board`: for the unit tests of this repository only, declared in `tests/include/linux/process.h` and in no public header;
/// no API, and any release may change it. The workers attached to the run, the slices it handed out to workers, the most slices that ran at once
/// the system calls it handled while a worker ran a slice and the faults of workers after which a thread ran its instruction again.
///
/// # Safety
/// `p` is a run of `armu_linux_new`, and the out pointers are writable.
#[doc(hidden)]
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_test_board(
    p: *const ArmuLinux,
    attached: *mut u32,
    slices: *mut u64,
    most: *mut u32,
    beside: *mut u64,
    again: *mut u64,
) {
    if p.is_null() || attached.is_null() || slices.is_null() || most.is_null() || beside.is_null() || again.is_null() {
        return;
    }
    (*attached, *slices, *most, *beside, *again) = board_of(p).map_or((0, 0, 0, 0, 0), |b| b.counts());
}

/// `armu_linux_worker_run`: lends the calling host thread to the run as a worker until `armu_linux_workers_stop`.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_worker_run(p: *mut ArmuLinux) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    board_of(p).map_or(ARMU_ERR_UNIMPL, |b| b.work())
}

/// `armu_linux_workers_attached`: the workers attached to the run.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_workers_attached(p: *const ArmuLinux) -> u32 {
    if p.is_null() {
        return 0;
    }
    board_of(p).map_or(0, |b| b.workers())
}

/// `armu_linux_workers_stop`: makes the workers of the run return.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_workers_stop(p: *mut ArmuLinux) {
    if let Some(b) = (!p.is_null()).then(|| board_of(p)).flatten() {
        b.stop();
    }
}

/// `armu_linux_message`: the text of the last `ARMU_LINUX_STOP` or `ARMU_LINUX_SIGNAL` outcome or failed `armu_linux_exec`.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_message(p: *const ArmuLinux) -> *const c_char {
    // While the run is in progress (a host function asks) it is held by armu_linux_step, and the reason it would give is not final.
    if p.is_null() || shared_of(p).running.get() {
        return c"".as_ptr();
    }
    (*p).msg.as_ptr().cast()
}
