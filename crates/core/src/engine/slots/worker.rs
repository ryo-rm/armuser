#![forbid(unsafe_code)]
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Claim {
    Existing,
    Acquire,
}

#[derive(Clone, Copy)]
pub(crate) struct Reservation {
    pub first: u32,
    pub count: u32,
}

pub(crate) trait HostWorker {
    fn ask(&self, slots: Reservation, numbers: &[AtomicU32], claim: Claim) -> u32;
    fn kept(&self) -> Option<KeptWorker>;
    fn keep(&self, k: Option<KeptWorker>);
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum KeptWorker {
    Number(KeptNumber),
    Refused { freed: u32 },
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct KeptNumber {
    pub n: u32,
    pub lo: u32,
    pub hi: u32,
}

pub(super) fn worker_count() -> u32 {
    u32::try_from(WORKERS).unwrap_or_default()
}

impl Slots {
    // With shared memory: the number of the worker that calls, from the host, which gives each worker its own and reserves the range in the
    // worker's table (jit.h, armu_jit_worker). Acquire lets a worker take a number. None before armu_jit_slots, for a worker without a
    // number that does not take one or finds none free, and when the host could not reserve the range.
    pub(crate) fn worker(&self, claim: Claim, host: &impl HostWorker) -> Option<u32> {
        self.worker_asked(claim, host).0
    }
    pub(crate) fn worker_asked(&self, claim: Claim, host: &impl HostWorker) -> (Option<u32>, bool) {
        #[cfg(armuser_jit_trace)]
        let t = crate::engine::trace::Hold::new();
        let take = claim == Claim::Acquire;
        let known = match host.kept() {
            Some(KeptWorker::Number(k)) if self.holds(k) => Some(Some(k.n)),
            Some(KeptWorker::Refused { freed }) if !take || freed == self.freed.load(SeqCst) => Some(None),
            _ => None,
        };
        if let Some(w) = known {
            #[cfg(armuser_jit_trace)]
            t.put(crate::engine::trace::WORKER, &[u32::from(take), w.unwrap_or(u32::MAX)]);
            return (w, false);
        }
        #[cfg(armuser_jit_trace)]
        drop(t);
        self.read(|r| {
            let (first, count) = (r.first, r.count);
            if count == 0 {
                #[cfg(armuser_jit_trace)]
                crate::engine::trace::put(crate::engine::trace::WORKER, &[u32::from(take), u32::MAX]);
                return (None, false);
            }
            let freed = self.freed.load(SeqCst);
            let w = host.ask(Reservation { first, count }, &self.numbers, claim);
            let refused = take && w >= worker_count();
            let all_taken = || self.numbers.iter().step_by(2).all(|lo| lo.load(SeqCst) != 0);
            host.keep(match self.token(w) {
                Some(k) => Some(KeptWorker::Number(k)),
                None if refused && freed != u32::MAX && all_taken() => Some(KeptWorker::Refused { freed }),
                None => None,
            });
            #[cfg(armuser_jit_trace)]
            crate::engine::trace::put(crate::engine::trace::WORKER, &[u32::from(take), w]);
            ((w < worker_count()).then_some(w), refused)
        })
    }

    fn number(&self, w: u32) -> Option<&[AtomicU32; 2]> {
        self.numbers.as_chunks::<2>().0.get(index(w))
    }

    fn holds(&self, k: KeptNumber) -> bool {
        self.number(k.n).is_some_and(|[lo, hi]| lo.load(SeqCst) == k.lo && hi.load(SeqCst) == k.hi)
    }

    fn token(&self, w: u32) -> Option<KeptNumber> {
        let [lo, hi] = self.number(w)?;
        Some(KeptNumber { n: w, lo: lo.load(SeqCst), hi: hi.load(SeqCst) })
    }

    // With shared memory: g, the guard of a lock taken before this one (an engine's mu: control.rs, forget_worker), while the worker that calls
    // still holds the number w; None once it does not, as after a restore beside give_back, so that its sweep leaves alone the cells of w.
    pub(crate) fn still_held<G>(&self, w: u32, host: &impl HostWorker, g: G) -> Option<G> {
        (self.worker(Claim::Existing, host) == Some(w)).then_some(g)
    }

    // With shared memory: the worker that calls gives its number back before it ends (jit.h, armu_jit_worker_end), if it has one. sweep(w) first
    // leaves nothing of w where a worker could find it: it empties every cell of w and releases w's slots, which as the caller's are emptied in
    // its table and free. Then its pair is zeroed under the lock, as a claim is made, if it still holds the caller's token: a restore beside the
    // call (forget) may have given w to another worker, which keeps it (sweep, too, leaves an engine alone once w is not the caller's:
    // still_held). The slots other threads freed for w stay pending for the number: the next worker with it empties them at its next entry, in
    // a fresh table that holds nothing there, and takes none of them before.
    pub(crate) fn give_back(&self, host: &impl HostWorker, sweep: impl FnOnce(u32)) {
        let Some(w) = self.worker(Claim::Existing, host) else { return };
        sweep(w);
        self.read(|r| {
            let (first, count) = (r.first, r.count);
            if count == 0 {
                return;
            }
            let still = host.ask(Reservation { first, count }, &self.numbers, Claim::Existing) == w;
            host.keep(None);
            if !still {
                return;
            }
            if let Some([lo, hi]) = self.number(w) {
                hi.store(0, SeqCst);
                lo.store(0, SeqCst);
                self.advance_freed();
            }
        });
    }

    // For a test entry (api.rs, armu_test_jit_take_numbers): n of the free numbers of workers are taken, by a token no worker has.
    #[cfg(all(armuser_shared_memory, armuser_test_entries))]
    pub(crate) fn numbers_take(&self, n: u32) {
        let mut left = n;
        for [lo, hi] in self.numbers.as_chunks::<2>().0 {
            if left != 0 && lo.compare_exchange(0, u32::MAX, SeqCst, SeqCst).is_ok() {
                hi.store(u32::MAX, SeqCst);
                left -= 1;
            }
        }
    }
}
