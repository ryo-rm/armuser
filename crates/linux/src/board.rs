#![forbid(unsafe_code)]
// The board that armu_linux_step and the host threads in armu_linux_worker_run share (linux.h). A worker holds one slot. The stepping thread puts a
// cpu and a budget in a free slot of an attached worker; the worker runs the cpu, writes what ended the run into the slot and posts it; the stepping
// thread takes it and frees the slot. Every slot, and every change of its state, is under the one lock of the board: a side looks at the states under
// the lock before it waits on a condition variable of that lock, so a post or an assignment made before the wait is seen at the wake that follows.
//
// A slot is Free, Assigned, Running or Posted:
//   Free -> Assigned      the stepping thread (assign), in a slot of an attached worker
//   Assigned -> Running   its worker, which then runs the cpu without the lock
//   Running -> Posted     its worker, once the run returned and a stop asked during it is taken back (below)
//   Posted -> Free        the stepping thread (take)
// The stepping thread asks a stop (stop_all) only of the cpu of an Assigned or Running slot, and the worker leaves Running only under the lock, so a
// request lands while the run is under way or before it begins. The core keeps a request that another event beat for the next run of the cpu
// (cpu.h): the worker takes such a request back with a run that returns the stop at once, so the cpu it posts has none pending.
// A worker attaches to a slot that no worker holds and leaves it at a stop (Board::stop), once its slot holds no cpu to run. A stop asks the
// workers attached when it is called; until the last of them has left, a worker that comes is refused, and then the board takes workers again.
// A WebAssembly build without shared memory has no workers (Board::work): what only they use is unused there.
#![cfg_attr(all(target_family = "wasm", not(armuser_shared_memory)), allow(dead_code))]
use armuser_core::ffi::{RawEvent, ARMU_EV_YIELD, ARMU_YIELD_STOP_REQUEST};
use core::sync::atomic::Ordering;
// Loom's lock, condition variables and atomic under cfg(loom), where tests/loom/board.rs explores the interleavings of the board.
#[cfg(not(loom))]
use core::sync::atomic::{AtomicU32, AtomicU64};
use core::time::Duration;
#[cfg(loom)]
use loom::sync::{atomic::AtomicU32, atomic::AtomicU64, Condvar, Mutex, MutexGuard};
#[cfg(not(loom))]
use std::sync::{Condvar, Mutex, MutexGuard};

// The workers a run can have at a time.
pub(crate) const SLOTS: usize = 64;

// How long a side looks for the other's hand-off before it sleeps on a condition variable: one that comes within it costs no wake-up.
#[cfg(all(not(loom), not(all(target_family = "wasm", target_os = "unknown"))))]
const SPIN: Duration = Duration::from_micros(20);

// Where no clock exists (WebAssembly without an operating system, whose std has no Instant), a count of looks bounds the spin in place of SPIN.
#[cfg(all(not(loom), target_family = "wasm", target_os = "unknown"))]
const LOOKS: u32 = 20_000;

// Whether this build has no clock to time a wait by (Pace).
const CLOCKLESS: bool = cfg!(all(not(loom), target_family = "wasm", target_os = "unknown"));

// Without a clock, a side that sleeps at once still spins on every PROBE-th wait, to find out whether hand-offs come quickly again (Pace).
const PROBE: u32 = 8;

// The tries for the lock before a side sleeps on it (hold).
#[cfg(not(loom))]
const TRIES: u32 = 200;

enum Spin {
    Changed,
    Expired,
}

// Spins until `changed` or for SPIN (LOOKS without a clock); whether it changed. Under Loom it does not spin: the condition variables decide.
#[cfg(all(not(loom), not(all(target_family = "wasm", target_os = "unknown"))))]
fn spin_until(changed: impl Fn() -> bool) -> Spin {
    let start = std::time::Instant::now();
    loop {
        for _ in 0..64 {
            if changed() {
                return Spin::Changed;
            }
            core::hint::spin_loop();
        }
        if start.elapsed() >= SPIN {
            return Spin::Expired;
        }
    }
}
#[cfg(all(not(loom), target_family = "wasm", target_os = "unknown"))]
fn spin_until(changed: impl Fn() -> bool) -> Spin {
    for _ in 0..LOOKS {
        if changed() {
            return Spin::Changed;
        }
        core::hint::spin_loop();
    }
    Spin::Expired
}
#[cfg(loom)]
fn spin_until(_changed: impl Fn() -> bool) -> Spin {
    Spin::Expired
}

// When a wait began, to tell whether it ended within SPIN. Under Loom, and without a clock, no wait does (Pace does not ask there).
#[cfg(all(not(loom), not(all(target_family = "wasm", target_os = "unknown"))))]
struct Began(std::time::Instant);
#[cfg(all(not(loom), not(all(target_family = "wasm", target_os = "unknown"))))]
impl Began {
    fn now() -> Began {
        Began(std::time::Instant::now())
    }
    fn within_spin(&self) -> bool {
        self.0.elapsed() < SPIN
    }
}
#[cfg(any(loom, all(target_family = "wasm", target_os = "unknown")))]
struct Began;
#[cfg(any(loom, all(target_family = "wasm", target_os = "unknown")))]
impl Began {
    fn now() -> Began {
        Began
    }
    fn within_spin(&self) -> bool {
        false
    }
}

// Whether a side spins before it sleeps on a condition variable: while the hand-offs it waits for come soon after it begins to wait. Each side
// keeps its own between its waits. With a clock, a wait is quick when its sleep ended within SPIN. Without one (CLOCKLESS), it is quick when its
// spin saw the hand-off; a side that was not sleeps at once, except on every PROBE-th wait, which spins to look again.
#[derive(Clone, Copy)]
struct Pace<const WITHOUT_CLOCK: bool> {
    quick: bool,
    waits: u32,
}

impl<const WITHOUT_CLOCK: bool> Pace<WITHOUT_CLOCK> {
    const FIRST: Self = Pace { quick: true, waits: 0 };

    // A wait begins: whether it spins first.
    fn spins(&mut self) -> bool {
        self.waits = self.waits.wrapping_add(1);
        self.quick || (WITHOUT_CLOCK && self.waits.is_multiple_of(PROBE))
    }

    // The spin of this wait saw the hand-off or not.
    fn spun(&mut self, saw: Spin) {
        if WITHOUT_CLOCK {
            self.quick = matches!(saw, Spin::Changed);
        }
    }

    // The wait slept on its condition variable from `began`.
    fn slept(&mut self, began: &Began) {
        if !WITHOUT_CLOCK {
            self.quick = began.within_spin();
        }
    }
}

// The pace of this build.
type SidePace = Pace<CLOCKLESS>;

// What a worker runs: a cpu of the run (guest::Lent), which any thread may run, one at a time, and any thread may ask to stop (cpu.h).
pub(crate) trait Cpu: Clone + Send {
    // armu_cpu_run with the budget and no flags.
    fn run(&self, budget: u64) -> Ended;
    // armu_cpu_request_stop.
    fn request_stop(&self);
}

// What ended a run: the result of armu_cpu_run and the members of its event that the layer reads.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(crate) struct Ended {
    pub result: i32,
    pub kind: u32,
    pub code: u32,
    pub addr: u64,
    pub insn: u32,
    pub size: u32,
    pub ran: u64, // the instructions the run executed (armu_event.ran)
}

impl Ended {
    pub(crate) fn of(result: i32, ev: &RawEvent) -> Ended {
        Ended { result, kind: ev.kind, code: ev.code, addr: ev.addr, insn: ev.insn, size: ev.size, ran: ev.ran }
    }
    pub(crate) fn event(&self) -> RawEvent {
        let mut ev = RawEvent::default();
        (ev.kind, ev.code, ev.addr, ev.insn, ev.size) = (self.kind, self.code, self.addr, self.insn, self.size);
        ev
    }
    fn stopped(&self) -> bool {
        self.result == 0 && self.kind == ARMU_EV_YIELD && self.code == ARMU_YIELD_STOP_REQUEST
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    Free,
    Assigned, // a cpu waits for the worker
    Running,  // the worker runs it
    Posted,   // the run ended and what ended it waits for the stepping thread
}

struct Slot<C> {
    attached: bool, // a worker holds the slot
    state: State,
    cpu: Option<C>,
    budget: u64,
    tid: i64,         // the thread of the cpu: the stepping thread's own note
    stop_asked: bool, // stop_all asked the cpu to stop since it was assigned
    ended: Ended,
}

#[cfg(any(not(target_family = "wasm"), armuser_shared_memory))]
impl<C: Cpu> Slot<C> {
    fn finish(&mut self, ended: Ended, cpu: Option<&C>) {
        self.ended = ended;
        // A stop asked during the run that another event beat is still pending in the core: this run returns it without executing an
        // instruction (cpu.h). stop_all asks only under the lock, which this side holds, so no request can follow.
        if self.stop_asked && !ended.stopped() {
            if let Some(c) = cpu {
                if !c.run(1).stopped() {
                    self.ended = Ended { result: armuser_core::ffi::ARMU_ERR_STATE, ..Ended::default() };
                }
            }
        }
        self.state = State::Posted;
    }
}

struct Slots<C> {
    #[cfg(feature = "aarch32")]
    arm: bool,
    slots: [Slot<C>; SLOTS],
    leaving: bool,  // a stop asked the attached workers to leave and one has not yet: only while one is attached
    pace: SidePace, // the stepping thread's, for its waits for a post
    slices: u64,    // the slices handed out
    running: u32,   // the slots that are Running
    most: u32,      // the most that were Running at once
}

impl<C> Slots<C> {
    fn any(&self, states: &[State]) -> bool {
        self.slots.iter().any(|s| states.contains(&s.state))
    }
}

pub(crate) struct Board<C> {
    lock: Mutex<Slots<C>>,
    attached: AtomicU32, // the workers attached: written under the lock, read without it as a hint (assign decides; workers reads under it)
    posts: AtomicU32,    // the posts so far: written under the lock, read without it by the stepping thread's spin and take
    taken: AtomicU32,    // the posts taken so far: written under the lock, read without it by take
    busy: AtomicU32,     // the slots that are Running: written under the lock, read without it by handled
    beside: AtomicU64,   // the system calls handled while a slot was Running (handled)
    again: AtomicU64,    // the faults after which the thread ran its instruction again (ran_again)
    gens: [AtomicU32; SLOTS], // the assignments of each slot and the stops: written under the lock, read without it by its worker's spin
    work: [Condvar; SLOTS], // the worker of each slot waits on its own for an assignment
    posted: Condvar,     // the stepping thread waits here for a post
}

impl<C> Default for Board<C> {
    fn default() -> Board<C> {
        let slot = || Slot { attached: false, state: State::Free, cpu: None, budget: 0, tid: 0, stop_asked: false, ended: Ended::default() };
        Board {
            lock: Mutex::new(Slots {
                slots: core::array::from_fn(|_| slot()),
                #[cfg(feature = "aarch32")]
                arm: false,
                leaving: false,
                pace: SidePace::FIRST,
                slices: 0,
                running: 0,
                most: 0,
            }),
            attached: AtomicU32::new(0),
            posts: AtomicU32::new(0),
            taken: AtomicU32::new(0),
            busy: AtomicU32::new(0),
            beside: AtomicU64::new(0),
            again: AtomicU64::new(0),
            gens: core::array::from_fn(|_| AtomicU32::new(0)),
            work: core::array::from_fn(|_| Condvar::new()),
            posted: Condvar::new(),
        }
    }
}

impl<C: Cpu> Board<C> {
    fn hold(&self) -> MutexGuard<'_, Slots<C>> {
        // The lock is held for a few loads and stores: a side that finds it taken tries again for a while before it sleeps on it, which on some
        // hosts costs a call into the kernel for each side. No code that holds the lock panics, so it is never poisoned; a poisoned one would
        // still hold consistent slots.
        #[cfg(not(loom))]
        for _ in 0..TRIES {
            match self.lock.try_lock() {
                Ok(b) => return b,
                Err(std::sync::TryLockError::Poisoned(e)) => return e.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => core::hint::spin_loop(),
            }
        }
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    // Whether a worker is attached.
    pub(crate) fn attached(&self) -> bool {
        self.attached.load(Ordering::Relaxed) != 0
    }

    // Gives the cpu of thread tid to a free worker for a run of budget instructions. False when every attached worker has a cpu.
    pub(super) fn assign(&self, cpu: C, budget: u64, tid: i64) -> bool {
        let mut b = self.hold();
        let Some(i) = b.slots.iter().position(|s| s.attached && s.state == State::Free) else { return false };
        let Some(s) = b.slots.get_mut(i) else { return false };
        (s.cpu, s.budget, s.tid, s.stop_asked, s.state) = (Some(cpu), budget, tid, false, State::Assigned);
        b.slices = b.slices.saturating_add(1);
        if let Some(g) = self.gens.get(i) {
            g.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(w) = self.work.get(i) {
            w.notify_one();
        }
        true
    }

    // What a worker posted and the thread it was for; the slot is free again. None when no slot is posted.
    pub(crate) fn take(&self) -> Option<(i64, Ended)> {
        // Every post is counted under the lock before its notify, and the stepping thread takes the lock before it waits or after a wait: a post
        // that a wait saw is counted here.
        if self.posts.load(Ordering::Acquire) == self.taken.load(Ordering::Relaxed) {
            return None;
        }
        let mut b = self.hold();
        let s = b.slots.iter_mut().find(|s| s.state == State::Posted)?;
        (s.state, s.cpu) = (State::Free, None);
        let r = (s.tid, s.ended);
        self.taken.fetch_add(1, Ordering::Relaxed);
        Some(r)
    }

    // Blocks until a worker posts, or for at most `most`.
    pub(crate) fn wait_posted(&self, most: Duration) {
        if self.posts.load(Ordering::Acquire) != self.taken.load(Ordering::Relaxed) {
            return;
        }
        let mut b = self.hold();
        if b.any(&[State::Posted]) {
            return;
        }
        // The stepping thread spins only while posts have come soon after it began to wait: while workers run long slices it sleeps at once.
        if b.pace.spins() {
            let seen = self.posts.load(Ordering::Relaxed);
            drop(b);
            let saw = spin_until(|| self.posts.load(Ordering::Relaxed) != seen);
            b = self.hold();
            b.pace.spun(saw);
            if b.any(&[State::Posted]) {
                return;
            }
        }
        let began = Began::now();
        let (mut b, _) = self.posted.wait_timeout(b, most).unwrap_or_else(|e| e.into_inner());
        b.pace.slept(&began);
    }

    // Asks every cpu that a worker has or is about to run to stop, and waits until no worker runs one.
    pub(crate) fn stop_all(&self) {
        let mut b = self.hold();
        for s in b.slots.iter_mut().filter(|s| matches!(s.state, State::Assigned | State::Running)) {
            s.stop_asked = true;
            if let Some(cpu) = &s.cpu {
                cpu.request_stop();
            }
        }
        self.wait_idle(b);
    }

    // Waits until no worker runs a cpu, without asking any to stop: each runs out its slice.
    pub(crate) fn drain(&self) {
        let b = self.hold();
        self.wait_idle(b);
    }

    fn wait_idle<'a>(&'a self, mut b: MutexGuard<'a, Slots<C>>) {
        while b.any(&[State::Assigned, State::Running]) {
            let seen = self.posts.load(Ordering::Relaxed);
            drop(b);
            let changed = spin_until(|| self.posts.load(Ordering::Relaxed) != seen);
            b = self.hold();
            if matches!(changed, Spin::Expired) {
                break;
            }
        }
        while b.any(&[State::Assigned, State::Running]) {
            b = self.posted.wait(b).unwrap_or_else(|e| e.into_inner());
        }
    }

    // Makes every attached worker return once it has posted what it runs. With none attached it does nothing.
    pub(crate) fn stop(&self) {
        let mut b = self.hold();
        if self.attached.load(Ordering::Relaxed) == 0 {
            return;
        }
        b.leaving = true;
        self.gens.iter().for_each(|g| {
            g.fetch_add(1, Ordering::Relaxed);
        });
        self.work.iter().for_each(Condvar::notify_all);
    }

    // The workers attached (armu_linux_workers_attached). Read under the lock: a worker leaves under it, and the release of the lock that ends its
    // leave is its last touch of the board, so after this reads 0 no worker that was counted reaches the board again. That release may still be
    // running when the board is freed: on Linux and WebAssembly the lock is a futex, whose unlock wakes a waiter after the release by the
    // address alone, which reads nothing of the board; elsewhere it is a pthread mutex, which POSIX lets be destroyed once it is unlocked.
    pub(crate) fn workers(&self) -> u32 {
        let _b = self.hold();
        self.attached.load(Ordering::Relaxed)
    }

    // A fault of a slice was for memory that the pages had by then (touched_since).
    pub(crate) fn ran_again(&self) {
        self.again.fetch_add(1, Ordering::Relaxed);
    }

    // A system call is handled beside the workers: counted when a worker runs a slice meanwhile.
    pub(crate) fn handled(&self) {
        if self.busy.load(Ordering::Relaxed) != 0 {
            self.beside.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[cfg(any(not(target_family = "wasm"), armuser_shared_memory))]
    pub(crate) fn work(&self) -> i32 {
        use armuser_core::ffi::{ARMU_ERR_BUSY, ARMU_ERR_STATE, ARMU_OK};
        let mut b = self.hold();
        #[cfg(feature = "aarch32")]
        if b.arm {
            return armuser_core::ffi::ARMU_ERR_UNIMPL;
        }
        if b.leaving {
            return ARMU_ERR_STATE;
        }
        let Some(i) = b.slots.iter().position(|s| !s.attached) else { return ARMU_ERR_BUSY };
        if let Some(s) = b.slots.get_mut(i) {
            s.attached = true;
        }
        self.attached.fetch_add(1, Ordering::Relaxed);
        // The worker spins for its next assignment only while one has come soon after it began to wait.
        let mut pace = SidePace::FIRST;
        loop {
            let (cpu, budget) = match self.assignment(b, i, &mut pace) {
                Ok(Some(job)) => job,
                Ok(None) => return ARMU_OK,
                Err(code) => return code,
            };
            let ended = cpu.as_ref().map_or(Ended { result: armuser_core::ffi::ARMU_ERR_ARG, ..Ended::default() }, |c| c.run(budget));
            b = self.hold();
            b.running = b.running.saturating_sub(1);
            self.busy.store(b.running, Ordering::Relaxed);
            let Some(s) = b.slots.get_mut(i) else { return ARMU_ERR_STATE };
            s.finish(ended, cpu.as_ref());
            self.posts.fetch_add(1, Ordering::Release);
            self.posted.notify_one();
        }
    }

    #[cfg(any(not(target_family = "wasm"), armuser_shared_memory))]
    fn assignment<'a>(&'a self, mut b: MutexGuard<'a, Slots<C>>, i: usize, pace: &mut SidePace) -> Result<Option<(Option<C>, u64)>, i32> {
        use armuser_core::ffi::ARMU_ERR_STATE;
        let mut began_wait = false;
        // A worker leaves only with no cpu to run: the stepping thread never waits for a slot that nobody holds.
        let (cpu, budget) = loop {
            let leaving = b.leaving;
            let Some(s) = b.slots.get_mut(i) else { return Err(ARMU_ERR_STATE) };
            if s.state == State::Assigned {
                s.state = State::Running;
                break (s.cpu.clone(), s.budget);
            }
            if leaving {
                // The last worker to leave ends the stop: the board takes workers again.
                s.attached = false;
                b.leaving = self.attached.fetch_sub(1, Ordering::Relaxed) > 1;
                return Ok(None);
            }
            if !began_wait {
                began_wait = true;
                if pace.spins() {
                    let Some(g) = self.gens.get(i) else { return Err(ARMU_ERR_STATE) };
                    let seen = g.load(Ordering::Relaxed);
                    drop(b);
                    let saw = spin_until(|| g.load(Ordering::Relaxed) != seen);
                    b = self.hold();
                    pace.spun(saw);
                    continue;
                }
            }
            let Some(w) = self.work.get(i) else { return Err(ARMU_ERR_STATE) };
            let began = Began::now();
            b = w.wait(b).unwrap_or_else(|e| e.into_inner());
            pace.slept(&began);
        };
        b.running = b.running.saturating_add(1);
        b.most = b.most.max(b.running);
        self.busy.store(b.running, Ordering::Relaxed);
        drop(b);

        Ok(Some((cpu, budget)))
    }

    #[cfg(all(target_family = "wasm", not(armuser_shared_memory)))]
    pub(crate) fn work(&self) -> i32 {
        armuser_core::ffi::ARMU_ERR_UNIMPL
    }

    // The workers attached, the slices handed out, the most slots that were Running at once, the system calls handled while one was and the
    // faults after which a thread ran again (armu_linux_test_board).
    pub(crate) fn counts(&self) -> (u32, u64, u32, u64, u64) {
        let b = self.hold();
        (self.attached.load(Ordering::Relaxed), b.slices, b.most, self.beside.load(Ordering::Relaxed), self.again.load(Ordering::Relaxed))
    }

    // Serialize architecture selection with attachment. A worker sees only the board.
    #[cfg(feature = "aarch32")]
    #[expect(clippy::fn_params_excessive_bools, reason = "called by the ARM image loader")]
    pub(crate) fn select_arm(&self, arm: bool) -> bool {
        let mut b = self.hold();
        if arm && b.slots.iter().any(|slot| slot.attached) {
            return false;
        }
        b.arm = arm;
        true
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;
    use alloc::sync::Arc;
    use armuser_core::ffi::{ARMU_ERR_STATE, ARMU_EV_SYSCALL, ARMU_OK};

    // A cpu as cpu.h describes one, for the order of a stop request and the end of a run: a request is kept until a run takes it, and a run that
    // finds one returns ARMU_YIELD_STOP_REQUEST without executing an instruction. Any other run executes instructions and ends at a system call,
    // once a stop has been asked during it when `until_asked` is set: the system call beats the stop, which stays pending.
    #[derive(Default)]
    struct Fake {
        state: Mutex<FakeState>,
        changed: Condvar,
    }
    #[derive(Default)]
    struct FakeState {
        pending: bool,
        until_asked: bool,
        inside: bool,  // a run that executes is under way
        executed: u32, // the runs that executed instructions
    }
    #[derive(Clone, Default)]
    struct FakeCpu(Arc<Fake>);

    impl FakeCpu {
        fn with<T>(&self, f: impl FnOnce(&mut FakeState) -> T) -> T {
            let mut st = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
            let r = f(&mut st);
            self.0.changed.notify_all();
            r
        }
        fn wait(&self, until: impl Fn(&FakeState) -> bool) {
            let mut st = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
            while !until(&st) {
                st = self.0.changed.wait(st).unwrap_or_else(|e| e.into_inner());
            }
        }
    }

    impl Cpu for FakeCpu {
        fn run(&self, _budget: u64) -> Ended {
            let mut st = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
            if core::mem::take(&mut st.pending) {
                return Ended { result: ARMU_OK, kind: ARMU_EV_YIELD, code: ARMU_YIELD_STOP_REQUEST, ..Ended::default() };
            }
            st.executed = st.executed.saturating_add(1);
            st.inside = true;
            self.0.changed.notify_all();
            while st.until_asked && !st.pending {
                st = self.0.changed.wait(st).unwrap_or_else(|e| e.into_inner());
            }
            st.inside = false;
            Ended { result: ARMU_OK, kind: ARMU_EV_SYSCALL, ..Ended::default() }
        }
        fn request_stop(&self) {
            self.with(|st| st.pending = true);
        }
    }

    fn attached_worker(board: &Arc<Board<FakeCpu>>) -> std::thread::JoinHandle<i32> {
        let worker = {
            let board = Arc::clone(board);
            std::thread::spawn(move || board.work())
        };
        while !board.attached() {
            assert!(!worker.is_finished(), "the worker returned without attaching");
            std::thread::yield_now();
        }
        worker
    }

    // The interleaving of linux.h's stop: the stop is asked while the cpu runs, the cpu reaches a system call first, and the worker posts the system
    // call. The cpu then has no stop pending, so the stepping thread's next run of it executes, as a step that cannot yield needs.
    #[test]
    fn a_stop_that_a_system_call_beat_is_taken_back_before_the_post() {
        let board = Arc::new(Board::<FakeCpu>::default());
        let worker = attached_worker(&board);
        let cpu = FakeCpu::default();
        cpu.with(|st| st.until_asked = true);
        assert!(board.assign(cpu.clone(), 100, 7));
        cpu.wait(|st| st.inside);
        board.stop_all();
        let (tid, ended) = board.take().unwrap();
        assert_eq!((tid, ended.kind, ended.result), (7, ARMU_EV_SYSCALL, ARMU_OK));
        assert!(!cpu.with(|st| st.pending), "the stop is still pending");
        cpu.with(|st| st.until_asked = false);
        assert_eq!(cpu.run(100).kind, ARMU_EV_SYSCALL);
        assert_eq!(cpu.with(|st| st.executed), 2);
        board.stop();
        assert_eq!(worker.join().unwrap(), ARMU_OK);
    }

    // A stop asked of a cpu that waits for its worker is taken by the run itself, which executes nothing, and no other run is made.
    #[test]
    fn a_stop_asked_before_the_run_ends_it_at_once() {
        let board = Arc::new(Board::<FakeCpu>::default());
        let cpu = FakeCpu::default();
        let first = attached_worker(&board);
        // The slot is assigned and the stop asked under the lock, so the worker finds both when it takes the slot.
        {
            let mut b = board.hold();
            let s = b.slots.iter_mut().find(|s| s.attached).unwrap();
            (s.cpu, s.budget, s.tid, s.stop_asked, s.state) = (Some(cpu.clone()), 100, 3, true, State::Assigned);
            cpu.request_stop();
            board.work.iter().for_each(Condvar::notify_all);
        }
        board.drain();
        let (tid, ended) = board.take().unwrap();
        assert_eq!(tid, 3);
        assert!(ended.stopped());
        assert_eq!(cpu.with(|st| (st.pending, st.executed)), (false, 0));
        board.stop();
        assert_eq!(first.join().unwrap(), ARMU_OK);
    }

    // A stop with no worker attached asks nothing of a worker that comes after it: that one attaches, and the next stop returns it.
    #[test]
    fn a_stop_with_no_worker_attached_leaves_a_later_worker_attached() {
        let board = Arc::new(Board::<FakeCpu>::default());
        board.stop();
        let worker = attached_worker(&board);
        board.stop();
        assert_eq!(worker.join().unwrap(), ARMU_OK);
    }

    // Once every worker has returned from a stop, a new one attaches and runs what it is given: a stop is not final.
    #[test]
    fn a_worker_after_every_worker_returned_from_a_stop_attaches_again() {
        let board = Arc::new(Board::<FakeCpu>::default());
        let first = attached_worker(&board);
        board.stop();
        assert_eq!(first.join().unwrap(), ARMU_OK);
        assert_eq!(board.workers(), 0);
        let second = attached_worker(&board);
        assert!(board.assign(FakeCpu::default(), 100, 9));
        board.drain();
        assert_eq!(board.take().map(|(t, e)| (t, e.kind)), Some((9, ARMU_EV_SYSCALL)));
        board.stop();
        assert_eq!(second.join().unwrap(), ARMU_OK);
    }

    // A worker that comes while a stop waits for a slice to be handed back is refused at once and never attached; the stopped worker returns
    // once its slice is taken back, and the count reads 0 only then.
    #[test]
    fn a_worker_during_a_stop_is_refused_without_attaching() {
        let board = Arc::new(Board::<FakeCpu>::default());
        let first = attached_worker(&board);
        let cpu = FakeCpu::default();
        cpu.with(|st| st.until_asked = true);
        assert!(board.assign(cpu.clone(), 100, 7));
        cpu.wait(|st| st.inside);
        board.stop();
        assert_eq!(board.work(), ARMU_ERR_STATE);
        assert_eq!(board.workers(), 1);
        board.stop_all();
        assert_eq!(board.take().map(|(t, _)| t), Some(7));
        assert_eq!(first.join().unwrap(), ARMU_OK);
        assert_eq!(board.workers(), 0);
        let again = attached_worker(&board);
        board.stop();
        assert_eq!(again.join().unwrap(), ARMU_OK);
    }

    // Without a clock a side spins while its spins see the hand-off; after one that did not, it spins only on every PROBE-th wait, and a probe
    // that sees one makes it spin on every wait again.
    #[test]
    fn without_a_clock_a_side_spins_while_its_spins_see_the_hand_off_and_probes_otherwise() {
        let mut pace = Pace::<true>::FIRST;
        assert!(pace.spins());
        pace.spun(Spin::Changed);
        assert!(pace.spins());
        pace.spun(Spin::Expired);
        pace.slept(&Began::now());
        let spun: Vec<bool> = (0..2 * PROBE).map(|_| pace.spins()).collect();
        assert_eq!(spun.iter().filter(|&&s| s).count(), 2, "{spun:?}");
        pace.spun(Spin::Changed);
        assert!(pace.spins() && pace.spins());
    }

    // With a clock the sleep decides: a spin that did not see the hand-off changes nothing, and after a sleep longer than SPIN no wait spins.
    #[test]
    fn with_a_clock_a_side_spins_while_its_sleeps_end_within_the_spin() {
        let mut pace = Pace::<false>::FIRST;
        assert!(pace.spins());
        pace.spun(Spin::Expired);
        assert!(pace.spins());
        let long_ago = std::time::Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        pace.slept(&Began(long_ago));
        assert!((0..2 * PROBE).all(|_| !pace.spins()));
    }

    // drain lets a slice run out: nothing is asked of the cpu, and the slice posts what ended it.
    #[test]
    fn a_drain_asks_no_stop() {
        let board = Arc::new(Board::<FakeCpu>::default());
        let worker = attached_worker(&board);
        let cpu = FakeCpu::default();
        assert!(board.assign(cpu.clone(), 100, 5));
        board.drain();
        assert_eq!(board.take().map(|(t, e)| (t, e.kind)), Some((5, ARMU_EV_SYSCALL)));
        assert!(board.take().is_none());
        assert_eq!(board.counts(), (1, 1, 1, 0, 0));
        board.stop();
        assert_eq!(worker.join().unwrap(), ARMU_OK);
    }
}
