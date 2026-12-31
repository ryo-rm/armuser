#![forbid(unsafe_code)]
use super::*;
use crate::{GUEST_LO, PAGE};

fn process(test: impl FnOnce(&mut Proc, u64, Shared)) {
    let state = crate::host::Shared::new(Default::default());
    let mut p = Proc::bare(state.host(), 16 << 20, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, PAGE));
    p.put(GUEST_LO, b"test\0").unwrap();
    let fd = mq_open(&mut p, [GUEST_LO, 0o102, 0, 0, 0, 0]).ok().unwrap();
    let (_, queue) = queue_of(&p, int(fd)).unwrap();
    test(&mut p, fd, queue);
}

#[test]
fn receive_consumes_before_copying_message_then_priority() {
    process(|p, fd, q| {
        let cost = q.borrow().charged;
        assert_eq!(mq_timedsend(p, [fd, GUEST_LO, 4, 7, 0, 0]).ok(), Some(0));
        assert!(matches!(mq_timedreceive(p, [fd, GUEST_LO + 16, 8192, 1, 0, 0]), Err(Halt::Errno(Errno::EFAULT))));
        assert_eq!(p.mem.read_array::<4>(GUEST_LO + 16), Some(*b"test"));
        assert_eq!(q.borrow().charged, cost);
        assert!(q.borrow().msgs.is_empty());
    });
}

#[test]
fn notification_stop_keeps_message_and_consumes_registration() {
    process(|p, fd, q| {
        let mut event = [0u8; 64];
        event[8] = 10;
        p.put(GUEST_LO + 16, &event).unwrap();
        assert_eq!(mq_notify(p, [fd, GUEST_LO + 16, 0, 0, 0, 0]).ok(), Some(0));
        q.borrow_mut().notify.as_mut().unwrap().pid = 999;
        assert!(matches!(mq_timedsend(p, [fd, GUEST_LO, 4, 1, 0, 0]), Err(Halt::Stop(_))));
        assert!(q.borrow().notify.is_none());
        assert_eq!((q.borrow().qsize, q.borrow().wakes), (4, (1, 0)));
    });
}

#[test]
fn failed_attribute_copy_does_not_roll_back_nonblocking() {
    process(|p, fd, _| {
        let at = GUEST_LO + 16;
        p.put(at, &u64::from(NONBLOCK).to_le_bytes()).unwrap();
        assert!(matches!(mq_getsetattr(p, [fd, at, 1, 0, 0, 0]), Err(Halt::Errno(Errno::EFAULT))));
        assert!(matches!(mq_timedreceive(p, [fd, 0, 8192, 0, 0, 0]), Err(Halt::Errno(Errno::EAGAIN))));
    });
}

#[test]
fn queue_status_reads_past_four_gib_return_eof() {
    process(|p, fd, _| {
        assert_eq!(p.test_call(62, [fd, 1 << 32, 0, 0, 0, 0]), 1 << 32);
        assert_eq!(p.test_call(63, [fd, GUEST_LO, 5, 0, 0, 0]), 0);
        assert_eq!(p.test_call(67, [fd, GUEST_LO, 5, 0, 0, 0]), 5);
        assert_eq!(p.mem.read_array(GUEST_LO), Some(*b"QSIZE"));
    });
}

#[test]
fn send_reads_the_timeout_before_checking_priority_or_descriptor() {
    process(|p, _, _| {
        assert!(matches!(mq_timedsend(p, [99, 0, 0, 32768, 1, 0]), Err(Halt::Errno(Errno::EFAULT))));
        assert!(matches!(mq_timedsend(p, [99, 0, 0, 32768, 0, 0]), Err(Halt::Errno(Errno::EINVAL))));
        p.put(GUEST_LO, &(-1_i64).to_le_bytes()).unwrap();
        assert!(matches!(mq_timedsend(p, [99, 0, 0, 7, GUEST_LO, 0]), Err(Halt::Errno(Errno::EINVAL))));
    });
}
