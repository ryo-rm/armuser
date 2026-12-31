use super::*;
use crate::host::Shared;
use crate::proc::{Job, StopSignal};
use crate::{GUEST_LO, PAGE};

fn process(test: impl FnOnce(&mut Proc)) {
    let host = Shared::new(Default::default());
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, PAGE));
    test(&mut p);
}

#[test]
fn cancellation_crosses_queues_even_without_delivery() {
    process(|p| {
        let tid = p.th.tid;
        let user = Instance::user(0, 1, 2);
        post(p, tid, 20, user);
        post(p, tid, 20, Instance::timer([0; 16]));
        post(p, 0, 19, user);
        assert!(queued(p));
        p.job = Job::Stopped(StopSignal::checked(19).unwrap());
        generate(p, 0, 18, None);
        assert!(matches!(p.job, Job::Running));
        assert!(!queued(p));
        assert_eq!(next(p, u64::MAX), None);
        post(p, 0, 18, user);
        generate(p, tid, 22, None);
        assert_eq!(next(p, u64::MAX), None);
        generate(p, 0, 9, None);
        generate(p, 0, 18, None);
        assert!(matches!(p.job, Job::Killed));
    });
}

#[test]
fn thread_then_fault_then_lowest_and_fifo() {
    process(|p| {
        let tid = p.th.tid;
        let user = Instance::user(0, 1, 2);
        let later = Instance::user(0, 3, 4);
        for sig in [1, 11, 32] {
            post(p, 0, sig, user);
        }
        post(p, 0, 32, later);
        post(p, tid, 64, user);
        for sig in [64, 11, 1, 32] {
            assert_eq!(take(p, u64::MAX), Some((sig, user)));
        }
        assert_eq!(take(p, u64::MAX), Some((32, later)));
        assert!(!queued(p));
    });
}

#[test]
fn signal_file_fault_after_a_complete_record_consumes_both() {
    process(|p| {
        let mask = 3u64;
        p.put(GUEST_LO, &mask.to_le_bytes()).unwrap();
        let fd = p.test_call(74, [u64::MAX, GUEST_LO, 8, 0, 0, 0]);
        assert!(fd >= 0);
        for sig in [1, 2] {
            post(p, 0, sig, Instance::user(0, 1, 2));
        }
        assert_eq!(p.test_call(63, [fd.cast_unsigned(), GUEST_LO + PAGE - 128, 256, 0, 0, 0]), 128);
        assert_eq!(p.pending, 0);
    });
}

#[test]
fn signal_file_checks_the_mask_before_flags_and_fd() {
    process(|p| {
        let bad = u64::MAX - 1;
        assert_eq!(p.test_call(74, [bad, 1, 7, 1, 0, 0]), Errno::EINVAL.negated());
        assert_eq!(p.test_call(74, [bad, 1, 8, 1, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(74, [bad, GUEST_LO, 8, 1, 0, 0]), Errno::EINVAL.negated());
        assert_eq!(p.test_call(74, [bad, GUEST_LO, 8, 0, 0, 0]), Errno::EBADF.negated());
        assert!(p.stopped.is_none());
    });
}

#[test]
fn suspension_saves_the_original_mask_once() {
    process(|p| {
        p.th.sigmask = 5;
        assert_eq!(p.test_call(133, [GUEST_LO, 8, 0, 0, 0, 0]), 0);
        assert_eq!(p.th.sigmask, 0);
        assert_eq!(p.test_call(133, [1, 7, 0, 0, 0, 0]), 0);
        assert_eq!(frame_mask(p), Some(5));
        assert_eq!(frame_mask(p), None);
    });
}
