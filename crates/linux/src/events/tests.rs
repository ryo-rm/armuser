#![forbid(unsafe_code)]

use super::*;
use crate::host::Shared;
use crate::{GUEST_LO, PAGE};

fn process(test: impl FnOnce(&mut Proc)) {
    let state = Shared::new(Default::default());
    let mut p = Proc::bare(state.host(), 16 << 20, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, PAGE));
    test(&mut p);
}

#[test]
fn bad_counter_copy_still_wakes_writers() {
    process(|p| {
        let fd = p.eventfd2([7, 0, 0, 0, 0, 0]).ok().unwrap();
        let f = p.file(fd).cloned().unwrap();
        let e = f.special.as_ref().and_then(|s| if let Special::Event(e) = s { Some(e) } else { None }).unwrap();
        assert!(matches!(e.read(p, &f, (0, 8)), Err(Halt::Errno(Errno::EFAULT))));
        assert_eq!((e.count.get(), e.wakes.get()), (0, (0, 1)));
    });
}

#[test]
fn epoll_checks_the_event_before_either_descriptor_and_the_operation_last() {
    process(|p| {
        assert!(matches!(p.epoll_ctl([90, 4, 91, 0, 0, 0]), Err(Halt::Errno(Errno::EFAULT))));
        assert!(matches!(p.epoll_ctl([90, 4, 91, GUEST_LO, 0, 0]), Err(Halt::Errno(Errno::EBADF))));
        assert!(matches!(p.epoll_ctl([90, 2, 91, 0, 0, 0]), Err(Halt::Errno(Errno::EBADF))));
        assert!(matches!(p.epoll_pwait2([90, 0, 0, 1, 0, 0]), Err(Halt::Errno(Errno::EFAULT))));
    });
}

#[test]
fn parking_keeps_signalfd_interest_until_the_wait_ends() {
    process(|p| {
        let mask = 1u64 << 12;
        p.put(GUEST_LO, &mask.to_le_bytes()).unwrap();
        let fd = u64::try_from(p.test_call(74, [u64::MAX, GUEST_LO, 8, 0, 0, 0])).unwrap();
        let ep = p.epoll_create1([0; 6]).ok().unwrap();
        p.put(GUEST_LO, &1u64.to_le_bytes()).unwrap();
        assert_eq!(p.epoll_ctl([ep, 1, fd, GUEST_LO, 0, 0]).ok(), Some(0));
        assert_eq!(p.epoll_pwait([ep, GUEST_LO, 1, u64::MAX, 0, 0]).ok(), Some(0));
        assert!(matches!(p.th.wait, Wait::Poll));
        assert_eq!(p.th.timer_wait.signals, mask);
    });
}
