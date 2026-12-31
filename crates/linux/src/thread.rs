#![forbid(unsafe_code)]
// Threads: a thread is one more cpu on the engine of its process, with the memory, the files and the signal handlers of the process and a signal mask,
// an alternate signal stack and a wait of its own. The threads of every process take turns on the stepping thread (lib.rs), whose guest code workers
// may run (workers.rs). This file holds what a thread waits for, futexes, robust lists, the alternate signal stack and the clone of a thread.
use crate::answer::{signed_answer, Answer};
use crate::guest::Core;
use crate::host::*;
use crate::shared_file::FileKey;
use crate::syscall::calls::{identity_state, sigevents_state};
use crate::{After, ArmuLinux, Proc, Vforked};
use armuser_linux_logic::args::{uint, Args};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::processes::NewThread;

mod altstack;
mod futex;
mod robust;

// sigaltstack (include/uapi/asm-generic/signal.h and arch/arm64/include/uapi/asm/signal.h values).
pub(crate) const SS_ONSTACK: u32 = 1;
pub(crate) const SS_DISABLE: u32 = 2;
const SS_AUTODISARM: u32 = 1 << 31;
pub(crate) const MINSIGSTKSZ: u64 = 5120;

// What Linux names a futex word by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FutexKey {
    Address { space: u64, addr: u64, private: bool }, // private: the operation has FUTEX_PRIVATE_FLAG
    Object { ino: u64, offset: u64 },
    File { file: FileKey, offset: u64 },
}

// What a thread waits for. Proc::wait_for starts every wait of a system call; the scheduler ends it (ArmuLinux::run and unpark in lib.rs) or a signal
// does (Proc::enter_handler). While a thread waits in a system call its pc is at the svc of the call that waits.
#[derive(Clone, PartialEq)]
pub(crate) enum Wait {
    None,
    // The system call runs again at every turn until it can finish: a pipe, a child, a stream of the host that answered "not now" (Thread::host).
    Retry,
    // The same for a wait for events (ppoll, pselect6, epoll_pwait), which may have a deadline: the scheduler ends a timed one when every thread waits
    // (ArmuLinux::idle). A handler never restarts it: the call fails with EINTR whatever SA_RESTART says.
    Poll,
    // Keep the open end across descriptor replacement. A slave has passed job control and sampled the line settings.
    TerminalRead(crate::terminals_state::Read),
    // Parked until a futex wake names the address, in the order of seq.
    Futex { key: FutexKey, bitset: u32, seq: u64 },
    // Parked until the deadline. rem is where nanosleep reports the time left when a handler interrupts it, or 0.
    Sleep { rem: u64 },
    // Parked in a host call (hostcall.rs): the thread entered the hostcall region, pc is its return address and the registers are the embedder's.
    // Not held, it is the thread of an event that was reported and goes on at its next turn; held, it stays until the embedder resumes it.
    Hostcall { held: bool },
    // Parked until the child of a vfork has execed or exited (ArmuLinux::vfork_done). Only a signal that ends the process is acted on meanwhile (ArmuLinux::vfork_wait_turn).
    Vfork { child: i64 },
}

/// A restore recomputes the monotonic deadline for an absolute realtime wait.
#[derive(Clone, Copy)]
pub(crate) struct Until {
    pub mono: i64,
    pub wall: Option<i64>,
}

// Outside the element's send, wrote counts whole messages. A partial
// element counts only once its length has been written to the caller.
pub(crate) struct PartialSend {
    pub length_addr: u64,
    pub bytes: u64,
}

pub(crate) struct Thread {
    pub tid: i64,
    #[cfg(feature = "aarch32")]
    pub call: Option<crate::entry::Decoded>,
    #[cfg(feature = "aarch32")]
    pub arm_hostcall: Option<Box<armuser_core::CpuState>>,
    pub core: Core,
    pub sigmask: u64,
    pub pending: u64,                  // the signals sent to this thread and not acted on yet, bit sig - 1
    pub info: [[u32; 3]; 65],          // si_code, si_pid and si_status of each of them
    pub tails: [Option<[u8; 16]>; 65], // bytes 16 to 32 of its siginfo, when the sender gave them whole (post_tail)
    pub autodisarm: bool,
    pub alt: (u64, u64), // the alternate signal stack: its lowest address and its size, 0 when there is none
    pub clear_tid: u64,  // set_tid_address: the word the exit of the thread zeroes and wakes
    pub robust: u64,     // set_robust_list: the list head
    pub wait: Wait,
    pub timer_wait: crate::timers_state::Interests,
    pub deadline: Option<i64>, // of a parked wait, on the monotonic clock of the host
    pub done: Option<i64>,     // the result of a parked wait that ended: the thread returns it at its next turn
    pub wrote: u64,            // bytes a write to a full pipe has moved so far, while the call waits for room
    pub stream: Option<crate::syscall::calls::sockets_state::StreamWait>,
    pub send: Option<crate::syscall::calls::passing_state::PendingSend>,
    pub partial_send: Option<PartialSend>,
    pub batch_deadline: Option<i64>,
    pub host: bool,  // the host can end the wait: the call asked it for bytes, room or events and got none (ArmuLinux::syscall sets it)
    pub cpu_ns: u64, // the host time the thread has run, which CLOCK_THREAD_CPUTIME_ID reads
    pub wall: Option<i64>, // the deadline of a wait for an absolute time of real time, on that clock (a restore moves the deadline: lib.rs, after_restore)
    pub comm: [u8; 16],    // the name of the thread (PR_SET_NAME), NUL padded: a new thread and a forked process start with their creator's
    pub pdeathsig: u8,     // PR_SET_PDEATHSIG: a new thread and a forked process start with none
    pub sigevents: crate::syscall::calls::sigevents_state::PerThread,
    pub worker: Worker, // the thread's cpu is with a host thread of armu_linux_worker_run, or back from it with an event (lib.rs)
    pub prof_left: u64,
    pub prof_ns: u64,
    pub slice_rest: u64,
}

// Where the guest code of a thread runs (linux.h, armu_linux_worker_run).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Worker {
    None, // on the stepping thread, as without workers
    Running { began: i64, piece: i64, given: u64, left: u64 },
    Posted { ended: crate::board::Ended, began: i64, ns: u64, given: u64, left: u64 },
}

impl Thread {
    pub fn new(tid: i64, core: Core) -> Box<Thread> {
        Box::new(Thread {
            tid,
            core,
            #[cfg(feature = "aarch32")]
            call: None,
            #[cfg(feature = "aarch32")]
            arm_hostcall: None,
            sigmask: 0,
            pending: 0,
            info: [[0; 3]; 65],
            tails: [None; 65],
            autodisarm: false,
            alt: (0, 0),
            clear_tid: 0,
            robust: 0,
            wait: Wait::None,
            timer_wait: Default::default(),
            deadline: None,
            done: None,
            wrote: 0,
            stream: None,
            send: None,
            partial_send: None,
            batch_deadline: None,
            host: false,
            cpu_ns: 0,
            wall: None,
            comm: [0; 16],
            pdeathsig: 0,
            sigevents: Default::default(),
            worker: Worker::None,
            prof_left: 0,
            prof_ns: 0,
            slice_rest: 0,
        })
    }
    pub fn resumed(&self) -> bool {
        matches!(self.wait, Wait::Retry | Wait::Poll | Wait::TerminalRead(_))
    }
    pub fn polling(&self) -> bool {
        matches!(self.wait, Wait::Poll | Wait::TerminalRead(_)) && self.deadline.is_some()
    }
    pub fn parked(&self) -> bool {
        matches!(self.wait, Wait::Futex { .. } | Wait::Sleep { .. })
    }
    pub fn in_hostcall(&self) -> bool {
        matches!(self.wait, Wait::Hostcall { .. })
    }
    // Whether sp is on the alternate signal stack.
    pub fn on_alt(&self, sp: u64) -> bool {
        !self.autodisarm && sp > self.alt.0 && sp.saturating_sub(self.alt.0) <= self.alt.1
    }
    // What a parked wait returns when its deadline passes.
    pub fn timed_out(&self) -> i64 {
        if matches!(self.wait, Wait::Futex { .. }) {
            Errno::ETIMEDOUT.negated()
        } else {
            0
        }
    }
}

impl Proc {
    pub(crate) fn threads(&self) -> usize {
        self.rest.len().saturating_add(1)
    }
    pub(crate) fn each_thread(&self) -> impl Iterator<Item = &Thread> {
        core::iter::once(&*self.th).chain(self.rest.iter().map(|t| &**t))
    }
    pub(crate) fn each_thread_mut(&mut self) -> impl Iterator<Item = &mut Thread> {
        core::iter::once(&mut *self.th).chain(self.rest.iter_mut().map(|t| &mut **t))
    }

    // The one place a thread starts to wait: every system call that cannot finish now comes here (a pipe, a child, a futex, a sleep, the host). The call
    // leaves the registers alone; the scheduler moves pc back to the svc and decides when the thread goes on.
    pub(crate) fn wait_for(&mut self, what: Wait, until: Option<Until>) -> i64 {
        self.th.wait = what;
        self.th.timer_wait = Default::default();
        self.th.deadline = until.map(|u| u.mono);
        self.th.wall = until.and_then(|u| u.wall);
        self.th.done = None;
        self.after = After::Block;
        0
    }

    // Gives the turn to the next thread of the process. False when every thread has had its turn: the first one is current again.
    pub(crate) fn rotate(&mut self) -> bool {
        if let Some(next) = self.rest.pop_front() {
            self.rest.push_back(core::mem::replace(&mut self.th, next));
            self.core = self.th.core;
        }
        self.turn = self.turn.saturating_add(1);
        if self.turn >= self.threads() {
            self.turn = 0;
            return false;
        }
        true
    }

    // Adds a thread that takes its turn after the ones that still wait for theirs in this round.
    fn add_thread(&mut self, t: Box<Thread>) {
        let at = self.rest.len().saturating_sub(self.turn);
        self.rest.insert(at, t);
    }

    // Removes the current thread, which exits, and makes the next one current. None when it is the only thread. Some(false) when the round of the
    // process ended with it.
    pub(crate) fn drop_thread(&mut self) -> Option<bool> {
        let next = self.rest.pop_front()?;
        let gone = core::mem::replace(&mut self.th, next);
        if gone.tid == self.pid {
            self.departed_leader_comm = gone.comm;
        }
        self.core = self.th.core;
        self.machine.free_cpu(gone.core);
        if self.turn >= self.threads() {
            self.turn = 0;
            return Some(false);
        }
        Some(true)
    }

    // execve leaves one thread, the caller, on the first cpu of the machine, with the pid as its tid. Its signal mask and the signals pending for it stay.
    pub(crate) fn only_this_thread(&mut self) {
        if let Ok(mut locks) = self.h.state().locks.try_borrow_mut() {
            locks.process_waits_end(self.pid);
        }
        for t in self.rest.drain(..) {
            self.machine.free_cpu(t.core);
        }
        let first = self.machine.core();
        if !first.same(&self.th.core) {
            self.machine.free_cpu(self.th.core);
            self.th.core = first;
            self.core = first;
        }
        self.turn = 0;
        self.th.tid = self.pid;
        self.th.autodisarm = false;
        (self.th.alt, self.th.clear_tid, self.th.robust) = ((0, 0), 0, 0);
    }
}

impl ArmuLinux {
    pub(crate) fn threads(&self) -> usize {
        self.procs.iter().map(|p| p.threads()).fold(0, usize::saturating_add)
    }

    pub(crate) fn new_thread(&mut self, request: NewThread) -> Answer {
        let tid = self.task_id().ok_or(Errno::EAGAIN)?;
        let p = self.procs.get_mut(self.cur).ok_or(Errno::EAGAIN)?;
        if p.vforked == Vforked::Borrows {
            return Err(p.limit_halt("clone", "of a thread in the child of a vfork", ""));
        }
        let word = uint(tid.cast_unsigned()).to_le_bytes();
        // The parent store survives failure to allocate the new CPU.
        if let Some(at) = request.parent_tid {
            p.put(at, &word).ok_or(Errno::EFAULT)?;
        }
        let core = p.machine.new_cpu().map_err(|_| Errno::ENOMEM)?;
        let stack = request.child.stack;
        if !crate::arm_only!(core.inherit_arm(&p.core, stack, request.tls), false) {
            core.copy_registers(&p.core);
            core.set_x(0, 0);
            if stack != 0 {
                core.set_sp(stack);
            }
            if let Some(tls) = request.tls {
                core.set_tpidr(tls);
            }
        }
        let mut t = Thread::new(tid, core);
        t.sigmask = p.th.sigmask;
        t.comm = p.th.comm;
        if let Some(at) = request.child.set_tid {
            let _ = p.put(at, &word);
        }
        t.clear_tid = request.child.clear_tid.unwrap_or(0);
        p.add_thread(t);
        self.task_created(tid);
        #[cfg(armuser_sched_trace)]
        self.trace(crate::trace::NEW, &[uint(tid.cast_unsigned())]);
        Ok(tid.cast_unsigned())
    }

    // exit of one thread. The last thread of a process ends the process with its status.
    pub(crate) fn exit_thread(&mut self, wstatus: i32) {
        let Some(p) = self.procs.get_mut(self.cur) else { return };
        if p.rest.is_empty() {
            return self.exit(self.cur, crate::proc::Exit::Status(wstatus));
        }
        crate::syscall::calls::hooks::thread_exit(p);
        p.flush_threads(1);
        let (pid, tid) = (p.pid, p.th.tid);
        // The wakes of the exit reach the waiters of every process.
        self.lending(|p| {
            p.thread_leaves();
            0
        });
        let Some(p) = self.procs.get_mut(self.cur) else { return };
        let more = p.drop_thread();
        // The exit may have woken a thread: the turns in a row that ended waiting count again from none.
        self.waiting = 0;
        self.calls = 0;
        // The first thread that lives, in the order they were made, which is the order of their tids (find_new_reaper).
        let heir = p.each_thread().map(|t| t.tid).min().unwrap_or(pid);
        if let Some(i) = self.procs.iter().position(|p| p.pid == pid) {
            self.parent_thread_left(i, |maker| maker == tid, heir);
        }
        if more == Some(false) {
            self.cur = if self.cur.saturating_add(1) < self.procs.len() { self.cur.saturating_add(1) } else { 0 };
        }
    }

    // tkill and tgkill: a signal for one thread. tgid is the process the thread must belong to, or -1 for any.
    pub(crate) fn thread_kill(&mut self, tgid: i64, tid: i64, sig: u64) -> Answer {
        let me = self.procs.get(self.cur).map_or(0, |p| p.pid);
        if tid <= 0 || tgid == 0 || tgid < -1 {
            return Err(Errno::EINVAL.into());
        }
        let Some(i) = self.procs.iter().position(|p| p.each_thread().any(|t| t.tid == tid)) else {
            // The host can name a process leader only. Its number may still belong to a run whose leader has exited.
            if (tgid == -1 || tgid == tid) && !self.procs.iter().any(|p| p.pid == tid) && !self.zombies.iter().any(|z| z.pid == tid) {
                return self.host_kill(tid, sig);
            }
            return Err(Errno::ESRCH.into());
        };
        if tgid != -1 && !self.procs.get(i).is_some_and(|p| p.pid == tgid) {
            return Err(Errno::ESRCH.into());
        }
        // The signal number is checked once the thread is found, as the permission is (check_kill_permission): a thread that does not exist is ESRCH.
        if sig > 64 {
            return Err(Errno::EINVAL.into());
        }
        let Some(sender) = self.procs.get(self.cur) else { return Err(Errno::ESRCH.into()) };
        let uid = identity_state::creds(sender)[0].real;
        if !self.procs.get(i).is_some_and(|t| identity_state::may_signal(sender, t, sig)) {
            return Err(Errno::EPERM.into());
        }
        if sig != 0 {
            if let Some(p) = self.procs.get_mut(i) {
                // SI_TKILL. A real-time signal that does not fit behind those that wait fails the call (EAGAIN), as a kernel's does.
                return signed_answer(sigevents_state::post(p, tid, sig, sigevents_state::Instance::user(-6, uint(me.cast_unsigned()), uid)));
            }
        }
        Ok(0)
    }

    // What must hold between two turns. The checks are cheap and compiled into debug builds only.
    pub(crate) fn check(&self) {
        debug_assert!(self.procs.is_empty() || self.cur < self.procs.len(), "the current process exists");
        for (i, p) in self.procs.iter().enumerate() {
            debug_assert!(p.core.same(&p.th.core), "a process runs the cpu of its current thread");
            debug_assert!(p.turn < p.threads(), "the turn counts threads of the process");
            debug_assert!(i == self.cur || p.turn == 0, "only the current process is inside a round of its threads");
            debug_assert!(
                p.th.wait != Wait::None || (p.th.deadline.is_none() && p.th.done.is_none()),
                "a thread that does not wait has no deadline and no result"
            );
            for t in p.each_thread() {
                debug_assert!(
                    t.parked() || t.polling() || matches!(t.wait, Wait::Vfork { .. }) || t.done.is_none(),
                    "only a parked wait, a wait for events or a vfork ends with a stored result"
                );
                debug_assert!(t.wait != Wait::Retry || t.deadline.is_none(), "a call that runs again has no deadline");
                debug_assert!(!t.host || t.resumed(), "only a call that runs again waits for the host");
                debug_assert!(
                    !t.in_hostcall() || (t.deadline.is_none() && t.done.is_none() && t.wrote == 0),
                    "a thread in a host call is in no system call"
                );
                debug_assert!(p.each_thread().filter(|o| o.core.same(&t.core)).count() == 1, "every thread has a cpu of its own");
                debug_assert!(self.procs.iter().flat_map(|q| q.each_thread()).filter(|o| o.tid == t.tid).count() == 1, "a tid names one thread");
            }
        }
        debug_assert!(self.waiting <= self.threads(), "no more turns ended waiting than there are threads");
    }
}
