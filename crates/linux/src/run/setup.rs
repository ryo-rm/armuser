use super::*;

/// `armu_linux_new`: a run for the configuration, with no program yet.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_new(cfg: *const ArmuLinuxConfig, out: *mut *mut ArmuLinux) -> i32 {
    if out.is_null() {
        return ARMU_ERR_ARG;
    }
    *out = core::ptr::null_mut();
    if cfg.is_null() {
        return ARMU_ERR_ARG;
    }
    let (cfg, table) = match read_config(cfg) {
        Ok(read) => read,
        Err(r) => return r,
    };
    let mut cfg = cfg;
    (cfg.memory_bytes, cfg.code_chunk_insns) = match geometry(&cfg) {
        Ok(g) => g,
        Err(r) => return r,
    };
    let cwd = (!cfg.cwd.is_null()).then(|| CStr::from_ptr(cfg.cwd).to_bytes().to_vec());
    if cwd.as_ref().is_some_and(|d| !d.starts_with(b"/") || byte_count(d.len()) >= syscall::PATH_MAX) {
        return ARMU_ERR_ARG;
    }
    let mut groups: Vec<u32> = (0..usize::try_from(cfg.groups_len).unwrap_or(0)).map(|i| cfg.groups.add(i).read_unaligned()).collect();
    groups.sort_unstable();
    if groups.last() == Some(&u32::MAX) {
        return ARMU_ERR_ARG;
    }
    let state = match host_state(&cfg, table) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match make_handle(&cfg, state, groups, cwd) {
        Ok(p) => {
            *out = p;
            ARMU_OK
        }
        Err(r) => r,
    }
}
fn geometry(cfg: &ArmuLinuxConfig) -> Result<(u64, u32), i32> {
    let size = if cfg.memory_bytes != 0 { cfg.memory_bytes } else { ARMU_LINUX_MEMORY_BYTES_DEFAULT };
    if !size.is_multiple_of(65536) || !(ARMU_LINUX_MEMORY_BYTES_MIN..=ARMU_LINUX_MEMORY_BYTES_MAX).contains(&size) || usize::try_from(size).is_err() {
        return Err(ARMU_ERR_ARG);
    }
    // The engine of every process is made with it: one that the core refuses is refused here, before anything is allocated.
    let code_chunk_insns = if cfg.code_chunk_insns != 0 { cfg.code_chunk_insns } else { ARMU_LINUX_CODE_CHUNK_INSNS_DEFAULT };
    if cfg.first_touch_frames > touch::MAX_FRAMES || cfg.exact_budget > 1 || armuser_core::__private::engine::Geo::new(code_chunk_insns).is_none() {
        return Err(ARMU_ERR_ARG);
    }
    // The region ends where the addresses of 48 bits end.
    if cfg.hostcall_region_size > hostcall::REGION_MAX
        || cfg.direct_mmap > 1
        || cfg.monotonic_passthrough > 1
        || cfg.processors > MAX_PROCESSORS
        || i64::try_from(cfg.profile_period).is_err()
        || usize::try_from(cfg.profile_limit).is_err()
        || (cfg.profile_period != 0 && (1..864).contains(&cfg.profile_limit))
        || u64::from(cfg.groups_len) > syscall::calls::identity_state::MAX_GROUPS
    {
        return Err(ARMU_ERR_ARG);
    }

    Ok((size, code_chunk_insns))
}
fn host_state(cfg: &ArmuLinuxConfig, table: ArmuHost) -> Result<Shared, i32> {
    let profiler = match cfg.profile_period {
        0 => None,
        period => match profile::new_profile(period, cfg.profile_limit) {
            Some(p) => Some(p),
            None => return Err(ARMU_ERR_NOMEM),
        },
    };
    let state = Shared::new(HostState {
        table,
        #[cfg(target_family = "wasm")]
        replay_limit: core::cell::Cell::new(u64::MAX),
        reported_memory_bytes: cfg.reported_memory_bytes,
        monotonic_passthrough: cfg.monotonic_passthrough == 1,
        ..HostState::default()
    });
    state.touch.borrow_mut().frames = cfg.first_touch_frames;
    *state.profile.borrow_mut() = profiler;
    state.profile_period.set(cfg.profile_period);
    state.hostcall_region_size.set(cfg.hostcall_region_size);
    state.direct_mmap.set(cfg.direct_mmap == 1);
    state.host_devices.set(cfg.host_devices == 1);
    state.processors.set(cfg.processors.max(1));
    state.inos.set(3); // 1 to 3 name the standard streams in the links of their descriptors
    if !state.monotonic_passthrough {
        state.start_ns.set(state.host().clock(host::ARMU_HOST_CLOCK_MONOTONIC).max(0));
    }

    Ok(state)
}
fn make_handle(cfg: &ArmuLinuxConfig, state: Shared, groups: Vec<u32>, cwd: Option<Vec<u8>>) -> Result<*mut ArmuLinux, i32> {
    #[cfg(all(target_family = "wasm", target_os = "unknown"))]
    let blocks = guest::blocks::Run::new();
    let mut first = Proc::new(state.host(), cfg.memory_bytes, cfg.uid, cfg.gid, cfg.code_chunk_insns)?;
    if !syscall::calls::identity_state::set_groups(&mut first, groups) {
        return Err(ARMU_ERR_NOMEM);
    }
    // A WebAssembly build without shared memory attaches no worker (linux.h), so its runs have no board.
    let board = if cfg!(all(target_family = "wasm", not(armuser_shared_memory))) {
        core::ptr::null()
    } else {
        Box::into_raw(Box::<RunBoard>::default()).cast_const()
    };
    let mut run = initial_run(
        first,
        state,
        cfg,
        #[cfg(all(target_family = "wasm", target_os = "unknown"))]
        blocks,
    );
    run.board = board;
    run.cwd = cwd;
    let shared = run.state.as_ptr();

    Ok(Box::into_raw(Box::new(Handle { run, shared, board })).cast())
}
pub(super) fn initial_run(
    first: Box<Proc>,
    state: Shared,
    cfg: &ArmuLinuxConfig,
    #[cfg(all(target_family = "wasm", target_os = "unknown"))] blocks: guest::blocks::Run,
) -> ArmuLinux {
    let (eng, cpu, st) = first.machine.handles();
    ArmuLinux {
        host: core::ptr::addr_of!(state.table),
        eng,
        cpu,
        st,
        #[cfg(all(target_family = "wasm", target_os = "unknown"))]
        _blocks: blocks,
        procs: vec![first],
        cur: 0,
        zombies: Vec::new(),
        next_pid: proc::FIRST_PID + 1,
        tasks: proc::TaskStats { created: 1, last_pid: proc::FIRST_PID },
        waiting: 0,
        ran_pid: 0,
        calls: 0,
        turn_ran: 0,
        charged: 0,
        exact: cfg.exact_budget != 0,
        wait_for_signal: false,
        profile: cfg.profile_period != 0,
        continuation: Continuation::Select,
        step_after: None,
        detail: None,
        hostcall: None,
        result: 0,
        status: 0,
        signal: 0,
        core_dumped: false,
        reason: 0,
        ended_pid: 0,
        msg: [0; 256],
        board: core::ptr::null(),
        lent: 0,
        refund: 0,
        cwd: None,
        state,
    }
}

// No structure of any version is longer.
const SIZE_LIMIT: usize = 65536;
// Where each member of the configuration after size ends: a smaller structure ends at one of these, or inside a member.
const CONFIG_MEMBER_ENDS: [usize; 21] = [
    core::mem::offset_of!(ArmuLinuxConfig, code_chunk_insns).saturating_add(4),
    core::mem::offset_of!(ArmuLinuxConfig, host).saturating_add(core::mem::size_of::<usize>()),
    core::mem::offset_of!(ArmuLinuxConfig, memory_bytes).saturating_add(8),
    core::mem::offset_of!(ArmuLinuxConfig, uid).saturating_add(4),
    core::mem::offset_of!(ArmuLinuxConfig, gid).saturating_add(4),
    core::mem::offset_of!(ArmuLinuxConfig, first_touch_frames).saturating_add(4),
    core::mem::offset_of!(ArmuLinuxConfig, exact_budget).saturating_add(4),
    core::mem::offset_of!(ArmuLinuxConfig, hostcall_region_size).saturating_add(8),
    core::mem::offset_of!(ArmuLinuxConfig, processors).saturating_add(4),
    core::mem::offset_of!(ArmuLinuxConfig, reserved).saturating_add(4),
    core::mem::offset_of!(ArmuLinuxConfig, profile_period).saturating_add(8),
    core::mem::offset_of!(ArmuLinuxConfig, profile_limit).saturating_add(8),
    core::mem::offset_of!(ArmuLinuxConfig, direct_mmap).saturating_add(8),
    core::mem::offset_of!(ArmuLinuxConfig, host_devices).saturating_add(4),
    core::mem::offset_of!(ArmuLinuxConfig, reserved2).saturating_add(4),
    core::mem::offset_of!(ArmuLinuxConfig, cwd).saturating_add(core::mem::size_of::<usize>()),
    core::mem::offset_of!(ArmuLinuxConfig, groups).saturating_add(core::mem::size_of::<usize>()),
    core::mem::offset_of!(ArmuLinuxConfig, groups_len).saturating_add(4),
    core::mem::offset_of!(ArmuLinuxConfig, reserved3).saturating_add(4),
    core::mem::offset_of!(ArmuLinuxConfig, reported_memory_bytes).saturating_add(8),
    core::mem::offset_of!(ArmuLinuxConfig, monotonic_passthrough).saturating_add(8),
];
// The configuration and the host table of a caller, each read as far as its own size member says and no further (linux.h, armu_linux_config). A
// structure shorter than this library's is that of an older caller, and the members it lacks keep their defaults: zero in the configuration, null
// in the table. A longer one is that of a newer caller: its configuration is taken if what this library does not know is zero, and the functions of
// its table that this library does not know are never called. Err is the ARMU_ERR_* code.
#[allow(unsafe_code)]
unsafe fn read_config(cfg: *const ArmuLinuxConfig) -> Result<(ArmuLinuxConfig, ArmuHost), i32> {
    let from = cfg.cast::<u8>();
    let size = usize::try_from(from.cast::<u32>().read_unaligned()).map_err(|_| ARMU_ERR_SIZE)?;
    let whole = core::mem::size_of::<ArmuLinuxConfig>();
    // A size inside a member would read half of it; below 4 there is no size.
    if !(4..=SIZE_LIMIT).contains(&size) || (size < whole && size != 4 && !CONFIG_MEMBER_ENDS.contains(&size)) {
        return Err(ARMU_ERR_SIZE);
    }
    let c = members(from, size);
    if c.host.is_null() || c.reserved != 0 || c.reserved2 != 0 || c.reserved3 != 0 || (c.groups_len != 0 && c.groups.is_null()) {
        return Err(ARMU_ERR_ARG);
    }
    for at in whole..size {
        if from.add(at).read() != 0 {
            return Err(ARMU_ERR_SIZE);
        }
    }
    let table = host_table(&c)?;
    Ok((c, table))
}
#[allow(unsafe_code)]
unsafe fn members(from: *const u8, size: usize) -> ArmuLinuxConfig {
    let mut c = ArmuLinuxConfig::default();
    // A member is read when the caller's structure holds all of it.
    macro_rules! member {
        ($name:ident) => {{
            let at = core::mem::offset_of!(ArmuLinuxConfig, $name);
            if at.saturating_add(core::mem::size_of_val(&c.$name)) <= size {
                c.$name = core::ptr::read_unaligned(from.add(at).cast());
            }
        }};
    }
    member!(code_chunk_insns);
    member!(host);
    member!(memory_bytes);
    member!(uid);
    member!(gid);
    member!(first_touch_frames);
    member!(exact_budget);
    member!(hostcall_region_size);
    member!(processors);
    member!(reserved);
    member!(profile_period);
    member!(profile_limit);
    member!(direct_mmap);
    member!(host_devices);
    member!(reserved2);
    member!(cwd);
    member!(groups);
    member!(groups_len);
    member!(reserved3);
    member!(reported_memory_bytes);
    member!(monotonic_passthrough);
    c
}
#[allow(unsafe_code)]
unsafe fn host_table(c: &ArmuLinuxConfig) -> Result<ArmuHost, i32> {
    let from = c.host.cast::<u8>();
    let size = usize::try_from(from.cast::<u32>().read_unaligned()).map_err(|_| ARMU_ERR_SIZE)?;
    // The table begins with size and reserved, and what follows is whole function pointers: a size is 4, 8 or 8 and some of them.
    let pointer = core::mem::size_of::<usize>();
    let head = core::mem::offset_of!(ArmuHost, user);
    if !(4..=SIZE_LIMIT).contains(&size) || (size != 4 && size != head && (size < head || !size.abs_diff(head).is_multiple_of(pointer))) {
        return Err(ARMU_ERR_SIZE);
    }
    let mut table = ArmuHost::EMPTY;
    core::ptr::copy_nonoverlapping(from, core::ptr::addr_of_mut!(table).cast(), size.min(core::mem::size_of::<ArmuHost>()));
    // A flag that forwards to a function the table lacks would answer every request of every device with a made-up errno.
    if table.reserved != 0 || !table.complete() || c.host_devices > 1 || (c.host_devices == 1 && table.ioctl.is_none()) {
        return Err(ARMU_ERR_ARG);
    }
    Ok(table)
}

/// `armu_linux_free`: frees a run and everything it holds.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_free(p: *mut ArmuLinux) {
    // A host function that frees the run it was called from would take it from under its own call: the call is ignored, and the caller frees the run
    // after armu_linux_step has returned.
    if p.is_null() || shared_of(p).running.get() {
        return;
    }
    // A worker still attached reaches the board, and may run a cpu of the run: the call is ignored until every worker has left (linux.h).
    if board_of(p).is_some_and(|b| b.workers() != 0) {
        return;
    }
    // The drop calls the host's close for each open file: marked as running, the run refuses a host function that would free or run it again
    // while it is half taken apart. The state goes last (ArmuLinux::state), so the mark outlives every file; nothing reads it afterwards.
    shared_of(p).running.set(true);
    // Each process closes its files and frees its engine before its guest memory. The board goes after them: no worker runs a cpu by then (linux.h).
    // The pointer the handle holds, not one made from a reference (board_of), which could not free the board.
    let board = core::ptr::addr_of!((*p.cast::<Handle>()).board).read();
    #[cfg(armuser_sched_trace)]
    trace::flush(p);
    let state = &(*p).state;
    syscall::calls::passing_state::abandon(state);
    state.ipc.borrow_mut().drop_segments();
    drop(Box::from_raw(p.cast::<Handle>()));
    #[cfg(armuser_sched_trace)]
    share_log::flush();
    if !board.is_null() {
        drop(Box::from_raw(board.cast_mut()));
    }
}
