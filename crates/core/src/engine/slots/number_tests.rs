#![forbid(unsafe_code)]
use super::*;

// All numbers but one (WORKERS, ARMU_JIT_WORKERS of the build) are taken, and two workers ask at once: one gets the last, the other none and runs
// no compiled code; a worker whose table cannot take the range (it has entries of its own past the first slot) gets none and takes none.
#[test]
fn loom_a_worker_past_the_limit_gets_no_number() {
    explore("a_worker_past_the_limit_gets_no_number", || {
        let s = Arc::new(Slots::new());
        assert_eq!(s.set(1, 2), ARMU_OK);
        for id in 0..u32::try_from(WORKERS).unwrap_or_default() - 1 {
            assert!(Host::new(10 + id, 1).number(&s, Claim::Acquire).is_some());
        }
        let short = Host::new(1000, 2);
        assert_eq!(short.number(&s, Claim::Acquire), None);
        assert_eq!(s.numbers_taken(), WORKERS - 1, "a worker that could not reserve the range took a number");
        let other = {
            let s = s.clone();
            thread::spawn(move || Host::new(2, 1).number(&s, Claim::Acquire))
        };
        let a = Host::new(1, 1);
        let na = a.number(&s, Claim::Acquire);
        let nb = joined(other.join());
        assert!(na.is_some() != nb.is_some(), "workers 1 and 2 got {na:?} and {nb:?}");
        assert_eq!(s.numbers_taken(), WORKERS);
    });
}

// The last number free is the one a worker gives back (Slots::give_back): the other numbers are taken first.
fn all_numbers_but_one(s: &Slots) {
    for id in 0..u32::try_from(WORKERS).unwrap_or_default() - 1 {
        assert!(Host::new(10 + id, 1).number(s, Claim::Acquire).is_some());
    }
}

#[test]
fn loom_a_worker_refused_a_number_takes_the_one_given_back() {
    explore("a_worker_refused_a_number_takes_the_one_given_back", || {
        let s = Arc::new(Slots::new());
        assert_eq!(s.set(1, 2), ARMU_OK);
        all_numbers_but_one(&s);
        let a = Host::new(1, 1);
        let na = required(a.number(&s, Claim::Acquire), "a number");
        let b = Host::new(2, 1);
        assert_eq!(b.number(&s, Claim::Acquire), None);
        assert!(matches!(b.kept.get(), Some(KeptWorker::Refused { .. })), "worker 2 keeps no refusal");
        let other = {
            let s = s.clone();
            thread::spawn(move || {
                let got = b.number(&s, Claim::Acquire);
                assert!(got.is_none() || got == Some(na), "worker 2 got {got:?}");
                (b, got)
            })
        };
        s.give_back(&a, |_| {});
        let (b, got) = joined(other.join());
        assert_eq!(b.number(&s, Claim::Acquire), Some(na), "worker 2 did not take the number given back, having got {got:?} beside it");
        assert_eq!(s.numbers_taken(), WORKERS);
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
        let n = a.number(&s, Claim::Acquire);
        assert!(n.is_some());
        s.freed_counter().store(u32::MAX - 1, SeqCst);
        assert_eq!(s.worker_asked(Claim::Acquire, &b), (None, true));
        assert_eq!(s.worker_asked(Claim::Acquire, &b), (None, false));
        s.give_back(&a, |_| {});
        assert_eq!(a.number(&s, Claim::Acquire), n);
        assert_eq!(s.worker_asked(Claim::Acquire, &b), (None, true));
        assert_eq!(s.worker_asked(Claim::Acquire, &b), (None, true));
        s.forget();
        assert_eq!(s.freed_counter().load(SeqCst), u32::MAX);
        assert_eq!(s.set(1, 2), ARMU_OK);
        assert!(b.number(&s, Claim::Acquire).is_some());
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
        let na = required(a.number(&s, Claim::Acquire), "a number");
        // The engine's lock, and the cell of the number na in a page of it.
        let mu = Arc::new(lock());
        let page = Arc::new(AtomicU32::new(required(a.compile(&s, na, P), "a slot")));
        let other = {
            let (s, page) = (s.clone(), page.clone());
            thread::spawn(move || {
                let b = Host::new(2, 1);
                let nb = b.number(&s, Claim::Acquire)?;
                assert_eq!(nb, na, "worker 2 got a number taken before");
                let i = page.load(Relaxed);
                let q = if i != 0 {
                    b.call(i, P);
                    i
                } else {
                    let q = required(b.compile(&s, nb, P), "a slot");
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
        let q = joined(other.join()).map(|(_b, q)| q);
        assert_eq!(a.table.borrow().len(), 0, "worker 1 keeps code after it gave its number back");
        assert_eq!(s.used(), Vec::from_iter(q), "the slots in use are not that of the page");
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
        let na = required(a.number(&s, Claim::Acquire), "a number");
        let p = required(a.compile(&s, na, P), "a slot");
        Host::new(3, 1).free(&s, p);
        let other = {
            let s = s.clone();
            thread::spawn(move || {
                let b = Host::new(2, 1);
                let nb = b.number(&s, Claim::Acquire)?;
                assert_eq!(nb, na, "worker 2 got a number taken before");
                b.drain(&s, nb);
                let q = required(b.compile(&s, nb, Q), "the slot freed for the old worker is lost");
                let freer = {
                    let s = s.clone();
                    thread::spawn(move || Host::new(3, 1).free(&s, q))
                };
                joined(freer.join());
                b.drain(&s, nb);
                let r = required(b.compile(&s, nb, R), "the freed slot is lost");
                Some((b, r))
            })
        };
        s.give_back(&a, |_| {});
        let r = joined(other.join()).map(|(_b, r)| r);
        assert_eq!(s.used(), Vec::from_iter(r));
        assert_eq!(s.any_pending(), r.is_none(), "a mark is lost, or left after the new holder's entry");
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
        let na = required(a.number(&s, Claim::Acquire), "a number");
        // The engine's lock, and the cell of the number na in a page of it.
        let mu = Arc::new(lock());
        let page = Arc::new(AtomicU32::new(required(a.compile(&s, na, P), "a slot")));
        let restore = {
            let (s, mu, page) = (s.clone(), mu.clone(), page.clone());
            thread::spawn(move || {
                s.forget();
                assert_eq!(s.set(1, 2), ARMU_OK);
                page.store(0, Relaxed);
                let b = Host::new(2, 1);
                let nb = required(b.number(&s, Claim::Acquire), "a number after the restore");
                let mut held = None;
                if nb == na {
                    let _g = mu.lock();
                    let slot = required(b.compile(&s, nb, P), "a slot");
                    page.store(slot, Relaxed);
                    held = Some(slot);
                }
                (b, nb, held)
            })
        };
        // forget_worker (control.rs): under mu, nothing once the number is not the caller's.
        s.give_back(&a, |w| {
            let Some(_g) = s.still_held(w, &a, mu.lock()) else { return };
            let slot = page.swap(0, Relaxed);
            if slot != 0 {
                a.free(&s, slot);
            }
        });
        let (b, nb, held) = joined(restore.join());
        assert_eq!(b.number(&s, Claim::Existing), Some(nb), "worker 2 lost the number it took after the restore");
        if let Some(slot) = held {
            assert_eq!(page.load(Relaxed), slot, "the end emptied the cell of worker 2");
            assert!(s.used().contains(&slot), "the end freed the slot of worker 2");
        }
        check_third_worker(&s, &page, na, nb);
    });
}

fn check_third_worker(s: &Slots, page: &AtomicU32, na: u32, nb: u32) {
    let c = Host::new(3, 1);
    let nc = c.number(s, Claim::Acquire);
    assert_ne!(nc, Some(nb), "workers 2 and 3 both hold one number");
    let i = page.load(Relaxed);
    if nc == Some(na) && i != 0 {
        c.call(i, P);
    }
}
