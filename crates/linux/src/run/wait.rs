#![forbid(unsafe_code)]

use super::*;

pub(super) enum Progress {
    Moved,
    None,
}

enum Wake {
    Completed(i64),
    Timeout,
}

impl Proc {
    fn wake_reason(&mut self) -> Option<Wake> {
        if let Some(result) = self.th.done.take() {
            return Some(Wake::Completed(result));
        }
        let at = self.th.deadline?;
        let now = self.h.clock(host::ARMU_HOST_CLOCK_MONOTONIC);
        (now < 0 || now >= at).then_some(Wake::Timeout)
    }

    fn resume_parked(&mut self, reason: Wake) {
        let value = match reason {
            Wake::Completed(value) => value,
            Wake::Timeout => self.th.timed_out(),
        };
        self.th.wait = Wait::None;
        self.th.deadline = None;
        crate::abi!(self, self.resume_svc(), self.core.set_pc(self.core.pc().wrapping_add(4)));
        crate::abi!(self, self.return_value::<true>(value), self.return_value::<false>(value));
    }
}

impl ArmuLinux {
    // The turn of a parked thread. A wait that ended (a wake, the deadline) returns its result and the thread runs at once; a signal interrupts the
    // wait; otherwise the turn passes.
    pub(super) fn unpark(&mut self, rotation: Option<usize>) -> Option<usize> {
        let p = self.procs.get_mut(self.cur)?;
        if let Some(reason) = p.wake_reason() {
            p.resume_parked(reason);
            self.waiting = 0;
            return None;
        }
        if let Some(delivery) = self.vfork_wait_turn() {
            self.handle_signal(delivery);
            return None;
        }
        let threads = rotation.unwrap_or_else(|| self.rotation_size());
        self.pass_counted(threads)
    }

    // The signals of a thread that waits for the child of a vfork: one that ends the process ends it, as a kernel's wait for the child is killable, and
    // any other waits until the thread goes on, since a handler would run on the space the child has. Any other thread: its signals are delivered. True
    // when the turn is over.
    pub(super) fn vfork_wait_turn(&mut self) -> Option<Delivery> {
        let p = self.procs.get(self.cur)?;
        let delivery = if matches!(p.th.wait, Wait::Vfork { .. }) {
            let sig = p.fatal_pending()?;
            self.exit(self.cur, proc::Exit::Pending(sig));
            Delivery::Acted
        } else {
            self.deliver()?
        };
        self.waiting = 0;
        Some(delivery)
    }

    // The current thread still waits and gives its turn away. moved says that the call made progress before it waited again. When every thread of the
    // run has waited in a row, nothing inside the run can end a wait any more (idle).
    pub(crate) fn pass(&mut self) {
        self.pass_counted(self.rotation_size());
    }

    fn pass_counted(&mut self, threads: usize) -> Option<usize> {
        self.waiting = self.wait_turn(Progress::None, threads);
        if self.result == 0 {
            self.next();
        }
        // Idle and wakeups can change the rotation, even when the wait count was reset.
        (self.waiting != 0 && self.waiting < threads).then_some(threads)
    }

    pub(super) fn wait_turn(&mut self, moved: Progress, threads: usize) -> usize {
        // A notification since the last counted turn starts the count again (FixNotify).
        let notified = self.state.notified.take();
        let n = if matches!(moved, Progress::Moved) || notified { 1 } else { self.waiting.saturating_add(1) };
        if n < threads || self.lent_out() {
            return n.min(threads);
        }
        self.idle();
        // A deadlock ends the run with every wait counted. After a pause or a deadline, ask every thread again (FixWaitReset).
        if self.result != 0 {
            n
        } else {
            0
        }
    }

    pub(super) fn fire_timers(&mut self, now: i64) {
        timers_state::fire(&mut self.procs, now);
        self.announce_jobs();
    }

    // The step returns ARMU_LINUX_WAIT: every thread waits, for ns nanoseconds at least (-1: for the host alone).
    fn pause(&mut self, ns: i64) {
        self.continuation = Continuation::Pause(ns);
    }

    // Every thread waits. If a wait has a deadline, the host sleeps until the earliest one and that wait ends; the layer takes the time as passed
    // whatever the clock then reads, so a clock that stands still cannot hold the run. A host that does not sleep (ARMU_ERRNO_EAGAIN) gets the step back
    // and calls again when it chooses: the deadlines are then judged by its clock. Without a deadline the step returns when the host can end a
    // wait, and otherwise the run stops as a deadlock.
    pub(super) fn idle(&mut self) {
        // A thread that waits for events with a deadline (ppoll) counts as parked here: the wait ends at the deadline whatever the clock reads.
        let parked = |t: &Thread| (t.parked() || t.polling()) && t.done.is_none();
        let active = || self.procs.iter().filter(|p| p.in_rotation());
        let waits = active().flat_map(|p| p.each_thread()).filter(|t| parked(t)).filter_map(|t| t.deadline).min();
        let timers = self.procs.iter().filter_map(|p| timers_state::wake_deadline(p)).min();
        let first = waits.into_iter().chain(timers).min().map(Deadline::new).unwrap_or_default();
        let Deadline::At(first) = first else { return self.untimed_idle() };
        let Some(h) = self.procs.first().map(|p| p.h) else { return };
        let now = h.clock(host::ARMU_HOST_CLOCK_MONOTONIC);
        if now >= 0 && first > now {
            if active().next().is_none() {
                return self.pause(first.saturating_sub(now));
            }
            match h.sleep(first.saturating_sub(now)) {
                r if r == -ARMU_ERRNO_EAGAIN => return self.pause(first.saturating_sub(now)),
                r if r < 0 => return self.stop(ARMU_STOP_HOST, "the host could not sleep until the next deadline"),
                _ => {}
            }
        }
        for t in self.procs.iter_mut().flat_map(|p| p.each_thread_mut()) {
            if parked(t) && t.deadline.is_some_and(|d| d <= first) {
                t.done = Some(t.timed_out());
                t.timer_wait = Default::default();
            }
        }
        self.fire_timers(first);
    }

    fn untimed_idle(&mut self) {
        let active = || self.procs.iter().filter(|p| p.in_rotation());
        // WaitSound of proofs/sched: a thread asked the host, which had nothing, and no notify has come since the count of waiting turns began.
        // A thread held in a host call waits for the embedder, which is the host as well.
        // With armu_linux_set_wait_for_signal the embedder is that host too: a signal of its own can end what nothing else does.
        // A stopped reader cannot use input, but closing the master can continue its foreground group.
        if self.wait_for_signal
            || self.pty_foreground()
            || active().flat_map(|p| p.each_thread()).any(|t| (t.wait != Wait::None && t.done.is_none() && t.host) || t.in_hostcall())
        {
            return self.pause(-1);
        }
        // DeadlockSound of proofs/sched: the turns counted are those of every thread, and each one is inside a wait that nothing has ended.
        // A thread that waits for the child of a vfork acts on no signal but one that ends the process (vfork_wait_turn), which is not here.
        // The model has no vfork.
        debug_assert!(active().all(|p| p.each_thread().all(|t| t.wait != Wait::None
            && t.done.is_none()
            && (matches!(t.wait, Wait::Vfork { .. }) || (t.pending | p.pending) & !t.sigmask == 0))));
        // Name the calls that are actually waiting.
        if active().next().is_none() {
            return self.stop(ARMU_STOP_DEADLOCK, "deadlock: every process is stopped");
        }
        let mut names: Vec<&str> =
            active().flat_map(|p| p.each_thread()).filter_map(|t| arm_only!(entry::wait_name(t), syscall::syscall_name(t.core.x(8)))).collect();
        names.sort_unstable();
        names.dedup();
        self.stop(
            ARMU_STOP_DEADLOCK,
            &format!("deadlock: every thread waits in a system call that nothing in the run can end: {}", names.join(", ")),
        );
    }
}
