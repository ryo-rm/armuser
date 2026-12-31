#![cfg(not(target_family = "wasm"))]
use crate::event::CallEnd;
use crate::host::Shared;
use crate::thread::Thread;
use crate::{ArmuLinux, Proc, GUEST_LO, PAGE};
use alloc::rc::{Rc, Weak};
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;

const MSG: u64 = GUEST_LO + 64;
const IOV: u64 = GUEST_LO + 128;
const DATA: u64 = GUEST_LO + PAGE;

fn process() -> ArmuLinux {
    let shared = Shared::new(Default::default());
    let mut p = Proc::bare(shared.host(), 16 << 20, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, 20 * PAGE));
    p.rest.push_back(Thread::new(2, p.machine.new_cpu().unwrap()));
    ArmuLinux::test_run(shared, p)
}

fn pipe(p: &mut Proc) -> (u64, u64) {
    assert_eq!(p.test_call(59, [GUEST_LO, 0, 0, 0, 0, 0]), 0);
    (u64::from(p.mem.read_u32(GUEST_LO).unwrap()), u64::from(p.mem.read_u32(GUEST_LO + 4).unwrap()))
}

fn message(p: &mut Proc, len: u64) {
    p.put(MSG + 16, &IOV.to_le_bytes()).unwrap();
    p.put(MSG + 24, &1u64.to_le_bytes()).unwrap();
    p.put(IOV, &DATA.to_le_bytes()).unwrap();
    p.put(IOV + 8, &len.to_le_bytes()).unwrap();
}

fn replace_blocked(run: &mut ArmuLinux, nr: u64, args: Args) -> Weak<crate::File> {
    let core = run.procs[0].core;
    let fd = args[0];
    let original = Rc::downgrade(run.procs[0].file(fd).unwrap());
    core.set_x(8, nr);
    for (index, value) in args.into_iter().enumerate() {
        core.set_x(index, value);
    }
    assert!(matches!(run.test_svc(), CallEnd::Waiting { .. }));
    let p = &mut run.procs[0];
    p.rotate();
    assert_eq!(p.test_call(57, [fd, 0, 0, 0, 0, 0]), 0);
    assert_eq!(p.test_call(19, [42, 0, 0, 0, 0, 0]), fd.cast_signed());
    original
}

fn finish(run: &mut ArmuLinux, original: Weak<crate::File>) -> i64 {
    run.procs[0].rotate();
    assert!(matches!(run.test_svc(), CallEnd::Keep));
    assert!(original.upgrade().is_none());
    let p = &run.procs[0];
    assert!(p.stopped.is_none());
    p.core.x(0).cast_signed()
}

#[test]
fn setting_nonblock_does_not_cancel_a_waiting_pipe_read() {
    let mut run = process();
    let p = &mut run.procs[0];
    let (rd, wr) = pipe(p);
    p.core.set_x(8, 63);
    p.core.set_x(0, rd);
    p.core.set_x(1, DATA);
    p.core.set_x(2, 1);
    assert!(matches!(run.test_svc(), CallEnd::Waiting { .. }));
    let p = &mut run.procs[0];
    p.rotate();
    assert_eq!(p.test_call(25, [rd, 4, 0o4000, 0, 0, 0]), 0);
    p.rotate();
    assert!(matches!(run.test_svc(), CallEnd::Waiting { .. }));
    let p = &mut run.procs[0];
    p.rotate();
    p.put(MSG, &[77]).unwrap();
    assert_eq!(p.test_call(64, [wr, MSG, 1, 0, 0, 0]), 1);
    p.rotate();
    assert!(matches!(run.test_svc(), CallEnd::Keep));
    let p = &mut run.procs[0];
    assert_eq!(p.core.x(0), 1);
    assert_eq!(p.mem.read_u8(DATA), Some(77));
    assert_eq!(p.test_call(63, [rd, DATA, 1, 0, 0, 0]), Errno::EAGAIN.negated());
}

#[test]
fn reads_ignore_reuse_and_release_the_last_reader() {
    for (nr, address, offset) in [(63, DATA, 0), (65, IOV, 0), (286, IOV, u64::MAX)] {
        let mut run = process();
        let p = &mut run.procs[0];
        let (rd, wr) = pipe(p);
        message(p, 1);
        let original = replace_blocked(&mut run, nr, [rd, address, 1, offset, 0, 0]);
        let p = &mut run.procs[0];
        p.put(MSG, &[77]).unwrap();
        assert_eq!(p.test_call(64, [wr, MSG, 1, 0, 0, 0]), 1);
        assert_eq!(finish(&mut run, original), 1);
        assert_eq!(run.procs[0].mem.read_u8(DATA), Some(77));
        assert_eq!(run.procs[0].test_call(63, [rd, DATA, 8, 0, 0, 0]), 8);
        assert_eq!(run.procs[0].mem.read_u64(DATA), Some(42));
    }
}

#[test]
fn partial_writes_finish_on_the_same_pipe() {
    for (nr, address, len, offset) in [(64, DATA, 65_537, 0), (66, IOV, 1, 0), (287, IOV, 1, u64::MAX)] {
        let mut run = process();
        let p = &mut run.procs[0];
        let (rd, wr) = pipe(p);
        message(p, 65_537);
        p.put(DATA + 65_536, &[88]).unwrap();
        let original = replace_blocked(&mut run, nr, [wr, address, len, offset, 0, 0]);
        assert_eq!(run.procs[0].test_call(63, [rd, DATA, 65_536, 0, 0, 0]), 65_536);
        assert_eq!(finish(&mut run, original), 65_537);
        assert_eq!(run.procs[0].test_call(63, [rd, DATA, 1, 0, 0, 0]), 1);
        assert_eq!(run.procs[0].mem.read_u8(DATA), Some(88));
    }
}

#[test]
fn receives_ignore_reuse() {
    for (nr, address, len) in [(207, DATA, 1), (212, MSG, 0), (243, MSG, 1)] {
        let mut run = process();
        let p = &mut run.procs[0];
        assert_eq!(p.test_call(199, [1, 1, 0, GUEST_LO, 0, 0]), 0);
        let rd = u64::from(p.mem.read_u32(GUEST_LO).unwrap());
        let wr = u64::from(p.mem.read_u32(GUEST_LO + 4).unwrap());
        message(p, 1);
        let original = replace_blocked(&mut run, nr, [rd, address, len, 0, 0, 0]);
        let p = &mut run.procs[0];
        p.put(GUEST_LO, &[55]).unwrap();
        assert_eq!(p.test_call(64, [wr, GUEST_LO, 1, 0, 0, 0]), 1);
        assert_eq!(finish(&mut run, original), 1);
        assert_eq!(run.procs[0].mem.read_u8(DATA), Some(55));
    }
}

#[test]
fn accepts_ignore_reuse_of_the_listener() {
    for nr in [202, 242] {
        let mut run = process();
        let p = &mut run.procs[0];
        p.put(DATA, &[1, 0, 0, 76]).unwrap();
        assert_eq!(p.test_call(198, [1, 1, 0, 0, 0, 0]), 0);
        assert_eq!(p.test_call(200, [0, DATA, 4, 0, 0, 0]), 0);
        assert_eq!(p.test_call(201, [0, 1, 0, 0, 0, 0]), 0);
        let original = replace_blocked(&mut run, nr, [0; 6]);
        let p = &mut run.procs[0];
        assert_eq!(p.test_call(198, [1, 1, 0, 0, 0, 0]), 1);
        assert_eq!(p.test_call(203, [1, DATA, 4, 0, 0, 0]), 0);
        assert_eq!(finish(&mut run, original), 2);
    }
}

#[test]
fn fault_on_retry_releases_the_held_file() {
    let mut run = process();
    let (rd, wr) = pipe(&mut run.procs[0]);
    let original = replace_blocked(&mut run, 63, [rd, 0, 1, 0, 0, 0]);
    assert_eq!(run.procs[0].test_call(64, [wr, MSG, 1, 0, 0, 0]), 1);
    assert_eq!(finish(&mut run, original), Errno::EFAULT.negated());
}

#[test]
fn interrupted_read_releases_the_file_even_on_restart() {
    for flags in [0u64, 0x1000_0000] {
        let mut run = process();
        let (rd, _) = pipe(&mut run.procs[0]);
        let original = replace_blocked(&mut run, 63, [rd, DATA, 1, 0, 0, 0]);
        let p = &mut run.procs[0];
        p.rotate();
        p.core.set_pc(GUEST_LO);
        p.core.set_sp(GUEST_LO + 20 * PAGE);
        p.sigactions[10][..8].copy_from_slice(&MSG.to_le_bytes());
        p.sigactions[10][8..16].copy_from_slice(&flags.to_le_bytes());
        let info = crate::proc::SigInfo { code: 0, pid: 0, status: 0, tail: None, fault: None };
        assert!(p.enter_handler(10, &info).unwrap());
        assert!(original.upgrade().is_none());
    }
}

#[test]
fn waitall_keeps_its_stream_after_a_partial_receive() {
    let mut run = process();
    let p = &mut run.procs[0];
    assert_eq!(p.test_call(199, [1, 1, 0, GUEST_LO, 0, 0]), 0);
    let rd = u64::from(p.mem.read_u32(GUEST_LO).unwrap());
    let wr = u64::from(p.mem.read_u32(GUEST_LO + 4).unwrap());
    p.put(MSG, &[19, 20]).unwrap();
    assert_eq!(p.test_call(64, [wr, MSG, 1, 0, 0, 0]), 1);
    let original = replace_blocked(&mut run, 207, [rd, DATA, 2, 0x100, 0, 0]);
    assert_eq!(run.procs[0].test_call(64, [wr, MSG + 1, 1, 0, 0, 0]), 1);
    assert_eq!(finish(&mut run, original), 2);
    assert_eq!(run.procs[0].mem.read_u8(DATA), Some(19));
    assert_eq!(run.procs[0].mem.read_u8(DATA + 1), Some(20));
}

#[test]
fn a_second_wait_keeps_the_same_open_end() {
    let mut run = process();
    let (rd, wr) = pipe(&mut run.procs[0]);
    let original = replace_blocked(&mut run, 63, [rd, DATA, 1, 0, 0, 0]);
    run.procs[0].rotate();
    assert!(matches!(run.test_svc(), CallEnd::Waiting { .. }));
    assert!(original.upgrade().is_some());
    let p = &mut run.procs[0];
    p.rotate();
    assert_eq!(p.test_call(57, [wr, 0, 0, 0, 0, 0]), 0);
    assert_eq!(finish(&mut run, original), 0);
}

#[test]
fn a_short_vector_cancels_the_last_wait_and_releases_the_reader() {
    let mut run = process();
    let p = &mut run.procs[0];
    let (rd, wr) = pipe(p);
    message(p, 1);
    p.put(IOV + 16, &(DATA + 1).to_le_bytes()).unwrap();
    p.put(IOV + 24, &1u64.to_le_bytes()).unwrap();
    let original = replace_blocked(&mut run, 65, [rd, IOV, 2, 0, 0, 0]);
    assert_eq!(run.procs[0].test_call(64, [wr, DATA, 1, 0, 0, 0]), 1);
    assert_eq!(finish(&mut run, original), 1);
    assert!(matches!(run.procs[0].th.wait, crate::thread::Wait::None));
}

#[test]
fn a_stale_host_file_stops_even_a_retry_and_drops_the_reader() {
    let mut run = process();
    let (rd, _) = pipe(&mut run.procs[0]);
    let original = replace_blocked(&mut run, 63, [rd, DATA, 1, 0, 0, 0]);
    let p = &mut run.procs[0];
    p.rotate();
    p.h.state().stale.set(Some("stale open file"));
    assert_eq!(p.test_call(63, [rd, DATA, 1, 0, 0, 0]), 0);
    assert!(matches!(p.stopped, Some((crate::ARMU_STOP_UNIMPLEMENTED, _))));
    assert!(original.upgrade().is_none());
}

#[test]
fn closing_the_last_reader_preserves_the_partial_write() {
    let mut run = process();
    let (rd, wr) = pipe(&mut run.procs[0]);
    let original = replace_blocked(&mut run, 64, [wr, DATA, 65_537, 0, 0, 0]);
    assert_eq!(run.procs[0].test_call(57, [rd, 0, 0, 0, 0, 0]), 0);
    assert_eq!(finish(&mut run, original), 65_536);
    assert_ne!(run.procs[0].th.pending & (1 << 12), 0);
}

#[test]
fn two_readers_can_hold_different_files_at_the_same_number() {
    let mut run = process();
    let p = &mut run.procs[0];
    p.rest.push_back(Thread::new(3, p.machine.new_cpu().unwrap()));
    let (rd, first) = pipe(p);
    let a = replace_blocked(&mut run, 63, [rd, DATA, 1, 0, 0, 0]);
    let p = &mut run.procs[0];
    assert_eq!(p.test_call(57, [rd, 0, 0, 0, 0, 0]), 0);
    let (other, second) = pipe(p);
    assert_eq!(other, rd);
    let b = replace_blocked(&mut run, 63, [rd, DATA + 1, 1, 0, 0, 0]);
    let p = &mut run.procs[0];
    p.put(MSG, &[13, 37]).unwrap();
    assert_eq!(p.test_call(64, [second, MSG + 1, 1, 0, 0, 0]), 1);
    assert_eq!(p.test_call(64, [first, MSG, 1, 0, 0, 0]), 1);
    assert_eq!(finish(&mut run, a), 1);
    assert!(b.upgrade().is_some());
    assert_eq!(finish(&mut run, b), 1);
    assert_eq!(run.procs[0].mem.read_array::<2>(DATA), Some([13, 37]));
}

#[test]
fn accept_can_install_its_result_at_the_vacated_number() {
    let mut run = process();
    let p = &mut run.procs[0];
    p.put(DATA, &[1, 0, 0, 68]).unwrap();
    assert_eq!(p.test_call(198, [1, 1, 0, 0, 0, 0]), 0);
    assert_eq!(p.test_call(200, [0, DATA, 4, 0, 0, 0]), 0);
    assert_eq!(p.test_call(201, [0, 1, 0, 0, 0, 0]), 0);
    let original = replace_blocked(&mut run, 202, [0; 6]);
    let p = &mut run.procs[0];
    assert_eq!(p.test_call(198, [1, 1, 0, 0, 0, 0]), 1);
    assert_eq!(p.test_call(203, [1, DATA, 4, 0, 0, 0]), 0);
    assert_eq!(p.test_call(57, [0; 6]), 0);
    assert_eq!(finish(&mut run, original), 0);
    assert!(run.procs[0].file(0).unwrap().socket().is_some());
}
