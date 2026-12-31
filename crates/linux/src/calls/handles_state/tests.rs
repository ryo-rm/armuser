use super::super::identity_state::{set_limit, RLIMIT_NOFILE};
use crate::host::Shared;
use crate::{Proc, GUEST_LO, PAGE};
use armuser_linux_logic::errno::Errno;

fn process(test: impl FnOnce(&mut Proc)) {
    let host = Shared::new(Default::default());
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, PAGE * 2));
    test(&mut p);
}

#[test]
fn a_refused_upgrade_releases_the_shared_lock() {
    process(|p| {
        assert_eq!(p.test_call(59, [GUEST_LO, 0, 0, 0, 0, 0]), 0);
        let rd = u64::from(p.mem.read_u32(GUEST_LO).unwrap());
        let wr = u64::from(p.mem.read_u32(GUEST_LO + 4).unwrap());
        let mut lock = |fd, op| p.test_call(32, [fd, op, 0, 0, 0, 0]);
        assert_eq!(lock(u64::MAX, 33), 0);
        assert_eq!(lock(rd, 1), 0);
        assert_eq!(lock(wr, 1), 0);
        assert_eq!(lock(rd, 6), Errno::EAGAIN.negated());
        assert_eq!(lock(wr, 6), 0);
    });
}

#[test]
fn creation_checks_the_name_before_huge_pages_and_consumes_an_inode_before_install() {
    process(|p| {
        assert_eq!(p.test_call(279, [0, 24, 0, 0, 0, 0]), Errno::EINVAL.negated());
        assert_eq!(p.test_call(279, [0, 4, 0, 0, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(279, [GUEST_LO, 4, 0, 0, 0, 0]), Errno::ENOSYS.negated());
        assert_eq!(p.h.state().handles.borrow().next_ino, 0);
        set_limit(p, RLIMIT_NOFILE, (0, 0));
        assert_eq!(p.test_call(279, [GUEST_LO, 0, 0, 0, 0, 0]), Errno::EMFILE.negated());
        assert_eq!(p.h.state().handles.borrow().next_ino, 1);
        assert!(p.h.state().handles.borrow().locks.is_empty());
    });
}

#[test]
fn an_exhausted_budget_leaves_the_first_page_and_position() {
    process(|p| {
        let fd = p.test_call(279, [GUEST_LO, 2, 0, 0, 0, 0]).cast_unsigned();
        let file = p.file(fd).unwrap().clone();
        let reserve = p.ipc_cap().saturating_sub(PAGE);
        assert!(p.charge(reserve));
        p.put(GUEST_LO, b"x").unwrap();
        assert_eq!(p.test_call(64, [fd, GUEST_LO, 2 * PAGE, 0, 0, 0]), PAGE.cast_signed());
        assert_eq!(file.pos.get(), PAGE.cast_signed());
        assert_eq!(file.memfd().unwrap().size(), PAGE);
        assert_eq!(p.test_call(64, [fd, GUEST_LO, 1, 0, 0, 0]), Errno::ENOSPC.negated());
        assert_eq!(p.test_call(67, [fd, GUEST_LO + 1, 1, 0, 0, 0]), 1);
        assert_eq!(file.pos.get(), PAGE.cast_signed());
        assert_eq!(p.mem.read_u8(GUEST_LO + 1), Some(b'x'));
        p.h.state().release(reserve);
    });
}

#[test]
fn a_pidfd_does_not_follow_a_reused_pid() {
    use super::{open_pidfd, pid_of, Group, Hooks};
    process(|parent| {
        let mut child = parent.snapshot(false).unwrap();
        child.pid = 300;
        let fd = open_pidfd(parent, child.pid);
        Group::exit(&mut child, 0);
        assert_eq!(pid_of(parent, fd), Ok(300));
        Group::fork(parent, &mut child).unwrap();
        assert_eq!(pid_of(parent, fd), Err(Errno::ECHILD));
    });
}
