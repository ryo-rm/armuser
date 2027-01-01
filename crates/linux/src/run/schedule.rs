#![forbid(unsafe_code)]

use super::*;

#[derive(Default)]
pub(super) enum Continuation {
    #[default]
    Select,
    Refetch,
    Pause(i64),
}

impl Continuation {
    pub(super) fn timeout(&self) -> i64 {
        match *self {
            Self::Pause(ns) => ns,
            Self::Select | Self::Refetch => -1,
        }
    }
}

enum Scan {
    Timers,
    Quiet(Option<usize>),
}

enum Park {
    Call(Scan),
    Replay,
    Held,
}

enum Turn {
    Again,
    Step(u32),
    Refetch,
    Runnable,
    Parked(Park),
    Worker,
    Killed,
    Stopped,
    // Children leave the rotation on exit. The initial process keeps its image for inspection.
    Zombie(u32),
}

impl Turn {
    #[inline]
    fn begin(p: &mut Proc, rotation: Scan) -> Self {
        match p.job {
            proc::Job::Stopped(_) => return Self::Stopped,
            proc::Job::Killed => return Self::Killed,
            proc::Job::Running => {}
        }
        if !matches!(p.th.worker, thread::Worker::None) {
            return Self::Worker;
        }
        match p.th.wait {
            Wait::Futex { .. } | Wait::Sleep { .. } | Wait::Vfork { .. } => Self::Parked(Park::Call(rotation)),
            // A replay normally precedes signal delivery. A terminating or stopping signal
            // can interrupt it, and delivery still needs the original wait.
            Wait::Retry | Wait::Poll | Wait::TerminalRead(_) => {
                if p.interrupt_retry() {
                    Self::Runnable
                } else {
                    Self::Parked(Park::Replay)
                }
            }
            Wait::Hostcall { held: true } => Self::Parked(Park::Held),
            Wait::None | Wait::Hostcall { held: false } => {
                // Explicit resume clears the wait before the ARM register view is copied back.
                #[cfg(feature = "aarch32")]
                p.th.finish_arm_hostcall();
                if matches!(p.th.wait, Wait::Hostcall { .. }) {
                    p.th.wait = Wait::None;
                }
                Self::Runnable
            }
        }
    }
}

struct Round {
    budget: u64,
    floor: u64,
    parked: Option<usize>,
}

impl ArmuLinux {
    // Gives the turn to the next thread: of the same process, or the first one of the next process.
    pub(crate) fn next(&mut self) {
        self.reset_turn();
        if self.procs.get_mut(self.cur).is_some_and(|p| p.rotate()) {
            return;
        }
        let next = self.cur.saturating_add(1);
        self.cur = if next < self.procs.len() { next } else { 0 };
    }

    fn reset_turn(&mut self) {
        self.calls = 0;
        self.turn_ran = 0;
        if let Some(p) = self.procs.get_mut(self.cur) {
            p.th.slice_rest = 0;
        }
    }

    pub(crate) fn rotation_size(&self) -> usize {
        self.procs.iter().filter(|p| p.in_rotation()).map(|p| p.threads()).sum()
    }

    // Choose a turn before touching a worker result or a suspended call. A stop removes the
    // whole group from the round. A latched kill owns its next turn, including a frozen post.
    #[inline]
    fn select_turn(&mut self, _used: u64, rotation: Scan) -> Option<Turn> {
        let p = self.procs.get(self.cur)?;
        if !p.in_rotation() {
            let after = self.cur.saturating_add(1);
            let mut order = self.procs.iter().enumerate().skip(after).chain(self.procs.iter().enumerate().take(self.cur));
            let Some((next, _)) = order.find(|(_, p)| p.in_rotation()) else { return Some(Turn::Stopped) };
            self.cur = next;
            self.reset_turn();
        }
        #[cfg(armuser_sched_trace)]
        self.trace_begin(_used);
        self.procs.get_mut(self.cur).map(|p| Turn::begin(p, rotation))
    }

    fn killed_turn(&mut self) {
        if self.procs.get(self.cur).is_some_and(|p| !p.mem.framed() || p.lists_at_hand()) {
            self.exit(self.cur, proc::Exit::Pending(SIGKILL));
        }
        #[cfg(armuser_sched_trace)]
        self.trace(trace::DELIVER, &[]);
    }

    // The scheduler: the threads of all processes take turns on the one host thread. A thread runs until it waits (a futex, a sleep, an empty or a full
    // pipe, a child that has not exited, the host), until its slice ends, or until it exits. A thread in a call that runs again (Wait::Retry, Wait::Poll)
    // runs it at its next turn; a parked thread (a futex, a sleep) runs when its wait has ended.
    // A step with a budget returns within it whatever the guest does, because no iteration of this loop is free: it is charged the instructions the
    // thread ran, and ARMU_LINUX_CALL_COST for a system call, a fault, a signal acted on and the turn of a parked or held thread; a host call
    // ends the step (StepBound of proofs/sched). With workers, the turn of a thread that a worker runs is not charged: it passes, and the stepping
    // thread blocks for a post when every thread runs or waits, and each slice out holds what it was given until it ends (workers.rs).
    pub(super) fn run(&mut self, budget: u64) -> u32 {
        let mut used = 0u64;
        #[cfg(armuser_sched_trace)]
        self.trace_step(budget);
        let r = self.steps(budget, &mut used);
        self.announce_jobs();
        #[cfg(armuser_sched_trace)]
        self.trace_close(used);
        // No guest code runs between two steps: what the workers hand back is handled in the next step. A step that ends at its budget holds
        // the slices it handed out, and lets them run out; any other end stops them. Either way it is then charged what they ran (workers.rs).
        let drained = r == ARMU_LINUX_YIELD && budget != 0 && used >= budget;
        if drained {
            self.drain();
        } else {
            self.quiet();
        }
        self.take_refund(&mut used);
        #[cfg(armuser_sched_trace)]
        self.trace(trace::STEP_END, &[r]);
        self.charged = used;
        r
    }

    fn steps(&mut self, budget: u64, used: &mut u64) -> u32 {
        let mut round = Round { budget, floor: self.state.source.resident_pages(), parked: None };
        loop {
            let execute = match self.continue_step(used, &mut round) {
                Turn::Zombie(result) | Turn::Step(result) => return result,
                Turn::Again => continue,
                Turn::Stopped => {
                    self.idle();
                    continue;
                }
                Turn::Worker => {
                    self.worker_turn(used);
                    continue;
                }
                Turn::Killed => {
                    self.killed_turn();
                    false
                }
                Turn::Parked(Park::Held) => {
                    self.held_turn();
                    false
                }
                Turn::Parked(Park::Call(rotation)) => {
                    self.parked_turn(rotation, &mut round);
                    false
                }
                Turn::Refetch | Turn::Parked(Park::Replay) => true,
                Turn::Runnable => !self.signal_turn(),
            };
            if execute {
                if let Some(step) = self.turn(budget, used) {
                    return step;
                }
                continue;
            }
            *used = used.saturating_add(ARMU_LINUX_CALL_COST);
        }
    }

    #[inline]
    fn signal_turn(&mut self) -> bool {
        let Some(delivery) = self.deliver() else { return false };
        self.handle_signal(delivery);
        #[cfg(armuser_sched_trace)]
        self.trace(trace::DELIVER, &[]);
        true
    }

    #[inline]
    fn continue_step(&mut self, used: &mut u64, round: &mut Round) -> Turn {
        match self.result {
            0 => {}
            ARMU_LINUX_EXIT | ARMU_LINUX_SIGNAL => return Turn::Zombie(self.result),
            other => return Turn::Step(other),
        }
        self.announce_jobs();
        #[cfg(armuser_sched_trace)]
        self.trace_close(*used);
        if self.state.source.fetch.wanting() {
            self.state.source.fetch.publish();
            return Turn::Step(ARMU_LINUX_FETCH);
        }
        // A fetch resumes before timer delivery, worker collection or a budget check.
        match self.continuation {
            Continuation::Refetch => {
                self.continuation = Continuation::Select;
                round.parked = None;
                Turn::Refetch
            }
            Continuation::Pause(_) => Turn::Step(ARMU_LINUX_WAIT),
            Continuation::Select => self.advance(round, used),
        }
    }

    #[inline]
    fn advance(&mut self, round: &mut Round, used: &mut u64) -> Turn {
        let budget = round.budget;
        let rotation = round.parked.take();
        self.collect();
        self.take_refund(used);
        if budget != 0 && *used >= budget && self.lent != 0 {
            self.drain();
            self.take_refund(used);
        }
        if budget != 0 && *used >= budget {
            return Turn::Step(ARMU_LINUX_YIELD);
        }
        #[cfg(target_family = "wasm")]
        if self.state.ran_ns.get() >= self.state.replay_limit.get() {
            return Turn::Step(ARMU_LINUX_YIELD);
        }
        self.check();
        if rotation.is_none() {
            if let Some(at) = self.procs.iter().position(|p| p.mem.is_short()) {
                self.out_of_memory(at);
                *used = used.saturating_add(ARMU_LINUX_CALL_COST);
                return Turn::Again;
            }
        }
        if self.stop_for_source() {
            return Turn::Step(self.result);
        }
        if self.evict_in_step(&mut round.floor) {
            return Turn::Step(ARMU_LINUX_YIELD);
        }
        let armed = rotation.is_none() && self.procs.iter().any(|p| timers_state::armed(p));
        if armed {
            let now = self.procs.first().map_or(-1, |p| p.h.clock(host::ARMU_HOST_CLOCK_MONOTONIC));
            self.fire_timers(now);
        }
        self.select_turn(*used, if armed { Scan::Timers } else { Scan::Quiet(rotation) }).unwrap_or(Turn::Again)
    }

    fn parked_turn(&mut self, rotation: Scan, round: &mut Round) {
        let count = self.unpark(match rotation {
            Scan::Timers => None,
            Scan::Quiet(n) => n,
        });
        // Only an uninterrupted rotation of parked turns can reuse the last scan.
        if matches!(rotation, Scan::Quiet(_)) && self.lent == 0 && !self.state.source.on() {
            round.parked = count;
        }
    }
}
