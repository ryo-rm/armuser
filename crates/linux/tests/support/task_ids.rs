use crate::host::{ArmuHost, ArmuHostStat, ArmuHostStatfs};
use crate::proc::{Exit, FIRST_PID, MAX_TASKS, PID_LIMIT};
use crate::{
    armu_linux_after_restore, armu_linux_free, armu_linux_new, timers_state, ArmuLinux, ArmuLinuxConfig, ARMU_ERR_FORMAT, ARMU_OK, GUEST_LO,
};

mod host;

struct Run(*mut ArmuLinux);

impl Run {
    fn new() -> Self {
        let table = host::table();
        let cfg = ArmuLinuxConfig { host: &table, memory_bytes: 4 << 20, ..Default::default() };
        let mut ptr = core::ptr::null_mut();
        assert_eq!(unsafe { armu_linux_new(&cfg, &mut ptr) }, ARMU_OK);
        Self(ptr)
    }
    fn get(&mut self) -> &mut ArmuLinux {
        unsafe { &mut *self.0 }
    }
    fn restore(&mut self) -> i32 {
        unsafe { armu_linux_after_restore(self.0) }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        unsafe { armu_linux_free(self.0) }
    }
}

fn fork(k: &mut ArmuLinux) -> i64 {
    let pid = k.kernel("clone", [17, 0, 0, 0, 0, 0]).0;
    assert!(pid > 0, "fork returned {pid}");
    pid
}

fn thread(k: &mut ArmuLinux) -> i64 {
    k.kernel("clone", [0x10f00, 0, 0, 0, 0, 0]).0
}

fn syscall(k: &mut ArmuLinux, nr: u64, args: [u64; 6]) -> i64 {
    k.lending(|p| crate::arm_only!(p.dispatch::<false>(nr, args), p.dispatch(nr, args)))
}

#[test]
fn restore_rejects_invalid_process_trees() {
    let mut run = Run::new();
    let a = fork(run.get());
    let b = fork(run.get());
    assert_eq!(run.restore(), ARMU_OK);
    let mut results = Vec::new();
    for (id, parent, other_parent) in [
        (a, a, FIRST_PID),
        (a, b, a),
        (a, b + 1, FIRST_PID),
        (b, FIRST_PID, FIRST_PID),
        (0, FIRST_PID, FIRST_PID),
        (1, FIRST_PID, FIRST_PID),
        (PID_LIMIT, FIRST_PID, FIRST_PID),
    ] {
        let k = run.get();
        k.procs[1].pid = id;
        k.procs[1].th.tid = id;
        k.procs[1].ppid = parent;
        k.procs[2].ppid = other_parent;
        results.push(run.restore());
    }
    assert_eq!(results, [ARMU_ERR_FORMAT; 7]);
}

#[test]
fn restore_rejects_a_thread_with_the_no_parent_id() {
    let mut run = Run::new();
    assert!(thread(run.get()) > 0);
    run.get().procs[0].rest[0].tid = 1;
    assert_eq!(run.restore(), ARMU_ERR_FORMAT);
}

#[test]
fn restore_counts_unreaped_children_towards_the_task_limit() {
    let mut run = Run::new();
    let k = run.get();
    fork(k);
    k.exit(1, Exit::Status(0));
    let child = k.zombies.pop().unwrap();
    for _ in 1..MAX_TASKS {
        assert!(thread(k) > 0);
    }
    assert_eq!(run.restore(), ARMU_OK);
    run.get().zombies.push(child);
    assert_eq!(run.restore(), ARMU_ERR_FORMAT);
}

#[test]
fn restore_rejects_unterminated_task_names() {
    let mut run = Run::new();
    run.get().procs[0].departed_leader_comm = [b'x'; 16];
    assert_eq!(run.restore(), ARMU_ERR_FORMAT);
    run.get().procs[0].departed_leader_comm[15] = 0;
    run.get().procs[0].th.comm = [b'y'; 16];
    assert_eq!(run.restore(), ARMU_ERR_FORMAT);
    run.get().procs[0].th.comm[15] = 0;
    assert_eq!(run.restore(), ARMU_OK);
}

#[test]
fn proc_handles_do_not_follow_a_reused_tid() {
    let mut run = Run::new();
    let k = run.get();
    assert!(k.procs[0].mem.take_open(GUEST_LO, 4096));
    k.next_pid = 300;
    assert_eq!(thread(k), 300);
    let open = |k: &mut ArmuLinux, dir: i64, path: &[u8], flags| {
        k.procs[0].put(GUEST_LO, path).unwrap();
        syscall(k, 56, [dir.cast_unsigned(), GUEST_LO, flags, 0, 0, 0])
    };
    let dir = open(k, -100, b"/proc/self/task/300\0", 0);
    assert!(dir >= 0);
    let comm = open(k, dir, b"comm\0", 2);
    assert!(comm >= 0);
    k.procs[0].put(GUEST_LO, b"/proc/self/task/300\0").unwrap();
    assert_eq!(syscall(k, 49, [GUEST_LO, 0, 0, 0, 0, 0]), 0);
    k.procs[0].rotate();
    k.exit_thread(0);
    k.next_pid = 300;
    assert_eq!(thread(k), 300);
    let read = syscall(k, 63, [comm.cast_unsigned(), GUEST_LO, 16, 0, 0, 0]);
    let write = syscall(k, 64, [comm.cast_unsigned(), GUEST_LO, 1, 0, 0, 0]);
    let relative = open(k, dir, b"comm\0", 0);
    let cwd = open(k, -100, b"comm\0", 0);
    let link = open(k, -100, format!("/proc/self/fd/{comm}\0").as_bytes(), 0);
    let entries = syscall(k, 61, [dir.cast_unsigned(), GUEST_LO, 4096, 0, 0, 0]);
    assert_eq!((read, write, relative, cwd, link, entries), (-3, -3, -2, -2, -2, -2));
    assert!(open(k, -100, b"/proc/self/task/300/comm\0", 0) >= 0);
}

#[test]
fn a_thread_directory_does_not_list_the_fds_of_a_reused_pid() {
    let mut run = Run::new();
    let k = run.get();
    assert!(k.procs[0].mem.take_open(GUEST_LO, 4096));
    k.next_pid = 300;
    assert_eq!(fork(k), 300);
    k.cur = 1;
    assert_eq!(thread(k), 301);
    k.cur = 0;
    k.procs[0].put(GUEST_LO, b"/proc/300/task/301/fd\0").unwrap();
    let dir = syscall(k, 56, [(-100i64).cast_unsigned(), GUEST_LO, 0, 0, 0, 0]);
    assert!(dir >= 0);
    k.exit(1, Exit::Status(0));
    assert_eq!(k.kernel("wait4", [300, 0, 0, 0, 0, 0]).0, 300);
    k.next_pid = 300;
    assert_eq!(fork(k), 300);
    assert_eq!(syscall(k, 61, [dir.cast_unsigned(), GUEST_LO, 4096, 0, 0, 0]), -2);
}

#[test]
fn a_thread_timer_holds_its_tid_until_deleted() {
    const TIMER_CREATE: u64 = 107;
    const TIMER_SETTIME: u64 = 110;
    const TIMER_DELETE: u64 = 111;
    let mut run = Run::new();
    let k = run.get();
    k.next_pid = 300;
    assert!(k.procs[0].mem.take_open(GUEST_LO, 4096));
    k.procs[0].th.sigmask = 1 << 13;
    assert_eq!(thread(k), 300);
    let p = &mut k.procs[0];
    p.put(GUEST_LO + 8, &14u32.to_le_bytes()).unwrap();
    p.put(GUEST_LO + 12, &4u32.to_le_bytes()).unwrap(); // SIGEV_THREAD_ID
    p.put(GUEST_LO + 16, &300u32.to_le_bytes()).unwrap();
    assert_eq!(p.test_call(TIMER_CREATE, [1, GUEST_LO, GUEST_LO + 64, 0, 0, 0]), 0);
    let timer = u64::from(p.mem.read_u32(GUEST_LO + 64).unwrap());
    assert_eq!(p.test_call(TIMER_CREATE, [1, GUEST_LO, GUEST_LO + 64, 0, 0, 0]), 0);
    let other = u64::from(p.mem.read_u32(GUEST_LO + 64).unwrap());
    assert_eq!(p.timers.thread_ids().collect::<Vec<_>>(), [300]);
    p.put(GUEST_LO + 128 + 24, &1u64.to_le_bytes()).unwrap();
    let expire = |k: &mut ArmuLinux| {
        k.procs[0].rotate();
        assert_eq!(k.procs[0].test_call(TIMER_SETTIME, [timer, 0, GUEST_LO + 128, 0, 0, 0]), 0);
        timers_state::fire(&mut k.procs, i64::MAX);
        assert_eq!(syscall(k, 136, [GUEST_LO, 8, 0, 0, 0, 0]), 0); // rt_sigpending
        k.procs[0].mem.read_u64(GUEST_LO).unwrap()
    };
    assert_eq!(expire(k), 1 << 13);
    k.exit_thread(0);
    assert_eq!(run.restore(), ARMU_OK);
    let k = run.get();
    k.next_pid = 300;
    assert_eq!(thread(k), 301);
    assert_eq!(expire(k), 0);
    k.next_pid = 300;
    assert_eq!(fork(k), 302);
    assert_eq!(k.procs[0].test_call(TIMER_DELETE, [timer, 0, 0, 0, 0, 0]), 0);
    k.next_pid = 300;
    assert_eq!(k.task_id(), Some(303));
    assert_eq!(k.procs[0].test_call(TIMER_DELETE, [other, 0, 0, 0, 0, 0]), 0);
    assert_eq!(thread(k), 300);
}

#[test]
fn a_terminal_holds_the_foreground_group_after_its_last_member_is_reaped() {
    let mut run = Run::new();
    let k = run.get();
    k.state.terminals.borrow_mut().program_loaded();
    assert_eq!(k.open_stdio(24, 80), Ok(0));
    assert!(k.procs[0].mem.take_open(GUEST_LO, 4096));
    k.next_pid = 300;
    assert_eq!(fork(k), 300);
    assert_eq!(k.kernel("setpgid", [300, 0, 0, 0, 0, 0]).0, 0);
    k.procs[0].put(GUEST_LO, &300u32.to_le_bytes()).unwrap();
    assert_eq!(syscall(k, 29, [0, 0x5410, GUEST_LO, 0, 0, 0]), 0); // TIOCSPGRP
    k.exit(1, Exit::Status(0));
    assert_eq!(k.kernel("wait4", [300, 0, 0, 0, 0, 0]).0, 300);
    k.next_pid = 300;
    let next = fork(k);
    assert_eq!(k.kernel("setpgid", [next.cast_unsigned(), 0, 0, 0, 0, 0]).0, 0);
    assert!(!k.pty_foreground());
    assert_eq!(next, 301);
}
