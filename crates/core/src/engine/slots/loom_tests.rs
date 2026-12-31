#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

// Every interleaving of the code of slots.rs, of the lock it holds (state.rs, Lock), of the counters and serials and of the hold of an engine's
// cpus (sync.rs) that the workers of a shared memory run at once, under Loom (tests/loom, a package of its own that builds the sources of the core with Loom):
//   RUSTFLAGS="--cfg loom --cfg armuser_shared_memory" cargo test --manifest-path tests/loom/Cargo.toml --lib --release -- --nocapture loom_
// The host is a stand-in (Host) for armu_jit_worker, armu_jit_load and armu_jit_release of crates/core/armuser_jit.js for one worker, which keeps
// its table slot by slot. The JavaScript itself is not under Loom: Host follows armu_jit_worker step by step (each load, the compare-exchange and
// the store of a number's two words are steps of their own; a worker whose number went empties the range it reserved in its table and nothing
// else; a worker whose table cannot take the range gets no number), but its tokens are distinct by construction where the JavaScript draws
// random ones; tests/unit/test_threads.cpp runs the JavaScript (test_restore_a_token_that_shares_a_word_is_not_the_workers). The host refuses
// nothing the core asks: a slot the core fills holds nothing in the worker's table, and a slot the core calls holds the code of the page that
// calls it. The runs that a hold meets claim their cpu as engine.rs does (run). What runs in compiled code only (jit/: the per-worker cells of a
// page, Worker) and the check points of the engine (Pin,
// MuGuard::collect, memory.rs quiesce, which proofs/core/CoreMap.tla models) are not here.
#[cfg(not(armuser_shared_memory))]
compile_error!("the Loom tests are of the shared-memory build: RUSTFLAGS=\"--cfg loom --cfg armuser_shared_memory\"");

extern crate std;

use super::slots::{Claim, HostWorker, KeptWorker, Reservation, Slots, WORKERS};
use crate::bits::index;
use crate::engine::sync::{
    claim_after_hold, count_add, count_add_within, count_sub, hold, lock, next_serial, unhold, AtomicU32, AtomicU64, UnsafeCell,
};
use crate::state::ARMU_OK;
use core::sync::atomic::Ordering::{Relaxed, SeqCst};
use loom::sync::Arc;
use loom::thread;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::eprintln;
use std::vec::Vec;

// The model of f with every interleaving, and the number of executions Loom explored.
fn explore(name: &str, f: impl Fn() + Sync + Send + 'static) {
    explore_within(name, None, f);
}
// The same with at most bound preemptions in an execution, for a model whose every interleaving is too many to explore.
fn explore_within(name: &str, bound: Option<usize>, f: impl Fn() + Sync + Send + 'static) {
    let runs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let start = std::time::Instant::now();
    let counted = runs.clone();
    let mut model = loom::model::Builder::new();
    if bound.is_some() {
        model.preemption_bound = bound;
    }
    model.check(move || {
        counted.fetch_add(1, Relaxed);
        f();
    });
    let n = runs.load(Relaxed);
    assert!(n > 0, "{name}: Loom explored nothing");
    eprintln!("loom {name}: {n} executions in {:.1} s", start.elapsed().as_secs_f64());
}

#[path = "model.rs"]
mod model;
use model::{Host, PROGRAM};

#[track_caller]
fn required(value: Option<u32>, what: &str) -> u32 {
    assert!(value.is_some(), "{what}");
    value.unwrap_or_default()
}

fn joined<T>(result: std::thread::Result<T>) -> T {
    match result {
        Ok(value) => value,
        Err(failure) => std::panic::resume_unwind(failure),
    }
}

const P: u32 = 1;
const Q: u32 = 2;
const R: u32 = 3;
const P2: u32 = 4;

// A worker asks for its number while the instance is restored (armu_jit_forget_slots, armu_jit_slots again) and a worker of the restored instance
// claims one. Two workers never hold one number, and a worker whose token went with the restore empties the range in its table, and only the
// range, and claims again.
#[test]
fn loom_numbers_across_a_restore() {
    explore("numbers_across_a_restore", || {
        let s = Arc::new(Slots::new());
        assert_eq!(s.set(1, 2), ARMU_OK);
        let a = Host::new(1, 3);
        a.table.borrow_mut().insert(0, PROGRAM);
        let na = required(a.number(&s, Claim::Acquire), "a number");
        required(a.compile(&s, na, P), "a slot");
        let restore = {
            let s = s.clone();
            thread::spawn(move || {
                s.forget();
                assert_eq!(s.set(1, 2), ARMU_OK);
                let b = Host::new(2, 1);
                let nb = b.number(&s, Claim::Acquire);
                assert!(nb.is_some(), "worker 2 found no number free");
                b
            })
        };
        let _ = a.number(&s, Claim::Acquire);
        let b = joined(restore.join());
        let (na, nb) = (a.number(&s, Claim::Acquire), b.number(&s, Claim::Existing));
        assert!(na.is_some(), "worker 1 has no number after the restore");
        let table: Vec<(u32, u32)> = a.table.borrow().iter().map(|(&k, &v)| (k, v)).collect();
        assert_eq!(table, [(0, PROGRAM)], "worker 1 keeps the code of the instance before the restore, or emptied an entry of the program");
        assert_ne!(na, nb, "workers 1 and 2 both hold one number");
    });
}

// A worker's page went, and another worker frees its slot while the first enters another page: the slot is never filled for two pages of one
// worker, a page calls only its own code, and no slot is lost.
#[test]
fn loom_slots_freed_by_another_worker() {
    explore("slots_freed_by_another_worker", || {
        let s = Arc::new(Slots::new());
        assert_eq!(s.set(1, 2), ARMU_OK);
        let a = Host::new(1, 3);
        let na = required(a.number(&s, Claim::Acquire), "a number");
        let p = required(a.compile(&s, na, P), "a slot");
        let other = {
            let s = s.clone();
            thread::spawn(move || {
                let b = Host::new(2, 1);
                let nb = required(b.number(&s, Claim::Acquire), "a number");
                b.free(&s, p);
                let q = b.compile(&s, nb, Q);
                (b, q)
            })
        };
        a.drain(&s, na);
        let r = a.compile(&s, na, R);
        let (_b, q) = joined(other.join());
        // The slot freed is free for the other worker at once, whatever the first did.
        assert!(q.is_some(), "worker 2 found no slot free");
        let mut live: Vec<u32> = q.into_iter().chain(r).collect();
        live.sort();
        assert_eq!(s.used(), live, "the slots in use are not those of the live pages {q:?} and {r:?}");
    });
}

// A thread that runs no cpu frees the slot of a worker's page: it takes no number, and the worker gets the slot again after its next entry.
#[test]
fn loom_a_thread_that_frees_takes_no_number() {
    explore("a_thread_that_frees_takes_no_number", || {
        let s = Arc::new(Slots::new());
        assert_eq!(s.set(1, 1), ARMU_OK);
        let a = Host::new(1, 2);
        let na = required(a.number(&s, Claim::Acquire), "a number");
        let p = required(a.compile(&s, na, P), "a slot");
        let freer = {
            let s = s.clone();
            thread::spawn(move || {
                let f = Host::new(3, 1);
                f.free(&s, p);
                assert!(f.mine.get().is_none(), "the thread that frees took a number");
                assert_eq!(f.number(&s, Claim::Existing), None);
            })
        };
        a.drain(&s, na);
        let r = a.compile(&s, na, R);
        joined(freer.join());
        assert_eq!(s.numbers_taken(), 1, "numbers taken by one worker");
        a.drain(&s, na);
        assert!(r.or_else(|| a.compile(&s, na, R)).is_some(), "the freed slot is lost");
    });
}

// A worker frees the slot of its own page (Slots::release with the caller's slots: emptied in its table at once, then free) while another
// worker compiles: the slot is empty in the first worker's table when release returns, and each worker fills only slots its table holds empty.
#[test]
fn loom_a_worker_frees_its_own_slot() {
    explore("a_worker_frees_its_own_slot", || {
        let s = Arc::new(Slots::new());
        assert_eq!(s.set(1, 2), ARMU_OK);
        let a = Host::new(1, 3);
        let na = required(a.number(&s, Claim::Acquire), "a number");
        let p = required(a.compile(&s, na, P), "a slot");
        let other = {
            let s = s.clone();
            thread::spawn(move || {
                let b = Host::new(2, 1);
                let nb = required(b.number(&s, Claim::Acquire), "a number");
                b.compile(&s, nb, Q)
            })
        };
        a.free(&s, p);
        assert_eq!(a.holds(p), None, "worker 1 keeps the code of its page after it freed the slot");
        let r = a.compile(&s, na, R);
        let q = joined(other.join());
        assert!(q.is_some(), "worker 2 found no slot free");
        assert!(!s.any_pending(), "a slot of worker 1 went pending for a worker");
        let mut live: Vec<u32> = q.into_iter().chain(r).collect();
        live.sort();
        assert_eq!(s.used(), live, "the slots in use are not those of the live pages {q:?} and {r:?}");
    });
}

// A page of an engine from before a restore is freed while the program restores: armu_jit_after_restore of another engine forgets the range,
// that of the page's engine sweeps the page under the engine's lock (control.rs, sweep, which forgets a slot without releasing it), the program
// gives the range again, and a worker of the new instance takes number 0, the owner a slot has by default, and a slot for a live page. The engine
// frees its pages under its lock (MuGuard::collect), and jit.h has armu_jit_after_restore called for every engine before armu_jit_slots: the
// release of the old slot, in two holds of the lock of the slots, never touches the slot of the live page.
#[test]
fn loom_a_release_across_a_restore() {
    explore("a_release_across_a_restore", || {
        let s = Arc::new(Slots::new());
        assert_eq!(s.set(1, 1), ARMU_OK);
        let a = Host::new(1, 2);
        let na = required(a.number(&s, Claim::Acquire), "a number");
        let p = required(a.compile(&s, na, P), "a slot");
        // The engine's lock, and the slot its page holds.
        let mu = Arc::new(lock());
        let page = Arc::new(AtomicU32::new(p));
        let restore = {
            let (s, mu, page) = (s.clone(), mu.clone(), page.clone());
            thread::spawn(move || {
                s.forget();
                {
                    let _g = mu.lock();
                    page.store(0, Relaxed);
                }
                assert_eq!(s.set(1, 1), ARMU_OK);
                let b = Host::new(2, 1);
                let nb = required(b.number(&s, Claim::Acquire), "a number");
                let q = b.compile(&s, nb, Q);
                (b, q)
            })
        };
        {
            let _g = mu.lock();
            let slot = page.swap(0, Relaxed);
            if slot != 0 {
                a.free(&s, slot);
            }
        }
        let (b, q) = joined(restore.join());
        let q = required(q, "the live page found no slot");
        assert_eq!(s.used(), [q], "the slot of the live page is not in use");
        assert!(!s.any_pending(), "the slot of the live page is pending for a worker");
        b.call(q, Q);
    });
}

// More than 64 slots: a slot past the first word of the map, of worker 1 (the pending word of worker w for slot k is w * words + k / 64), freed
// by another worker, serves that worker, and worker 1 empties that slot, and only it, at its next entry.
#[test]
fn loom_a_slot_past_the_first_word() {
    explore("a_slot_past_the_first_word", || {
        let s = Arc::new(Slots::new());
        assert_eq!(s.set(1, 130), ARMU_OK);
        let z = Host::new(9, 131);
        assert_eq!(z.number(&s, Claim::Acquire), Some(0));
        let a = Host::new(1, 131);
        let na = required(a.number(&s, Claim::Acquire), "a number");
        assert_eq!(na, 1);
        let rest = required(s.take(129, na), "129 slots");
        for k in rest..rest + 129 {
            a.load(k, P2);
        }
        let p = required(a.compile(&s, na, P), "a slot");
        assert_eq!(p, 130);
        let other = {
            let s = s.clone();
            thread::spawn(move || {
                let b = Host::new(2, 1);
                let nb = required(b.number(&s, Claim::Acquire), "a number");
                b.free(&s, p);
                let q = b.compile(&s, nb, Q);
                (b, q)
            })
        };
        a.drain(&s, na);
        let (b, q) = joined(other.join());
        assert_eq!(q, Some(p), "worker 2 did not get the freed slot");
        b.call(p, Q);
        a.drain(&s, na);
        assert_eq!(a.holds(p), None, "worker 1 keeps the code of the freed slot");
        assert_eq!(a.table.borrow().len(), 129, "worker 1 emptied a slot of a live page");
        assert!(!s.any_pending());
    });
}

#[path = "number_tests.rs"]
mod number_tests;
#[path = "sync_tests.rs"]
mod sync_tests;
