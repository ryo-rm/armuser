#![forbid(unsafe_code)]

// The atomics, the cell and the lock of what the workers of a shared memory share outside an engine (slots.rs), the hold of an engine's cpus
// (engine.rs, Held), and the counters and serials of compiled code (jit/stats.rs): those of core and the spin lock of state.rs in a build; under cfg(loom), Loom's atomics and cell and the same spin lock over a
// Loom atomic, so that the tests (slots/loom_tests.rs) run the interleavings of the code that uses them and see each access of the cell. Nothing
// else of the crate goes through here.
use core::sync::atomic::Ordering::Relaxed;
#[cfg(armuser_shared_memory)]
use core::sync::atomic::Ordering::SeqCst;

#[cfg(all(armuser_shared_memory, not(loom)))]
pub use core::sync::atomic::AtomicU32;
#[cfg(not(loom))]
pub use core::sync::atomic::AtomicU64;
#[cfg(loom)]
pub use loom::cell::UnsafeCell;
#[cfg(loom)]
pub use loom::sync::atomic::{AtomicU32, AtomicU64};

// The spin lock of state.rs, over a core atomic, or over a Loom one under cfg(loom).
#[cfg(not(loom))]
pub use crate::state::Lock;
#[cfg(loom)]
pub type Lock = crate::state::Lock<AtomicU32>;
// The lock swaps 1 in with Acquire. Under Loom a swap that finds 1 writes it again, and Loom lets the next swap of a spinning thread read that
// write rather than the release of the holder, so that the spin never ends (Model exceeded maximum number of branches); a compare-exchange from 0
// returns what the swap returns and leaves the same value, and fails without a write.
#[cfg(loom)]
impl crate::state::LockWord for AtomicU32 {
    fn swap(&self, v: u32, o: core::sync::atomic::Ordering) -> u32 {
        AtomicU32::compare_exchange(self, 0, v, o, core::sync::atomic::Ordering::Acquire).unwrap_or_else(|now| now)
    }
    fn load(&self, o: core::sync::atomic::Ordering) -> u32 {
        AtomicU32::load(self, o)
    }
    fn store(&self, v: u32, o: core::sync::atomic::Ordering) {
        AtomicU32::store(self, v, o)
    }
    fn spin() {
        loom::hint::spin_loop();
    }
}
#[cfg(loom)]
pub fn lock() -> Lock {
    Lock::over(AtomicU32::new(0))
}

// core's cell, reached as Loom's is: by a pointer handed to a closure.
#[cfg(not(loom))]
pub struct UnsafeCell<T>(core::cell::UnsafeCell<T>);
#[cfg(not(loom))]
impl<T> UnsafeCell<T> {
    pub const fn new(v: T) -> UnsafeCell<T> {
        UnsafeCell(core::cell::UnsafeCell::new(v))
    }
    #[inline(always)]
    pub fn with<R>(&self, f: impl FnOnce(*const T) -> R) -> R {
        f(self.0.get())
    }
    #[inline(always)]
    pub fn with_mut<R>(&self, f: impl FnOnce(*mut T) -> R) -> R {
        f(self.0.get())
    }
}

// The running flag of a cpu that hold has, where a run has 1: a run is refused while it is up, and the calls of cpu.h that hold the cpu wait.
#[cfg(armuser_shared_memory)]
pub const HELD: u32 = 2;

// With shared memory: the cpus of an engine held by their running flags, as a run holds its cpu (engine.rs, Held and Running): each flag goes
// from 0 to HELD by a compare-exchange; when one is up already, the flags this call raised go down again, and none is held (false). each calls f on
// every flag until f returns false, and returns whether it reached the end; it visits the same flags in the same order each time (engine.rs:
// the list of cpus does not change under mu), so the first n are those this call raised.
#[cfg(armuser_shared_memory)]
pub fn hold(each: impl Fn(&mut dyn FnMut(&AtomicU32) -> bool) -> bool) -> bool {
    let mut n = 0usize;
    if each(&mut |r| {
        #[cfg(armuser_jit_trace)]
        let t = super::trace::Hold::new();
        let won = r.compare_exchange(0, HELD, SeqCst, Relaxed).is_ok();
        #[cfg(armuser_jit_trace)]
        t.put(super::trace::HOLD, &[0, super::trace::id(r), u32::from(won)]);
        n += usize::from(won);
        won
    }) {
        return true;
    }
    each(&mut |r| {
        if n == 0 {
            return false;
        }
        r.store(0, SeqCst);
        n -= 1;
        true
    });
    false
}
// With shared memory: the claim of a running flag by a call of cpu.h that holds the cpu for its length (engine.rs, Gate::enter_call): claim,
// the compare-exchange of the flag from 0, again while hold has the flag (flag, its load), until it succeeds (true) or a run has it (false). A hold lasts one call of jit.h, which
// calls nothing of the program that may call into the core, so it ends; a run can last for ever, and a call that waited for it could wait on its own
// thread (from the run's hook callback).
#[cfg(armuser_shared_memory)]
pub fn claim_after_hold(mut claim: impl FnMut() -> bool, flag: impl Fn() -> u32) -> bool {
    loop {
        if claim() {
            return true;
        }
        match flag() {
            0 => {}
            HELD => {
                #[cfg(loom)]
                loom::thread::yield_now();
                #[cfg(not(loom))]
                core::hint::spin_loop();
            }
            _ => return false,
        }
    }
}
// The flags that hold raised go down.
#[cfg(armuser_shared_memory)]
pub fn unhold(each: impl Fn(&mut dyn FnMut(&AtomicU32) -> bool) -> bool) {
    each(&mut |r| {
        r.store(0, SeqCst);
        true
    });
}

// With shared memory: the next number of a counter that only grows (jit/stats.rs, the serial of an engine), not 0; one atomic add, so that
// engines made at once on two workers get two numbers.
#[cfg(armuser_shared_memory)]
pub fn next_serial(c: &AtomicU64) -> u64 {
    c.fetch_add(1, Relaxed).wrapping_add(1)
}

// A counter grows by n, or shrinks by n down to 0. Without shared memory the engine's cpus count one at a time, a load and a store; with it,
// cpus on other workers count at once, and each count is one atomic operation, so that none is lost.
#[cfg(not(armuser_shared_memory))]
#[inline(always)]
pub fn count_add(c: &AtomicU64, n: u64) {
    c.store(c.load(Relaxed).wrapping_add(n), Relaxed);
}
#[cfg(not(armuser_shared_memory))]
#[inline(always)]
pub fn count_sub(c: &AtomicU64, n: u64) {
    c.store(c.load(Relaxed).saturating_sub(n), Relaxed);
}
#[cfg(armuser_shared_memory)]
pub fn count_add(c: &AtomicU64, n: u64) {
    c.fetch_add(n, Relaxed);
}
// With shared memory: c grows by n unless c - less + n would pass max (0: none), and says whether it grew: the reservation of the emitted bytes
// of a page against max_code_bytes (jit/stats.rs, reserve). The test and the add are one compare-exchange, so that pages that workers compile at
// once do not pass the limit together.
#[cfg(all(armuser_shared_memory, any(feature = "jit", loom)))]
pub fn count_add_within(c: &AtomicU64, n: u64, less: u64, max: u64) -> bool {
    let mut v = c.load(Relaxed);
    loop {
        if max != 0 && v.saturating_sub(less).saturating_add(n) > max {
            return false;
        }
        match c.compare_exchange_weak(v, v.wrapping_add(n), Relaxed, Relaxed) {
            Ok(_) => return true,
            Err(now) => v = now,
        }
    }
}
#[cfg(armuser_shared_memory)]
pub fn count_sub(c: &AtomicU64, n: u64) {
    // try_update, which Loom's atomics do not have.
    let mut v = c.load(Relaxed);
    while let Err(now) = c.compare_exchange_weak(v, v.saturating_sub(n), Relaxed, Relaxed) {
        v = now;
    }
}
