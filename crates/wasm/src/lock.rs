// The lock of the plain module's allocator when the module runs over a shared memory (plain.rs, "Threads"). It spins and never waits on the
// memory: the thread that takes it may be one that cannot block (the main thread of a browser), and what it guards is a few list operations.
use core::sync::atomic::{AtomicBool, Ordering};

pub struct Lock(AtomicBool);

// The lock is held until this is dropped.
pub struct Held<'a>(&'a Lock);

impl Lock {
    pub const fn new() -> Lock {
        Lock(AtomicBool::new(false))
    }

    // Takes the lock, spinning while another thread holds it. Not reentrant: a thread that holds it and asks again spins forever.
    pub fn hold(&self) -> Held<'_> {
        while self.0.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            while self.0.load(Ordering::Relaxed) {
                core::hint::spin_loop();
            }
        }
        Held(self)
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.0 .0.store(false, Ordering::Release);
    }
}
