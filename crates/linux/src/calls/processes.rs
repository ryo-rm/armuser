// Processes and threads: creation, exit, waiting, scheduling, futexes and the introspection of the machine, and the handles of a process, of memory and
// of a lock on an open file (pidfd, memfd, flock).
// The rows of the call table (table.rs) that belong to this group, one each. The state of
// the handles is in handles_state.rs.
use super::handles_state;
use crate::syscall::*;

pub(crate) const ROWS: &[Call] = &[
    call(
        "execve",
        "stat open read close",
        &[],
        &[crate::proc::LIMIT_RELATIVE_INTERPRETER, crate::proc::LIMIT_STATIC_INTERPRETER, crate::proc::LIMIT_SETID],
        |p, a| p.execve(a[0], a[1], a[2]),
    ),
    // exit ends the calling thread, and the process when it is the last one (thread.rs).
    call("exit", "", &[], &[], |p, a| {
        p.after = After::ExitThread(((a[0] & 0xff) << 8) as i32);
        0
    }),
    call("exit_group", "", &[], &[], |p, a| {
        p.after = After::Exit(((a[0] & 0xff) << 8) as i32);
        0
    }),
    call(
        "clone",
        "",
        // The low byte, the signal the parent gets at the exit, is not a flag. A process is made by the flag sets of fork and vfork and a thread by
        // the five flags that share (proc.rs, thread.rs).
        &[bits(
            "flags",
            16,
            &[
                ("CLONE_VM", 0x100),
                ("CLONE_FS", 0x200),
                ("CLONE_FILES", 0x400),
                ("CLONE_SIGHAND", 0x800),
                ("CLONE_PIDFD", 0x1000),
                ("CLONE_VFORK", 0x4000),
                ("CLONE_THREAD", 0x10000),
                ("CLONE_SYSVSEM", 0x40000),
                ("CLONE_SETTLS", 0x80000),
                ("CLONE_PARENT_SETTID", 0x10_0000),
                ("CLONE_CHILD_CLEARTID", 0x20_0000),
                ("CLONE_DETACHED", 0x40_0000),
                ("CLONE_CHILD_SETTID", 0x100_0000),
            ],
            &[
                ("CLONE_PTRACE", 0x2000),
                ("CLONE_PARENT", 0x8000),
                ("CLONE_NEWNS", 0x20000),
                ("CLONE_UNTRACED", 0x80_0000),
                ("CLONE_NEWCGROUP", 0x200_0000),
                ("CLONE_NEWUTS", 0x400_0000),
                ("CLONE_NEWIPC", 0x800_0000),
                ("CLONE_NEWUSER", 0x1000_0000),
                ("CLONE_NEWPID", 0x2000_0000),
                ("CLONE_NEWNET", 0x4000_0000),
                ("CLONE_IO", 0x8000_0000),
            ],
        )],
        &[
            "only fork, vfork and threads",
            "a thread shares the memory, the files and the signal handlers",
            "of a process with a shared mapping",
            "of a thread in the child of a vfork",
        ],
        kernel!("clone"),
    ),
    call("clone3", "", &[], &["with set_tid"], kernel!("clone3")),
    // No process stops, so WUNTRACED, WSTOPPED and WCONTINUED report nothing. __WCLONE finds the children made with no exit signal.
    call(
        "wait4",
        "",
        &[bits(
            "options",
            16,
            &[("WNOHANG", 1), ("WUNTRACED", 2), ("WCONTINUED", 8), ("__WALL", 0x4000_0000), ("__WCLONE", 0x8000_0000)],
            &[("__WNOTHREAD", 0x2000_0000)],
        )],
        &[],
        kernel!("wait4"),
    ),
    call(
        "waitid",
        "",
        &[
            value("idtype", 10, &[("P_ALL", 0), ("P_PID", 1), ("P_PGID", 2), ("P_PIDFD", 3)], &[]),
            bits(
                "options",
                16,
                &[
                    ("WNOHANG", 1),
                    ("WSTOPPED", 2),
                    ("WEXITED", 4),
                    ("WCONTINUED", 8),
                    ("WNOWAIT", 0x0100_0000),
                    ("__WALL", 0x4000_0000),
                    ("__WCLONE", 0x8000_0000),
                ],
                &[("__WNOTHREAD", 0x2000_0000)],
            ),
        ],
        &[],
        kernel!("waitid"),
    ),
    call("setpgid", "", &[], &[], kernel!("setpgid")),
    call("getpgid", "", &[], &[], kernel!("getpgid")),
    call("getsid", "", &[], &[], kernel!("getsid")),
    call("setsid", "", &[], &[], kernel!("setsid")),
    // The exit of the thread zeroes the word at the address and wakes one waiter on it (thread.rs).
    call("set_tid_address", "", &[], &[], |p, a| {
        p.th.clear_tid = a[0];
        p.th.tid
    }),
    call(
        "futex",
        "clock",
        &[
            // FUTEX_FD left Linux in 2.6.26 and answers ENOSYS, as every number Linux does not know.
            value(
                "operation",
                10,
                &[
                    ("FUTEX_WAIT", 0),
                    ("FUTEX_WAKE", 1),
                    ("FUTEX_FD", 2),
                    ("FUTEX_REQUEUE", 3),
                    ("FUTEX_CMP_REQUEUE", 4),
                    ("FUTEX_WAKE_OP", 5),
                    ("FUTEX_WAIT_BITSET", 9),
                    ("FUTEX_WAKE_BITSET", 10),
                ],
                &[],
            ),
            // The flags that come in the same word as the operation.
            bits("flags", 10, &[("FUTEX_PRIVATE_FLAG", 128), ("FUTEX_CLOCK_REALTIME", 256)], &[]),
        ],
        &[],
        |p, a| p.futex(a),
    ),
    // The length is the size of struct robust_list_head.
    call("set_robust_list", "", &[], &[], |p, a| {
        if crate::arm_only!(a[1] != 3 * p.pointer_size(), a[1] != 24) {
            return err(ARMU_ERRNO_EINVAL);
        }
        p.th.robust = a[0];
        0
    }),
    call("getrusage", "", &[], &[], |p, a| p.getrusage(a[0], a[1])),
    call("sched_yield", "", &[], &[], |p, _| {
        p.after = After::Yield;
        0
    }),
    // A kernel older than these calls answers ENOSYS, and the C libraries go on without them.
    call("membarrier", "", &[], &[], |_, _| err(ARMU_ERRNO_ENOSYS)),
    call("rseq", "", &[], &[], |_, _| err(ARMU_ERRNO_ENOSYS)),
    call("sched_getaffinity", "", &[], &[], kernel!("sched_getaffinity")),
    call("prctl", "", &[], &[], |p, a| p.prctl(a[0], [a[1], a[2], a[3], a[4]])),
    call("sched_getscheduler", "", &[], &[], kernel!("sched_getscheduler")),
    call("sched_get_priority_max", "", &[], &[], |_, a| sched_priority(a[0], 99)),
    call("sched_get_priority_min", "", &[], &[], |_, a| sched_priority(a[0], 1)),
    call("sched_getparam", "", &[], &[], kernel!("sched_getparam")),
    call("uname", "", &[], &[], |p, a| p.uname(a[0])),
    call("getpid", "", &[], &[], |p, _| p.pid),
    call("gettid", "", &[], &[], |p, _| p.th.tid),
    call("getppid", "", &[], &[], |p, _| p.ppid),
    // GRND_NONBLOCK, GRND_RANDOM and GRND_INSECURE change nothing here: the host never blocks and its bytes are always secure.
    call("getrandom", "random", &[bits("flags", 16, &[("GRND_NONBLOCK", 1), ("GRND_RANDOM", 2), ("GRND_INSECURE", 4)], &[])], &[], |p, a| {
        p.getrandom(a[0], a[1], a[2])
    }),
    call("sysinfo", "clock", &[], &[], |p, a| p.sysinfo(a[0])),
    // Calls added to Linux after the baseline (BASELINE in table.rs). A kernel of the baseline answers ENOSYS, and so does the layer.
    absent("landlock_create_ruleset", 5, 13),
    absent("landlock_add_rule", 5, 13),
    absent("landlock_restrict_self", 5, 13),
    absent("process_mrelease", 5, 15),
    absent("futex_waitv", 5, 16),
    absent("futex_wake", 6, 7),
    absent("futex_wait", 6, 7),
    absent("futex_requeue", 6, 7),
    absent("lsm_get_self_attr", 6, 8),
    absent("lsm_set_self_attr", 6, 8),
    absent("lsm_list_modules", 6, 8),
    absent("listns", 6, 19),
    absent("rseq_slice_yield", 7, 0),
    // Administration and privilege: out of scope, each answers the errno given.
    out_of_scope("vhangup", ARMU_ERRNO_EPERM),
    out_of_scope("acct", ARMU_ERRNO_EPERM),
    out_of_scope("unshare", ARMU_ERRNO_EPERM),
    out_of_scope("kexec_load", ARMU_ERRNO_EPERM),
    out_of_scope("init_module", ARMU_ERRNO_EPERM),
    out_of_scope("delete_module", ARMU_ERRNO_EPERM),
    out_of_scope("syslog", ARMU_ERRNO_EPERM),
    out_of_scope("ptrace", ARMU_ERRNO_EPERM),
    out_of_scope("restart_syscall", ARMU_ERRNO_ENOSYS),
    out_of_scope("reboot", ARMU_ERRNO_EPERM),
    out_of_scope("sethostname", ARMU_ERRNO_EPERM),
    out_of_scope("setdomainname", ARMU_ERRNO_EPERM),
    out_of_scope("perf_event_open", ARMU_ERRNO_EPERM),
    call("setns", "", &[], &[], |p, a| err(if p.file(a[0]).is_none() { ARMU_ERRNO_EBADF } else { ARMU_ERRNO_EPERM })),
    out_of_scope("kcmp", ARMU_ERRNO_ENOSYS),
    out_of_scope("finit_module", ARMU_ERRNO_EPERM),
    out_of_scope("seccomp", ARMU_ERRNO_EINVAL),
    out_of_scope("bpf", ARMU_ERRNO_EPERM),
    out_of_scope("kexec_file_load", ARMU_ERRNO_EPERM),
    // The layer has one cpu and runs every process under SCHED_OTHER at nice 0 with the default I/O priority. A call about a process of the run
    // answers for it as for the caller (proc.rs, scheduling), and one that asks for another state is EPERM.
    call("sched_setparam", "", &[], &[], kernel!("sched_setparam")),
    call("sched_setscheduler", "", &[], &[], kernel!("sched_setscheduler")),
    call("sched_setaffinity", "", &[], &[], kernel!("sched_setaffinity")),
    call("sched_rr_get_interval", "", &[], &[], kernel!("sched_rr_get_interval")),
    call("sched_setattr", "", &[], &[], kernel!("sched_setattr")),
    call("sched_getattr", "", &[], &[], kernel!("sched_getattr")),
    // Every cpu number and node number is 0: the run has one cpu.
    call("getcpu", "", &[], &[], |p, a| getcpu(p, a[0], a[1])),
    call(
        "personality",
        "",
        // PER_LINUX32 is EINVAL as in a kernel without AArch32 (the low byte of the value decides). The bits taken change nothing here: addresses are
        // not randomized, and READ_IMPLIES_EXEC adds PROT_EXEC to no mapping.
        &[bits(
            "persona",
            16,
            &[("ADDR_NO_RANDOMIZE", 0x40000), ("ADDR_COMPAT_LAYOUT", 0x200000), ("READ_IMPLIES_EXEC", 0x400000)],
            &[("MMAP_PAGE_ZERO", 0x100000)],
        )],
        &[],
        |p, a| personality(p, a[0] as u32),
    ),
    call("ioprio_set", "", &[], &[], kernel!("ioprio_set")),
    call("ioprio_get", "", &[], &[], kernel!("ioprio_get")),
    // The robust list of the calling thread. The list of another thread is in its own thread.
    call("get_robust_list", "", &[], &[], |p, a| get_robust_list(p, a[0] as i32, a[1], a[2])),
    call(
        "execveat",
        "stat open read close",
        &[bits("flags", 16, &[("AT_EMPTY_PATH", 0x1000)], &[("AT_SYMLINK_NOFOLLOW", 0x100)])],
        &[
            "of a path relative to a directory descriptor",
            "of a descriptor whose file has no path",
            crate::proc::LIMIT_RELATIVE_INTERPRETER,
            crate::proc::LIMIT_STATIC_INTERPRETER,
            crate::proc::LIMIT_SETID,
        ],
        execveat,
    ),
    // A pidfd names a process of the run (handles_state.rs). The calls that look at other processes are answered with every process in reach.
    call("pidfd_send_signal", "", &[], &["with a siginfo"], kernel!("pidfd_send_signal")),
    call("pidfd_open", "", &[], &[], kernel!("pidfd_open")),
    call("pidfd_getfd", "", &[], &[], kernel!("pidfd_getfd")),
    // A file in memory.
    call("memfd_create", "", &[], &[], |p, a| handles_state::memfd_create(p, a[0], a[1])),
    call("flock", "", &[], &[], |p, a| handles_state::flock(p, a[0], a[1])),
];

const E2BIG: i32 = 7;
const ESRCH: i32 = 3;
// struct sched_attr of the kernel: the sizes of its first and of its latest version, and the largest a caller may pass.
const ATTR_VER0: u32 = 48;
const ATTR_SIZE: u32 = 56;
const ATTR_MAX: u32 = 4096;
// The scheduling flags the kernel knows (SCHED_FLAG_ALL), as the flags of a sched_attr.
const ATTR_FLAGS: u64 = 0x7f;
const SCHED_RESET_ON_FORK: i32 = 0x4000_0000;
// What the pinned kernel reports for a group or a user in which no process set a priority (the recording says 0x2004); one process reads 0.
const IOPRIO_DEFAULT_GROUP: i64 = 0x2004;

// Whether pid names the caller: 0, its thread id, or its process id. Any other id is a process or a thread that this call cannot see.
fn own(p: &Proc, pid: i32) -> bool {
    pid == 0 || pid as i64 == p.th.tid || pid as i64 == p.pid
}

fn sched_setparam(p: &mut Proc, pid: i32, param: u64) -> i64 {
    if param == 0 || pid < 0 {
        return err(ARMU_ERRNO_EINVAL);
    }
    let Some(priority) = p.mem.read_u32(param) else { return err(ARMU_ERRNO_EFAULT) };
    // SCHED_OTHER takes no priority but 0.
    if priority != 0 {
        err(ARMU_ERRNO_EINVAL)
    } else {
        0
    }
}

fn sched_setscheduler(p: &mut Proc, pid: i32, policy: i32, param: u64) -> i64 {
    if policy < 0 || param == 0 || pid < 0 {
        return err(ARMU_ERRNO_EINVAL);
    }
    let Some(priority) = p.mem.read_u32(param) else { return err(ARMU_ERRNO_EFAULT) };
    // The deadline policy is not one that sched_setscheduler can set; 4 and the numbers over 6 are no policy of this kernel.
    let base = policy & !SCHED_RESET_ON_FORK;
    let real_time = matches!(base, 1 | 2);
    if !matches!(base, 0 | 1 | 2 | 3 | 5) || (real_time && !(1..=99).contains(&priority)) || (!real_time && priority != 0) {
        return err(ARMU_ERRNO_EINVAL);
    }
    if policy != 0 {
        err(ARMU_ERRNO_EPERM)
    } else {
        0
    }
}

// The mask has one cpu. Only the first min(size, 8) bytes of the mask are read, so a short size is a mask padded with zeros and a long one is cut.
fn sched_setaffinity(p: &mut Proc, pid: i32, size: u32, mask: u64) -> i64 {
    let n = size.min(8) as usize;
    let mut bytes = [0u8; 8];
    if n > 0 && p.mem.read(mask, &mut bytes[..n]).is_none() {
        return err(ARMU_ERRNO_EFAULT);
    }
    if pid < 0 {
        return err(ESRCH);
    }
    // The cpu that is there is cpu 0: a mask without it names no cpu that exists.
    if bytes[0] & 1 == 0 {
        err(ARMU_ERRNO_EINVAL)
    } else {
        0
    }
}

// No policy has a time slice here: SCHED_OTHER answers 0, as it does in the pinned kernel.
fn sched_rr_get_interval(p: &mut Proc, pid: i32, ts: u64) -> i64 {
    if pid < 0 {
        return err(ARMU_ERRNO_EINVAL);
    }
    let none = [0u8; 16];
    crate::abi!(p, p.put_arm_time(ts, &none), p.put(ts, &none).map_or(err(ARMU_ERRNO_EFAULT), |()| 0))
}

// struct sched_attr, as the kernel fills it for a process of SCHED_OTHER, priority 0 and nice 0: the runtime is the base slice of the pinned kernel on one cpu,
// the clamps of utilization are not compiled in.
fn sched_getattr(p: &mut Proc, pid: i32, attr: u64, size: u32, flags: u32) -> i64 {
    if attr == 0 || pid < 0 || !(ATTR_VER0..=ATTR_MAX).contains(&size) || flags != 0 {
        return err(ARMU_ERRNO_EINVAL);
    }
    let n = size.min(ATTR_SIZE);
    let mut out = [0u8; ATTR_SIZE as usize];
    out[0..4].copy_from_slice(&n.to_le_bytes());
    out[24..32].copy_from_slice(&700_000u64.to_le_bytes());
    match out.get(..n as usize) {
        Some(bytes) if p.put(attr, bytes).is_some() => 0,
        _ => err(ARMU_ERRNO_EFAULT),
    }
}

fn sched_setattr(p: &mut Proc, pid: i32, attr: u64, flags: u32) -> i64 {
    if attr == 0 || pid < 0 {
        return err(ARMU_ERRNO_EINVAL);
    }
    if flags != 0 {
        // The call has no flags in this kernel.
        return err(ARMU_ERRNO_EINVAL);
    }
    let Some(mut size) = p.mem.read_u32(attr) else { return err(ARMU_ERRNO_EFAULT) };
    if size == 0 {
        size = ATTR_VER0;
    }
    // A size the layer cannot take is E2BIG, and the size it does know is written back.
    let too_big = |p: &mut Proc| {
        let _ = p.put(attr, &ATTR_SIZE.to_le_bytes());
        err(E2BIG)
    };
    if !(ATTR_VER0..=ATTR_MAX).contains(&size) {
        return too_big(p);
    }
    let mut kept = [0u8; ATTR_SIZE as usize];
    let known = size.min(ATTR_SIZE) as usize;
    if p.mem.read(attr, &mut kept[..known]).is_none() {
        return err(ARMU_ERRNO_EFAULT);
    }
    // What lies past the fields this layer knows must be zero: a caller that sets it asks for something this layer does not do.
    let mut at = ATTR_SIZE;
    while at < size {
        let mut chunk = [0u8; 256];
        let n = (size - at).min(256) as usize;
        if p.mem.read(attr.wrapping_add(at as u64), &mut chunk[..n]).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        if chunk[..n].iter().any(|&b| b != 0) {
            return too_big(p);
        }
        at += n as u32;
    }
    let word = |from: usize| u32::from_le_bytes([kept[from], kept[from + 1], kept[from + 2], kept[from + 3]]);
    let (policy, attr_flags, nice, priority) =
        (word(4), u64::from_le_bytes([kept[8], kept[9], kept[10], kept[11], kept[12], kept[13], kept[14], kept[15]]), word(16) as i32, word(20));
    let real_time = matches!(policy, 1 | 2);
    if !matches!(policy, 0 | 1 | 2 | 3 | 5 | 6)
        || attr_flags & !ATTR_FLAGS != 0
        || (policy != 6 && ((real_time && !(1..=99).contains(&priority)) || (!real_time && priority != 0)))
    {
        return err(ARMU_ERRNO_EINVAL);
    }
    if policy != 0 || attr_flags != 0 || nice != 0 {
        return err(ARMU_ERRNO_EPERM);
    }
    0
}

fn getcpu(p: &mut Proc, cpu: u64, node: u64) -> i64 {
    if cpu != 0 && p.put(cpu, &0u32.to_le_bytes()).is_none() {
        return err(ARMU_ERRNO_EFAULT);
    }
    if node != 0 && p.put(node, &0u32.to_le_bytes()).is_none() {
        return err(ARMU_ERRNO_EFAULT);
    }
    0
}

// The call returns the persona it replaced, or with all bits set only the persona.
fn personality(p: &mut Proc, persona: u32) -> i64 {
    let old = p.identity.persona as i64;
    if persona == u32::MAX {
        return old;
    }
    // PER_LINUX32 is a 32-bit persona, which a kernel without AArch32 refuses; the kernel looks at the low byte only.
    if persona & 0xff == 8 {
        return err(ARMU_ERRNO_EINVAL);
    }
    // A persona that is not taken stops the run: the call then returns what the run is told to ignore.
    if p.takes("personality", "persona", persona as u64) {
        p.identity.persona = persona;
    }
    old
}

// The class of an I/O priority is in bits 13 to 15, and its level in the low three bits of the data. A class of none has no level.
fn ioprio_valid(value: i32) -> bool {
    match (value as u32 >> 13) & 7 {
        0 => value & 7 == 0,
        1..=3 => true,
        _ => false,
    }
}

// Every process has the default priority, which a process reads back as 0: a set to it changes nothing, and any other value is EPERM.
fn ioprio_set(p: &mut Proc, which: i32, who: i32, value: i32) -> i64 {
    if !ioprio_valid(value) {
        return err(ARMU_ERRNO_EINVAL);
    }
    let ours = match which {
        1 if who < 0 => return err(ESRCH),
        1 => own(p, who),
        2 => who == 0 || who as i64 == p.pgid,
        3 => who == 0 || who as u32 == p.uid,
        _ => return err(ARMU_ERRNO_EINVAL),
    };
    if !ours || value != 0 {
        return err(ARMU_ERRNO_EPERM);
    }
    0
}

fn ioprio_get(p: &mut Proc, which: i32, who: i32) -> i64 {
    match which {
        1 if own(p, who) => 0,
        2 if who == 0 || who as i64 == p.pgid => IOPRIO_DEFAULT_GROUP,
        3 if who == 0 || who as u32 == p.uid => IOPRIO_DEFAULT_GROUP,
        1..=3 => err(ESRCH),
        _ => err(ARMU_ERRNO_EINVAL),
    }
}

// A call whose argument names a process: for one of the run, the answer the layer gives the caller, since every process has the same scheduling state.
pub(crate) fn scheduling(p: &mut Proc, name: &str, a: [u64; 6]) -> i64 {
    let pid = a[0] as i32;
    match name {
        "sched_getparam" => p.sched_getparam(a[0], a[1]),
        "sched_getscheduler" => p.sched_getscheduler(a[0]),
        "sched_getaffinity" => p.sched_getaffinity(a[0], a[1], a[2]),
        "sched_setparam" => sched_setparam(p, pid, a[1]),
        "sched_setscheduler" => sched_setscheduler(p, pid, a[1] as i32, a[2]),
        "sched_setaffinity" => sched_setaffinity(p, pid, a[1] as u32, a[2]),
        "sched_rr_get_interval" => sched_rr_get_interval(p, pid, a[1]),
        "sched_getattr" => sched_getattr(p, pid, a[1], a[2] as u32, a[3] as u32),
        "sched_setattr" => sched_setattr(p, pid, a[1], a[2] as u32),
        "ioprio_get" => ioprio_get(p, a[0] as i32, a[1] as i32),
        _ => ioprio_set(p, a[0] as i32, a[1] as i32, a[2] as i32),
    }
}

// The list of the calling thread: the size is the size of struct robust_list_head, and the length is written first, as the kernel does.
fn get_robust_list(p: &mut Proc, pid: i32, head: u64, size: u64) -> i64 {
    if pid < 0 {
        return err(ESRCH);
    }
    if pid != 0 && pid as i64 != p.th.tid {
        return err(ARMU_ERRNO_EPERM);
    }
    if crate::arm_only!(p.put_word(size, 3 * p.pointer_size()).is_none(), p.put(size, &24u64.to_le_bytes()).is_none()) {
        return err(ARMU_ERRNO_EFAULT);
    }
    if crate::arm_only!(p.put_word(head, p.th.robust).is_some(), p.put(head, &p.th.robust.to_le_bytes()).is_some()) {
        0
    } else {
        err(ARMU_ERRNO_EFAULT)
    }
}

fn execveat(p: &mut Proc, a: [u64; 6]) -> i64 {
    let (dirfd, flags) = (a[0] as i32, a[4] as i32);
    if flags & !(0x1000 | 0x100) != 0 {
        return err(ARMU_ERRNO_EINVAL);
    }
    if !p.takes("execveat", "flags", flags as u64) {
        return 0;
    }
    if flags & 0x1000 != 0 && p.mem.read_u8(a[1]) == Some(0) {
        return execute_descriptor(p, dirfd, a[2], a[3]);
    }
    // The directory counts only for a relative path; an unreadable path is EFAULT in execve.
    if dirfd != AT_FDCWD && p.mem.read_u8(a[1]).is_some_and(|c| c != b'/') {
        return match p.resolve(dirfd as i64, a[1]) {
            Err(e) => e,
            Ok(_) => p.limit("execveat", "of a path relative to a directory descriptor", ""),
        };
    }
    p.execve(a[1], a[2], a[3])
}

// As a kernel does, AT_EXECFN is /dev/fd/N and the thread takes the name of the file.
fn execute_descriptor(p: &mut Proc, dirfd: i32, argv: u64, envp: u64) -> i64 {
    let path = if dirfd == AT_FDCWD {
        p.cwd.path()
    } else {
        let Some(f) = u64::try_from(dirfd).ok().and_then(|fd| p.file(fd)).cloned() else { return err(ARMU_ERRNO_EBADF) };
        let path = f.path();
        let mut st = ArmuHostStat::default();
        if !f.reopen || path.is_empty() || p.h.stat(&path, 0, &mut st) < 0 || st.ino != f.ino {
            return p.limit("execveat", "of a descriptor whose file has no path", "");
        }
        path
    };
    let name = path.rsplit(|&c| c == b'/').next().unwrap_or_default().to_vec();
    let done = p.execute(path, format!("/dev/fd/{dirfd}").into_bytes(), argv, envp);
    if done >= 0 && p.execed {
        p.th.comm = [0; 16];
        for (d, s) in p.th.comm.iter_mut().take(15).zip(name) {
            *d = s;
        }
    }
    done
}
