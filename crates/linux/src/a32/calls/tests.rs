use super::*;
#[test]
fn aligned_pairs_ignore_padding() {
    for pad in [0, 1, u32::MAX] {
        for low in [0, 1, 0x80000000, u32::MAX] {
            for high in [0, 1, 0x80000000, u32::MAX] {
                let mut r = [0; 16];
                r[..6].copy_from_slice(&[7, pad, low, high, high, low]);
                let x = u64::from(low) | u64::from(high) << 32;
                for nr in [193, 194, 225, 270, 341] {
                    assert_eq!(decode(nr, &r).args[1], x);
                }
                assert_eq!(decode(352, &r).args[2..4], [x, x.rotate_left(32)]);
                assert_eq!(decode(181, &r).args[3], x.rotate_left(32));
                assert_eq!(decode(266, &r).arm.unwrap().error, Some(Errno::EINVAL));
            }
        }
    }
}

// (call, argument index, register word, expected argument)
const ROWS: [(u32, usize, u32, u64); 30] = [
    (16, 2, 0, 0),
    (16, 2, 0xfffe, 0xfffe),
    (16, 2, 0xffff, 0xffff_ffff),
    (16, 2, 0x1_ffff, 0xffff_ffff),
    (16, 2, 0x1_0000, 0),
    (182, 2, 0xffff, 0xffff_ffff),
    (182, 3, 0xffff, 0xffff_ffff),
    (95, 1, 0xffff, 0xffff_ffff),
    (95, 2, 0xfffe, 0xfffe),
    (23, 0, 0xffff, 0xffff_ffff),
    (23, 0, 0x1_0001, 1),
    (70, 0, 0xffff, 0xffff_ffff),
    (70, 1, 0x1_0002, 2),
    (164, 0, 0xffff, 0xffff_ffff),
    (164, 2, 0xffff, 0xffff_ffff),
    (46, 0, 0xffff, 0xffff_ffff),
    (71, 1, 0xffff, 0xffff_ffff),
    (198, 2, 0xffff, 0xffff),
    (198, 2, 0xffff_ffff, 0xffff_ffff),
    (212, 2, 0x1_0000, 0x1_0000),
    (207, 1, 0xffff, 0xffff),
    (207, 2, 0xffff_ffff, 0xffff_ffff),
    (213, 0, 0xffff, 0xffff),
    (203, 0, 0xffff_ffff, 0xffff_ffff),
    (208, 0, 0x1_0000, 0x1_0000),
    (208, 1, 0xffff, 0xffff),
    (24, 0, 0, 0),
    (47, 0, 0, 0),
    (49, 0, 0, 0),
    (50, 0, 0, 0),
];
#[test]
fn sixteen_bit_identifiers() {
    for (nr, at, word, expected) in ROWS {
        let mut r = [0; 16];
        r[..3].fill(word);
        assert_eq!(decode(nr, &r).args[at], expected, "{nr} {at} {word:#x}");
    }
    for nr in [24, 47, 49, 50] {
        assert_eq!(decode(nr, &[0; 16]).arm.unwrap().layout, Layout::Id16, "{nr}");
    }
}

#[test]
fn sixteen_bit_getter_results() {
    let call = decode(24, &[0; 16]);
    let host = crate::host::Shared::new(Default::default());
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    for (r, expected) in [(0, 0), (1000, 1000), (0xffff, 0xffff), (0x1_0000, 65534), (0x7fff_ffff, 65534), (-1, -1), (-22, -22)] {
        assert_eq!(p.arm_finish(call, r), expected, "{r:#x}");
    }
}

#[test]
fn hostile_register_words() {
    for value in [0, 1, 0x7fff_ffff, 0x8000_0000, u32::MAX] {
        let mut regs = [value; 16];
        regs[3] = !value;
        for nr in [180, 181] {
            let a = decode(nr, &regs).args;
            assert_eq!(a[3], u64::from(value) | u64::from(value) << 32);
        }
        for nr in [300, 304, 308] {
            let slot = if nr == 300 { 2 } else { 1 };
            let expected = i64::from((value & !0x100).cast_signed()).cast_unsigned();
            assert_eq!(decode(nr, &regs).args[slot], expected);
        }
        assert_eq!(decode(302, &regs).args[3], i64::from((!value).cast_signed()).cast_unsigned());
        assert_eq!(decode(441, &regs).args[3], u64::from(!value));
    }
}

#[test]
fn arm64_compat_omits_old_getrlimit_old_select_and_get_tls() {
    for nr in [76, 82, 0xf0006] {
        let call = decode(nr, &[u32::MAX; 16]);
        assert_eq!(call.arm.unwrap().layout, Layout::Unknown);
        assert!(call.row.is_none());
    }
}

#[test]
fn eabi_table() {
    let facts = include_str!("../../../../../tests/unit/linux/arm-eabi-numbers.txt").lines().filter(|s| !s.starts_with('#'));
    let regs = core::array::from_fn(|i| 0x8000_0001u32.checked_add(u32::try_from(i).unwrap()).unwrap());
    for fact in facts {
        let [n, name, order]: [&str; 3] = fact.split_whitespace().collect::<Vec<_>>().try_into().unwrap();
        let nr = n.parse().unwrap();
        let c = decode(nr, &regs);
        let expected = operation(name);
        match name {
            "cacheflush" | "set_tls" => {
                let layout = if name == "cacheflush" { Layout::Cacheflush } else { Layout::SetTls };
                assert_eq!(c.arm.unwrap().layout, layout);
                assert_eq!(c.name(), expected);
            }
            _ => assert_eq!(c.row.unwrap().name, expected, "{name}"),
        }
        assert_eq!(Some(c.args), expected_args(&regs, order), "{name}");
    }
}
fn expected_args(regs: &[u32; 16], order: &str) -> Option<Args> {
    let mut expected_args = [0; 6];
    for (slot, arg) in expected_args.iter_mut().zip(order.bytes()) {
        *slot = match arg {
            b'a'..=b'f' => u64::from(regs[usize::from(arg.abs_diff(b'a'))]),
            b'A'..=b'F' => i64::from(regs[usize::from(arg.abs_diff(b'A'))].cast_signed()).cast_unsigned(),
            b'K' => 17,
            b'V' => 0x4111,
            b'H' => 0x80000002_80000003,
            b'J' => 0x80000004_80000003,
            b'M' => 0x80000005_80000004,
            b'Q' => 0x80000006_80000005,
            b'P' => 0x0800_0000_6000,
            b'!' => (-100i64).cast_unsigned(),
            b'L' => 0x100,
            b'R' => 0x200,
            b'0'..=b'5' => u64::from(regs[usize::from(arg.abs_diff(b'0'))]) & 0xffff,
            b'-' => 0,
            _ => return None,
        };
    }
    Some(expected_args)
}

fn operation(name: &str) -> &str {
    match name {
        "truncate64" => "truncate",
        "ftruncate64" => "ftruncate",
        "arm_fadvise64_64" => "fadvise64",
        "sync_file_range2" => "sync_file_range",
        "pipe" => "pipe2",
        "dup2" => "dup3",
        "_newselect" => "pselect6",
        "poll" => "ppoll",
        "epoll_create" => "epoll_create1",
        "epoll_wait" => "epoll_pwait",
        "signalfd" => "signalfd4",
        "eventfd" => "eventfd2",
        "pselect6_time64" => "pselect6",
        "send" => "sendto",
        "recv" => "recvfrom",
        "recvmmsg_time64" => "recvmmsg",
        "getdents" => "getdents64",
        "utimes" => "utimensat",
        "getpgrp" => "getpgid",
        "fork" => "clone",
        "vfork" => "clone",
        "open" => "openat",
        "access" => "faccessat",
        "unlink" => "unlinkat",
        "sigreturn" => "rt_sigreturn",
        "mmap2" => "mmap",
        "_llseek" => "lseek",
        "ugetrlimit" => "getrlimit",
        "fcntl64" => "fcntl",
        "stat64" | "lstat64" | "fstatat64" => "newfstatat",
        "fstat64" => "fstat",
        "fstatfs64" => "fstatfs",
        "statfs64" => "statfs",
        other => legacy_name(other),
    }
}
fn legacy_name(name: &str) -> &str {
    match name {
        "getuid32" => "getuid",
        "getgid32" => "getgid",
        "geteuid32" => "geteuid",
        "getegid32" => "getegid",
        "clock_gettime64" => "clock_gettime",
        "link" => "linkat",
        "mknod" => "mknodat",
        "chmod" => "fchmodat",
        "chown" | "lchown" | "chown32" | "lchown32" => "fchownat",
        "rename" => "renameat",
        "mkdir" => "mkdirat",
        "rmdir" => "unlinkat",
        "symlink" => "symlinkat",
        "readlink" => "readlinkat",
        "sendfile64" => "sendfile",
        "setreuid32" | "setregid32" | "getgroups32" | "setgroups32" | "fchown32" | "setresuid32" | "getresuid32" | "setresgid32" | "getresgid32"
        | "setuid32" | "setgid32" | "setfsuid32" | "setfsgid32" => name.trim_end_matches("32"),
        other => other
            .strip_suffix("_time64")
            .or_else(|| {
                other
                    .strip_suffix("64")
                    .filter(|_| matches!(other, "timer_gettime64" | "timer_settime64" | "timerfd_gettime64" | "timerfd_settime64"))
            })
            .unwrap_or(other),
    }
}

fn invoke(p: &mut Proc, nr: u32, args: [u32; 6]) -> i64 {
    let mut regs = [0; 16];
    regs[..6].copy_from_slice(&args);
    let call = decode(nr, &regs);
    p.th.call = Some(call);
    let result = p.dispatch_arm(call.original, call.args);
    p.complete_call(result);
    i64::from(p.core.arm().unwrap().r[0].cast_signed())
}

#[test]
fn llseek_copyout_follows_the_change_of_position() {
    let host = crate::host::Shared::new(Default::default());
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    assert!(p.mem.take(crate::GUEST_LO, crate::PAGE));
    p.mem.protect(crate::GUEST_LO, crate::GUEST_LO + crate::PAGE, 3);
    let out = u32::try_from(crate::GUEST_LO).unwrap();
    let fd = u32::try_from(invoke(&mut p, 385, [out, 0, 0, 0, 0, 0])).unwrap();
    assert_eq!(invoke(&mut p, 140, [fd, 1, 7, 0, 0, 0]), Errno::EFAULT.negated());
    assert_eq!(invoke(&mut p, 19, [fd, 0, 1, 0, 0, 0]), Errno::EOVERFLOW.negated());
    assert_eq!(invoke(&mut p, 140, [fd, 0, 0, out, 1, 0]), 0);
    assert_eq!(p.mem.read_u64(crate::GUEST_LO), Some(0x1_0000_0007));
    assert_eq!(invoke(&mut p, 140, [u32::MAX, 0, 0, 0, 0, 0]), Errno::EBADF.negated());
}

#[test]
fn private_calls_and_self_duplication() {
    let host = crate::host::Shared::new(Default::default());
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    assert_eq!(invoke(&mut p, 0xf0005, [u32::MAX; 6]), 0);
    assert_eq!(p.core.arm().unwrap().tpidruro, u32::MAX);
    assert_eq!(invoke(&mut p, 0xf0002, [3, 2, 0, 0, 0, 0]), Errno::EINVAL.negated());
    assert_eq!(invoke(&mut p, 0xf0002, [2, 3, 1, 0, 0, 0]), Errno::EINVAL.negated());
    assert_eq!(invoke(&mut p, 0xf0002, [3, 3, 0, 0, 0, 0]), 0);
    assert_eq!(invoke(&mut p, 63, [u32::MAX; 6]), Errno::EBADF.negated());
    assert_eq!(invoke(&mut p, 0xf0006, [0; 6]), Errno::ENOSYS.negated());
    assert!(matches!(p.abi_diagnostic.get(), Some(crate::a32::Diagnostic::UnsupportedCall(0xf0006))));
}
