// Every interleaving of the board of the workers (crates/linux/src/board.rs) between the stepping thread and one or two workers, under Loom:
//   RUSTFLAGS="--cfg loom --cfg armuser_shared_memory" cargo test --manifest-path tests/loom/Cargo.toml --test board --release -- --nocapture loom_
// The board is built from its source with Loom's lock, condition variables and atomic. Loom's wait_timeout never times out, so the stepping
// thread's bounded wait for a post (wait_posted) is a plain wait here: a lost post is a deadlock, which Loom reports. The cpu is a stand-in (Fake)
// that keeps a stop request until a run takes it, as cpu.h describes: a run that finds one returns ARMU_YIELD_STOP_REQUEST, any other run ends at a
// system call, and a request asked during that run stays pending. Under Loom the spins and the tries for the lock are compiled out (spin_until,
// Board::hold) and no wait ends within the spin (Began), so the paths after a spin that saw a change, and the try-lock loop, are not explored.
#[allow(dead_code)]
#[path = "../../crates/linux/src/board.rs"]
mod board;

use armuser_core::ffi::{ARMU_ERR_STATE, ARMU_EV_SYSCALL, ARMU_EV_YIELD, ARMU_OK, ARMU_YIELD_STOP_REQUEST};
use board::{Board, Cpu, Ended};
use loom::sync::{Arc, Mutex, MutexGuard};
use loom::thread;
use std::sync::atomic::Ordering::SeqCst;

// The model of f with every interleaving, and the number of executions Loom explored.
fn explore(name: &str, f: impl Fn() + Sync + Send + 'static) {
    explore_within(name, None, f);
}

// The same with at most `preemptions` preemptions in an execution (None: no bound).
fn explore_within(name: &str, preemptions: Option<usize>, f: impl Fn() + Sync + Send + 'static) {
    let runs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let start = std::time::Instant::now();
    let counted = runs.clone();
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = preemptions;
    builder.check(move || {
        counted.fetch_add(1, SeqCst);
        f();
    });
    let n = runs.load(SeqCst);
    assert!(n > 0, "{name}: Loom explored nothing");
    eprintln!("loom {name}: {n} executions in {:.1} s", start.elapsed().as_secs_f64());
}

// The state of the cpu under a lock of its own: Loom 0.7.3 can let a swap miss a store that happens before it, so it holds no atomics.
#[derive(Default)]
struct FakeState {
    pending: bool, // a stop request that no run has taken
    inside: bool,  // a run is under way
}
#[derive(Clone, Default)]
struct Fake(Arc<Mutex<FakeState>>);

impl Fake {
    fn state(&self) -> MutexGuard<'_, FakeState> {
        self.0.lock().unwrap()
    }
}

impl Cpu for Fake {
    fn run(&self, _budget: u64) -> Ended {
        let pending = {
            let mut st = self.state();
            st.inside = true;
            std::mem::take(&mut st.pending)
        };
        // The run executes here, beside a stop request that lands too late for it.
        let ended = if pending {
            Ended { result: ARMU_OK, kind: ARMU_EV_YIELD, code: ARMU_YIELD_STOP_REQUEST, ..Ended::default() }
        } else {
            Ended { result: ARMU_OK, kind: ARMU_EV_SYSCALL, ..Ended::default() }
        };
        self.state().inside = false;
        ended
    }
    fn request_stop(&self) {
        self.state().pending = true;
    }
}

// A worker in armu_linux_worker_run on a board of its own.
fn worker() -> (Arc<Board<Fake>>, thread::JoinHandle<i32>) {
    let board = Arc::new(Board::<Fake>::default());
    let handle = {
        let board = board.clone();
        thread::spawn(move || board.work())
    };
    (board, handle)
}

// A second worker on the same board.
fn another(board: &Arc<Board<Fake>>) -> thread::JoinHandle<i32> {
    let board = board.clone();
    thread::spawn(move || board.work())
}

// Gives the cpu to the worker once it is attached, as armu_linux_step does with a worker that armu_linux_test_board counts.
fn assign(board: &Board<Fake>, cpu: &Fake, tid: i64) {
    while !board.assign(cpu.clone(), 100, tid) {
        thread::yield_now();
    }
}

// Stops the worker and checks that it returns.
fn end(board: &Board<Fake>, handle: thread::JoinHandle<i32>) {
    board.stop();
    assert_eq!(handle.join().unwrap(), ARMU_OK);
    assert!(!board.attached());
    assert_eq!(board.workers(), 0);
}

// An assignment made while the worker goes to wait for one reaches it: the worker runs the cpu and posts.
#[test]
fn loom_an_assignment_beside_a_worker_going_to_wait_is_not_lost() {
    explore("assignment", || {
        let (board, handle) = worker();
        let cpu = Fake::default();
        assign(&board, &cpu, 7);
        board.drain();
        assert_eq!(board.take().map(|(tid, e)| (tid, e.kind)), Some((7, ARMU_EV_SYSCALL)));
        end(&board, handle);
    });
}

// A post made while the stepping thread goes to wait for one wakes it.
#[test]
fn loom_a_post_beside_the_stepping_thread_going_to_wait_is_not_lost() {
    explore("post", || {
        let (board, handle) = worker();
        let cpu = Fake::default();
        assign(&board, &cpu, 7);
        board.wait_posted(std::time::Duration::from_millis(1));
        assert_eq!(board.take().map(|(tid, _)| tid), Some(7));
        end(&board, handle);
    });
}

// A stop asked beside the end of a run leaves no request on the cpu that the stepping thread takes back, whether the request came before the run,
// during it or after it: the stepping thread's next run of the cpu executes.
#[test]
fn loom_a_stop_beside_a_post_leaves_no_request_on_the_cpu() {
    explore("stale stop", || {
        let (board, handle) = worker();
        let cpu = Fake::default();
        assign(&board, &cpu, 7);
        board.stop_all();
        let (tid, ended) = board.take().expect("posted");
        assert_eq!(tid, 7);
        assert_ne!(ended.result, ARMU_ERR_STATE);
        assert!(!cpu.state().pending, "a stop request is left on a cpu that no worker runs");
        assert_eq!(cpu.run(100).kind, ARMU_EV_SYSCALL);
        end(&board, handle);
    });
}

// stop_all returns only once the cpu it asked to stop is posted, whether the worker had taken it or not.
#[test]
fn loom_stop_all_returns_only_when_no_slot_runs() {
    explore("stop all", || {
        let (board, handle) = worker();
        let cpu = Fake::default();
        assign(&board, &cpu, 7);
        board.stop_all();
        assert!(!cpu.state().inside, "stop_all returned while the worker runs the cpu");
        assert_eq!(board.take().map(|(tid, _)| tid), Some(7));
        end(&board, handle);
    });
}

// armu_linux_workers_stop beside an armu_linux_worker_run that comes late: a stop that finds the worker attached returns it, and one that finds
// none asks nothing, so the worker stays attached for the next stop. Either way it returns ARMU_OK and the count ends at 0.
#[test]
fn loom_workers_stop_beside_a_late_worker_run_returns_it_or_leaves_it_for_the_next() {
    explore("late worker", || {
        let board = Arc::new(Board::<Fake>::default());
        let returned = Arc::new(loom::sync::atomic::AtomicBool::new(false));
        let handle = {
            let (board, returned) = (board.clone(), returned.clone());
            thread::spawn(move || {
                let r = board.work();
                returned.store(true, SeqCst);
                r
            })
        };
        board.stop();
        while !returned.load(SeqCst) {
            if board.workers() != 0 {
                board.stop();
            }
            thread::yield_now();
        }
        assert_eq!(handle.join().unwrap(), ARMU_OK);
        assert_eq!(board.workers(), 0);
    });
}

// A stop is not final: once the worker it asked has left, a new worker attaches, whether it came while the first was leaving or after, and
// runs the cpu it is given. A worker that comes while the first is leaving is refused at once and comes again, at most ATTACH_TRIES times: a
// Loom yield runs the other threads first, and within this bound of preemptions the first has always left by the third try (a bound of 2 fails),
// so an execution in which it has not fails instead of spinning.
#[test]
fn loom_a_worker_attaches_again_after_the_stopped_worker_left() {
    const ATTACH_TRIES: usize = 4;
    explore_within("attach again", Some(3), || {
        let (board, first) = worker();
        while !board.attached() {
            thread::yield_now();
        }
        board.stop();
        let gave_up = Arc::new(loom::sync::atomic::AtomicBool::new(false));
        let second = {
            let (board, gave_up) = (board.clone(), gave_up.clone());
            thread::spawn(move || {
                for _ in 0..ATTACH_TRIES {
                    match board.work() {
                        ARMU_ERR_STATE => thread::yield_now(),
                        r => return r,
                    }
                }
                gave_up.store(true, SeqCst);
                ARMU_ERR_STATE
            })
        };
        assert_eq!(first.join().unwrap(), ARMU_OK);
        let cpu = Fake::default();
        while !board.assign(cpu.clone(), 100, 9) {
            assert!(!gave_up.load(SeqCst), "the second worker was refused {ATTACH_TRIES} times");
            thread::yield_now();
        }
        board.drain();
        assert_eq!(board.take().map(|(tid, e)| (tid, e.kind)), Some((9, ARMU_EV_SYSCALL)));
        end(&board, second);
    });
}

// The count of attached workers is the join: once it reads 0 after a stop, every worker has posted what it ran and left its slot, so the
// stepping thread takes the slice and the embedder may free the board. Two workers, one with a slice out when the stop comes.
#[test]
fn loom_the_count_reads_zero_only_once_every_worker_has_left() {
    explore_within("join", Some(2), || {
        let (board, first) = worker();
        let second = another(&board);
        while board.workers() != 2 {
            thread::yield_now();
        }
        let cpu = Fake::default();
        assign(&board, &cpu, 7);
        board.stop();
        while board.workers() != 0 {
            thread::yield_now();
        }
        assert!(!board.attached());
        assert_eq!(board.take().map(|(tid, e)| (tid, e.kind)), Some((7, ARMU_EV_SYSCALL)), "the count read 0 before the slice was posted");
        assert!(!cpu.state().inside, "the count read 0 while a worker runs the cpu");
        assert_eq!(first.join().unwrap(), ARMU_OK);
        assert_eq!(second.join().unwrap(), ARMU_OK);
    });
}

// Two workers: each assignment reaches the worker whose slot holds it, which waits on the condition variable of that slot, and stop_all ends
// both slices and leaves no request on either cpu. At most 2 preemptions, which keeps the exploration to seconds.
#[test]
fn loom_two_workers_each_run_the_cpu_their_slot_holds() {
    explore_within("two workers", Some(2), || {
        let (board, first) = worker();
        let second = another(&board);
        let (a, b) = (Fake::default(), Fake::default());
        assign(&board, &a, 7);
        assign(&board, &b, 8);
        board.stop_all();
        let mut tids = [board.take().expect("posted").0, board.take().expect("posted").0];
        tids.sort_unstable();
        assert_eq!(tids, [7, 8]);
        assert!(!a.state().pending && !b.state().pending, "a stop request is left on a cpu that no worker runs");
        board.stop();
        assert_eq!(first.join().unwrap(), ARMU_OK);
        assert_eq!(second.join().unwrap(), ARMU_OK);
        assert!(!board.attached());
    });
}

// armu_linux_workers_stop beside a slot that is still Assigned: the worker runs the cpu and posts before it leaves, so the stepping thread's wait
// for the slices ends.
#[test]
fn loom_workers_stop_beside_an_assigned_slot_lets_the_slice_post() {
    explore("stop beside assigned", || {
        let (board, handle) = worker();
        let cpu = Fake::default();
        assign(&board, &cpu, 7);
        board.stop();
        board.drain();
        assert_eq!(board.take().map(|(tid, e)| (tid, e.kind)), Some((7, ARMU_EV_SYSCALL)));
        assert_eq!(handle.join().unwrap(), ARMU_OK);
        assert!(!board.attached());
    });
}

// A slot used again: the second assignment of the worker's slot, after a stop of the first, reaches the worker, which runs the second cpu as
// assigned, with no stop of the first left on the slot. At most 3 preemptions, as for the second wait below: unbounded, the two take 11 s.
#[test]
fn loom_a_slot_assigned_again_after_a_stop_runs_the_second_cpu() {
    explore_within("slot again", Some(3), || {
        let (board, handle) = worker();
        let (a, b) = (Fake::default(), Fake::default());
        assign(&board, &a, 7);
        board.stop_all();
        assert_eq!(board.take().map(|(tid, _)| tid), Some(7));
        assign(&board, &b, 8);
        board.drain();
        assert_eq!(board.take().map(|(tid, e)| (tid, e.result, e.kind)), Some((8, ARMU_OK, ARMU_EV_SYSCALL)));
        end(&board, handle);
    });
}

// Two waits for a post in a row: after a first wait that slept, the second sleeps at once (no spin first), and a post beside it still wakes it.
#[test]
fn loom_a_second_wait_for_a_post_that_sleeps_at_once_misses_no_post() {
    explore_within("second wait", Some(3), || {
        let (board, handle) = worker();
        let cpu = Fake::default();
        for tid in [7, 8] {
            assign(&board, &cpu, tid);
            board.wait_posted(std::time::Duration::from_millis(1));
            assert_eq!(board.take().map(|(t, _)| t), Some(tid));
        }
        end(&board, handle);
    });
}
