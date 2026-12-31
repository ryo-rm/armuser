use super::*;
use crate::host::Shared;
use crate::{GUEST_LO, PAGE};

fn terminal(test: impl FnOnce(&mut Proc, u64, u64)) {
    let state = Shared::new(Default::default());
    let mut p = Proc::bare(state.host(), 16 << 20, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, 16 * PAGE));
    let flags = OpenFlags::RDWR.union(OpenFlags::NONBLOCK);
    let master = p.open_terminal(Node::of(What::Ptmx), flags.bits(), flags).ok().unwrap();
    assert_eq!(p.test_call(29, [master, 0x40045431, GUEST_LO, 0, 0, 0]), 0);
    let slave = p.test_call(29, [master, 0x5441, u64::from(flags.bits()), 0, 0, 0]);
    test(&mut p, master, u64::try_from(slave).unwrap());
    assert!(p.stopped.is_none());
}

#[test]
fn a_fault_in_the_second_element_publishes_the_first() {
    terminal(|p, master, slave| {
        let data = GUEST_LO + PAGE;
        p.mem.write(data, b"x\n").unwrap();
        let parts = [data, 2, 0, 1].map(u64::to_le_bytes);
        p.mem.write(GUEST_LO, parts.as_flattened()).unwrap();
        assert_eq!(p.test_call(66, [master, GUEST_LO, 2, 0, 0, 0]), 2);
        assert_eq!(p.test_call(63, [slave, 0, 2, 0, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(63, [slave, GUEST_LO, 2, 0, 0, 0]), 2);
        assert_eq!(p.mem.read_array(GUEST_LO), Some(*b"x\n"));
        assert_eq!(p.test_call(63, [master, GUEST_LO, 3, 0, 0, 0]), 3);
        assert_eq!(p.mem.read_array(GUEST_LO), Some(*b"x\r\n"));
    });
}

#[test]
fn deferred_input_uses_the_settings_at_refill() {
    terminal(|p, master, slave| {
        p.mem.write(GUEST_LO, &[0; 36]).unwrap();
        assert_eq!(p.test_call(29, [slave, 0x5402, GUEST_LO, 0, 0, 0]), 0);
        let mut bytes = [b'x'; 65536];
        bytes[CAP - 1..CAP + 2].copy_from_slice(b"a\rb");
        p.mem.write(GUEST_LO, &bytes).unwrap();
        let written = p.test_call(64, [master, GUEST_LO, 65536, 0, 0, 0]);
        assert_eq!(written, byte_count(CAP - 1 + PENDING).cast_signed());
        assert_eq!(p.test_call(64, [master, GUEST_LO, 1, 0, 0, 0]), Errno::EAGAIN.negated());
        p.mem.write(GUEST_LO, Termios::default().bytes()).unwrap();
        assert_eq!(p.test_call(29, [slave, 0x5402, GUEST_LO, 0, 0, 0]), 0);
        assert_eq!(p.test_call(63, [slave, GUEST_LO, 4096, 0, 0, 0]), 4095);
        assert_eq!(p.mem.read_array(GUEST_LO), Some([b'x'; 4095]));
        assert_eq!(p.test_call(63, [slave, GUEST_LO, 4096, 0, 0, 0]), 2);
        assert_eq!(p.mem.read_array(GUEST_LO), Some(*b"a\n"));
    });
}

#[test]
fn orphaned_background_group_is_checked_before_the_argument() {
    terminal(|p, master, slave| {
        assert!(p.tty_index().is_some());
        p.pgid = p.pgid.strict_add(1);
        assert_eq!(p.test_call(29, [slave, 0x540b, 3, 0, 0, 0]), Errno::EIO.negated());
        assert_eq!(p.test_call(29, [master, 0x540b, 3, 0, 0, 0]), Errno::EINVAL.negated());
        assert_eq!(p.test_call(29, [master, 0x5402, 0, 0, 0, 0]), Errno::EIO.negated());
        assert_eq!(p.test_call(29, [slave, 0x5410, 0, 0, 0, 0]), Errno::ENOTTY.negated());
    });
}
