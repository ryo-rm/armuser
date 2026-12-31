mod int_args;

use crate::host::Shared;
use crate::{Proc, GUEST_LO, PAGE};
use armuser_linux_logic::errno::Errno;

fn process<T>(test: impl FnOnce(&mut Proc) -> T) -> T {
    let host = Shared::new(Default::default());
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, PAGE));
    test(&mut p)
}

#[test]
fn duplicate_minimum_uses_the_low_word() {
    process(|p| {
        let fd = p.test_call(279, [GUEST_LO, 0, 0, 0, 0, 0]).cast_unsigned();
        for cmd in [0, 1030] {
            assert_eq!(p.test_call(25, [fd, cmd, (1 << 32) | 20, 0, 0, 0]), 20);
            assert_eq!(p.test_call(57, [20, 0, 0, 0, 0, 0]), 0);
        }
    });
}

#[test]
fn copy_range_reads_offsets_before_flags() {
    process(|p| {
        let fd = p.test_call(279, [GUEST_LO, 0, 0, 0, 0, 0]).cast_unsigned();
        assert_eq!(p.test_call(285, [fd, 8, fd, 0, 1, 1]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(285, [fd, 0, fd, 0, 1, 1]), Errno::EINVAL.negated());
    });
}

#[test]
fn sendfile_cannot_position_a_pipe() {
    process(|p| {
        assert_eq!(p.test_call(59, [GUEST_LO, 0, 0, 0, 0, 0]), 0);
        let rd = u64::from(p.mem.read_u32(GUEST_LO).unwrap());
        assert_eq!(p.test_call(71, [rd + 1, rd, GUEST_LO + 8, 1, 0, 0]), Errno::ESPIPE.negated());
    });
}

#[test]
fn file_type_precedes_advice_and_the_directory_count() {
    process(|p| {
        assert_eq!(p.test_call(59, [GUEST_LO, 0, 0, 0, 0, 0]), 0);
        let rd = u64::from(p.mem.read_u32(GUEST_LO).unwrap());
        assert_eq!(p.test_call(223, [rd, 0, u64::MAX, 6, 0, 0]), Errno::ESPIPE.negated());
        assert_eq!(p.test_call(61, [rd, 0, u64::MAX, 0, 0, 0]), Errno::ENOTDIR.negated());
        assert_eq!(p.test_call(57, [rd | 1 << 32, 0, 0, 0, 0, 0]), 0);
        assert_eq!(p.test_call(57, [rd, 0, 0, 0, 0, 0]), Errno::EBADF.negated());
        assert!(p.file(rd).is_none());
    });
}

#[test]
fn only_a_position_argument_is_checked_before_the_descriptor() {
    process(|p| {
        assert_eq!(p.test_call(67, [u64::MAX, 0, 1, u64::MAX, 0, 0]), Errno::EINVAL.negated());
        assert_eq!(p.test_call(71, [u64::MAX, u64::MAX, 1, 1, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(62, [u64::MAX, 0, 17, 0, 0, 0]), Errno::EBADF.negated());
        assert!(p.stopped.is_none());
    });
}

#[test]
fn duplicate_keeps_the_source_when_a_flag_is_refused() {
    process(|p| {
        let fd = p.test_call(279, [GUEST_LO, 0, 0, 0, 0, 0]).cast_unsigned();
        let target = fd.saturating_add(1);
        assert_eq!(p.test_call(24, [fd, target, (1 << 32) | 1, 0, 0, 0]), Errno::EINVAL.negated());
        assert!(p.file(target).is_none());
        assert!(p.file(fd).is_some());
    });
}

#[test]
fn invalid_link_length_and_owner_flags_precede_the_path_probe() {
    process(|p| {
        assert_eq!(p.test_call(78, [0; 6]), Errno::EINVAL.negated());
        assert_eq!(p.test_call(78, [0, 0, 0, 1, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(54, [0, 0, 0, 0, 1 << 32, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(54, [0, 0, 0, 0, 1, 0]), Errno::EINVAL.negated());
        assert!(p.stopped.is_none());
    });
}

#[test]
fn pipe_copyout_fault_releases_both_ends_and_the_buffer() {
    process(|p| {
        let budget = p.ipc_cap();
        p.mem.guard(GUEST_LO, GUEST_LO + PAGE, 1);
        assert_eq!(p.test_call(59, [GUEST_LO, 0, 0, 0, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.ipc_cap(), budget);
        assert!(p.fds.iter().all(|entry| entry.file.is_none()));
    });
}

#[test]
fn invalid_ranges_do_not_hide_a_closed_descriptor() {
    process(|p| {
        let bad = Errno::EBADF.negated();
        assert_eq!(p.test_call(84, [123, 0, 0, 8, 0, 0]), bad);
        assert_eq!(p.test_call(285, [123, 0, 123, 0, 1, 1]), bad);
        assert_eq!(p.test_call(71, [123, 123, 0, u64::MAX, 0, 0]), bad);
    });
}
