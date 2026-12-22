// The slots of compiled code (jit.h, armu_jit_load, armu_jit_slots): indices of the function table of the module instance, which every engine of
// the instance shares; so the range the host reserved for them and the map of the slots in use are the instance's too, not an engine's. They
// live in the module's memory, so a slot number means the same in every worker that shares that memory. A bit per slot of the range.
// With shared memory each worker has a table of its own, which reserves the same range (jit.h, armu_jit_worker): a slot in use is one worker's,
// which filled it in its table, and the map keeps its owner. Another thread that frees it marks it pending for the owner (Slots::release): it is
// free at once for every other worker, whose table holds nothing there, and for the owner once it emptied it in its table at its next entry into
// compiled code (Slots::drain).
// The instance has one Slots (engine.rs, SLOTS); the Loom tests (loom_tests.rs) make one for each execution, and stand in for the host (HostWorker).
#[cfg(armuser_shared_memory)]
use super::sync::{AtomicU32, AtomicU64};
use super::sync::{Lock, UnsafeCell};
use super::Block;
use crate::state::*;
#[cfg(armuser_shared_memory)]
use core::sync::atomic::Ordering::SeqCst;

const SLOTS_MAX: u32 = 1 << 24;
// The workers that may hold compiled code of a page with shared memory; a worker numbered past them runs the interpreter alone. The build sets
// them (ARMU_JIT_WORKERS, which CMake's ARMUSER_JIT_WORKERS passes on), WORKERS_DEFAULT when it does not; a decoded page holds a cell of compiled
// code for each, and Slots::pending has a bit for each.
#[cfg(armuser_shared_memory)]
pub(crate) const WORKERS: usize = workers(option_env!("ARMU_JIT_WORKERS"));
#[cfg(armuser_shared_memory)]
const WORKERS_DEFAULT: usize = 8;
#[cfg(armuser_shared_memory)]
const WORKERS_MAX: usize = 64;
#[cfg(armuser_shared_memory)]
const _: () = assert!(WORKERS >= 1 && WORKERS <= WORKERS_MAX, "ARMU_JIT_WORKERS is from 1 to 64");
// The decimal number of ARMU_JIT_WORKERS, at compile time; anything else stops the build.
#[cfg(armuser_shared_memory)]
const fn workers(v: Option<&str>) -> usize {
    let Some(v) = v else { return WORKERS_DEFAULT };
    let b = v.as_bytes();
    assert!(!b.is_empty() && b.len() <= 2, "ARMU_JIT_WORKERS is not a number from 1 to 64");
    let mut n = 0;
    let mut i = 0;
    while i < b.len() {
        assert!(b[i].is_ascii_digit(), "ARMU_JIT_WORKERS is not a number from 1 to 64");
        n = n * 10 + (b[i] - b'0') as usize;
        i += 1;
    }
    n
}

#[cfg(armuser_shared_memory)]
pub(crate) trait HostWorker {
    fn ask(&self, first: u32, count: u32, numbers: &[AtomicU32], take: bool) -> u32;
    fn kept(&self) -> Option<KeptWorker>;
    fn keep(&self, k: Option<KeptWorker>);
}
#[cfg(armuser_shared_memory)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum KeptWorker {
    Number(KeptNumber),
    Refused { freed: u32 },
}
#[cfg(armuser_shared_memory)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct KeptNumber {
    pub n: u32,
    pub lo: u32,
    pub hi: u32,
}

pub(crate) struct Slots {
    lock: Lock,
    range: UnsafeCell<SlotRange>, // under lock
    // With shared memory: the workers with slots pending (drain), a bit each; and the numbers of the workers (armu_jit_worker), two words each:
    // 0 for a number free, else the token of the worker that has it.
    #[cfg(armuser_shared_memory)]
    pending: AtomicU64,
    #[cfg(armuser_shared_memory)]
    numbers: [AtomicU32; 2 * WORKERS],
    #[cfg(armuser_shared_memory)]
    freed: AtomicU32,
}
// [first, first + count) and its map; count 0 before armu_jit_slots and after a restore. With shared memory, the owner of each slot in use, and
// for each worker the bits of its slots that another thread freed.
struct SlotRange {
    first: u32,
    count: u32,
    words: Block<u64>,
    #[cfg(armuser_shared_memory)]
    owner: Block<u8>,
    #[cfg(armuser_shared_memory)]
    pending: Block<u64>,
}
// The range is reached under the lock alone, and its blocks are its own; the Loom tests share a Slots between threads by Arc, which asks Send too.
unsafe impl Sync for Slots {}
#[cfg(loom)]
unsafe impl Send for SlotRange {}
impl SlotRange {
    fn contains(&self, first: u32, count: u32) -> bool {
        count > 0 && first >= self.first && u64::from(first) + u64::from(count) <= u64::from(self.first) + u64::from(self.count)
    }

    const NONE: SlotRange = SlotRange {
        first: 0,
        count: 0,
        words: Block::empty(),
        #[cfg(armuser_shared_memory)]
        owner: Block::empty(),
        #[cfg(armuser_shared_memory)]
        pending: Block::empty(),
    };
}

impl Slots {
    #[cfg(not(loom))]
    pub(crate) const fn new() -> Slots {
        Slots {
            lock: Lock::new(),
            range: UnsafeCell::new(SlotRange::NONE),
            #[cfg(armuser_shared_memory)]
            pending: AtomicU64::new(0),
            #[cfg(armuser_shared_memory)]
            numbers: [const { AtomicU32::new(0) }; 2 * WORKERS],
            #[cfg(armuser_shared_memory)]
            freed: AtomicU32::new(0),
        }
    }
    #[cfg(loom)]
    pub(crate) fn new() -> Slots {
        Slots {
            lock: super::sync::lock(),
            range: UnsafeCell::new(SlotRange::NONE),
            #[cfg(armuser_shared_memory)]
            pending: AtomicU64::new(0),
            #[cfg(armuser_shared_memory)]
            numbers: core::array::from_fn(|_| AtomicU32::new(0)),
            #[cfg(armuser_shared_memory)]
            freed: AtomicU32::new(0),
        }
    }

    // armu_jit_slots: the range of slots of the instance, once.
    pub(crate) fn set(&self, first: u32, count: u32) -> i32 {
        // Slot 0 and u32::MAX mean no slot to a page (PageHead::jit).
        if first == 0 || count == 0 || count > SLOTS_MAX || first.checked_add(count).is_none() {
            return ARMU_ERR_ARG;
        }
        let _g = self.lock.lock();
        // The write is the guard's: Loom records it here, and the pointer does not outlive the guard. The body is not in the closure, which would
        // change the code of plain builds.
        let r = unsafe { &mut *self.range.with_mut(|r| r) };
        if r.count != 0 {
            return ARMU_ERR_BUSY;
        }
        let Some(words) = Block::<u64>::zeroed(count.div_ceil(64) as usize) else { return ARMU_ERR_NOMEM };
        #[cfg(armuser_shared_memory)]
        let Some(owner) = Block::<u8>::zeroed(count as usize) else {
            return ARMU_ERR_NOMEM;
        };
        #[cfg(armuser_shared_memory)]
        let Some(pending) = Block::<u64>::zeroed(count.div_ceil(64) as usize * WORKERS) else {
            return ARMU_ERR_NOMEM;
        };
        *r = SlotRange {
            first,
            count,
            words,
            #[cfg(armuser_shared_memory)]
            owner,
            #[cfg(armuser_shared_memory)]
            pending,
        };
        ARMU_OK
    }

    #[cfg(not(armuser_shared_memory))]
    pub(crate) fn bound_ptr(&self, count: bool) -> *const u32 {
        self.range.with(|r| unsafe {
            if count {
                &raw const (*r).count
            } else {
                &raw const (*r).first
            }
        })
    }

    #[cfg(not(armuser_shared_memory))]
    pub(crate) fn contains(&self, first: u32, count: u32) -> bool {
        let _g = self.lock.lock();
        self.range.with(|r| unsafe { &*r }.contains(first, count))
    }

    // Whether the instance has its range.
    pub(crate) fn ready(&self) -> bool {
        let _g = self.lock.lock();
        self.range.with(|r| unsafe { &*r }.count != 0)
    }

    #[cfg(armuser_shared_memory)]
    fn advance_freed(&self) {
        self.freed.store(self.freed.load(SeqCst).saturating_add(1), SeqCst);
    }

    // After a restore: the range and the map are those of the instance that wrote the snapshot, and go.
    pub(crate) fn forget(&self) {
        let _g = self.lock.lock();
        self.range.with_mut(|r| unsafe { *r = SlotRange::NONE });
        // The numbers are those of the writer's workers, or of this instance's before the restore: each worker asks again, and finds that its
        // number went (armu_jit_worker).
        #[cfg(armuser_jit_trace)]
        let t = super::trace::Hold::new();
        #[cfg(armuser_jit_trace)]
        t.put(super::trace::FORGET_SLOTS, &[]);
        #[cfg(armuser_shared_memory)]
        {
            self.pending.store(0, SeqCst);
            for n in self.numbers.iter() {
                n.store(0, SeqCst);
            }
            self.advance_freed();
        }
    }

    // n free slots of the range in a row, now in use by the worker numbered who (ignored without shared memory): the first. None when n is 0 or
    // no n are free in a row.
    pub(crate) fn take(&self, n: u32, who: u32) -> Option<u32> {
        let _g = self.lock.lock();
        #[cfg(not(armuser_jit_trace))]
        return self.range.with_mut(|r| Self::take_in(unsafe { &mut *r }, n, who));
        #[cfg(armuser_jit_trace)]
        {
            let got = self.range.with_mut(|r| Self::take_in(unsafe { &mut *r }, n, who));
            super::trace::put(super::trace::TAKE, &[n, who, got.unwrap_or(0)]);
            got
        }
    }
    #[inline(always)]
    fn take_in(r: &mut SlotRange, n: u32, who: u32) -> Option<u32> {
        // n is 0 or more than the range.
        if n.wrapping_sub(1) >= r.count {
            return None;
        }
        #[cfg(armuser_shared_memory)]
        let mine = who as usize * r.count.div_ceil(64) as usize;
        let mut run = 0u32;
        for k in 0..r.count {
            let used = r.words.get(k as usize / 64).is_some_and(|w| w >> (k % 64) & 1 != 0);
            // A slot pending for who is not empty in its table yet.
            #[cfg(armuser_shared_memory)]
            let used = used || r.pending.get(mine + k as usize / 64).is_some_and(|w| w >> (k % 64) & 1 != 0);
            run = if used { 0 } else { run + 1 };
            if run == n {
                let at = k + 1 - n;
                for j in at..=k {
                    if let Some(w) = r.words.get_mut(j as usize / 64) {
                        *w |= 1 << (j % 64);
                    }
                    #[cfg(armuser_shared_memory)]
                    if let Some(o) = r.owner.get_mut(j as usize) {
                        *o = who as u8;
                    }
                }
                let _ = who;
                return r.first.checked_add(at);
            }
        }
        None
    }

    // The n slots from first, which take gave, are free again. Slots outside the range (of an instance before a restore) are no one's.
    pub(crate) fn give(&self, first: u32, n: u32) {
        let _g = self.lock.lock();
        self.range.with_mut(|r| {
            let r = unsafe { &mut *r };
            for s in first..first.saturating_add(n) {
                let Some(k) = s.checked_sub(r.first).filter(|&k| k < r.count) else { continue };
                if let Some(w) = r.words.get_mut(k as usize / 64) {
                    *w &= !(1 << (k % 64));
                }
            }
        });
        #[cfg(armuser_jit_trace)]
        super::trace::put(super::trace::GIVE, &[first, n]);
    }

    // With shared memory: the n slots from first go. Those of the worker that calls, if it has a number (a thread that runs no cpu takes none), are
    // emptied at once (empty: the host empties them in its table); those of another worker are marked pending for it. Either way they are free
    // again. Slots outside the range are no one's.
    #[cfg(armuser_shared_memory)]
    pub(crate) fn release(&self, first: u32, n: u32, host: &impl HostWorker, mut empty: impl FnMut(u32, u32)) {
        let here = self.worker(false, host);
        let mine = {
            let _g = self.lock.lock();
            #[cfg(not(armuser_jit_trace))]
            let mine = self.range.with_mut(|r| self.release_in(unsafe { &mut *r }, first, n, here));
            #[cfg(armuser_jit_trace)]
            let mine = {
                let mine = self.range.with_mut(|r| self.release_in(unsafe { &mut *r }, first, n, here));
                super::trace::put(super::trace::RELEASE, &[first, n, mine]);
                mine
            };
            mine
        };
        // The slots of one release are all one worker's: those of a page's code are one, those of a module's instance were taken together.
        if mine != 0 {
            empty(first, n);
            self.give(first, n);
        }
    }

    // The slots of release not the caller's, under the lock: pending for their owner, and free. The number of those of the caller.
    #[cfg(armuser_shared_memory)]
    #[inline(always)]
    fn release_in(&self, r: &mut SlotRange, first: u32, n: u32, here: Option<u32>) -> u32 {
        if !r.contains(first, n) {
            return 0;
        }
        let words = r.count.div_ceil(64) as usize;
        let mut mine = 0;
        for s in first..first.saturating_add(n) {
            let Some(k) = s.checked_sub(r.first).filter(|&k| k < r.count) else { continue };
            let o = r.owner.get(k as usize).copied().unwrap_or(0) as u32;
            if here == Some(o) {
                mine += 1;
                continue;
            }
            if let Some(p) = r.pending.get_mut(o as usize * words + k as usize / 64) {
                *p |= 1 << (k % 64);
                self.pending.fetch_or(1 << o, SeqCst);
            }
            if let Some(u) = r.words.get_mut(k as usize / 64) {
                *u &= !(1 << (k % 64));
            }
        }
        mine
    }

    // With shared memory: the worker numbered w empties the slots that other threads freed for it (empty: the host empties one in w's table),
    // which it may take again from then on.
    #[cfg(armuser_shared_memory)]
    pub(crate) fn drain(&self, w: u32, mut empty: impl FnMut(u32)) {
        let bit = 1u64 << w;
        #[cfg(armuser_jit_trace)]
        let t = super::trace::Hold::new();
        if self.pending.load(SeqCst) & bit == 0 {
            #[cfg(armuser_jit_trace)]
            t.put(super::trace::DRAIN, &[w, 0]);
            return;
        }
        #[cfg(armuser_jit_trace)]
        drop(t);
        let _g = self.lock.lock();
        self.pending.fetch_and(!bit, SeqCst);
        #[cfg(armuser_jit_trace)]
        let mut emptied = 0u32;
        #[cfg(armuser_jit_trace)]
        let mut empty = |s: u32| {
            emptied += 1;
            empty(s)
        };
        self.range.with_mut(|r| {
            let r = unsafe { &mut *r };
            let words = r.count.div_ceil(64) as usize;
            for i in 0..words {
                let at = w as usize * words + i;
                let Some(p) = r.pending.get_mut(at) else { continue };
                let mut bits = core::mem::take(p);
                while bits != 0 {
                    let b = bits.trailing_zeros();
                    bits &= bits - 1;
                    empty(r.first + (i * 64) as u32 + b);
                }
            }
        });
        #[cfg(armuser_jit_trace)]
        super::trace::put(super::trace::DRAIN, &[w, emptied]);
    }

    // With shared memory: the number of the worker that calls, from the host, which gives each worker its own and reserves the range in the
    // worker's table (jit.h, armu_jit_worker). take: a worker without a number takes one. None before armu_jit_slots, for a worker without a
    // number that does not take one or finds none free, and when the host could not reserve the range.
    #[cfg(armuser_shared_memory)]
    pub(crate) fn worker(&self, take: bool, host: &impl HostWorker) -> Option<u32> {
        self.worker_asked(take, host).0
    }
    #[cfg(armuser_shared_memory)]
    pub(crate) fn worker_asked(&self, take: bool, host: &impl HostWorker) -> (Option<u32>, bool) {
        #[cfg(armuser_jit_trace)]
        let t = super::trace::Hold::new();
        let known = match host.kept() {
            Some(KeptWorker::Number(k)) if self.holds(k) => Some(Some(k.n)),
            Some(KeptWorker::Refused { freed }) if !take || freed == self.freed.load(SeqCst) => Some(None),
            _ => None,
        };
        if let Some(w) = known {
            #[cfg(armuser_jit_trace)]
            t.put(super::trace::WORKER, &[take as u32, w.unwrap_or(u32::MAX)]);
            return (w, false);
        }
        #[cfg(armuser_jit_trace)]
        drop(t);
        let _g = self.lock.lock();
        let (first, count) = self.range.with(|r| {
            let r = unsafe { &*r };
            (r.first, r.count)
        });
        if count == 0 {
            #[cfg(armuser_jit_trace)]
            super::trace::put(super::trace::WORKER, &[take as u32, u32::MAX]);
            return (None, false);
        }
        let freed = self.freed.load(SeqCst);
        let w = host.ask(first, count, &self.numbers, take);
        let refused = take && w >= WORKERS as u32;
        let all_taken = || self.numbers.iter().step_by(2).all(|lo| lo.load(SeqCst) != 0);
        host.keep(match self.token(w) {
            Some(k) => Some(KeptWorker::Number(k)),
            None if refused && freed != u32::MAX && all_taken() => Some(KeptWorker::Refused { freed }),
            None => None,
        });
        #[cfg(armuser_jit_trace)]
        super::trace::put(super::trace::WORKER, &[take as u32, w]);
        ((w < WORKERS as u32).then_some(w), refused)
    }

    #[cfg(armuser_shared_memory)]
    fn holds(&self, k: KeptNumber) -> bool {
        (k.n < WORKERS as u32)
            && self
                .numbers
                .get(2 * k.n as usize..2 * k.n as usize + 2)
                .is_some_and(|p| matches!(p, [lo, hi] if lo.load(SeqCst) == k.lo && hi.load(SeqCst) == k.hi))
    }

    #[cfg(armuser_shared_memory)]
    fn token(&self, w: u32) -> Option<KeptNumber> {
        if w >= WORKERS as u32 {
            return None;
        }
        match self.numbers.get(2 * w as usize..2 * w as usize + 2)? {
            [lo, hi] => Some(KeptNumber { n: w, lo: lo.load(SeqCst), hi: hi.load(SeqCst) }),
            _ => None,
        }
    }

    // With shared memory: g, the guard of a lock taken before this one (an engine's mu: control.rs, forget_worker), while the worker that calls
    // still holds the number w; None once it does not, as after a restore beside give_back, so that its sweep leaves alone the cells of w.
    #[cfg(armuser_shared_memory)]
    pub(crate) fn still_held<G>(&self, w: u32, host: &impl HostWorker, g: G) -> Option<G> {
        (self.worker(false, host) == Some(w)).then_some(g)
    }

    // With shared memory: the worker that calls gives its number back before it ends (jit.h, armu_jit_worker_end), if it has one. sweep(w) first
    // leaves nothing of w where a worker could find it: it empties every cell of w and releases w's slots, which as the caller's are emptied in
    // its table and free. Then its pair is zeroed under the lock, as a claim is made, if it still holds the caller's token: a restore beside the
    // call (forget) may have given w to another worker, which keeps it (sweep, too, leaves an engine alone once w is not the caller's:
    // still_held). The slots other threads freed for w stay pending for the number: the next worker with it empties them at its next entry, in
    // a fresh table that holds nothing there, and takes none of them before.
    #[cfg(armuser_shared_memory)]
    pub(crate) fn give_back(&self, host: &impl HostWorker, sweep: impl FnOnce(u32)) {
        let Some(w) = self.worker(false, host) else { return };
        sweep(w);
        let _g = self.lock.lock();
        let (first, count) = self.range.with(|r| {
            let r = unsafe { &*r };
            (r.first, r.count)
        });
        if count == 0 {
            return;
        }
        let still = host.ask(first, count, &self.numbers, false) == w;
        host.keep(None);
        if !still {
            return;
        }
        if let Some([lo, hi]) = self.numbers.get(2 * w as usize..2 * w as usize + 2) {
            hi.store(0, SeqCst);
            lo.store(0, SeqCst);
            self.advance_freed();
        }
    }

    // For a test entry (api.rs, armu_test_jit_take_numbers): n of the free numbers of workers are taken, by a token no worker has.
    #[cfg(all(armuser_shared_memory, armuser_test_entries))]
    pub(crate) fn numbers_take(&self, n: u32) {
        let mut left = n;
        for pair in self.numbers.chunks_exact(2) {
            if let [lo, hi] = pair {
                if left != 0 && lo.compare_exchange(0, u32::MAX, SeqCst, SeqCst).is_ok() {
                    hi.store(u32::MAX, SeqCst);
                    left -= 1;
                }
            }
        }
    }
}

#[cfg(all(test, loom))]
mod loom_tests;
