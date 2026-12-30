#![forbid(unsafe_code)]

use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

static CALLS: AtomicU32 = AtomicU32::new(0);
static RETIRED: AtomicU32 = AtomicU32::new(0);
static FIRST: AtomicU32 = AtomicU32::new(0);

pub(super) fn helper(before: u64, after: u64) {
    CALLS.fetch_add(1, Relaxed);
    RETIRED.fetch_add(crate::bits::low32(after.wrapping_sub(before)), Relaxed);
    if before == 0 {
        FIRST.store(1, Relaxed);
    }
}

pub fn take() -> (u32, u32, bool) {
    (CALLS.swap(0, Relaxed), RETIRED.swap(0, Relaxed), FIRST.swap(0, Relaxed) != 0)
}
