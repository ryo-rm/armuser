// The lock of the plain module's allocator over a shared memory (src/lock.rs), on threads of this process.
#[path = "../src/lock.rs"]
mod lock;

use lock::Lock;
use std::cell::UnsafeCell;

// A count that is read and written in two steps, so that two threads inside it at once lose an increment.
struct Count(UnsafeCell<u64>);
unsafe impl Sync for Count {}

#[test]
fn threads_that_hold_the_lock_do_not_overlap() {
    const THREADS: u64 = 8;
    const ROUNDS: u64 = 100_000;
    let lock = Lock::new();
    let count = Count(UnsafeCell::new(0));
    std::thread::scope(|s| {
        for _ in 0..THREADS {
            let (lock, count) = (&lock, &count);
            s.spawn(move || {
                for _ in 0..ROUNDS {
                    let _held = lock.hold();
                    // SAFETY: the lock is held, so no other thread reads or writes the count.
                    unsafe {
                        let cell = count.0.get();
                        let v = std::ptr::read_volatile(cell);
                        std::hint::spin_loop();
                        std::ptr::write_volatile(cell, v + 1);
                    }
                }
            });
        }
    });
    assert_eq!(count.0.into_inner(), THREADS * ROUNDS);
}

#[test]
fn the_lock_is_free_again_once_the_holder_is_dropped() {
    let lock = Lock::new();
    drop(lock.hold());
    let other = std::thread::scope(|s| s.spawn(|| drop(lock.hold())).join());
    assert!(other.is_ok());
}
