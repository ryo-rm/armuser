use super::*;

// The spin lock of state.rs, on Loom's atomics: two threads add to a word under it, which Loom sees as a cell; neither sees the other inside.
#[test]
fn loom_the_lock_excludes() {
    explore("the_lock_excludes", || {
        let l = Arc::new((lock(), UnsafeCell::new(0u32)));
        let other = {
            let l = l.clone();
            thread::spawn(move || {
                let _g = l.0.lock();
                // SAFETY: The spin lock is held exclusively.
                l.1.with_mut(|v| unsafe { *v += 1 });
            })
        };
        {
            let _g = l.0.lock();
            // SAFETY: The spin lock is held exclusively.
            l.1.with_mut(|v| unsafe { *v += 1 });
        }
        joined(other.join());
        let _g = l.0.lock();
        // SAFETY: Both increments completed under the lock.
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
        joined(one.join());
        joined(two.join());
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
        joined(sub.join());
        let v = c.load(SeqCst);
        assert!(v == 1 || v == 2, "the counter is {v}");
    });
}

use crate::engine::heat;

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
        joined(worker.join());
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
        let two = joined(other.join());
        assert!(one != two, "both pages {}", if one { "got their bytes" } else { "were refused" });
        assert_eq!(c.load(SeqCst), 10);
    });
}

// A run on cpu k as engine.rs makes it (Gate::enter, Drop for Running): the running flag from 0 to 1 by a compare-exchange, ARMU_ERR_BUSY (false)
// when it is up; the run reads what a sweep writes (the slot of a page) and lowers the flag at its end.
fn run(flags: &[AtomicU32], k: usize, page: &UnsafeCell<u32>) -> bool {
    assert!(k < flags.len());
    let Some(flag) = flags.get(k) else { return false };
    if flag.compare_exchange(0, 1, SeqCst, Relaxed).is_err() {
        return false;
    }
    // SAFETY: A running flag excludes a writer while the page is read.
    page.with(|v| unsafe { core::ptr::read_volatile(v) });
    flag.store(0, SeqCst);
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
        let each = |f: &mut dyn FnMut(&AtomicU32) -> bool| s.0.iter().all(f);
        let held = hold(each);
        if held {
            // SAFETY: The hold owns both running flags.
            s.1.with_mut(|v| unsafe { *v += 1 });
            unhold(each);
        }
        let ran: Vec<bool> = runs.into_iter().map(|r| joined(r.join())).collect();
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
                let each = |f: &mut dyn FnMut(&AtomicU32) -> bool| s.0.iter().all(f);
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
            // SAFETY: The call claimed the running flag.
            s.1.with_mut(|v| unsafe { *v = 0 });
            r.store(0, SeqCst);
        }
        joined(holder.join());
        let ran = joined(runner.join());
        assert!(entered || ran, "the call found the cpu held and did nothing");
        if entered {
            // SAFETY: The other threads have joined.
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
        let b = joined(other.join());
        assert!(a != b && a != 0 && b != 0, "serials {a} and {b}");
    });
}

#[test]
fn loom_loader_and_mapper() {
    use crate::state::LockMode;
    explore("loader_and_mapper", || {
        let op = Arc::new(lock());
        let running = Arc::new(AtomicU32::new(1));
        let published = Arc::new(AtomicU32::new(0));
        let mapper = {
            let published = published.clone();
            let op = op.clone();
            let running = running.clone();
            thread::spawn(move || {
                let guard = op.lock_for_change(LockMode::Wait);
                assert!(guard.is_some());
                published.store(1, SeqCst);
                while running.load(SeqCst) != 0 {
                    thread::yield_now();
                }
            })
        };
        while published.load(SeqCst) == 0 {
            thread::yield_now();
        }
        assert!(op.lock_for_change(LockMode::Try).is_none());
        running.store(0, SeqCst);
        joined(mapper.join());
        assert!(op.lock_for_change(LockMode::Try).is_some());
    });
}
