// Threads: a thread is one more cpu on the engine of its process, with the memory, the files and the signal handlers of the process and a signal mask,
// an alternate signal stack and a wait of its own. The threads of every process take turns on the stepping thread (lib.rs), whose guest code workers
// may run (workers.rs). This file holds what a thread waits for, futexes, robust lists, the alternate signal stack and the clone of a thread.
use crate::guest::Core;
use crate::host::*;
use crate::shared_file::FileKey;
use crate::syscall::calls::{identity_state, sigevents_state};
use crate::syscall::{err, ESRCH};
use crate::table;
use crate::ARMU_STOP_UNIMPLEMENTED;
use crate::{After, ArmuLinux, Proc, Vforked};

pub(crate) const ETIMEDOUT: i32 = 110;
// Threads of all processes together, so that a loop of clones cannot grow the run without end.
const MAX_THREADS: usize = 256;

// clone flags (include/uapi/linux/sched.h values).
const CSIGNAL: u64 = 0xff;
const CLONE_VM: u64 = 0x100;
const CLONE_FS: u64 = 0x200;
const CLONE_FILES: u64 = 0x400;
const CLONE_SIGHAND: u64 = 0x800;
pub(crate) const CLONE_THREAD: u64 = 0x10000;
const CLONE_SYSVSEM: u64 = 0x40000;
const CLONE_SETTLS: u64 = 0x80000;
pub(crate) const CLONE_PARENT_SETTID: u64 = 0x10_0000;
pub(crate) const CLONE_CHILD_CLEARTID: u64 = 0x20_0000;
const CLONE_DETACHED: u64 = 0x40_0000;
pub(crate) const CLONE_CHILD_SETTID: u64 = 0x100_0000;

// futex operations and flags (include/uapi/linux/futex.h values).
const FUTEX_WAIT: u32 = 0;
const FUTEX_WAKE: u32 = 1;
const FUTEX_REQUEUE: u32 = 3;
const FUTEX_CMP_REQUEUE: u32 = 4;
const FUTEX_WAKE_OP: u32 = 5;
const FUTEX_WAIT_BITSET: u32 = 9;
const FUTEX_WAKE_BITSET: u32 = 10;
const FUTEX_LOCK_PI2: u32 = 13; // the last operation Linux knows
const FUTEX_PRIVATE_FLAG: u32 = 128;
const FUTEX_CLOCK_REALTIME: u32 = 256;
// The lock word of a robust futex: the tid of the owner, and two flags.
const FUTEX_WAITERS: u32 = 0x8000_0000;
const FUTEX_OWNER_DIED: u32 = 0x4000_0000;
const FUTEX_TID_MASK: u32 = 0x3fff_ffff;
const ROBUST_LIST_LIMIT: usize = 2048; // entries the exit of a thread walks, the list is guest memory and may be a loop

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
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Wait {
    None,
    // The system call runs again at every turn until it can finish: a pipe, a child, a stream of the host that answered "not now" (Thread::host).
    Retry,
    // The same for a wait for events (ppoll, pselect6, epoll_pwait), which may have a deadline: the scheduler ends a timed one when every thread waits
    // (ArmuLinux::idle). A handler never restarts it: the call fails with EINTR whatever SA_RESTART says.
    Poll,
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
    pub alt: (u64, u64),               // the alternate signal stack: its lowest address and its size, 0 when there is none
    pub clear_tid: u64,                // set_tid_address: the word the exit of the thread zeroes and wakes
    pub robust: u64,                   // set_robust_list: the list head
    pub wait: Wait,
    pub deadline: Option<i64>, // of a parked wait, on the monotonic clock of the host
    pub done: Option<i64>,     // the result of a parked wait that ended: the thread returns it at its next turn
    pub wrote: u64,            // bytes a write to a full pipe has moved so far, while the call waits for room
    pub host: bool,            // the host can end the wait: the call asked it for bytes, room or events and got none (ArmuLinux::syscall sets it)
    pub resumed: bool,         // the system call in progress is a call that waited and runs again, not a new one: it finds its deadline in `deadline`
    pub cpu_ns: u64,           // the host time the thread has run, which CLOCK_THREAD_CPUTIME_ID reads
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
            alt: (0, 0),
            clear_tid: 0,
            robust: 0,
            wait: Wait::None,
            deadline: None,
            done: None,
            wrote: 0,
            host: false,
            resumed: false,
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
    pub fn parked(&self) -> bool {
        matches!(self.wait, Wait::Futex { .. } | Wait::Sleep { .. })
    }
    pub fn in_hostcall(&self) -> bool {
        matches!(self.wait, Wait::Hostcall { .. })
    }
    // Whether sp is on the alternate signal stack.
    pub fn on_alt(&self, sp: u64) -> bool {
        sp > self.alt.0 && sp - self.alt.0 <= self.alt.1
    }
    // What a parked wait returns when its deadline passes.
    pub fn timed_out(&self) -> i64 {
        match self.wait {
            Wait::Futex { .. } => err(ETIMEDOUT),
            _ => 0,
        }
    }
}

impl Proc {
    pub(crate) fn threads(&self) -> usize {
        self.rest.len() + 1
    }
    pub(crate) fn each_thread(&self) -> impl Iterator<Item = &Thread> {
        std::iter::once(&*self.th).chain(self.rest.iter().map(|t| &**t))
    }
    pub(crate) fn each_thread_mut(&mut self) -> impl Iterator<Item = &mut Thread> {
        std::iter::once(&mut *self.th).chain(self.rest.iter_mut().map(|t| &mut **t))
    }

    // The one place a thread starts to wait: every system call that cannot finish now comes here (a pipe, a child, a futex, a sleep, the host). The call
    // leaves the registers alone; the scheduler moves pc back to the svc and decides when the thread goes on.
    pub(crate) fn wait_for(&mut self, what: Wait, deadline: Option<i64>) -> i64 {
        self.th.wait = what;
        self.th.deadline = deadline;
        self.th.wall = None;
        self.th.done = None;
        self.after = After::Block;
        0
    }

    // Gives the turn to the next thread of the process. False when every thread has had its turn: the first one is current again.
    pub(crate) fn rotate(&mut self) -> bool {
        if let Some(next) = self.rest.pop_front() {
            self.rest.push_back(std::mem::replace(&mut self.th, next));
            self.core = self.th.core;
        }
        self.turn += 1;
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
        let gone = std::mem::replace(&mut self.th, next);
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
        (self.th.alt, self.th.clear_tid, self.th.robust) = ((0, 0), 0, 0);
    }

    pub(crate) fn timespec(&self, addr: u64) -> Result<i64, i64> {
        #[cfg(feature = "aarch32")]
        let (Some(sec), Some(nsec)) = self.time_values(addr) else {
            return Err(err(ARMU_ERRNO_EFAULT));
        };
        #[cfg(not(feature = "aarch32"))]
        let (Some(sec), Some(nsec)) =
            (self.mem.read_u64(addr).map(|v| v as i64), addr.checked_add(8).and_then(|a| self.mem.read_u64(a)).map(|v| v as i64))
        else {
            return Err(err(ARMU_ERRNO_EFAULT));
        };
        if sec < 0 || !(0..1_000_000_000).contains(&nsec) {
            return Err(err(ARMU_ERRNO_EINVAL));
        }
        Ok(sec.saturating_mul(1_000_000_000).saturating_add(nsec))
    }

    // A futex address identifies a word within one process.
    pub(crate) fn futex(&mut self, a: [u64; 6]) -> i64 {
        let (uaddr, op, val, uaddr2, val3) = (a[0], a[1] as u32, a[2] as u32, a[4], a[5] as u32);
        // The operation is the word without the flags of the row. A number past the last operation is unknown to Linux, which answers ENOSYS.
        let cmd = op & !table::arg("futex", "flags").map_or(0, |f| f.mask() as u32);
        let realtime = op & FUTEX_CLOCK_REALTIME != 0;
        let shared = op & FUTEX_PRIVATE_FLAG == 0;
        if cmd > FUTEX_LOCK_PI2 {
            return err(ARMU_ERRNO_ENOSYS);
        }
        // The priority-inheritance operations, as a kernel without them answers: a C library asks before it makes such a mutex.
        if matches!(cmd, 6..=8 | 11..=13) {
            return err(ARMU_ERRNO_ENOSYS);
        }
        if !self.takes("futex", "operation", cmd as u64) {
            return 0;
        }
        // Only the waits that take an absolute time accept the flag; a plain FUTEX_WAIT counts its timeout from now and Linux refuses the flag there.
        if realtime && cmd != FUTEX_WAIT_BITSET {
            return err(ARMU_ERRNO_ENOSYS);
        }
        match cmd {
            FUTEX_WAIT | FUTEX_WAIT_BITSET => {
                let bitset = if cmd == FUTEX_WAIT { !0 } else { val3 };
                // FUTEX_WAIT counts its timeout from now. FUTEX_WAIT_BITSET names a point of the monotonic clock, or of the realtime clock with the flag.
                let mut deadline = None;
                let mut wall = None;
                if a[3] != 0 {
                    let t = match self.timespec(a[3]) {
                        Ok(t) => t,
                        Err(e) => return e,
                    };
                    let now = self.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
                    if now < 0 {
                        return now;
                    }
                    deadline = Some(if cmd == FUTEX_WAIT {
                        now.saturating_add(t)
                    } else if realtime {
                        let real = self.h.clock(ARMU_HOST_CLOCK_REALTIME);
                        if real < 0 {
                            return real;
                        }
                        wall = Some(t);
                        now.saturating_add(t.saturating_sub(real))
                    } else {
                        t
                    });
                }
                if bitset == 0 || uaddr % 4 != 0 {
                    return err(ARMU_ERRNO_EINVAL);
                }
                let Some(cur) = self.mem.load_u32(uaddr).or_else(|| self.mem.read_u32(uaddr)) else { return err(ARMU_ERRNO_EFAULT) };
                if cur != val {
                    return err(ARMU_ERRNO_EAGAIN);
                }
                let key = self.futex_key(uaddr, !shared);
                let seq = self.next_futex_seq();
                #[cfg(armuser_sched_trace)]
                self.trace_key(key, uaddr, -1);
                let r = self.wait_for(Wait::Futex { key, bitset, seq }, deadline);
                self.th.wall = wall;
                r
            }
            FUTEX_WAKE | FUTEX_WAKE_BITSET => {
                let bitset = if cmd == FUTEX_WAKE { !0 } else { val3 };
                if bitset == 0 || uaddr % 4 != 0 {
                    return err(ARMU_ERRNO_EINVAL);
                }
                if shared && self.mem.read_u32(uaddr).is_none() {
                    return err(ARMU_ERRNO_EFAULT);
                }
                // Linux wakes one waiter before it compares the count, so a count of 0 or less wakes one.
                let key = self.futex_key(uaddr, !shared);
                let woken = self.futex_wake(key, bitset, (val as i32).max(1) as u64, None);
                #[cfg(armuser_sched_trace)]
                self.trace_key(key, uaddr, woken);
                woken
            }
            FUTEX_REQUEUE | FUTEX_CMP_REQUEUE => {
                let (wake, requeue) = (val as i32, a[3] as u32 as i32);
                if wake < 0 || requeue < 0 || uaddr % 4 != 0 || uaddr2 % 4 != 0 {
                    return err(ARMU_ERRNO_EINVAL);
                }
                if shared && (self.mem.read_u32(uaddr).is_none() || self.mem.read_u32(uaddr2).is_none()) {
                    return err(ARMU_ERRNO_EFAULT);
                }
                if cmd == FUTEX_CMP_REQUEUE {
                    let Some(cur) = self.mem.read_u32(uaddr) else { return err(ARMU_ERRNO_EFAULT) };
                    if cur != val3 {
                        return err(ARMU_ERRNO_EAGAIN);
                    }
                }
                let (key, target) = (self.futex_key(uaddr, !shared), self.futex_key(uaddr2, !shared));
                self.futex_wake(key, !0, wake as u64, Some((target, requeue as u64)))
            }
            FUTEX_WAKE_OP => self.futex_wake_op([uaddr, uaddr2], shared, val as i32, a[3] as u32 as i32, val3),
            // FUTEX_FD left Linux in 2.6.26.
            _ => err(ARMU_ERRNO_ENOSYS),
        }
    }

    fn futex_key(&self, addr: u64, private: bool) -> FutexKey {
        match self.mem.shared_word(addr).filter(|_| !private) {
            Some((object, offset)) => match &object.file {
                Some(f) => FutexKey::File { file: f.key, offset },
                None => FutexKey::Object { ino: object.ino, offset },
            },
            None => FutexKey::Address { space: self.space, addr, private },
        }
    }

    #[cfg(armuser_sched_trace)]
    fn trace_key(&self, key: FutexKey, addr: u64, woken: i64) {
        let kind = match key {
            FutexKey::Address { private: true, .. } => 0,
            FutexKey::Object { .. } | FutexKey::File { .. } => 1,
            FutexKey::Address { .. } => 2,
        };
        self.h.state().traced_key.set(Some([kind, addr as u32, (addr >> 32) as u32, woken as u32]));
    }

    // Invariant: the futex_seq of a process is at least the seq of each of its waits.
    fn next_futex_seq(&mut self) -> u64 {
        let others = self.world.peers.iter().map(|p| p.futex_seq).max().unwrap_or(0);
        self.futex_seq = self.futex_seq.max(others).wrapping_add(1);
        self.futex_seq
    }

    // Returns the number of waiters woken and moved. `to` is the target of a requeue and the most it moves.
    pub(crate) fn futex_wake(&mut self, key: FutexKey, bitset: u32, wake: u64, to: Option<(FutexKey, u64)>) -> i64 {
        let matching = |t: &Thread| match t.wait {
            Wait::Futex { key: k, bitset: b, seq } if k == key && b & bitset != 0 && t.done.is_none() => Some(seq),
            _ => None,
        };
        let mut waiters: Vec<(u64, Option<usize>, usize)> = Vec::new();
        waiters.extend(self.each_thread().enumerate().filter_map(|(thread, t)| Some((matching(t)?, None, thread))));
        for (peer, p) in self.world.peers.iter().enumerate() {
            waiters.extend(p.each_thread().enumerate().filter_map(|(thread, t)| Some((matching(t)?, Some(peer), thread))));
        }
        waiters.sort_unstable();
        let mut count = 0u64;
        for (_, peer, thread) in waiters {
            let moved = if count < wake {
                None
            } else {
                let Some((target, limit)) = to else { break };
                if count - wake >= limit {
                    break;
                }
                Some((target, self.next_futex_seq()))
            };
            let p = match peer {
                None => &mut *self,
                Some(peer) => match self.world.peers.get_mut(peer) {
                    Some(p) => p,
                    None => continue,
                },
            };
            if let Some((_, seq)) = moved {
                p.futex_seq = seq;
            }
            let Some(t) = p.each_thread_mut().nth(thread) else { continue };
            match (moved, t.wait) {
                (None, _) => t.done = Some(0),
                (Some((key, seq)), Wait::Futex { bitset, .. }) => t.wait = Wait::Futex { key, bitset, seq },
                _ => continue,
            }
            count += 1;
        }
        count as i64
    }

    fn futex_wake_op(&mut self, at: [u64; 2], shared: bool, wake: i32, wake2: i32, val3: u32) -> i64 {
        let [first, second] = at;
        if first % 4 != 0 || second % 4 != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if shared && self.mem.read_u32(first).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        let Some(old) = self.mem.read_u32(second) else { return err(ARMU_ERRNO_EFAULT) };
        let signed12 = |v: u32| ((v << 20) as i32) >> 20;
        let mut arg = signed12(val3 >> 12);
        if val3 >> 31 != 0 {
            arg = 1i32.wrapping_shl(arg as u32);
        }
        let new = match val3 >> 28 & 7 {
            0 => arg as u32,
            1 => old.wrapping_add(arg as u32),
            2 => old | arg as u32,
            3 => old & !(arg as u32),
            4 => old ^ arg as u32,
            _ => return err(ARMU_ERRNO_ENOSYS),
        };
        if self.put(second, &new.to_le_bytes()).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        // As in Linux, an unknown comparison fails after the word has changed.
        let (old, with) = (old as i32, signed12(val3));
        let passes = match val3 >> 24 & 15 {
            0 => old == with,
            1 => old != with,
            2 => old < with,
            3 => old <= with,
            4 => old > with,
            5 => old >= with,
            _ => return err(ARMU_ERRNO_ENOSYS),
        };
        let key = self.futex_key(first, !shared);
        let mut woken = self.futex_wake(key, !0, wake.max(1) as u64, None);
        if passes {
            let key = self.futex_key(second, !shared);
            woken += self.futex_wake(key, !0, wake2.max(1) as u64, None);
        }
        woken
    }

    // Mark robust locks and clear the TID, waking a joiner only if the word was still mapped.
    pub(crate) fn thread_leaves(&mut self) {
        self.robust_walk(self.th.tid, self.th.robust);
        let addr = self.th.clear_tid;
        // The zero is filled in, not written: a page of a lazy area that has no memory reads as zero already, and takes none for it.
        if addr != 0
            && self.mapped(addr, addr.saturating_add(4))
            && self.mem.permits(addr, 4, crate::report::PROT_WRITE)
            && crate::abi!(self, self.mem.embedder_write(addr, &[0; 4]), self.mem.fill(addr, 4, 0)).is_some()
        {
            self.core.invalidate(addr, 4);
            self.wake_one(addr);
        }
    }

    // Linux makes the wakes at the end of a thread without FUTEX_PRIVATE_FLAG.
    fn wake_one(&mut self, addr: u64) {
        let key = self.futex_key(addr, false);
        self.futex_wake(key, !0, 1, None);
    }

    // A lock that no other process and no file can see goes with the memory, so its list is not walked.
    pub(crate) fn walks_at_end(&self) -> bool {
        self.vforked == Vforked::Borrows || self.mem.any_shared(0, u64::MAX)
    }

    pub(crate) fn process_leaves(&mut self) {
        if !self.walks_at_end() {
            return;
        }
        // The waits end first, so that no wake of the walk is spent on a thread that is going.
        for t in self.each_thread_mut() {
            (t.wait, t.done) = (Wait::None, None);
        }
        let lists: Vec<(i64, u64)> = self.each_thread().map(|t| (t.tid, t.robust)).collect();
        for (tid, head) in lists {
            self.robust_walk(tid, head);
        }
    }

    pub(crate) fn name_process_leaves(&self) {
        if self.walks_at_end() {
            for t in self.each_thread() {
                self.name_robust_list(t.robust);
            }
        }
    }

    // Before the layer ends the process of its own accord, in a run that has a page source: whether what process_leaves needs is at hand. Where
    // it is not it is on the list of the step (linux.h, "Fetch").
    pub(crate) fn lists_at_hand(&self) -> bool {
        let fetch = &self.h.state().source.fetch;
        fetch.naming(self.pid);
        self.name_process_leaves();
        fetch.named("the end of a process", false);
        !fetch.wanting()
    }

    // Name the robust list and clear-tid word before thread exit.
    pub(crate) fn name_thread_leaves(&self) {
        if self.rest.is_empty() {
            return self.name_process_leaves();
        }
        self.mem.name(self.th.clear_tid, 4);
        self.name_robust_list(self.th.robust);
    }

    fn name_robust_list(&self, head: u64) {
        let m = &self.mem;
        m.name(head, crate::abi!(self, 3 * self.pointer_size(), 24));
        let Some([first, distance, pending]) = self.robust_head(head) else { return };
        let mut at = first;
        for _ in 0..ROBUST_LIST_LIMIT {
            let entry = at & !1;
            if entry == head || self.h.state().source.fetch.full() {
                break;
            }
            m.name(entry, crate::abi!(self, self.pointer_size(), 8));
            m.name(entry.wrapping_add(distance), 4);
            let Some(next) = crate::abi!(self, self.user_word(entry), m.read_u64(entry)) else { break };
            at = next;
        }
        m.name((pending & !1).wrapping_add(distance), 4);
    }

    // The robust-futex list of the exiting thread. The guest registered a head of three words: the first entry, the signed distance from an entry to its
    // lock word, and the entry of a lock operation that may have been cut short. The entries form a ring that returns to the head. The list is guest
    // memory and can lie, so the rules are:
    //   1. The entries are all read before any lock word is written, and at most ROBUST_LIST_LIMIT are taken: a ring that never closes costs a bounded walk.
    //   2. An entry that cannot be read is the last one taken; the entries before it still count, and the pending entry does not.
    //   3. Bit 0 of an entry pointer is not part of the address. It marks a priority-inheritance lock.
    //   4. The pending entry is not released as a list member: it is released once, last, by its own rule.
    //   5. A lock word that cannot be reached, as one truncated away from a memory file, ends the walk.
    fn robust_walk(&mut self, tid: i64, head: u64) {
        let Some([first, distance, pending]) = self.robust_head(head) else { return };
        let mut locks = Vec::new();
        let mut at = first;
        let mut cut_short = false;
        for _ in 0..ROBUST_LIST_LIMIT {
            let entry = at & !1;
            if entry == head {
                break;
            }
            if entry != pending & !1 {
                locks.push((entry.wrapping_add(distance), at & 1 != 0));
            }
            let Some(next) = crate::abi!(self, self.user_word(entry), self.mem.read_u64(entry)) else {
                cut_short = true;
                break;
            };
            at = next;
        }
        for (word, inherits) in locks {
            if !self.robust_release(tid, word, inherits) {
                return;
            }
        }
        if !cut_short && pending & !1 != 0 {
            self.robust_release_pending(tid, (pending & !1).wrapping_add(distance), pending & 1 != 0);
        }
    }

    fn robust_head(&self, head: u64) -> Option<[u64; 3]> {
        if head == 0 {
            return None;
        }
        let word = |at: u64| head.checked_add(at).and_then(|a| crate::abi!(self, self.mem.read_u32(a).map(u64::from), self.mem.read_u64(a)));
        Some(crate::abi!(self, crate::a32::thread::head(word(0)?, word(4)?, word(8)?), [word(0)?, word(8)?, word(16)?]))
    }

    // The lock word of a robust lock, or None when the exiting thread has no say over it: the address must be aligned and readable.
    fn robust_word(&self, word: u64) -> Option<u32> {
        if !word.is_multiple_of(4) {
            return None;
        }
        self.mem.read_u32(word)
    }

    // A lock in the list. When the word names the exiting thread as owner, the owner is replaced by FUTEX_OWNER_DIED and the waiters bit stays; if
    // that bit was set, one waiter is woken to take the lock over. A priority-inheritance lock is marked but nobody is woken here. False when the
    // word cannot be read or written.
    fn robust_release(&mut self, tid: i64, word: u64, inherits: bool) -> bool {
        let Some(value) = self.robust_word(word) else { return false };
        if (value & FUTEX_TID_MASK) as i64 != tid {
            return true;
        }
        let marked = (value & FUTEX_WAITERS) | FUTEX_OWNER_DIED;
        if self.put(word, &marked.to_le_bytes()).is_none() {
            return false;
        }
        if !inherits && value & FUTEX_WAITERS != 0 {
            self.wake_one(word);
        }
        true
    }

    // The lock operation that was under way. If its word already names the exiting thread it is released as any other lock. If an unlock had cleared
    // the word (it holds 0) the wake that follows the clearing may not have happened, so one waiter is woken.
    fn robust_release_pending(&mut self, tid: i64, word: u64, inherits: bool) {
        if !inherits && self.robust_word(word) == Some(0) {
            self.wake_one(word);
            return;
        }
        self.robust_release(tid, word, inherits);
    }

    // Sets the alternate signal stack from the stack_t fields, as sigaltstack and rt_sigreturn do. Err is the negated errno.
    pub(crate) fn set_altstack(&mut self, sp: u64, flags: u32, size: u64) -> Result<(), i64> {
        if self.th.on_alt(crate::abi!(self, self.stack_pointer(), self.core.x(31))) {
            return Err(err(ARMU_ERRNO_EPERM));
        }
        if flags & SS_AUTODISARM != 0 {
            self.takes("sigaltstack", "ss_flags", flags as u64);
            return Ok(());
        }
        match flags {
            SS_DISABLE => self.th.alt = (0, 0),
            0 | SS_ONSTACK => {
                if size < crate::abi!(self, 2048, MINSIGSTKSZ) {
                    return Err(err(ARMU_ERRNO_ENOMEM));
                }
                self.th.alt = (sp, size);
            }
            _ => return Err(err(ARMU_ERRNO_EINVAL)),
        }
        Ok(())
    }

    // The stack_t of the current thread: ss_sp, ss_flags, ss_size.
    pub(crate) fn altstack(&self) -> [u8; 24] {
        let flags = if self.th.alt.1 == 0 {
            SS_DISABLE
        } else if self.th.on_alt(crate::abi!(self, self.stack_pointer(), self.core.x(31))) {
            SS_ONSTACK
        } else {
            0
        };
        let mut k = [0u8; 24];
        for (at, v) in [(0, self.th.alt.0), (8, flags as u64), (16, self.th.alt.1)] {
            if let Some(d) = k.get_mut(at..at + 8) {
                d.copy_from_slice(&v.to_le_bytes());
            }
        }
        k
    }

    pub(crate) fn sigaltstack(&mut self, new: u64, old: u64) -> i64 {
        let mut next = None;
        if new != 0 {
            let Some(b) = crate::abi!(self, self.arm_stack(new), self.mem.read_array::<24>(new)) else { return err(ARMU_ERRNO_EFAULT) };
            let word = |at: usize| b.get(at..at + 8).and_then(|w| <[u8; 8]>::try_from(w).ok()).map_or(0, u64::from_le_bytes);
            next = Some((word(0), word(8) as u32, word(16)));
        }
        let before = self.altstack();
        if let Some((sp, flags, size)) = next {
            if let Err(e) = self.set_altstack(sp, flags, size) {
                return e;
            }
        }
        if old != 0 && crate::abi!(self, self.put(old, &crate::a32::layout::stack(&before)), self.put(old, &before)).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        0
    }
}

impl ArmuLinux {
    pub(crate) fn threads(&self) -> usize {
        self.procs.iter().map(|p| p.threads()).sum()
    }

    // CLONE_THREAD receives normalized flags, stack, parent tid pointer, TLS and child tid pointer.
    pub(crate) fn clone_thread(&mut self, a: [u64; 6]) -> (i64, After) {
        let flags = a[0];
        if flags & CLONE_SIGHAND == 0 || flags & CLONE_VM == 0 {
            return (err(ARMU_ERRNO_EINVAL), After::Return);
        }
        if let Some(why) = table::arg("clone", "flags").and_then(|f| f.refuse("clone", flags & !CSIGNAL)) {
            self.stop(ARMU_STOP_UNIMPLEMENTED, &why);
            return (0, After::Return);
        }
        let shares = CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD;
        let known =
            shares | CSIGNAL | CLONE_SYSVSEM | CLONE_SETTLS | CLONE_PARENT_SETTID | CLONE_CHILD_CLEARTID | CLONE_CHILD_SETTID | CLONE_DETACHED;
        if flags & shares != shares || flags & !known != 0 {
            self.stop(
                ARMU_STOP_UNIMPLEMENTED,
                &table::limit("clone", "a thread shares the memory, the files and the signal handlers", &format!("flags 0x{:x}", flags)),
            );
            return (0, After::Return);
        }
        if self.threads() >= MAX_THREADS {
            return (err(ARMU_ERRNO_EAGAIN), After::Return);
        }
        // The child of a vfork may run on the memory of its parent, whose cpus the threads of the child would share.
        if self.procs.get(self.cur).is_some_and(|p| p.vforked == Vforked::Borrows) {
            self.stop(ARMU_STOP_UNIMPLEMENTED, &table::limit("clone", "of a thread in the child of a vfork", ""));
            return (0, After::Return);
        }
        let tid = self.next_pid;
        let Some(p) = self.procs.get_mut(self.cur) else { return (err(ARMU_ERRNO_EAGAIN), After::Return) };
        if flags & CLONE_PARENT_SETTID != 0 && p.put(a[2], &(tid as u32).to_le_bytes()).is_none() {
            return (err(ARMU_ERRNO_EFAULT), After::Return);
        }
        let Ok(core) = p.machine.new_cpu() else { return (err(ARMU_ERRNO_ENOMEM), After::Return) };
        // Only ARM passes TLS with the bank copy.
        if !crate::arm_only!(core.inherit_arm(&p.core, a[1], (flags & CLONE_SETTLS != 0).then_some(a[3])), false) {
            core.copy_registers(&p.core);
            core.set_x(0, 0);
            if a[1] != 0 {
                core.set_sp(a[1]);
            }
            if flags & CLONE_SETTLS != 0 {
                core.set_tpidr(a[3]);
            }
        }
        let mut t = Thread::new(tid, core);
        t.sigmask = p.th.sigmask;
        t.comm = p.th.comm;
        if flags & CLONE_CHILD_SETTID != 0 {
            let _ = p.put(a[4], &(tid as u32).to_le_bytes());
        }
        if flags & CLONE_CHILD_CLEARTID != 0 {
            t.clear_tid = a[4];
        }
        p.add_thread(t);
        self.next_pid = self.next_pid.saturating_add(1);
        #[cfg(armuser_sched_trace)]
        self.trace(crate::trace::NEW, &[tid as u32]);
        (tid, After::Return)
    }

    // exit of one thread. The last thread of a process ends the process with its status.
    pub(crate) fn exit_thread(&mut self, wstatus: i32) {
        let Some(p) = self.procs.get_mut(self.cur) else { return };
        if p.rest.is_empty() {
            return self.exit(self.cur, wstatus);
        }
        crate::syscall::calls::hooks::thread_exit(p);
        p.profile_flush(false);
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
            self.cur = if self.cur + 1 < self.procs.len() { self.cur + 1 } else { 0 };
        }
    }

    // tkill and tgkill: a signal for one thread. tgid is the process the thread must belong to, or -1 for any.
    pub(crate) fn thread_kill(&mut self, tgid: i64, tid: i64, sig: u64) -> i64 {
        let me = self.procs.get(self.cur).map_or(0, |p| p.pid);
        if tid <= 0 || tgid == 0 || tgid < -1 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(i) = self.procs.iter().position(|p| (tgid == -1 || p.pid == tgid) && p.each_thread().any(|t| t.tid == tid)) else {
            return err(ESRCH);
        };
        // The signal number is checked once the thread is found, as the permission is (check_kill_permission): a thread that does not exist is ESRCH.
        if sig > 64 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(sender) = self.procs.get(self.cur) else { return err(ESRCH) };
        let uid = identity_state::creds(sender)[0].real;
        if !self.procs.get(i).is_some_and(|t| identity_state::may_signal(sender, t)) {
            return err(ARMU_ERRNO_EPERM);
        }
        if sig != 0 {
            if let Some(p) = self.procs.get_mut(i) {
                // SI_TKILL. A real-time signal that does not fit behind those that wait fails the call (EAGAIN), as a kernel's does.
                return sigevents_state::post(p, tid, sig, sigevents_state::Instance::user(-6, me as u32, uid));
            }
        }
        0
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
                    t.parked() || t.wait == Wait::Poll || matches!(t.wait, Wait::Vfork { .. }) || t.done.is_none(),
                    "only a parked wait, a wait for events or a vfork ends with a stored result"
                );
                debug_assert!(t.wait != Wait::Retry || t.deadline.is_none(), "a call that runs again has no deadline");
                debug_assert!(!t.host || matches!(t.wait, Wait::Retry | Wait::Poll), "only a call that runs again waits for the host");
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
