use crate::host::{ArmuHost, ArmuHostSockDiag, ArmuHostSockEmit, ArmuHostSockRows, HostState, Shared};
use crate::{Proc, ARMU_STOP_UNIMPLEMENTED, GUEST_LO, PAGE};
use armuser_linux_logic::errno::Errno;
use core::ffi::c_void;

#[cfg(not(target_family = "wasm"))]
mod retry;

const NAME: u64 = GUEST_LO + 128;
const LEN: u64 = GUEST_LO + 8;
const DATA: u64 = GUEST_LO + PAGE;
const OUTSIDE: [u8; 16] = [2, 0, 0, 80, 192, 0, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0];

fn process(table: ArmuHost, test: impl FnOnce(&mut Box<Proc>)) {
    let host = Shared::new(HostState { table, ..Default::default() });
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, 20 * PAGE));
    test(&mut p);
}

fn socket(p: &mut Proc, family: u64, kind: u64) -> u64 {
    u64::try_from(p.test_call(198, [family, kind, 0, 0, 0, 0])).unwrap()
}

fn pair(p: &mut Proc, kind: u64) -> (u64, u64) {
    assert_eq!(p.test_call(199, [1, kind, 0, GUEST_LO, 0, 0]), 0);
    (u64::from(p.mem.read_u32(GUEST_LO).unwrap()), u64::from(p.mem.read_u32(GUEST_LO + 4).unwrap()))
}

fn socket_error(p: &mut Proc, fd: u64) -> i32 {
    p.put(LEN, &4u32.to_le_bytes()).unwrap();
    assert_eq!(p.test_call(209, [fd, 1, 4, DATA, LEN, 0]), 0);
    p.mem.read_u32(DATA).unwrap().cast_signed()
}

fn restored(test: impl FnOnce(&mut Proc, u64)) {
    extern "C" fn connect(_: *mut c_void, _: u32, _: *const u8, _: usize) -> i32 {
        42
    }
    extern "C" fn status(_: *mut c_void, _: i32) -> i32 {
        0
    }
    extern "C" fn shutdown(_: *mut c_void, _: i32, _: u32) -> i32 {
        0
    }
    process(ArmuHost { connect: Some(connect), connect_status: Some(status), shutdown: Some(shutdown), ..Default::default() }, |p| {
        let fd = socket(p, 2, 0x801);
        p.put(NAME, &OUTSIDE).unwrap();
        assert_eq!(p.test_call(203, [fd, NAME, 16, 0, 0, 0]), Errno::EINPROGRESS.negated());
        assert_eq!(socket_error(p, fd), 0);
        let epoch = &p.h.state().epoch;
        epoch.set(epoch.get().wrapping_add(1));
        test(p, fd);
    });
}

#[test]
fn recvmmsg_reads_the_timeout_before_rejecting_the_descriptor() {
    process(Default::default(), |p| {
        let call = |p: &mut Proc, at| p.test_call(243, [u64::MAX, 0, 1, 0, at, 0]);
        assert_eq!(call(p, 1), Errno::EFAULT.negated());
        p.put(DATA, &(-1i64).to_le_bytes()).unwrap();
        assert_eq!(call(p, DATA), Errno::EINVAL.negated());
        assert_eq!(call(p, 0), Errno::EBADF.negated());
    });
}

#[test]
fn repeated_nonblocking_connect_leaves_the_reset_for_so_error() {
    restored(|p, fd| {
        assert_eq!(p.test_call(203, [fd, NAME, 16, 0, 0, 0]), 0);
        assert_eq!(socket_error(p, fd), Errno::ECONNRESET.get());
        assert_eq!(socket_error(p, fd), 0);
    });
}

#[test]
fn tcp_maxseg_detects_a_reset_before_reading_the_length() {
    for (length, error) in [(LEN, Errno::EINVAL), (0, Errno::EFAULT)] {
        restored(|p, fd| {
            p.put(LEN, &u32::MAX.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(209, [fd, 6, 2, DATA, length, 0]), error.negated());
            p.put(LEN, &16u32.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(205, [fd, NAME, LEN, 0, 0, 0]), Errno::ENOTCONN.negated());
            assert_eq!(socket_error(p, fd), Errno::ECONNRESET.get());
        });
    }
}

#[test]
fn so_error_and_tcp_info_validate_the_length_before_probing_the_host() {
    for (level, option) in [(1, 4), (6, 11)] {
        restored(|p, fd| {
            p.put(LEN, &u32::MAX.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(209, [fd, level, option, DATA, LEN, 0]), Errno::EINVAL.negated());
            p.put(LEN, &16u32.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(205, [fd, NAME, LEN, 0, 0, 0]), 0);
            assert_eq!(socket_error(p, fd), Errno::ECONNRESET.get());
        });
    }
}

fn stopped_receive(p: &mut Proc, fd: u64, family: u8, size: u32) {
    for call in [212, 207] {
        p.put(NAME, &[0xff; 32]).unwrap();
        p.put(GUEST_LO, &NAME.to_le_bytes()).unwrap();
        p.put(LEN, &32u32.to_le_bytes()).unwrap();
        p.put(GUEST_LO + 32, &DATA.to_le_bytes()).unwrap();
        p.put(GUEST_LO + 40, &24u64.to_le_bytes()).unwrap();
        p.put(GUEST_LO + 48, &u32::MAX.to_le_bytes()).unwrap();
        let args = if call == 207 { [fd, DATA, 1, 0, NAME, LEN] } else { [fd, GUEST_LO, 0, 0, 0, 0] };
        assert_eq!(p.test_call(call, args), 0);
        assert!(matches!(p.stopped.take(), Some((ARMU_STOP_UNIMPLEMENTED, _))));
        assert_eq!(p.mem.read_u32(LEN), Some(size));
        let mut expected = vec![0; usize::try_from(size).unwrap()];
        expected[0] = family;
        assert_eq!(p.mem.read_vec(NAME, u64::from(size)), Some(expected));
        if call == 212 {
            assert_eq!(p.mem.read_u64(GUEST_LO + 40), Some(0));
            assert_eq!(p.mem.read_u32(GUEST_LO + 48), Some(0));
        }
    }
}

#[test]
fn stopped_udp_receive_reports_the_wildcard_sender() {
    process(ArmuHost::EMPTY, |p| {
        let fd = socket(p, 2, 2);
        stopped_receive(p, fd, 2, 16);
    });
}

#[test]
fn stopped_netlink_receive_reports_the_kernel_sender() {
    process(ArmuHost::EMPTY, |p| {
        let fd = socket(p, 16, 2);
        stopped_receive(p, fd, 16, 12);
    });
}

#[test]
fn stopped_host_receive_reports_the_sender() {
    extern "C" fn open(_: *mut c_void, _: u32) -> i32 {
        42
    }
    extern "C" fn send(_: *mut c_void, _: i32, _: *const u8, _: usize, _: *const c_void, _: usize) -> i32 {
        1
    }
    extern "C" fn receive(_: *mut c_void, _: i32, _: *mut u8, _: usize, _: *mut c_void, _: usize) -> i32 {
        Errno::ENOSYS.get().saturating_neg()
    }
    process(ArmuHost { open_datagram: Some(open), sendto: Some(send), recvfrom: Some(receive), ..Default::default() }, |p| {
        let fd = socket(p, 2, 2);
        p.put(NAME, &OUTSIDE).unwrap();
        assert_eq!(p.test_call(206, [fd, DATA, 1, 0, NAME, 16]), 1);
        stopped_receive(p, fd, 2, 16);
    });
}

#[test]
fn oversized_seqpacket_send_restores_the_reset_and_its_epoll_edge() {
    process(ArmuHost::EMPTY, |p| {
        let (a, b) = pair(p, 5);
        assert_eq!(p.test_call(206, [a, DATA, 1, 0, 0, 0]), 1);
        assert_eq!(p.test_call(57, [b, 0, 0, 0, 0, 0]), 0);
        let ep = u64::try_from(p.test_call(20, [0; 6])).unwrap();
        p.put(DATA, &0x8000_0001u32.to_le_bytes()).unwrap();
        assert_eq!(p.test_call(21, [ep, 1, a, DATA, 0, 0]), 0);
        let wait = [ep, DATA, 1, 0, 0, 0];
        assert_eq!(p.test_call(22, wait), 1);
        assert_eq!(p.test_call(22, wait), 0);
        assert_eq!(p.test_call(206, [a, DATA, 212_961, 0, 0, 0]), Errno::EMSGSIZE.negated());
        assert_eq!(p.test_call(22, wait), 1);
        assert_eq!(socket_error(p, a), Errno::ECONNRESET.get());
    });
}

#[test]
fn socketpair_fault_leaves_both_descriptors_free() {
    process(ArmuHost::EMPTY, |p| {
        let charged = p.h.state().charged.get();
        p.mem.guard(DATA, DATA + PAGE, 1);
        assert_eq!(p.test_call(199, [1, 1, 0, DATA, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.h.state().charged.get(), charged);
        assert_eq!(pair(p, 1), (0, 1));
    });
}

fn message(p: &mut Proc, at: u64, n: u64) {
    let iov = at.checked_add(256).unwrap();
    p.put(at.checked_add(16).unwrap(), &iov.to_le_bytes()).unwrap();
    p.put(at.checked_add(24).unwrap(), &1u64.to_le_bytes()).unwrap();
    p.put(iov, &DATA.to_le_bytes()).unwrap();
    p.put(iov.checked_add(8).unwrap(), &n.to_le_bytes()).unwrap();
}

fn rights_message(p: &mut Proc, fd: u64) -> u64 {
    let msg = GUEST_LO + 32;
    message(p, msg, 1);
    p.put(msg + 32, &NAME.to_le_bytes()).unwrap();
    p.put(msg + 40, &24u64.to_le_bytes()).unwrap();
    p.put(NAME, &20u64.to_le_bytes()).unwrap();
    p.put(NAME + 8, &[1, 0, 0, 0, 1, 0, 0, 0]).unwrap();
    p.put(NAME + 16, &fd.to_le_bytes()).unwrap();
    msg
}

fn fill_socket(p: &mut Proc, kind: u64, a: u64) -> u64 {
    let n = if kind == 1 {
        65_536u64
    } else {
        p.put(DATA, &1u32.to_le_bytes()).unwrap();
        assert_eq!(p.test_call(208, [a, 1, 7, DATA, 4, 0]), 0);
        4096
    };
    assert_eq!(p.test_call(206, [a, DATA, n, 0, 0, 0]), n.cast_signed());
    n
}

fn blocked_rights(kind: u64, call: u64, after_close: impl FnOnce(&mut Proc, u64)) {
    process(ArmuHost::EMPTY, |p| {
        let (a, b) = pair(p, kind);
        let n = fill_socket(p, kind, a);
        let (fd, peer) = pair(p, 1);
        p.put(DATA, &17u64.to_le_bytes()).unwrap();
        assert_eq!(p.test_call(206, [peer, DATA, 8, 0, 0, 0]), 8);
        let msg = rights_message(p, fd);
        let args = [a, msg, u64::from(call == 269), 0, 0, 0];
        assert_eq!(p.test_call(call, args), 0);
        assert!(matches!(core::mem::take(&mut p.after), crate::After::Block));
        let other = p.machine.new_cpu().unwrap();
        p.rest.push_back(crate::thread::Thread::new(2, other));
        p.rotate();
        assert_eq!(p.test_call(57, [fd, 0, 0, 0, 0, 0]), 0);
        after_close(p, fd);
        crate::syscall::calls::passing_state::sweep(core::slice::from_ref(p), p.h.state());
        assert_eq!(p.test_call(207, [b, DATA, n, 0, 0, 0]), n.cast_signed());
        p.rotate();
        assert_eq!(p.test_call(call, args), 1);
        p.rotate();
        p.put(NAME, &[0xff; 24]).unwrap();
        assert_eq!(p.test_call(212, [b, msg, 0, 0, 0, 0]), 1);
        let passed = u64::from(p.mem.read_u32(NAME + 16).unwrap());
        assert_eq!(p.test_call(63, [passed, DATA, 8, 0, 0, 0]), 8);
        assert_eq!(p.mem.read_u64(DATA), Some(17));
    });
}

#[test]
fn blocked_stream_send_keeps_rights_across_close() {
    for call in [211, 269] {
        blocked_rights(1, call, |_, _| {});
    }
}

#[test]
fn blocked_packet_send_keeps_rights_across_reuse() {
    for call in [211, 269] {
        blocked_rights(5, call, |p, fd| {
            assert_eq!(p.test_call(19, [23, 0, 0, 0, 0, 0]), fd.cast_signed());
        });
    }
}

fn restart_signal(p: &mut Proc) {
    p.core.set_pc(GUEST_LO);
    p.core.set_sp(GUEST_LO + 20 * PAGE);
    p.sigactions[10][..8].copy_from_slice(&NAME.to_le_bytes());
    p.sigactions[10][8..16].copy_from_slice(&0x1000_0000u64.to_le_bytes());
    let info = crate::proc::SigInfo { code: 0, pid: 0, status: 0, tail: None, fault: None };
    assert!(p.enter_handler(10, &info).unwrap());
    p.rt_sigreturn();
    assert!(matches!(core::mem::take(&mut p.after), crate::After::Resume));
}

#[test]
fn restarting_before_any_byte_releases_the_saved_rights() {
    process(ArmuHost::EMPTY, |p| {
        let (a, _) = pair(p, 1);
        assert_eq!(p.test_call(206, [a, DATA, 65_536, 0, 0, 0]), 65_536);
        let fd = u64::try_from(p.test_call(19, [0; 6])).unwrap();
        let msg = rights_message(p, fd);
        let charged = p.h.state().charged.get();
        assert_eq!(p.test_call(211, [a, msg, 0, 0, 0, 0]), 0);
        assert!(matches!(core::mem::take(&mut p.after), crate::After::Block));
        assert!(p.h.state().charged.get() > charged);
        restart_signal(p);
        assert_eq!(p.core.pc(), GUEST_LO);
        assert_eq!(p.h.state().charged.get(), charged);
    });
}

#[test]
fn a_signal_completes_the_partial_sendmmsg_element_once() {
    for slot in [0, 1] {
        process(ArmuHost::EMPTY, |p| {
            let (a, b) = pair(p, 1);
            let vec = GUEST_LO + 32;
            let at = vec + 64 * slot;
            message(p, vec, 1);
            message(p, at, 65_537);
            p.core.set_x(0, a);
            assert_eq!(p.test_call(269, [a, vec, slot + 1, 0, 0, 0]), 0);
            assert!(matches!(core::mem::take(&mut p.after), crate::After::Block));
            restart_signal(p);
            assert_eq!(p.core.pc(), GUEST_LO + 4);
            assert_eq!(p.core.x(0), slot + 1);
            assert_eq!(p.mem.read_u32(at + 56), Some(u32::try_from(65_536 - slot).unwrap()));
            assert_eq!(p.test_call(207, [b, DATA, 65_537, 0x40, 0, 0]), 65_536);
            assert_eq!(p.test_call(207, [b, DATA, 1, 0x40, 0, 0]), Errno::EAGAIN.negated());
        });
    }
}

#[test]
fn a_send_wakes_the_file_named_by_the_low_descriptor_word() {
    process(ArmuHost::EMPTY, |p| {
        let fd = socket(p, 2, 2);
        let ep = u64::try_from(p.test_call(20, [0; 6])).unwrap();
        p.put(DATA, &0x8000_0004u32.to_le_bytes()).unwrap();
        assert_eq!(p.test_call(21, [ep, 1, fd, DATA, 0, 0]), 0);
        let wait = [ep, DATA, 1, 0, 0, 0];
        assert_eq!(p.test_call(22, wait), 1);
        assert_eq!(p.test_call(22, wait), 0);
        p.put(NAME, &[2, 0, 31, 65, 127, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(p.test_call(206, [1 << 32 | fd, DATA, 1, 0, NAME, 16]), 1);
        assert_eq!(p.test_call(22, wait), 1);
        assert_eq!(p.test_call(22, wait), 0);
    });
}

extern "C" fn diagnostic_listener(_: *mut c_void, family: u8, rows: &mut ArmuHostSockRows, emit: ArmuHostSockEmit) -> i32 {
    let mut row = ArmuHostSockDiag {
        size: u32::try_from(size_of::<ArmuHostSockDiag>()).unwrap_or_default(),
        family,
        kind: 1,
        state: 10,
        inode: 12345,
        name_len: 4,
        name: [0; 108],
    };
    row.name[..4].copy_from_slice(b"\0a\0b");
    emit(rows, Some(&row))
}

fn diag_reply(p: &mut Proc, q: &[u32]) -> i64 {
    p.put(NAME, &q.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>()).unwrap();
    assert_eq!(p.test_call(206, [0, NAME, 40, 0, 0, 0]), 40);
    p.test_call(207, [0, DATA, PAGE, 64, 0, 0])
}

#[test]
fn unix_diag_dumps_guest_and_host_names_and_refuses_other_requests() {
    for kind in [2, 3] {
        process(ArmuHost { sock_diag: Some(diagnostic_listener), ..Default::default() }, |p| {
            let fd = p.test_call(198, [16, kind, 4, 0, 0, 0]);
            assert_eq!(fd, 0);
            let guest = socket(p, 1, 2);
            p.put(NAME, b"\x01\0\0xyz").unwrap();
            assert_eq!(p.test_call(200, [guest, NAME, 6, 0, 0, 0]), 0);
            let mut query = [40u32, 0x3010014, 42, 0, 1, u32::MAX, 0, 1, u32::MAX, u32::MAX];
            assert_eq!(diag_reply(p, &query), 80);
            assert_eq!(p.mem.read_u32(DATA + 4), Some(0x20014));
            assert_eq!(p.mem.read_u32(DATA + 8), Some(42));
            assert_eq!(p.mem.read_u32(DATA + 16), Some(0x070201));
            assert_ne!(p.mem.read_u32(DATA + 20), Some(0));
            assert_eq!(p.mem.read_u32(DATA + 32), Some(8));
            assert_eq!(p.mem.read_vec(DATA + 36, 4).unwrap(), b"\0xyz");
            assert_eq!(p.mem.read_u32(DATA + 56), Some(0x0a0101));
            assert_eq!(p.mem.read_u32(DATA + 60), Some(12345));
            assert_eq!(p.mem.read_vec(DATA + 76, 4).unwrap(), b"\0a\0b");
            assert_eq!(p.test_call(207, [0, DATA, PAGE, 64, 0, 0]), 20);
            assert_eq!(p.mem.read_u32(DATA + 4), Some(0x20003));
            query[5] = 1 << 10;
            query[7] = 0;
            assert_eq!(diag_reply(p, &query), 32);
            assert_eq!(p.mem.read_u32(DATA + 20), Some(12345));
            assert_eq!(p.test_call(207, [0, DATA, PAGE, 64, 0, 0]), 20);
            for (kind, family) in [(20, 2), (18, 1)] {
                query[1] = 0x3010000 | kind;
                query[4] = family;
                assert_eq!(diag_reply(p, &query), 60);
                assert_eq!(p.mem.read_u32(DATA + 4), Some(2));
                assert_eq!(p.mem.read_u32(DATA + 8), Some(42));
            }
        });
    }
}

#[test]
fn unix_diag_receives_whole_records_across_datagrams() {
    extern "C" fn list(_: *mut c_void, family: u8, rows: &mut ArmuHostSockRows, emit: ArmuHostSockEmit) -> i32 {
        for inode in 1..=300 {
            let row = ArmuHostSockDiag {
                size: u32::try_from(size_of::<ArmuHostSockDiag>()).unwrap_or_default(),
                family,
                kind: 1,
                state: 7,
                inode,
                name_len: 0,
                name: [0; 108],
            };
            let result = emit(rows, Some(&row));
            if result != 0 {
                return result;
            }
        }
        0
    }
    process(ArmuHost { sock_diag: Some(list), ..Default::default() }, |p| {
        assert_eq!(p.test_call(198, [16, 3, 4, 0, 0, 0]), 0);
        let query = [40u32, 0x3010014, 42, 0, 1, u32::MAX, 0, 0, u32::MAX, u32::MAX];
        p.put(NAME, &query.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>()).unwrap();
        assert_eq!(p.test_call(206, [0, NAME, 40, 0, 0, 0]), 40);
        let mut inodes = Vec::new();
        loop {
            let n = u64::try_from(p.test_call(207, [0, DATA, 8192, 64, 0, 0])).unwrap();
            if n == 20 {
                assert_eq!(p.mem.read_u32(DATA + 4), Some(0x20003));
                break;
            }
            assert!(n > 0 && n.is_multiple_of(32));
            for at in (0..n).step_by(32) {
                inodes.push(p.mem.read_u32(DATA + at + 20).unwrap());
            }
        }
        inodes.sort_unstable();
        assert_eq!(inodes, (1..=300).collect::<Vec<_>>());
    });
}
