use super::*;
use core::mem::MaybeUninit;

/// Only complete pages can reach the source. A fresh frame is uninitialized until success.
pub(crate) struct PageBatch<'a> {
    count: u32,
    bytes: &'a mut [MaybeUninit<u8>],
}
impl<'a> PageBatch<'a> {
    pub(crate) fn frame(frame: &'a mut [MaybeUninit<u8>; PAGE_BYTES]) -> Self {
        Self { count: 1, bytes: frame }
    }

    #[allow(unsafe_code)]
    fn initialized(bytes: &'a mut [u8], count: usize) -> Option<Self> {
        if !(1..=PAGE_BATCH).contains(&count) {
            return None;
        }
        let bytes = bytes.get_mut(..count.checked_mul(PAGE_BYTES)?)?;
        // SAFETY: the byte layouts coincide. A source writes only initialized bytes, also on failure.
        let bytes = unsafe { core::slice::from_raw_parts_mut(bytes.as_mut_ptr().cast(), bytes.len()) };
        Some(Self { count: u32::try_from(count).ok()?, bytes })
    }

    pub(crate) fn staging(buf: &'a mut [u64], count: usize) -> Option<Self> {
        Self::initialized(staging_bytes(buf), count)
    }
}

#[allow(unsafe_code)]
pub(crate) fn staging_bytes(buf: &mut [u64]) -> &mut [u8] {
    // SAFETY: u64 has no padding and accepts every bit pattern. The borrow covers the same allocation.
    unsafe { core::slice::from_raw_parts_mut(buf.as_mut_ptr().cast(), core::mem::size_of_val(buf)) }
}

impl State {
    #[allow(unsafe_code)]
    pub(crate) fn write_out(&self, block: u32, page: u32, src: &[u8; PAGE_BYTES]) -> bool {
        // SAFETY: the array lends exactly one complete page for the duration of the call.
        let r = unsafe { self.callback(Callback::SwapOut { block, page, count: 1, src }) };
        if r == ARMU_OK {
            add(&self.swapped_out, 1);
            true
        } else {
            add(&self.swap_failures, 1);
            false
        }
    }

    #[allow(unsafe_code)]
    fn call(&self, block: u32, page: u32, dst: PageBatch<'_>) -> i32 {
        add(&self.calls, 1);
        // SAFETY: PageBatch guarantees count complete pages. No state borrow spans the callback.
        unsafe { self.callback(Callback::Pages { block, page, count: dst.count, dst: dst.bytes }) }
    }
    pub(crate) fn bring(&self, block: u32, page: u32, dst: PageBatch<'_>) -> bool {
        let count = dst.count;
        let r = self.call(block, page, dst);
        if r == crate::fetch::ARMU_HOST_FETCH_FIRST {
            if let Some(who) = self.fetch.pages(block, page, count) {
                self.fail(&crate::fetch::not_named(who, block, page, count));
            }
            return false;
        }
        if r != ARMU_OK {
            self.fail(&format!("page source: block {}, page {}, count {} returned {}", block, page, count, r));
            return false;
        }
        add(&self.brought_in, u64::from(count));
        if self.fetch.keeps.get() {
            if let Ok(mut b) = self.brought_now.try_borrow_mut() {
                b.extend((page..page.saturating_add(count)).map(|p| (block, p)));
            }
        }
        true
    }
    // Asks the source for one page for a core file (dump.rs): its answer as it is, which neither stops the run nor gives the page a frame.

    pub(crate) fn peek(&self, block: u32, page: u32, dst: &mut [u8]) -> i32 {
        PageBatch::initialized(dst, 1).map_or(ARMU_ERR_ARG, |batch| self.call(block, page, batch))
    }

    // A failed comparison leaves the pages resident. Eviction never asks for a fetch.
    pub(crate) fn compare(&self, block: u32, page: u32, batch: PageBatch<'_>) -> bool {
        self.call(block, page, batch) == ARMU_OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn fetch_first(_: *mut c_void, _: u32, _: u32, _: u32, _: *mut c_void) -> i32 {
        crate::fetch::ARMU_HOST_FETCH_FIRST
    }

    #[test]
    fn a_split_fault_requests_both_pages_before_retry() {
        let shared = crate::host::Shared::new(Default::default());
        let h = shared.host();
        let st = &h.state().source;
        st.func.set(Some(fetch_first));
        let lo = crate::GUEST_LO;
        let mut mem = GuestMem::alloc_frames(lo, 2 * PAGE, h).unwrap();
        assert!(mem.take(lo, 2 * PAGE));
        assert!(mem.mark_stored(0) && mem.mark_stored(1));
        st.fetch.naming(1);
        assert!(matches!(mem.touch(lo + PAGE - 1, 2), crate::guest::Touch::Fetch));
        st.fetch.publish();
        assert_eq!(st.fetch.listed_count(), 2);
        assert_eq!(st.calls.get(), 2);
        assert_eq!(st.resident_pages(), 0);
        assert_eq!(st.failure(), None);
    }

    #[test]
    fn a_source_failure_preserves_the_first_stop() {
        let state = State::default();
        assert_eq!(usize::try_from(ARMU_PAGE_SOURCE_COUNT_MAX), Ok(PAGE_BATCH));
        let mut buffer = state.take_buffer();
        assert!(PageBatch::staging(&mut buffer, 0).is_none());
        assert!(PageBatch::staging(&mut buffer, PAGE_BATCH + 1).is_none());
        assert!(!state.bring(1, 2, PageBatch::staging(&mut buffer, 3).unwrap()));
        let first = state.failure().unwrap();
        assert_eq!(first.0, crate::ARMU_STOP_HOST);
        state.fail_memory("another failure");
        assert_eq!(state.failure(), Some(first));
        assert_eq!(state.calls.get(), 1);
        assert_eq!(state.brought_in.get(), 0);
    }
}
