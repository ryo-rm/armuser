use super::*;
use crate::answer::Halt;
use crate::{GUEST_LO, PAGE};
use armuser_linux_logic::errno::Errno;

fn process(check: impl FnOnce(&mut Proc)) {
    let shared = crate::host::Shared::new(Default::default());
    let mut p = Proc::bare(shared.host(), 16 << 20, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, 2 * PAGE));
    check(&mut p);
}

#[test]
fn failed_old_timer_store_does_not_undo_the_new_timer() {
    process(|p| {
        let which = (1 << 32) | 1;
        p.put(GUEST_LO + 16, &7u64.to_le_bytes()).unwrap();
        assert_eq!(p.test_call(103, [which, GUEST_LO, u64::MAX, 0, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(102, [which, GUEST_LO + 32, 0, 0, 0, 0]), 0);
        assert_eq!(p.mem.read_u64(GUEST_LO + 48), Some(7));
        assert_eq!(p.test_call(103, [which, 0, 0, 0, 0, 0]), 0);
        assert_eq!(p.test_call(102, [which, GUEST_LO + 32, 0, 0, 0, 0]), 0);
        assert_eq!(p.mem.read_u64(GUEST_LO + 48), Some(0));
    });
}

#[test]
fn bad_capability_versions_write_the_preferred_version_before_return() {
    process(|p| {
        for write in [false, true] {
            p.put(GUEST_LO, &[0; 8]).unwrap();
            let result = if write { p.capset(GUEST_LO, 1) } else { p.capget(GUEST_LO, 1, &[]) };
            assert!(matches!(result, Err(Halt::Errno(Errno::EINVAL))));
            assert_eq!(p.mem.read_u32(GUEST_LO), Some(0x2008_0522));
        }
        p.put(GUEST_LO, &[0; 8]).unwrap();
        p.mem.guard(GUEST_LO, GUEST_LO + PAGE, 1);
        assert!(matches!(p.capget(GUEST_LO, 1, &[]), Err(Halt::Errno(Errno::EFAULT))));
        assert!(matches!(p.capset(GUEST_LO, 1), Err(Halt::Errno(Errno::EINVAL))));
    });
}

#[test]
fn the_second_timespec_is_checked_before_reporting_a_host_limit() {
    process(|p| {
        p.put(GUEST_LO, &i64::MAX.to_le_bytes()).unwrap();
        p.put(GUEST_LO + 24, &1_000_000_000i64.to_le_bytes()).unwrap();
        assert_eq!(p.test_call(88, [0, 1, GUEST_LO, 0, 0, 0]), Errno::EINVAL.negated());
        assert!(p.stopped.is_none());
        p.put(GUEST_LO + 24, &0i64.to_le_bytes()).unwrap();
        assert_eq!(p.test_call(88, [0, 1, GUEST_LO, 0, 0, 0]), 0);
        assert!(matches!(p.stopped.take(), Some((ARMU_STOP_UNIMPLEMENTED, _))));
        for off in [8, 24] {
            p.put(GUEST_LO + off, &0x3fff_fffei64.to_le_bytes()).unwrap();
        }
        assert_eq!(p.test_call(88, [0, 1, GUEST_LO, 0, 0, 0]), 0);
        assert!(p.stopped.is_none());
    });
}

#[test]
fn bad_names_precede_descriptor_and_mount_checks() {
    process(|p| {
        let bad = u64::MAX;
        assert_eq!(p.test_call(37, [bad, GUEST_LO, bad, bad, 0, 0]), Errno::ENOENT.negated());
        assert_eq!(p.test_call(276, [bad, GUEST_LO, bad, bad, 0, 0]), Errno::ENOENT.negated());
        assert_eq!(p.test_call(276, [bad, bad, bad, bad, 3, 0]), Errno::EINVAL.negated());
        p.put(GUEST_LO, b"x\0").unwrap();
        assert_eq!(p.test_call(276, [bad, GUEST_LO, bad, bad, 0, 0]), Errno::EBADF.negated());
    });
}

#[test]
fn integer_width_and_descriptor_order() {
    process(|p| {
        let hi = 1u64 << 32;
        assert_eq!(p.test_call(278, [0, 0, hi, 0, 0, 0]), 0);
        assert_eq!(p.test_call(167, [hi | 1, 12, 0, 0, 0, 0]), 0);
        assert_eq!(p.test_call(167, [hi | 2, GUEST_LO, 0, 0, 0, 0]), 0);
        assert_eq!(p.mem.read_u32(GUEST_LO), Some(12));
        assert_eq!(p.test_call(71, [0, 1, u64::MAX, 1, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(285, [0, u64::MAX, 1, u64::MAX, 1, 1]), Errno::EBADF.negated());
        assert!(p.stopped.is_none());
    });
}
