use super::*;
use crate::event::CallEnd;
use crate::thread::Thread;
use crate::ArmuLinux;

fn run() -> ArmuLinux {
    extern "C" fn clock(_: *mut c_void, _: i32) -> i64 {
        0
    }
    let table = ArmuHost { clock: Some(clock), ..ArmuHost::EMPTY };
    let host = Shared::new(HostState { table, ..Default::default() });
    let mut p = Proc::bare(host.host(), 16 << 20, 1000, 1000, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, 20 * PAGE));
    p.rest.push_back(Thread::new(2, p.machine.new_cpu().unwrap()));
    ArmuLinux::test_run(host, p)
}

fn block(run: &mut ArmuLinux, nr: u64, args: [u64; 6]) {
    let core = run.procs[0].core;
    core.set_x(8, nr);
    for (i, arg) in args.into_iter().enumerate() {
        core.set_x(i, arg);
    }
    assert!(matches!(run.test_svc(), CallEnd::Waiting { .. }));
}

fn finish(run: &mut ArmuLinux) -> i64 {
    assert!(matches!(run.test_svc(), CallEnd::Keep));
    run.procs[0].core.x(0).cast_signed()
}

const LENGTH: u64 = GUEST_LO + 19 * PAGE;

fn partial_batch(count: u64) -> ArmuLinux {
    let mut run = run();
    let p = &mut run.procs[0];
    let (a, _) = pair(p, 1);
    p.put(NAME, &1u64.to_le_bytes()).unwrap();
    assert_eq!(p.test_call(208, [a, 1, 21, NAME, 16, 0]), 0);
    let at = LENGTH - 56;
    let base = if count == 1 { at } else { at - 64 };
    message(p, base, 1);
    message(p, at, 65_537);
    block(&mut run, 269, [a, base, count, 0, 0, 0]);
    run
}

#[test]
fn sendmmsg_timeout_counts_the_partial_element() {
    let mut run = partial_batch(2);
    run.state.mono_offset.set(1_000_000_000);
    assert_eq!(finish(&mut run), 2);
    let p = &run.procs[0];
    assert_eq!(p.mem.read_u32(LENGTH - 64), Some(1));
    assert_eq!(p.mem.read_u32(LENGTH), Some(65_535));
}

#[test]
fn sendmmsg_header_fault_still_writes_the_partial_length() {
    let mut run = partial_batch(1);
    run.procs[0].mem.guard(LENGTH - PAGE, LENGTH, 0);
    assert_eq!(finish(&mut run), 1);
    assert_eq!(run.procs[0].mem.read_u32(LENGTH), Some(65_536));
}

#[test]
fn sendmmsg_length_fault_counts_only_earlier_elements() {
    for count in [1, 2] {
        let mut run = partial_batch(count);
        run.state.mono_offset.set(1_000_000_000);
        run.procs[0].mem.guard(LENGTH, LENGTH + PAGE, 1);
        assert_eq!(finish(&mut run), if count == 1 { Errno::EFAULT.negated() } else { 1 });
        assert_eq!(run.procs[0].mem.read_u32(LENGTH), Some(0));
    }
}

#[test]
fn a_shortened_vector_cannot_reduce_the_queued_length() {
    let mut run = partial_batch(2);
    message(&mut run.procs[0], LENGTH - 56, 1);
    assert_eq!(finish(&mut run), 2);
    assert_eq!(run.procs[0].mem.read_u32(LENGTH), Some(65_535));
}

#[test]
fn sendmmsg_stops_at_a_short_element_without_raising_sigpipe() {
    let mut run = run();
    let p = &mut run.procs[0];
    let (sender, _) = pair(p, 1);
    let mask = 1u64 << 12;
    p.put(LEN, &mask.to_le_bytes()).unwrap();
    assert_eq!(p.test_call(135, [0, LEN, 0, 8, 0, 0]), 0);
    message(p, NAME, 65_537);
    message(p, NAME + 64, 1);
    block(&mut run, 269, [sender, NAME, 2, 0, 0, 0]);
    let p = &mut run.procs[0];
    p.rotate();
    assert_eq!(p.test_call(210, [sender, 1, 0, 0, 0, 0]), 0);
    p.rotate();
    assert_eq!(finish(&mut run), 1);
    let p = &mut run.procs[0];
    assert_eq!(p.mem.read_u32(NAME + 56), Some(65_536));
    assert_eq!(p.test_call(136, [DATA, 8, 0, 0, 0, 0]), 0);
    assert_eq!(p.mem.read_u64(DATA), Some(0));
}

#[test]
fn sendmmsg_keeps_its_prefix_after_shutdown_and_an_empty_retry() {
    let mut run = partial_batch(1);
    let p = &mut run.procs[0];
    let sender = p.core.x(0);
    p.rotate();
    message(p, LENGTH - 56, 0);
    assert_eq!(p.test_call(210, [sender, 1, 0, 0, 0, 0]), 0);
    p.rotate();
    assert_eq!(finish(&mut run), 1);
    assert_eq!(run.procs[0].mem.read_u32(LENGTH), Some(65_536));
}

enum Change {
    Close,
    Reuse,
}

fn send_across_close(call: u64, fill: u64, change: Change) {
    let mut run = run();
    let p = &mut run.procs[0];
    let (a, b) = pair(p, 1);
    assert_eq!(p.test_call(206, [a, DATA, fill, 0, 0, 0]), fill.cast_signed());
    p.put(DATA, b"ab").unwrap();
    let msg = GUEST_LO + 32;
    message(p, msg, 2);
    message(p, msg + 64, 1);
    let args = match call {
        206 => [a, DATA, 2, 0, 0, 0],
        211 => [a, msg, 0, 0, 0, 0],
        _ => [a, msg, 2, 0, 0, 0],
    };
    block(&mut run, call, args);
    let p = &mut run.procs[0];
    p.rotate();
    assert_eq!(p.test_call(57, [a, 0, 0, 0, 0, 0]), 0);
    let replacement = matches!(change, Change::Reuse).then(|| {
        let (new, peer) = pair(p, 1);
        assert_eq!(new, a);
        peer
    });
    assert_eq!(p.test_call(207, [b, DATA + 8, fill, 0x40, 0, 0]), fill.cast_signed());
    p.rotate();
    assert_eq!(finish(&mut run), 2);
    let p = &mut run.procs[0];
    if call == 269 {
        assert_eq!(p.mem.read_u32(msg + 56), Some(2));
        assert_eq!(p.mem.read_u32(msg + 120), Some(1));
    }
    let expected = if call == 269 { b"aba".as_slice() } else { b"ab".as_slice() };
    assert_eq!(p.test_call(207, [b, DATA + 8, 4, 0x40, 0, 0]), i64::try_from(expected.len()).unwrap());
    assert_eq!(p.mem.read_vec(DATA + 8, u64::try_from(expected.len()).unwrap()).unwrap(), expected);
    assert_eq!(p.test_call(207, [b, DATA, 1, 0x40, 0, 0]), 0);
    if let Some(peer) = replacement {
        assert_eq!(p.test_call(207, [peer, DATA, 1, 0x40, 0, 0]), Errno::EAGAIN.negated());
    }
}

#[test]
fn closing_the_sender_after_a_prefix_preserves_the_rest_of_the_batch() {
    send_across_close(269, 65_535, Change::Close);
}

#[test]
fn descriptor_reuse_cannot_redirect_a_sendto() {
    for fill in [65_535, 65_536] {
        send_across_close(206, fill, Change::Reuse);
    }
}

#[test]
fn descriptor_reuse_cannot_redirect_a_message_or_a_later_element() {
    for call in [211, 269] {
        for fill in [65_535, 65_536] {
            send_across_close(call, fill, Change::Reuse);
        }
    }
}

#[test]
fn only_the_first_byte_carries_the_rights_across_a_retry() {
    let mut run = run();
    let p = &mut run.procs[0];
    let (a, b) = pair(p, 1);
    let fd = u64::try_from(p.test_call(19, [17, 0, 0, 0, 0, 0])).unwrap();
    let msg = rights_message(p, fd);
    message(p, msg, 65_537);
    block(&mut run, 211, [a, msg, 0, 0, 0, 0]);
    let p = &mut run.procs[0];
    p.rotate();
    assert_eq!(p.test_call(57, [a, 0, 0, 0, 0, 0]), 0);
    assert_eq!(p.test_call(212, [b, msg, 0, 0, 0, 0]), 65_536);
    let received = u64::from(p.mem.read_u32(NAME + 16).unwrap());
    assert_eq!(received, a);
    assert_eq!(p.test_call(63, [received, DATA, 8, 0, 0, 0]), 8);
    assert_eq!(p.mem.read_u64(DATA), Some(17));
    p.rotate();
    assert_eq!(finish(&mut run), 65_537);
    let p = &mut run.procs[0];
    assert_eq!(p.test_call(212, [b, msg, 0x40, 0, 0, 0]), 1);
    assert_eq!(p.mem.read_u64(msg + 40), Some(0));
}

fn rights_at_limit(kind: u64) {
    for drain in [false, true] {
        let mut run = run();
        let p = &mut run.procs[0];
        let (a, b) = pair(p, kind);
        let (c, d) = pair(p, kind);
        let n = fill_socket(p, kind, a);
        let msg = rights_message(p, a);
        // Linux checks whether the existing count exceeds the limit before adding the new files.
        p.put(DATA, &[0; 16]).unwrap();
        assert_eq!(p.test_call(261, [0, 7, DATA, 0, 0, 0]), 0);
        block(&mut run, 211, [a, msg, 0, 0, 0, 0]);
        let p = &mut run.procs[0];
        p.rotate();
        let other = [c, msg, 0, 0, 0, 0];
        assert_eq!(p.test_call(211, other), 1);
        assert_eq!(p.test_call(211, other), Errno::ETOOMANYREFS.negated());
        if drain {
            assert_eq!(p.test_call(207, [d, DATA, 1, 0, 0, 0]), 1);
        }
        assert_eq!(p.test_call(207, [b, DATA, n, 0, 0, 0]), n.cast_signed());
        p.rotate();
        assert_eq!(finish(&mut run), if drain { 1 } else { Errno::ETOOMANYREFS.negated() });
        let p = &mut run.procs[0];
        assert_eq!(p.test_call(211, other), Errno::ETOOMANYREFS.negated());
        assert_eq!(p.test_call(207, [if drain { b } else { d }, DATA, 1, 0, 0, 0]), 1);
        assert_eq!(p.test_call(207, [b, DATA, 1, 0x40, 0, 0]), Errno::EAGAIN.negated());
        assert_eq!(p.test_call(211, other), 1);
    }
}

#[test]
fn stream_rights_count_only_from_queueing_until_receipt() {
    rights_at_limit(1);
}

#[test]
fn packet_rights_count_only_from_queueing_until_receipt() {
    rights_at_limit(5);
}
