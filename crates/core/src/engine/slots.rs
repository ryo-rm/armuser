#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]
use crate::bits::index;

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
    match v.as_bytes() {
        [b'0'..=b'9'] | [b'0'..=b'9', b'0'..=b'9'] => match usize::from_str_radix(v, 10) {
            Ok(n) => n,
            Err(_) => 0,
        },
        _ => 0,
    }
}

#[cfg(armuser_shared_memory)]
pub(crate) use worker::*;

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
// SAFETY: Only read and edit borrow the range, with the lock held throughout.
unsafe impl Sync for Slots {}
#[cfg(loom)]
// SAFETY: The range owns its blocks and stores no thread-local pointers.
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

    fn read<T>(&self, f: impl FnOnce(&SlotRange) -> T) -> T {
        let _guard = self.lock.lock();
        // SAFETY: The guard excludes edits and the borrow cannot escape the closure.
        self.range.with(|r| f(unsafe { &*r }))
    }

    fn edit<T>(&self, f: impl FnOnce(&mut SlotRange) -> T) -> T {
        let _guard = self.lock.lock();
        // SAFETY: The guard gives this closure exclusive access to the range.
        self.range.with_mut(|r| f(unsafe { &mut *r }))
    }

    // armu_jit_slots: the range of slots of the instance, once.
    pub(crate) fn set(&self, first: u32, count: u32) -> i32 {
        // Slot 0 and u32::MAX mean no slot to a page (PageHead::jit).
        if first == 0 || count == 0 || count > SLOTS_MAX || first.checked_add(count).is_none() {
            return ARMU_ERR_ARG;
        }
        self.edit(|r| {
            if r.count != 0 {
                return ARMU_ERR_BUSY;
            }
            let Some(words) = Block::<u64>::zeroed(index(count.div_ceil(64))) else { return ARMU_ERR_NOMEM };
            #[cfg(armuser_shared_memory)]
            let Some(owner) = Block::<u8>::zeroed(index(count)) else {
                return ARMU_ERR_NOMEM;
            };
            #[cfg(armuser_shared_memory)]
            let Some(pending) = Block::<u64>::zeroed(index(count.div_ceil(64)) * WORKERS) else {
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
        })
    }

    #[cfg(not(armuser_shared_memory))]
    pub(crate) fn bound_ptr(&self, count: u32) -> *const u32 {
        // SAFETY: The range stays in its cell. Forming a field address does not read it.
        self.range.with(|r| unsafe {
            if count != 0 {
                &raw const (*r).count
            } else {
                &raw const (*r).first
            }
        })
    }

    #[cfg(not(armuser_shared_memory))]
    pub(crate) fn contains(&self, first: u32, count: u32) -> bool {
        self.read(|r| r.contains(first, count))
    }

    // Whether the instance has its range.
    pub(crate) fn ready(&self) -> bool {
        self.read(|r| r.count != 0)
    }

    #[cfg(armuser_shared_memory)]
    fn advance_freed(&self) {
        self.freed.store(self.freed.load(SeqCst).saturating_add(1), SeqCst);
    }

    // After a restore: the range and the map are those of the instance that wrote the snapshot, and go.
    pub(crate) fn forget(&self) {
        self.edit(|r| {
            *r = SlotRange::NONE;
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
        });
    }

    // n free slots of the range in a row, now in use by the worker numbered who (ignored without shared memory): the first. None when n is 0 or
    // no n are free in a row.
    pub(crate) fn take(&self, n: u32, who: u32) -> Option<u32> {
        self.edit(|r| {
            let got = Self::take_in(r, n, who);
            #[cfg(armuser_jit_trace)]
            super::trace::put(super::trace::TAKE, &[n, who, got.unwrap_or(0)]);
            got
        })
    }
    #[inline(always)]
    fn take_in(r: &mut SlotRange, n: u32, who: u32) -> Option<u32> {
        // n is 0 or more than the range.
        if n.wrapping_sub(1) >= r.count {
            return None;
        }
        #[cfg(armuser_shared_memory)]
        let mine = {
            if index(who) >= WORKERS {
                return None;
            }
            index(who) * index(r.count.div_ceil(64))
        };
        let mut run = 0u32;
        for k in 0..r.count {
            let used = r.words.get(index(k) / 64).is_some_and(|w| w >> (k % 64) & 1 != 0);
            // A slot pending for who is not empty in its table yet.
            #[cfg(armuser_shared_memory)]
            let used = used || r.pending.get(mine + index(k) / 64).is_some_and(|w| w >> (k % 64) & 1 != 0);
            run = if used { 0 } else { run + 1 };
            if run == n {
                let at = k + 1 - n;
                for j in at..=k {
                    if let Some(w) = r.words.get_mut(index(j) / 64) {
                        *w |= 1 << (j % 64);
                    }
                    #[cfg(armuser_shared_memory)]
                    if let Some(o) = r.owner.get_mut(index(j)) {
                        *o = u8::try_from(who).ok()?;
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
        self.edit(|r| {
            for s in first..first.saturating_add(n) {
                let Some(k) = s.checked_sub(r.first).filter(|&k| k < r.count) else { continue };
                if let Some(w) = r.words.get_mut(index(k) / 64) {
                    *w &= !(1 << (k % 64));
                }
            }
            #[cfg(armuser_jit_trace)]
            super::trace::put(super::trace::GIVE, &[first, n]);
        });
    }

    // With shared memory: the n slots from first go. Those of the worker that calls, if it has a number (a thread that runs no cpu takes none), are
    // emptied at once (empty: the host empties them in its table); those of another worker are marked pending for it. Either way they are free
    // again. Slots outside the range are no one's.
    #[cfg(armuser_shared_memory)]
    pub(crate) fn release(&self, slots: Reservation, host: &impl HostWorker, mut empty: impl FnMut(u32, u32)) {
        let Reservation { first, count: n } = slots;
        let here = self.worker(Claim::Existing, host);
        let mine = self.edit(|r| {
            let mine = self.release_in(r, slots, here);
            #[cfg(armuser_jit_trace)]
            super::trace::put(super::trace::RELEASE, &[first, n, mine]);
            mine
        });
        // The slots of one release are all one worker's: those of a page's code are one, those of a module's instance were taken together.
        if mine != 0 {
            empty(first, n);
            self.give(first, n);
        }
    }

    // The slots of release not the caller's, under the lock: pending for their owner, and free. The number of those of the caller.
    #[cfg(armuser_shared_memory)]
    #[inline(always)]
    fn release_in(&self, r: &mut SlotRange, slots: Reservation, here: Option<u32>) -> u32 {
        let Reservation { first, count: n } = slots;
        if !r.contains(first, n) {
            return 0;
        }
        let words = index(r.count.div_ceil(64));
        let mut mine = 0;
        for s in first..first.saturating_add(n) {
            let Some(k) = s.checked_sub(r.first).filter(|&k| k < r.count) else { continue };
            let o = u32::from(*r.owner.get(index(k)).unwrap_or(&0));
            if here == Some(o) {
                mine += 1;
                continue;
            }
            if let Some(p) = r.pending.get_mut(index(o) * words + index(k) / 64) {
                *p |= 1 << (k % 64);
                self.pending.fetch_or(1 << o, SeqCst);
            }
            if let Some(u) = r.words.get_mut(index(k) / 64) {
                *u &= !(1 << (k % 64));
            }
        }
        mine
    }

    // With shared memory: the worker numbered w empties the slots that other threads freed for it (empty: the host empties one in w's table),
    // which it may take again from then on.
    #[cfg(armuser_shared_memory)]
    pub(crate) fn drain(&self, w: u32, mut empty: impl FnMut(u32)) {
        let Some(bit) = 1u64.checked_shl(w) else { return };
        #[cfg(armuser_jit_trace)]
        let t = super::trace::Hold::new();
        if self.pending.load(SeqCst) & bit == 0 {
            #[cfg(armuser_jit_trace)]
            t.put(super::trace::DRAIN, &[w, 0]);
            return;
        }
        #[cfg(armuser_jit_trace)]
        drop(t);
        self.edit(|r| {
            self.pending.fetch_and(!bit, SeqCst);
            #[cfg(armuser_jit_trace)]
            let mut emptied = 0u32;
            #[cfg(armuser_jit_trace)]
            let mut empty = |s: u32| {
                emptied += 1;
                empty(s)
            };

            let words = index(r.count.div_ceil(64));
            for i in 0..words {
                let at = index(w) * words + i;
                let Some(p) = r.pending.get_mut(at) else { continue };
                let mut bits = core::mem::take(p);
                while bits != 0 {
                    let b = bits.trailing_zeros();
                    bits &= bits - 1;
                    empty(r.first + u32::try_from(i * 64).unwrap_or_default() + b);
                }
            }
            #[cfg(armuser_jit_trace)]
            super::trace::put(super::trace::DRAIN, &[w, emptied]);
        });
    }
}

#[cfg(armuser_shared_memory)]
mod worker;

#[cfg(all(test, loom))]
extern crate std;

#[cfg(all(test, loom))]
impl Slots {
    // The slots in use in the map.
    pub(super) fn used(&self) -> std::vec::Vec<u32> {
        self.read(|r| (0..r.count).filter(|&k| r.words.get(index(k) / 64).is_some_and(|w| w >> (k % 64) & 1 != 0)).map(|k| r.first + k).collect())
    }
    // Whether a slot is pending for some worker in the map.
    pub(super) fn any_pending(&self) -> bool {
        self.read(|r| r.pending.iter().any(|&w| w != 0))
    }
    pub(super) fn numbers_taken(&self) -> usize {
        self.numbers.iter().step_by(2).filter(|lo| lo.load(SeqCst) != 0).count()
    }

    pub(super) fn freed_counter(&self) -> &AtomicU32 {
        &self.freed
    }
}
