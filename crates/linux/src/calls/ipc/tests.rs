use super::*;
use crate::host::Shared;
use crate::{GUEST_LO, PAGE};

fn process(test: impl FnOnce(&mut Proc)) {
    let host = Shared::new(Default::default());
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, PAGE));
    test(&mut p);
}

#[test]
fn setting_an_attribute_copies_the_name_and_value_before_descriptor_lookup() {
    process(|p| {
        p.put(GUEST_LO, b"user.a\0").unwrap();
        let bad = u64::MAX;
        assert_eq!(p.test_call(7, [bad, 1, 1, 65537, 4, 0]), Errno::EINVAL.negated());
        assert_eq!(p.test_call(7, [bad, 1, 1, 65537, 1 << 32, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(7, [bad, GUEST_LO, 1, 65537, 0, 0]), Errno::E2BIG.negated());
        assert_eq!(p.test_call(7, [bad, GUEST_LO, 1, 1, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(7, [bad, GUEST_LO, 1, 0, 0, 0]), Errno::EBADF.negated());
        assert_eq!(p.test_call(16, [bad, 1, 0, 0, 0, 0]), Errno::EBADF.negated());
    });
}

#[test]
fn message_fault_consumes_only_a_destructive_read() {
    process(|p| {
        let id = p.test_call(186, [0, 0o600, 0, 0, 0, 0]).cast_unsigned();
        p.put(GUEST_LO, &1u64.to_le_bytes()).unwrap();
        assert_eq!(p.test_call(189, [id, GUEST_LO, 8, 0, 0, 0]), 0);
        let mut receive = |flags| p.test_call(188, [id, 1, 8, 0, flags | IPC_NOWAIT, 0]);
        assert_eq!(receive(MSG_COPY), Errno::EFAULT.negated());
        assert_eq!(receive(0), Errno::EFAULT.negated());
        assert_eq!(receive(0), Errno::ENOMSG.negated());
    });
}

#[test]
fn permissions_and_operation_order_do_not_hide_a_fault() {
    process(|p| {
        for nr in [187, 195] {
            assert_eq!(p.test_call(nr, [0, 1, 1, 0, 0, 0]), Errno::EFAULT.negated());
            assert_eq!(p.test_call(nr, [u64::MAX, 1, 1, 0, 0, 0]), Errno::EINVAL.negated());
        }
        assert_eq!(p.test_call(191, [0, 0, 1, 1, 0, 0]), Errno::EINVAL.negated());
        assert_eq!(p.test_call(191, [0, 0, 16, 32768, 0, 0]), Errno::ERANGE.negated());
        assert_eq!(p.test_call(191, [u64::MAX, 0, 16, 32768, 0, 0]), Errno::EINVAL.negated());
        assert_eq!(p.test_call(193, [u64::MAX, 1, 501, 0, 0, 0]), Errno::EINVAL.negated());
        assert_eq!(p.test_call(193, [0, 1, 501, 0, 0, 0]), Errno::E2BIG.negated());
        assert_eq!(p.test_call(193, [0, 1, 500, 0, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(188, [0, 0, 0, 0, MSG_COPY | 1, 0]), Errno::EINVAL.negated());
        assert!(p.stopped.is_none());
    });
}

#[test]
fn semop_publishes_the_batch_only_on_success() {
    process(|p| {
        let id = p.test_call(190, [0, 1, 0o600, 0, 0, 0]).cast_unsigned();
        for (last, flags, result, want) in [
            (32767i16, 0u16, Errno::ERANGE.negated(), 0),
            (-2, 0o4000, Errno::EAGAIN.negated(), 0),
            (0, 0o4000, Errno::EAGAIN.negated(), 0),
            (1, 0, 0, 2),
        ] {
            let mut buf = [0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            buf[8..10].copy_from_slice(&last.to_le_bytes());
            buf[10..].copy_from_slice(&flags.to_le_bytes());
            p.put(GUEST_LO, &buf).unwrap();
            assert_eq!(p.test_call(193, [id, GUEST_LO, 2, 0, 0, 0]), result);
            assert_eq!(p.test_call(191, [id, 0, 12, 0, 0, 0]), want);
        }
    });
}

#[test]
fn operations_stop_before_timeout_and_waiter_replacement() {
    process(|p| {
        let id = p.test_call(190, [0, 1, 0o600, 0, 0, 0]).cast_unsigned();
        p.put(GUEST_LO, &[0, 0, 255, 255, 0, 0]).unwrap();
        assert_eq!(p.test_call(193, [id, GUEST_LO, 1, 0, 0, 0]), 0);
        assert_eq!(p.test_call(191, [id, 0, 14, 0, 0, 0]), 1);
        p.put(GUEST_LO, &[0, 0, 255, 255, 0, 16]).unwrap();
        assert_eq!(p.test_call(192, [id, GUEST_LO, 1, 1, 0, 0]), 0);
        assert!(p.stopped.is_some());
        assert_eq!(p.h.state().ipc.borrow().semaphores.waiters.len(), 1);
    });
}

#[test]
fn detach_finds_later_views_after_a_hole() {
    process(|p| {
        let id = p.test_call(194, [0, 3 * PAGE, 0o600, 0, 0, 0]).cast_unsigned();
        let at = p.test_call(196, [id, 0, 0, 0, 0, 0]);
        assert!(at > 0);
        let base = at.cast_unsigned();
        assert_eq!(p.test_call(196, [id, base, 0, 0, 0, 0]), Errno::EINVAL.negated());
        assert_eq!(p.sys_munmap(base + PAGE, PAGE), 0);
        assert_eq!(p.test_call(195, [id, 0, 0, 0, 0, 0]), 0);
        assert_eq!(p.test_call(197, [base, 0, 0, 0, 0, 0]), 0);
        assert_eq!(p.test_call(197, [base, 0, 0, 0, 0, 0]), Errno::EINVAL.negated());
        assert_eq!(p.test_call(195, [id, 2, GUEST_LO, 0, 0, 0]), Errno::EINVAL.negated());
    });
}

#[test]
fn getpid_returns_the_signed_low_word_even_in_the_errno_range() {
    process(|p| {
        let id = p.test_call(190, [0, 1, 0o600, 0, 0, 0]).cast_unsigned();
        for (pid, expected) in [(0xffff_f001, -4095), (0xffff_ffff, -1), (0x1_0000_0001, 1)] {
            p.pid = pid;
            assert_eq!(p.test_call(191, [id, 0, 16, 1, 0, 0]), 0);
            assert_eq!(p.test_call(191, [id, 0, 11, 0, 0, 0]), expected);
            assert!(p.stopped.is_none());
        }
    });
}
