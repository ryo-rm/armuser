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

use super::{HostWorker, KeptWorker, Slots, WORKERS};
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

// What armuJitWorker holds: the number, its token, and the range the worker reserved.
#[derive(Clone, Copy)]
struct Mine {
    n: u32,
    lo: u32,
    hi: u32,
    first: u32,
    count: u32,
}

struct Host {
    id: u32,
    claims: Cell<u32>,
    mine: Cell<Option<Mine>>,
    kept: Cell<Option<KeptWorker>>,
    len: Cell<u32>,
    table: RefCell<BTreeMap<u32, u32>>,
}
const PROGRAM: u32 = u32::MAX;
impl HostWorker for Host {
    fn ask(&self, first: u32, count: u32, numbers: &[AtomicU32], take: bool) -> u32 {
        self.worker(first, count, numbers, take)
    }
    fn kept(&self) -> Option<KeptWorker> {
        self.kept.get()
    }
    fn keep(&self, k: Option<KeptWorker>) {
        self.kept.set(k)
    }
}
impl Host {
    // A worker whose table has len entries: the first slot of the range on a worker that is not the main thread, which reserved none.
    fn new(id: u32, len: u32) -> Host {
        Host { id, claims: Cell::new(0), mine: Cell::new(None), kept: Cell::new(None), len: Cell::new(len), table: RefCell::new(BTreeMap::new()) }
    }
    // armu_jit_worker.
    fn worker(&self, first: u32, count: u32, numbers: &[AtomicU32], take: bool) -> u32 {
        if let Some(m) = self.mine.get() {
            if numbers[2 * m.n as usize].load(SeqCst) == m.lo && numbers[2 * m.n as usize + 1].load(SeqCst) == m.hi {
                return m.n;
            }
            let len = self.len.get();
            self.table.borrow_mut().retain(|&k, _| k < m.first || k >= m.first + m.count || k >= len);
            self.mine.set(None);
        }
        if !take {
            return u32::MAX;
        }
        let have = self.len.get();
        if have == first {
            self.len.set(first + count);
        } else if have < first + count {
            return u32::MAX;
        }
        let c = self.claims.get();
        self.claims.set(c + 1);
        let (lo, hi) = (self.id << 16 | c << 1 | 1, self.id);
        for k in 0..WORKERS as u32 {
            if numbers[2 * k as usize].compare_exchange(0, lo, SeqCst, SeqCst).is_err() {
                continue;
            }
            numbers[2 * k as usize + 1].store(hi, SeqCst);
            self.mine.set(Some(Mine { n: k, lo, hi, first, count }));
            return k;
        }
        u32::MAX
    }
    fn number(&self, s: &Slots, take: bool) -> Option<u32> {
        s.worker(take, self)
    }
    // armu_jit_load of the code of page into slot.
    fn load(&self, slot: u32, page: u32) {
        assert!(slot < self.len.get(), "worker {}: slot {slot} past its table", self.id);
        let before = self.table.borrow_mut().insert(slot, page);
        assert_eq!(before, None, "worker {}: slot {slot} filled for page {page} holds {before:?}", self.id);
    }
    // armu_jit_release.
    fn release(&self, slot: u32, n: u32) {
        for k in slot..slot + n {
            self.table.borrow_mut().remove(&k);
        }
    }
    fn holds(&self, slot: u32) -> Option<u32> {
        self.table.borrow().get(&slot).copied()
    }
    // A call of the slot that page holds for this worker.
    fn call(&self, slot: u32, page: u32) {
        let held = self.holds(slot);
        assert_eq!(held, Some(page), "worker {}: page {page} calls slot {slot}, which holds {held:?}", self.id);
    }
    // A page of this worker gets a slot of its own, as compile_page does (container.rs): taken, filled, and called.
    fn compile(&self, s: &Slots, w: u32, page: u32) -> Option<u32> {
        let slot = s.take(1, w)?;
        self.load(slot, page);
        self.call(slot, page);
        Some(slot)
    }
    // Page went, and this thread frees its slot (mod.rs, freed).
    fn free(&self, s: &Slots, slot: u32) {
        s.release(slot, 1, self, |k, n| self.release(k, n));
    }
    // The entry of a worker into compiled code empties what others freed for it first (mod.rs, enter).
    fn drain(&self, s: &Slots, w: u32) {
        s.drain(w, |k| self.release(k, 1));
    }
}

// The slots in use in the map.
fn used(s: &Slots) -> Vec<u32> {
    let _g = s.lock.lock();
    s.range.with(|r| {
        let r = unsafe { &*r };
        (0..r.count).filter(|&k| r.words.get(k as usize / 64).is_some_and(|w| w >> (k % 64) & 1 != 0)).map(|k| r.first + k).collect()
    })
}
// Whether a slot is pending for some worker in the map.
fn any_pending(s: &Slots) -> bool {
    let _g = s.lock.lock();
    s.range.with(|r| unsafe { &*r }.pending.iter().any(|&w| w != 0))
}
fn numbers_taken(s: &Slots) -> usize {
    (0..WORKERS).filter(|&k| s.numbers[2 * k].load(SeqCst) != 0).count()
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
        let na = a.number(&s, true).expect("a number");
        a.compile(&s, na, P).expect("a slot");
        let restore = {
            let s = s.clone();
            thread::spawn(move || {
                s.forget();
                assert_eq!(s.set(1, 2), ARMU_OK);
                let b = Host::new(2, 1);
                let nb = b.number(&s, true);
                assert!(nb.is_some(), "worker 2 found no number free");
                b
            })
        };
        let _ = a.number(&s, true);
        let b = restore.join().unwrap();
        let (na, nb) = (a.number(&s, true), b.number(&s, false));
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
        let na = a.number(&s, true).expect("a number");
        let p = a.compile(&s, na, P).expect("a slot");
        let other = {
            let s = s.clone();
            thread::spawn(move || {
                let b = Host::new(2, 1);
                let nb = b.number(&s, true).expect("a number");
                b.free(&s, p);
                let q = b.compile(&s, nb, Q);
                (b, q)
            })
        };
        a.drain(&s, na);
        let r = a.compile(&s, na, R);
        let (_b, q) = other.join().unwrap();
        // The slot freed is free for the other worker at once, whatever the first did.
        assert!(q.is_some(), "worker 2 found no slot free");
        let mut live: Vec<u32> = q.into_iter().chain(r).collect();
        live.sort();
        assert_eq!(used(&s), live, "the slots in use are not those of the live pages {q:?} and {r:?}");
    });
}

// A thread that runs no cpu frees the slot of a worker's page: it takes no number, and the worker gets the slot again after its next entry.
#[test]
fn loom_a_thread_that_frees_takes_no_number() {
    explore("a_thread_that_frees_takes_no_number", || {
        let s = Arc::new(Slots::new());
        assert_eq!(s.set(1, 1), ARMU_OK);
        let a = Host::new(1, 2);
        let na = a.number(&s, true).expect("a number");
        let p = a.compile(&s, na, P).expect("a slot");
        let freer = {
            let s = s.clone();
            thread::spawn(move || {
                let f = Host::new(3, 1);
                f.free(&s, p);
                assert!(f.mine.get().is_none(), "the thread that frees took a number");
                assert_eq!(f.number(&s, false), None);
            })
        };
        a.drain(&s, na);
        let r = a.compile(&s, na, R);
        freer.join().unwrap();
        assert_eq!(numbers_taken(&s), 1, "numbers taken by one worker");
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
        let na = a.number(&s, true).expect("a number");
        let p = a.compile(&s, na, P).expect("a slot");
        let other = {
            let s = s.clone();
            thread::spawn(move || {
                let b = Host::new(2, 1);
                let nb = b.number(&s, true).expect("a number");
                b.compile(&s, nb, Q)
            })
        };
        a.free(&s, p);
        assert_eq!(a.holds(p), None, "worker 1 keeps the code of its page after it freed the slot");
        let r = a.compile(&s, na, R);
        let q = other.join().unwrap();
        assert!(q.is_some(), "worker 2 found no slot free");
        assert!(!any_pending(&s), "a slot of worker 1 went pending for a worker");
        let mut live: Vec<u32> = q.into_iter().chain(r).collect();
        live.sort();
        assert_eq!(used(&s), live, "the slots in use are not those of the live pages {q:?} and {r:?}");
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
        let na = a.number(&s, true).expect("a number");
        let p = a.compile(&s, na, P).expect("a slot");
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
                let nb = b.number(&s, true).expect("a number");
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
        let (b, q) = restore.join().unwrap();
        let q = q.expect("the live page found no slot");
        assert_eq!(used(&s), [q], "the slot of the live page is not in use");
        assert!(!any_pending(&s), "the slot of the live page is pending for a worker");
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
        assert_eq!(z.number(&s, true), Some(0));
        let a = Host::new(1, 131);
        let na = a.number(&s, true).expect("a number");
        assert_eq!(na, 1);
        let rest = s.take(129, na).expect("129 slots");
        for k in rest..rest + 129 {
            a.load(k, P2);
        }
        let p = a.compile(&s, na, P).expect("a slot");
        assert_eq!(p, 130);
        let other = {
            let s = s.clone();
            thread::spawn(move || {
                let b = Host::new(2, 1);
                let nb = b.number(&s, true).expect("a number");
                b.free(&s, p);
                let q = b.compile(&s, nb, Q);
                (b, q)
            })
        };
        a.drain(&s, na);
        let (b, q) = other.join().unwrap();
        assert_eq!(q, Some(p), "worker 2 did not get the freed slot");
        b.call(p, Q);
        a.drain(&s, na);
        assert_eq!(a.holds(p), None, "worker 1 keeps the code of the freed slot");
        assert_eq!(a.table.borrow().len(), 129, "worker 1 emptied a slot of a live page");
        assert!(!any_pending(&s));
    });
}

// All numbers but one (WORKERS, ARMU_JIT_WORKERS of the build) are taken, and two workers ask at once: one gets the last, the other none and runs
// no compiled code; a worker whose table cannot take the range (it has entries of its own past the first slot) gets none and takes none.
#[test]
fn loom_a_worker_past_the_limit_gets_no_number() {
    explore("a_worker_past_the_limit_gets_no_number", || {
        let s = Arc::new(Slots::new());
        assert_eq!(s.set(1, 2), ARMU_OK);
        for id in 0..WORKERS as u32 - 1 {
            assert!(Host::new(10 + id, 1).number(&s, true).is_some());
        }
        let short = Host::new(1000, 2);
        assert_eq!(short.number(&s, true), None);
        assert_eq!(numbers_taken(&s), WORKERS - 1, "a worker that could not reserve the range took a number");
        let other = {
            let s = s.clone();
            thread::spawn(move || Host::new(2, 1).number(&s, true))
        };
        let a = Host::new(1, 1);
        let na = a.number(&s, true);
        let nb = other.join().unwrap();
        assert!(na.is_some() != nb.is_some(), "workers 1 and 2 got {na:?} and {nb:?}");
        assert_eq!(numbers_taken(&s), WORKERS);
    });
}

// The last number free is the one a worker gives back (Slots::give_back): the other numbers are taken first.
fn all_numbers_but_one(s: &Slots) {
    for id in 0..WORKERS as u32 - 1 {
        assert!(Host::new(10 + id, 1).number(s, true).is_some());
    }
}

#[test]
fn loom_a_worker_refused_a_number_takes_the_one_given_back() {
    explore("a_worker_refused_a_number_takes_the_one_given_back", || {
        let s = Arc::new(Slots::new());
        assert_eq!(s.set(1, 2), ARMU_OK);
        all_numbers_but_one(&s);
        let a = Host::new(1, 1);
        let na = a.number(&s, true).expect("a number");
        let b = Host::new(2, 1);
        assert_eq!(b.number(&s, true), None);
        assert!(matches!(b.kept.get(), Some(KeptWorker::Refused { .. })), "worker 2 keeps no refusal");
        let other = {
            let s = s.clone();
            thread::spawn(move || {
                let got = b.number(&s, true);
                assert!(got.is_none() || got == Some(na), "worker 2 got {got:?}");
                (b, got)
            })
        };
        s.give_back(&a, |_| {});
        let (b, got) = other.join().unwrap();
        assert_eq!(b.number(&s, true), Some(na), "worker 2 did not take the number given back, having got {got:?} beside it");
        assert_eq!(numbers_taken(&s), WORKERS);
    });
}

#[test]
fn loom_a_saturated_generation_does_not_cache_refusals() {
    explore("a_saturated_generation_does_not_cache_refusals", || {
        let s = Slots::new();
        assert_eq!(s.set(1, 2), ARMU_OK);
        all_numbers_but_one(&s);
        let a = Host::new(1, 1);
        let b = Host::new(2, 1);
        let n = a.number(&s, true);
        assert!(n.is_some());
        s.freed.store(u32::MAX - 1, SeqCst);
        assert_eq!(s.worker_asked(true, &b), (None, true));
        assert_eq!(s.worker_asked(true, &b), (None, false));
        s.give_back(&a, |_| {});
        assert_eq!(a.number(&s, true), n);
        assert_eq!(s.worker_asked(true, &b), (None, true));
        assert_eq!(s.worker_asked(true, &b), (None, true));
        s.forget();
        assert_eq!(s.freed.load(SeqCst), u32::MAX);
        assert_eq!(s.set(1, 2), ARMU_OK);
        assert!(b.number(&s, true).is_some());
    });
}

// A worker gives its number back while another asks for one and, if it gets it, enters a page whose cell of that number held the first worker's
// slot: the cell is empty once the number is free, so the second worker compiles the page into its own table and never calls the slot of the first.
#[test]
fn loom_a_number_given_back_beside_a_claim() {
    explore("a_number_given_back_beside_a_claim", || {
        let s = Arc::new(Slots::new());
        assert_eq!(s.set(1, 2), ARMU_OK);
        all_numbers_but_one(&s);
        let a = Host::new(1, 3);
        let na = a.number(&s, true).expect("a number");
        // The engine's lock, and the cell of the number na in a page of it.
        let mu = Arc::new(lock());
        let page = Arc::new(AtomicU32::new(a.compile(&s, na, P).expect("a slot")));
        let other = {
            let (s, page) = (s.clone(), page.clone());
            thread::spawn(move || {
                let b = Host::new(2, 1);
                let nb = b.number(&s, true)?;
                assert_eq!(nb, na, "worker 2 got a number taken before");
                let i = page.load(Relaxed);
                let q = if i != 0 {
                    b.call(i, P);
                    i
                } else {
                    let q = b.compile(&s, nb, P).expect("a slot");
                    page.store(q, Relaxed);
                    q
                };
                Some((b, q))
            })
        };
        let sweep = |_| {
            let _g = mu.lock();
            let slot = page.swap(0, Relaxed);
            if slot != 0 {
                a.free(&s, slot);
            }
        };
        s.give_back(&a, sweep);
        let q = other.join().unwrap().map(|(_b, q)| q);
        assert_eq!(a.table.borrow().len(), 0, "worker 1 keeps code after it gave its number back");
        assert_eq!(used(&s), Vec::from_iter(q), "the slots in use are not that of the page");
    });
}

// A worker gives its number back with a slot pending for it, which a thread that runs no cpu freed, while another worker asks for a number and,
// if it gets that one, enters (drain), compiles a page, and the thread frees that page's slot too: the new holder empties each mark at its next
// entry, in a table that never held the old worker's code, and takes the slot again. The old worker, whose table goes, drains nothing after its
// number is free, which would take a mark of the new holder's slot from it.
#[test]
fn loom_a_number_given_back_beside_a_release_and_a_drain() {
    explore("a_number_given_back_beside_a_release_and_a_drain", || {
        let s = Arc::new(Slots::new());
        assert_eq!(s.set(1, 1), ARMU_OK);
        all_numbers_but_one(&s);
        let a = Host::new(1, 2);
        let na = a.number(&s, true).expect("a number");
        let p = a.compile(&s, na, P).expect("a slot");
        Host::new(3, 1).free(&s, p);
        let other = {
            let s = s.clone();
            thread::spawn(move || {
                let b = Host::new(2, 1);
                let nb = b.number(&s, true)?;
                assert_eq!(nb, na, "worker 2 got a number taken before");
                b.drain(&s, nb);
                let q = b.compile(&s, nb, Q).expect("the slot freed for the old worker is lost");
                let freer = {
                    let s = s.clone();
                    thread::spawn(move || Host::new(3, 1).free(&s, q))
                };
                freer.join().unwrap();
                b.drain(&s, nb);
                let r = b.compile(&s, nb, R).expect("the freed slot is lost");
                Some((b, r))
            })
        };
        s.give_back(&a, |_| {});
        let r = other.join().unwrap().map(|(_b, r)| r);
        assert_eq!(used(&s), Vec::from_iter(r));
        assert_eq!(any_pending(&s), r.is_none(), "a mark is lost, or left after the new holder's entry");
    });
}

// A worker gives its number back while the program restores beside it (armu_jit_forget_slots, armu_jit_slots again) and a worker of the
// restored instance takes that number and compiles a page into its cell (the restore emptied the cell, as armu_jit_after_restore does). The end
// zeroes the pair only while it holds the token of the worker that ends: the second worker keeps its number, and a third that asks after never
// takes it and calls the second's slot. The sweep of the end (Slots::still_held, as forget_worker) leaves the second's cell and slot alone.
#[test]
fn loom_a_number_given_back_beside_a_restore() {
    explore_within("a_number_given_back_beside_a_restore", Some(5), || {
        let s = Arc::new(Slots::new());
        assert_eq!(s.set(1, 2), ARMU_OK);
        let a = Host::new(1, 3);
        let na = a.number(&s, true).expect("a number");
        // The engine's lock, and the cell of the number na in a page of it.
        let mu = Arc::new(lock());
        let page = Arc::new(AtomicU32::new(a.compile(&s, na, P).expect("a slot")));
        let restore = {
            let (s, mu, page) = (s.clone(), mu.clone(), page.clone());
            thread::spawn(move || {
                s.forget();
                assert_eq!(s.set(1, 2), ARMU_OK);
                page.store(0, Relaxed);
                let b = Host::new(2, 1);
                let nb = b.number(&s, true).expect("a number after the restore");
                let mut held = None;
                if nb == na {
                    let _g = mu.lock();
                    let slot = b.compile(&s, nb, P).expect("a slot");
                    page.store(slot, Relaxed);
                    held = Some(slot);
                }
                (b, nb, held)
            })
        };
        // forget_worker (control.rs): under mu, nothing once the number is not the caller's.
        let sweep = |w| {
            let Some(_g) = s.still_held(w, &a, mu.lock()) else { return };
            let slot = page.swap(0, Relaxed);
            if slot != 0 {
                a.free(&s, slot);
            }
        };
        s.give_back(&a, sweep);
        let (b, nb, held) = restore.join().unwrap();
        assert_eq!(b.number(&s, false), Some(nb), "worker 2 lost the number it took after the restore");
        if let Some(slot) = held {
            assert_eq!(page.load(Relaxed), slot, "the end emptied the cell of worker 2");
            assert!(used(&s).contains(&slot), "the end freed the slot of worker 2");
        }
        let c = Host::new(3, 1);
        let nc = c.number(&s, true);
        assert_ne!(nc, Some(nb), "workers 2 and 3 both hold one number");
        let i = page.load(Relaxed);
        if nc == Some(na) && i != 0 {
            c.call(i, P);
        }
    });
}

// The spin lock of state.rs, on Loom's atomics: two threads add to a word under it, which Loom sees as a cell; neither sees the other inside.
#[test]
fn loom_the_lock_excludes() {
    explore("the_lock_excludes", || {
        let l = Arc::new((lock(), UnsafeCell::new(0u32)));
        let other = {
            let l = l.clone();
            thread::spawn(move || {
                let _g = l.0.lock();
                l.1.with_mut(|v| unsafe { *v += 1 });
            })
        };
        {
            let _g = l.0.lock();
            l.1.with_mut(|v| unsafe { *v += 1 });
        }
        other.join().unwrap();
        let _g = l.0.lock();
        assert_eq!(l.1.with(|v| unsafe { *v }), 2);
    });
}

// Counters of compiled code bumped by cpus on three workers at once lose no count.
#[test]
fn loom_counters_lose_no_count() {
    explore("counters_lose_no_count", || {
        let c = Arc::new(AtomicU64::new(1));
        let one = {
            let c = c.clone();
            thread::spawn(move || {
                count_add(&c, 1);
                count_sub(&c, 1);
            })
        };
        let two = {
            let c = c.clone();
            thread::spawn(move || count_sub(&c, 1))
        };
        count_add(&c, 2);
        one.join().unwrap();
        two.join().unwrap();
        assert_eq!(c.load(SeqCst), 2);
    });
}

// A counter at 0 shrinks while another worker adds: it stops at 0 and loses neither count, 2 when the subtraction came first, else 1.
#[test]
fn loom_a_counter_stops_at_0() {
    explore("a_counter_stops_at_0", || {
        let c = Arc::new(AtomicU64::new(0));
        let sub = {
            let c = c.clone();
            thread::spawn(move || {
                count_sub(&c, 1);
                assert!(c.load(SeqCst) <= 2, "the counter went below 0");
            })
        };
        count_add(&c, 2);
        sub.join().unwrap();
        let v = c.load(SeqCst);
        assert!(v == 1 || v == 2, "the counter is {v}");
    });
}

#[path = "../../jit/heat.rs"]
mod heat;

#[test]
fn loom_colliding_first_entries_add_to_the_shared_heat() {
    explore("colliding_first_entries_add_to_the_shared_heat", || {
        let shared = Arc::new(AtomicU32::new(0));
        let collide = |shared: &AtomicU32| {
            let mut local = heat::Heat::EMPTY;
            let hot = AtomicU32::new(0);
            for _ in 0..3 {
                local.warming(1, &hot, u32::MAX);
            }
            local.warming(1025, shared, u32::MAX);
            local.done(1);
        };
        let other = shared.clone();
        let worker = thread::spawn(move || collide(&other));
        collide(&shared);
        worker.join().unwrap();
        assert_eq!(shared.load(Relaxed), 2);
    });
}

#[test]
fn loom_displaced_page_resumes_from_shared_heat() {
    explore("displaced_page_resumes_from_shared_heat", || {
        let mut local = heat::Heat::EMPTY;
        let a = AtomicU32::new(0);
        let b = AtomicU32::new(0);
        for _ in 0..2 {
            assert!(local.warming(1, &a, 3));
        }
        for _ in 0..3 {
            assert!(local.warming(1025, &b, 3));
        }
        assert!(!local.warming(1025, &b, 3));
        local.done(1025);
        for _ in 0..3 {
            assert!(local.warming(1, &a, 3));
        }
        assert!(!local.warming(1, &a, 3));
    });
}

#[test]
fn loom_shared_heat_reaches_the_largest_threshold() {
    explore("shared_heat_reaches_the_largest_threshold", || {
        let mut local = heat::Heat::EMPTY;
        let near = AtomicU32::new(u32::MAX - 1);
        assert!(local.warming(1, &near, u32::MAX));
        assert!(!local.warming(1, &near, u32::MAX));
        assert!(local.warming(1025, &near, u32::MAX));
        assert!(!local.warming(1025, &near, u32::MAX));
    });
}

// Two workers compile a page each at once, with room under max_code_bytes for one: one gets its bytes, the other is refused, and the count stays
// within the limit.
#[test]
fn loom_two_pages_compiled_at_once_stay_within_the_limit() {
    explore("two_pages_compiled_at_once_stay_within_the_limit", || {
        let c = Arc::new(AtomicU64::new(4));
        let other = {
            let c = c.clone();
            thread::spawn(move || count_add_within(&c, 6, 0, 10))
        };
        let one = count_add_within(&c, 6, 0, 10);
        let two = other.join().unwrap();
        assert!(one != two, "both pages {}", if one { "got their bytes" } else { "were refused" });
        assert_eq!(c.load(SeqCst), 10);
    });
}

// A run on cpu k as engine.rs makes it (Gate::enter, Drop for Running): the running flag from 0 to 1 by a compare-exchange, ARMU_ERR_BUSY (false)
// when it is up; the run reads what a sweep writes (the slot of a page) and lowers the flag at its end.
fn run(flags: &[AtomicU32], k: usize, page: &UnsafeCell<u32>) -> bool {
    if flags[k].compare_exchange(0, 1, SeqCst, Relaxed).is_err() {
        return false;
    }
    page.with(|v| unsafe { core::ptr::read_volatile(v) });
    flags[k].store(0, SeqCst);
    true
}

// A call that forgets compiled code holds both cpus of its engine (sync.rs, hold; engine.rs, Held) while runs start on each on two workers:
// never does a sweep write while a run reads (Loom sees the cell), one of the hold and the runs goes ahead, and at the end no flag is up, so a
// refused hold left no cpu held.
#[test]
fn loom_a_hold_excludes_the_runs_that_start() {
    explore("a_hold_excludes_the_runs_that_start", || {
        let s = Arc::new(([AtomicU32::new(0), AtomicU32::new(0)], UnsafeCell::new(0u32)));
        let runs: Vec<_> = (0..2)
            .map(|k| {
                let s = s.clone();
                thread::spawn(move || run(&s.0, k, &s.1))
            })
            .collect();
        let each = |f: &mut dyn FnMut(&AtomicU32) -> bool| s.0.iter().all(|r| f(r));
        let held = hold(each);
        if held {
            s.1.with_mut(|v| unsafe { *v += 1 });
            unhold(each);
        }
        let ran: Vec<bool> = runs.into_iter().map(|r| r.join().unwrap()).collect();
        assert!(held || ran.iter().any(|&r| r), "the hold and both runs were refused");
        for (k, f) in s.0.iter().enumerate() {
            assert_eq!(f.load(SeqCst), 0, "cpu {k} stays held");
        }
    });
}

// armu_cpu_clear_exclusive on a cpu, while a call that forgets compiled code holds the cpus of its engine on another worker and a run of the cpu
// starts on a third, whose hook callback calls armu_cpu_clear_exclusive on its own cpu: the call waits out the hold and clears the monitor, which a
// store-exclusive of the next run would otherwise find set, unless the run has the cpu; the call from the run's callback is refused, not waited
// for, since the run cannot end before it returns (HELD tells a hold from a run); the hold goes ahead or is refused.
#[test]
fn loom_a_call_beside_a_hold_is_not_lost() {
    explore("a_call_beside_a_hold_is_not_lost", || {
        let s = Arc::new(([AtomicU32::new(0)], UnsafeCell::new(1u32)));
        let claim = |r: &AtomicU32| claim_after_hold(|| r.compare_exchange(0, 1, SeqCst, Relaxed).is_ok(), || r.load(SeqCst));
        let holder = {
            let s = s.clone();
            thread::spawn(move || {
                let each = |f: &mut dyn FnMut(&AtomicU32) -> bool| s.0.iter().all(|r| f(r));
                if hold(each) {
                    unhold(each);
                }
            })
        };
        let runner = {
            let s = s.clone();
            thread::spawn(move || {
                let r = &s.0[0];
                if r.compare_exchange(0, 1, SeqCst, Relaxed).is_err() {
                    return false;
                }
                assert!(!claim(r), "the call from the run's callback entered the cpu the run has");
                r.store(0, SeqCst);
                true
            })
        };
        let r = &s.0[0];
        let entered = claim(r);
        if entered {
            s.1.with_mut(|v| unsafe { *v = 0 });
            r.store(0, SeqCst);
        }
        holder.join().unwrap();
        let ran = runner.join().unwrap();
        assert!(entered || ran, "the call found the cpu held and did nothing");
        if entered {
            assert_eq!(s.1.with(|v| unsafe { *v }), 0);
        }
        assert_eq!(r.load(SeqCst), 0, "the cpu stays held");
    });
}

// Engines made at once on two workers get two serials, neither 0.
#[test]
fn loom_engines_made_at_once_get_two_serials() {
    explore("engines_made_at_once_get_two_serials", || {
        let c = Arc::new(AtomicU64::new(0));
        let other = {
            let c = c.clone();
            thread::spawn(move || next_serial(&c))
        };
        let a = next_serial(&c);
        let b = other.join().unwrap();
        assert!(a != b && a != 0 && b != 0, "serials {a} and {b}");
    });
}

#[test]
fn loom_loader_and_mapper() {
    explore("loader_and_mapper", || {
        let op = Arc::new(lock());
        let running = Arc::new(AtomicU32::new(1));
        let published = Arc::new(AtomicU32::new(0));
        let mapper = {
            let published = published.clone();
            let op = op.clone();
            let running = running.clone();
            thread::spawn(move || {
                let _guard = op.lock_for_change(true).unwrap();
                published.store(1, SeqCst);
                while running.load(SeqCst) != 0 {
                    thread::yield_now();
                }
            })
        };
        while published.load(SeqCst) == 0 {
            thread::yield_now();
        }
        assert!(op.lock_for_change(false).is_none());
        running.store(0, SeqCst);
        mapper.join().unwrap();
        assert!(op.lock_for_change(false).is_some());
    });
}
