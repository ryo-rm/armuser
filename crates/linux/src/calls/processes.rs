#![forbid(unsafe_code)]
// Cross-process calls run once the scheduler has recovered the peer list.
use super::handles_state;
use crate::answer::{Answer, Halt};
use crate::syscall::*;
use armuser_linux_logic::args::{int, uint, Args};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::Buffer;
use armuser_linux_logic::processes::{exit_status, unshare, ExecFlags};
use Named::{By, Bytes, Sized};
mod schedule;
pub(crate) use schedule::scheduling;

// The raw affinity syscalls take an unsigned int for the mask length.
const AFFINITY: &[Named] = &[By(|p, &[_, len, addr, ..]| p.mem.name(addr, u64::from(uint(len))))];

pub(crate) const ROWS: &[Call] = &[
    typed(
        "execve",
        "stat open read close",
        &[],
        &[crate::proc::LIMIT_RELATIVE_INTERPRETER, crate::proc::LIMIT_STATIC_INTERPRETER, crate::proc::LIMIT_SETID],
        &[Named::By(|p, a| p.name_execve(a[0], a[1], a[2]))],
        Proc::execve,
    ),
    typed("exit", "", &[], &[], &[By(|p, _| p.name_thread_leaves())], |p, [code, ..]| {
        p.after = After::ExitThread(exit_status(code));
        Ok(0)
    }),
    typed("exit_group", "", &[], &[], &[By(|p, _| p.name_process_leaves())], |p, [code, ..]| {
        p.after = After::Exit(exit_status(code));
        Ok(0)
    }),
    typed(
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
        &[Bytes(2, 4), Bytes(4, 4)],
        kernel!("clone"),
    ),
    typed("clone3", "", &[], &["with set_tid"], &[Sized(0, 1, 1), crate::fetch::CLONE3], kernel!("clone3")),
    // __WCLONE finds the children made with no exit signal.
    typed(
        "wait4",
        "",
        &[bits(
            "options",
            16,
            &[("WNOHANG", 1), ("WUNTRACED", 2), ("WCONTINUED", 8), ("__WALL", 0x4000_0000), ("__WCLONE", 0x8000_0000)],
            &[("__WNOTHREAD", 0x2000_0000)],
        )],
        &[],
        &[Bytes(1, 4), Bytes(3, 144)],
        kernel!("wait4"),
    ),
    typed(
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
        &[Bytes(2, 128), Bytes(4, 144)],
        kernel!("waitid"),
    ),
    typed("setpgid", "", &[], &[], &[], kernel!("setpgid")),
    typed("getpgid", "", &[], &[], &[], kernel!("getpgid")),
    typed("getsid", "", &[], &[], &[], kernel!("getsid")),
    typed("setsid", "", &[], &[], &[], kernel!("setsid")),
    // The exit of the thread zeroes the word at the address and wakes one waiter on it (thread.rs).
    typed("set_tid_address", "", &[], &[], &[Bytes(0, 4)], |p, [clear, ..]| {
        p.th.clear_tid = clear;
        Ok(p.th.tid.cast_unsigned())
    }),
    typed(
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
        &[crate::fetch::FUTEX],
        Proc::futex,
    ),
    // The length is the size of struct robust_list_head.
    typed("set_robust_list", "", &[], &[], &[], Proc::set_robust_list),
    typed("getrusage", "", &[], &[], &[Bytes(1, 144)], |p, [who, addr, ..]| p.getrusage(int(who), addr)),
    typed("sched_yield", "", &[], &[], &[], |p, _| {
        p.after = After::Yield;
        Ok(0)
    }),
    typed("membarrier", "", &[], &[], &[], |_, _| Err(Errno::ENOSYS.into())),
    typed("rseq", "", &[], &[], &[Sized(0, 1, 1)], |_, _| Err(Errno::ENOSYS.into())),
    typed("sched_getaffinity", "", &[], &[], AFFINITY, kernel!("sched_getaffinity")),
    typed("prctl", "", &[], &[], &[crate::fetch::PRCTL], |p, [op, a, b, c, d, _]| p.prctl(int(op), [a, b, c, d])),
    typed("sched_getscheduler", "", &[], &[], &[], kernel!("sched_getscheduler")),
    typed("sched_get_priority_max", "", &[], &[], &[], |_, [policy, ..]| sched_priority(int(policy), 99)),
    typed("sched_get_priority_min", "", &[], &[], &[], |_, [policy, ..]| sched_priority(int(policy), 1)),
    typed("sched_getparam", "", &[], &[], &[Bytes(1, 4)], kernel!("sched_getparam")),
    typed("uname", "", &[], &[], &[Bytes(0, 390)], |p, [at, ..]| p.uname(at)),
    typed("getpid", "", &[], &[], &[], |p, _| Ok(p.pid.cast_unsigned())),
    typed("gettid", "", &[], &[], &[], |p, _| Ok(p.th.tid.cast_unsigned())),
    typed("getppid", "", &[], &[], &[], |p, _| Ok(p.ppid.cast_unsigned())),
    typed(
        "getrandom",
        "random",
        &[bits("flags", 16, &[("GRND_NONBLOCK", 1), ("GRND_RANDOM", 2), ("GRND_INSECURE", 4)], &[])],
        &[],
        &[Sized(0, 1, 1)],
        |p, [addr, len, flags, ..]| p.getrandom(Buffer { addr, len }, uint(flags)),
    ),
    typed("sysinfo", "clock", &[], &[], &[Bytes(0, 112)], |p, [at, ..]| p.sysinfo(at)),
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
    out_of_scope("vhangup", Errno::EPERM.get()),
    out_of_scope("acct", Errno::EPERM.get()),
    typed("unshare", "", &[], &[], &[], |p, args| {
        unshare(args, p.threads())?;
        Ok(0)
    }),
    out_of_scope("kexec_load", Errno::EPERM.get()),
    out_of_scope("init_module", Errno::EPERM.get()),
    out_of_scope("delete_module", Errno::EPERM.get()),
    out_of_scope("syslog", Errno::EPERM.get()),
    out_of_scope("ptrace", Errno::EPERM.get()),
    out_of_scope("restart_syscall", Errno::ENOSYS.get()),
    out_of_scope("reboot", Errno::EPERM.get()),
    out_of_scope("sethostname", Errno::EPERM.get()),
    out_of_scope("setdomainname", Errno::EPERM.get()),
    out_of_scope("perf_event_open", Errno::EPERM.get()),
    typed("setns", "", &[], &[], &[], |p, [fd, kind, ..]| {
        let f = p.file(u64::from(uint(fd))).ok_or(Errno::EBADF)?;
        if matches!(f.special, Some(Special::Pid(_))) && int(kind) != 0 {
            return Err(Errno::EPERM.into());
        }
        Err(Errno::EINVAL.into())
    }),
    out_of_scope("kcmp", Errno::ENOSYS.get()),
    out_of_scope("finit_module", Errno::EPERM.get()),
    out_of_scope("seccomp", Errno::EINVAL.get()),
    out_of_scope("bpf", Errno::EPERM.get()),
    out_of_scope("kexec_file_load", Errno::EPERM.get()),
    // The layer has one cpu and runs every process under SCHED_OTHER at nice 0 with the default I/O priority. A call about a process of the run
    // answers for it as for the caller (proc.rs, scheduling), and one that asks for another state is EPERM.
    typed("sched_setparam", "", &[], &[], &[Bytes(1, 4)], kernel!("sched_setparam")),
    typed("sched_setscheduler", "", &[], &[], &[Bytes(2, 4)], kernel!("sched_setscheduler")),
    typed("sched_setaffinity", "", &[], &[], AFFINITY, kernel!("sched_setaffinity")),
    typed("sched_rr_get_interval", "", &[], &[], &[Bytes(1, crate::fetch::TIMESPEC)], kernel!("sched_rr_get_interval")),
    typed("sched_setattr", "", &[], &[], &[Bytes(1, 56)], kernel!("sched_setattr")),
    typed("sched_getattr", "", &[], &[], &[By(|p, &[_, addr, n, ..]| p.mem.name(addr, u64::from(uint(n).min(56))))], kernel!("sched_getattr")),
    // Every cpu number and node number is 0: the run has one cpu.
    typed("getcpu", "", &[], &[], &[Bytes(0, 4), Bytes(1, 4)], getcpu),
    typed(
        "personality",
        "",
        // PER_LINUX32 is EINVAL as in a kernel without AArch32 (the low byte of the value decides). The bits taken change nothing here: addresses are
        // not randomized, and READ_IMPLIES_EXEC adds PROT_EXEC to no mapping.
        &[bits(
            "persona",
            16,
            &[
                ("SHORT_INODE", 0x1000000),
                ("WHOLE_SECONDS", 0x2000000),
                ("ADDR_NO_RANDOMIZE", 0x40000),
                ("ADDR_COMPAT_LAYOUT", 0x200000),
                ("READ_IMPLIES_EXEC", 0x400000),
            ],
            &[("MMAP_PAGE_ZERO", 0x100000)],
        )],
        &[],
        &[],
        personality,
    ),
    typed("ioprio_set", "", &[], &[], &[], kernel!("ioprio_set")),
    typed("ioprio_get", "", &[], &[], &[], kernel!("ioprio_get")),
    typed("get_robust_list", "", &[], &[], crate::arm_only!(&[By(crate::a32::name_robust)], &[Bytes(1, 8), Bytes(2, 8)]), Proc::get_robust_list),
    typed(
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
        &[Named::By(|p, a| p.name_execve(a[1], a[2], a[3]))],
        execveat,
    ),
    // A pidfd names a process of the run (handles_state.rs). The calls that look at other processes are answered with every process in reach.
    typed("pidfd_send_signal", "", &[], &["with a siginfo"], &[Named::Bytes(2, 128)], kernel!("pidfd_send_signal")),
    typed("pidfd_open", "", &[], &[], &[], kernel!("pidfd_open")),
    typed("pidfd_getfd", "", &[], &[], &[], kernel!("pidfd_getfd")),
    // A file in memory.
    typed("memfd_create", "", &[], &[], &[Named::Str(0)], handles_state::memfd_create),
    typed("flock", "", &[], &[], &[], handles_state::flock),
];

fn getcpu(p: &mut Proc, [cpu, node, ..]: Args) -> Answer {
    for addr in [cpu, node] {
        if addr != 0 {
            p.put(addr, &0u32.to_le_bytes()).ok_or(Errno::EFAULT)?;
        }
    }
    Ok(0)
}

// The call returns the persona it replaced, or with all bits set only the persona.
fn personality(p: &mut Proc, [raw, ..]: Args) -> Answer {
    let persona = uint(raw);
    let old = u64::from(p.identity.persona);
    if persona == u32::MAX {
        return Ok(old);
    }
    // PER_LINUX32 is a 32-bit persona, which a kernel without AArch32 refuses; the kernel looks at the low byte only.
    if persona & 0xff == 8 {
        return Err(Errno::EINVAL.into());
    }
    // A persona that is not taken stops the run: the call then returns what the run is told to ignore.
    let flags = if matches!(persona & 0xff, 6 | 16) { persona & !0xff } else { persona };
    match Proc::check_arg("personality", "persona", u64::from(flags)) {
        Ok(()) => p.identity.persona = persona,
        Err(halt) => {
            p.halt(halt);
        }
    }
    Ok(old)
}

fn execveat(p: &mut Proc, [fd, path, argv, envp, raw, _]: Args) -> Answer {
    let dirfd = int(fd);
    let flags = ExecFlags::parse(u64::from(uint(raw))).ok_or(Errno::EINVAL)?;
    Proc::check_arg("execveat", "flags", u64::from(flags.bits()))?;
    if flags.contains(ExecFlags::EMPTY_PATH) && p.mem.read_u8(path) == Some(0) {
        return execute_descriptor(p, dirfd, [argv, envp]);
    }
    if dirfd != AT_FDCWD && p.mem.read_u8(path).is_some_and(|c| c != b'/') {
        p.resolve(i64::from(dirfd), path).map_err(Halt::from_error)?;
        return Err(p.limit_halt("execveat", "of a path relative to a directory descriptor", ""));
    }
    p.execve([path, argv, envp, 0, 0, 0])
}

fn execute_descriptor(p: &mut Proc, dirfd: i32, args: [u64; 2]) -> Answer {
    let path = if dirfd == AT_FDCWD {
        p.cwd.path()
    } else {
        let f = u64::try_from(dirfd).ok().and_then(|fd| p.file(fd)).cloned().ok_or(Errno::EBADF)?;
        let path = f.path();
        let mut st = ArmuHostStat::default();
        if !f.reopen || path.is_empty() || p.h.stat(&path, 0, &mut st) < 0 || st.ino != f.ino {
            return Err(p.limit_halt("execveat", "of a descriptor whose file has no path", ""));
        }
        path
    };
    let name = path.rsplit(|&c| c == b'/').next().unwrap_or_default().to_vec();
    let done = p.execute(path, format!("/dev/fd/{dirfd}").into_bytes(), args);
    // A named stop used to return zero here, including after an earlier successful exec.
    if matches!(done, Ok(_) | Err(Halt::Stop(_))) && p.execed {
        p.th.comm = [0; 16];
        for (d, s) in p.th.comm.iter_mut().take(15).zip(name) {
            *d = s;
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GUEST_LO;

    #[test]
    fn size_precedes_head_and_cpu_precedes_node() -> Result<(), i32> {
        let state = Shared::new(Default::default());
        let mut p = Proc::new(state.host(), 16 << 20, 0, 0, 32)?;
        assert!(p.mem.take(GUEST_LO, crate::PAGE));
        assert_eq!(p.test_call(100, [1 << 42, 1, GUEST_LO, 0, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.mem.read_u64(GUEST_LO), Some(24));
        assert_eq!(p.test_call(168, [GUEST_LO, 1, 0, 0, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.mem.read_u32(GUEST_LO), Some(0));
        Ok(())
    }

    #[test]
    fn int_arguments_ignore_the_upper_word_and_named_stop_keeps_persona() {
        let state = Shared::new(Default::default());
        let mut p = Proc::bare(state.host(), 16 << 20, 0, 0, 32).unwrap();
        let high = 1 << 42;
        assert_eq!(p.test_call(97, [high, 0, 0, 0, 0, 0]), 0);
        assert_eq!(p.test_call(167, [high | 1, 9, 0, 0, 0, 0]), 0);
        assert_eq!(p.th.pdeathsig, 9);
        assert_eq!(p.test_call(167, [1, high | 9, 0, 0, 0, 0]), Errno::EINVAL.negated());
        p.identity.persona = 0x40000;
        assert_eq!(p.test_call(92, [0x100000, 0, 0, 0, 0, 0]), 0x40000);
        assert_eq!(p.identity.persona, 0x40000);
        assert!(p.stopped.is_some());
    }
}
