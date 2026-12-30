use crate::host::{ArmuHost, HostState, Shared, ARMU_HOST_SEEK_CUR};
use crate::{File, Proc, GUEST_LO, PAGE};
use alloc::rc::Rc;
use armuser_linux_logic::errno::Errno;
use core::cell::Cell;
use core::ffi::c_void;

thread_local! {
    static POSITION: Cell<i64> = const { Cell::new(17) };
    static WRITES: Cell<usize> = const { Cell::new(0) };
    static FAIL_RESTORE: Cell<bool> = const { Cell::new(false) };
}

extern "C" fn seek(_: *mut c_void, _: i32, at: i64, how: i32) -> i64 {
    if how != ARMU_HOST_SEEK_CUR {
        if at == 17 && FAIL_RESTORE.get() {
            return Errno::EIO.negated();
        }
        POSITION.set(at);
    }
    POSITION.get()
}

extern "C" fn write(_: *mut c_void, _: i32, _: *const c_void, n: usize) -> i32 {
    WRITES.set(n);
    i32::try_from(n).unwrap_or(0)
}

fn process(test: impl FnOnce(&mut Proc)) {
    let host = Shared::new(HostState { table: ArmuHost { seek: Some(seek), write: Some(write), ..Default::default() }, ..Default::default() });
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, 2 * PAGE));
    test(&mut p);
}

fn pipe(p: &mut Proc) -> (u64, u64) {
    assert_eq!(p.test_call(59, [GUEST_LO, 0, 0, 0, 0, 0]), 0);
    (u64::from(p.mem.read_u32(GUEST_LO).unwrap()), u64::from(p.mem.read_u32(GUEST_LO + 4).unwrap()))
}

#[test]
fn a_fault_storing_the_offset_keeps_the_write_and_consumes_the_pipe_bytes() {
    process(|p| {
        let (rd, wr) = pipe(p);
        let out = Rc::new(File::opened(p.h, 7, 2, b"/file".to_vec(), 2));
        let fd = p.install(out.clone(), false, 0).ok().unwrap();
        let offset = GUEST_LO + PAGE;
        p.put(offset, &4u64.to_le_bytes()).unwrap();
        p.mem.guard(offset, offset + PAGE, 1);
        assert_eq!(p.test_call(64, [wr, GUEST_LO, 3, 0, 0, 0]), 3);
        assert_eq!(p.test_call(76, [rd, 0, fd, offset, 3, 0]), Errno::EFAULT.negated());
        assert_eq!(WRITES.get(), 3);
        assert_eq!(POSITION.get(), 17);
        assert_eq!(out.pos.get(), 17);
        assert_eq!(p.mem.read_u64(offset), Some(4));
        assert_eq!(p.test_call(57, [wr, 0, 0, 0, 0, 0]), 0);
        assert_eq!(p.test_call(63, [rd, GUEST_LO, 3, 0, 0, 0]), 0);
    });
}

#[test]
fn open_how_checks_the_tail_before_the_flags() {
    process(|p| {
        let at = GUEST_LO + 2 * PAGE - 25;
        p.put(at, &4u64.to_le_bytes()).unwrap();
        p.put(at + 24, &[1]).unwrap();
        assert_eq!(p.test_call(437, [0, 0, at, 26, 0, 0]), Errno::E2BIG.negated());
        p.put(at + 24, &[0]).unwrap();
        assert_eq!(p.test_call(437, [0, 0, at, 26, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(437, [0, 0, at, 25, 0, 0]), Errno::EINVAL.negated());
    });
}

#[test]
fn failed_second_vector_keeps_the_first_read_and_the_remaining_pipe_byte() {
    process(|p| {
        let (rd, wr) = pipe(p);
        p.put(GUEST_LO, b"ab").unwrap();
        assert_eq!(p.test_call(64, [wr, GUEST_LO, 2, 0, 0, 0]), 2);
        let v = GUEST_LO + 16;
        for (at, word) in [(v, GUEST_LO), (v + 8, 1), (v + 16, GUEST_LO + 2 * PAGE), (v + 24, 1)] {
            p.put(at, &word.to_le_bytes()).unwrap();
        }
        assert_eq!(p.test_call(75, [rd, v, 2, 0, 0, 0]), 1);
        assert_eq!(p.mem.read_u8(GUEST_LO), Some(b'a'));
        assert_eq!(p.test_call(63, [rd, GUEST_LO, 2, 0, 0, 0]), 1);
        assert_eq!(p.mem.read_u8(GUEST_LO), Some(b'b'));
    });
}

#[test]
fn failed_restore_stops_before_the_offset_and_pipe_are_advanced() {
    process(|p| {
        let (rd, wr) = pipe(p);
        let out = Rc::new(File::opened(p.h, 7, 2, b"/file".to_vec(), 2));
        let fd = p.install(out.clone(), false, 0).ok().unwrap();
        let offset = GUEST_LO + PAGE;
        p.put(offset, &4u64.to_le_bytes()).unwrap();
        assert_eq!(p.test_call(64, [wr, GUEST_LO, 3, 0, 0, 0]), 3);
        FAIL_RESTORE.set(true);
        assert_eq!(p.test_call(76, [rd, 0, fd, offset, 3, 0]), 0);
        assert!(matches!(p.stopped.take(), Some((crate::ARMU_STOP_HOST, _))));
        assert_eq!(WRITES.get(), 3);
        assert_eq!(POSITION.get(), 4);
        assert_eq!(out.pos.get(), 0);
        assert_eq!(p.mem.read_u64(offset), Some(4));
        assert_eq!(p.test_call(63, [rd, GUEST_LO, 3, 0, 0, 0]), 3);
    });
}

#[test]
fn a_broken_destination_posts_sigpipe_without_consuming_the_source() {
    process(|p| {
        let (rd, wr) = pipe(p);
        let (reader, dst) = pipe(p);
        assert_eq!(p.test_call(57, [reader, 0, 0, 0, 0, 0]), 0);
        assert_eq!(p.test_call(64, [wr, GUEST_LO, 1, 0, 0, 0]), 1);
        p.th.wrote = 7;
        assert_eq!(p.test_call(76, [rd, 0, dst, 0, 1, 0]), Errno::EPIPE.negated());
        assert_eq!(p.th.wrote, 0);
        assert_ne!(p.th.pending & (1 << 12), 0);
        assert_eq!(p.test_call(63, [rd, GUEST_LO, 1, 0, 0, 0]), 1);
    });
}
