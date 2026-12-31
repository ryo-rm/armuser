#![forbid(unsafe_code)]

use super::*;

#[cfg(all(test, not(target_family = "wasm")))]
#[test]
fn inbound_borrows_the_parked_registers_until_resume() {
    let state = Shared::new(Default::default());
    let p = Proc::bare(state.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    let mut run = initial_run(p, state, &ArmuLinuxConfig::default());
    let tid = run.procs[0].th.tid;
    run.enter_hostcall(1);
    let next = Inbound::StepAgain { after: StepEnd::Hostcall, budget: 1 };
    assert_eq!(run.inbound(Inbound::HostcallHold { tid }), ARMU_OK);
    run.procs[0].core.set_x(0, 42);
    let resume = Inbound::HostcallResume { tid };
    for arrival in [&next, &resume] {
        let (id, regs) = arrival.registers(&run).next().unwrap();
        assert_eq!((id, regs.x[0]), (tid, 42));
        assert!(core::ptr::eq(regs, run.procs[0].core.state()));
    }
    assert_eq!(run.inbound(resume), ARMU_OK);
    assert_eq!(next.registers(&run).count(), 0);
}

#[cfg(all(test, not(target_family = "wasm")))]
#[test]
fn a_job_stop_between_stretches_preserves_the_unfinished_stretch() {
    let state = Shared::new(Default::default());
    let p = Proc::bare(state.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    let mut run = initial_run(p, state, &ArmuLinuxConfig::default());
    (run.stretch, run.turn_ran, run.stretch_left) = (256, 192, 192);
    let stop = proc::StopSignal::checked(19).unwrap();
    run.handle_signal(Delivery::Stop(stop));
    assert!(run.procs[0].job == proc::Job::Stopped(stop));
    assert_eq!((run.stretch, run.turn_ran, run.stretch_left), (256, 192, 192));
}

#[cfg(all(test, not(target_family = "wasm")))]
#[test]
fn passing_the_turn_is_independent_of_returning_from_the_step() {
    let state = Shared::new(Default::default());
    let p = Proc::bare(state.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    let mut run = initial_run(p, state, &ArmuLinuxConfig::default());
    assert!(run.kernel("clone", [0x10f00, 0, 0, 0, 0, 0]).0 > 0);
    let tid = run.procs[0].th.tid;
    let here = || Piece::Here { given: Given { stretch: 128, slice: 1, exact: true, cut_by_profile: false }, ran: 1 };
    run.waiting = 1;
    let keep = run.settle(Handled::HostCall, here());
    assert_eq!(keep, Decision { pass: false, step: Some(ARMU_LINUX_HOSTCALL), update: Update::Call, stop: None });
    run.calls = CALLS_PER_TURN - 1;
    let pass = run.settle(Handled::HostCall, here());
    assert_eq!(pass, Decision { pass: true, ..keep });
    assert!(run.settle(Handled::Called(CallEnd::Pass), here()).pass);
    assert_eq!(run.settle(Handled::StopRequest, here()).step, Some(ARMU_LINUX_YIELD));
    assert_eq!(run.settle(Handled::StopRequest, Piece::Worker { left: 1, ran: 0 }).step, None);
    assert_eq!((run.procs[0].th.tid, run.waiting, run.calls), (tid, 1, CALLS_PER_TURN - 1));
    assert_eq!(run.apply(pass), Some(ARMU_LINUX_HOSTCALL));
    assert_ne!(run.procs[0].th.tid, tid);
    assert_eq!((run.waiting, run.calls), (0, 0));
}

#[cfg(all(test, not(target_family = "wasm")))]
#[test]
fn a_fault_in_a_retried_call_collects_the_peer() {
    let board = RunBoard::default();
    let state = Shared::new(Default::default());
    let mut p = Proc::bare(state.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, PAGE));
    // A retry can find a different instruction at the svc. CNTFRQ traps to the layer and resumes without exiting.
    p.mem.write(GUEST_LO, &0xd53b_e000_u32.to_le_bytes()).unwrap();
    p.core.set_pc(GUEST_LO);
    let mut run = initial_run(p, state, &ArmuLinuxConfig::default());
    run.board = &board;
    assert!(run.kernel("clone", [0x10f00, 0, 0, 0, 0, 0]).0 > 0);
    let mut used = 0;
    std::thread::scope(|scope| {
        scope.spawn(|| board.work());
        while !board.attached() {
            std::thread::yield_now();
        }
        run.dispatch(0, &mut used);
        run.procs[0].th.wait = Wait::Retry;
        run.turn(0, &mut used);
        board.stop();
    });
    assert_eq!(run.procs[0].core.x(0), 1_000_000_000);
    assert_eq!(run.lent, 0);
    assert!(matches!(run.procs[0].rest[0].worker, thread::Worker::Posted { .. }));
}

#[test]
fn completing_the_last_master_read_posts_the_hangup_before_the_next_call() {
    const TIOCSPTLCK: u64 = 0x4004_5431;
    const TIOCGPTPEER: u64 = 0x5441;
    const SIGHUP: u64 = 1;
    const SIGCONT: u64 = 18;
    const DATA: u64 = GUEST_LO;

    fn svc(run: &mut ArmuLinux, nr: u64, args: [u64; 3]) -> CallEnd {
        let core = run.procs[0].core;
        core.set_x(8, nr);
        for (i, arg) in args.into_iter().enumerate() {
            core.set_x(i, arg);
        }
        run.test_svc()
    }

    let state = Shared::new(Default::default());
    let mut p = Proc::bare(state.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, PAGE));
    let master = p.open_terminal(procfs::Node::of(procfs::What::Ptmx), 2, armuser_linux_logic::open::OpenFlags::RDWR).ok().unwrap();
    assert_eq!(p.test_call(29, [master, TIOCSPTLCK, DATA, 0, 0, 0]), 0);
    let slave = u64::try_from(p.test_call(29, [master, TIOCGPTPEER, 2, 0, 0, 0])).unwrap();
    assert!(p.tty_index().is_some());
    p.put(DATA, b"x").unwrap();
    let mut run = ArmuLinux::test_run(state, p);
    assert!(run.kernel("clone", [0x10f00, 0, 0, 0, 0, 0]).0 > 0);

    assert!(matches!(svc(&mut run, 63, [master, DATA + 1, 1]), CallEnd::Waiting { .. }));
    run.next();
    assert!(matches!(svc(&mut run, 57, [master, 0, 0]), CallEnd::Keep));
    assert_eq!(run.procs[0].core.x(0), 0);
    assert!(matches!(svc(&mut run, 64, [slave, DATA, 1]), CallEnd::Keep));
    assert_eq!(run.procs[0].core.x(0), 1);
    assert_eq!(run.procs[0].pending, 0);

    run.next();
    assert!(matches!(run.test_svc(), CallEnd::Keep));
    let leader = &run.procs[0];
    assert_eq!(leader.core.x(0), 1);
    assert_eq!(leader.mem.read_vec(DATA + 1, 1).unwrap(), b"x");
    assert_eq!(leader.pending, (1 << (SIGHUP - 1)) | (1 << (SIGCONT - 1)));
}

#[test]
fn completed_wait_precedes_deadline_and_pending_signal() {
    let state = Shared::new(Default::default());
    let p = Proc::bare(state.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    let mut run = initial_run(p, state, &ArmuLinuxConfig::default());
    let p = &mut run.procs[0];
    p.th.wait = Wait::Sleep { rem: 0 };
    p.th.deadline = Some(0);
    p.th.done = Some(42);
    p.th.pending = 1;
    p.core.set_pc(GUEST_LO);
    run.waiting = 1;
    assert_eq!(run.unpark(None), None);
    let p = &run.procs[0];
    assert_eq!((p.core.pc(), p.core.x(0)), (GUEST_LO + 4, 42));
    assert_eq!((p.th.pending, p.th.done, p.th.deadline, run.waiting), (1, None, None, 0));
    assert!(matches!(p.th.wait, Wait::None));
}

#[test]
fn expired_sleep_returns_once_at_the_next_instruction() {
    let state = Shared::new(Default::default());
    let p = Proc::bare(state.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
    let mut run = initial_run(p, state, &ArmuLinuxConfig::default());
    let p = &mut run.procs[0];
    p.th.wait = Wait::Sleep { rem: 0 };
    p.th.deadline = Some(0);
    p.core.set_pc(GUEST_LO);
    p.core.set_x(0, 42);
    assert_eq!(run.unpark(None), None);
    let p = &run.procs[0];
    assert_eq!((p.core.pc(), p.core.x(0)), (GUEST_LO + 4, 0));
    assert!(matches!(p.th.wait, Wait::None));
    assert_eq!(p.th.deadline, None);
}
