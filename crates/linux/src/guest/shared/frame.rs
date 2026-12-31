use super::*;
use core::{alloc::Layout, ptr::NonNull};

#[repr(align(16))]
struct Aligned {
    _page: [u8; PAGE_BYTES],
}

const LAYOUT: Layout = Layout::new::<Aligned>();
// One page of an object: zeroed when made, aligned for the atomics of the core (mem.h), freed when dropped.
pub(crate) struct Frame {
    at: NonNull<u8>,
    #[cfg(armuser_sched_trace)]
    pub(crate) id: u32,
}

impl Frame {
    // None when the allocator refuses.
    #[allow(unsafe_code)]
    pub(crate) fn new() -> Option<Frame> {
        // SAFETY: the layout has a size.
        let at = NonNull::new(unsafe { alloc::alloc::alloc_zeroed(LAYOUT) })?;
        Some(Frame {
            at,
            #[cfg(armuser_sched_trace)]
            id: crate::share_log::number(),
        })
    }
    pub(crate) fn ptr(&self) -> *mut u8 {
        self.at.as_ptr()
    }
}

impl Drop for Frame {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: at came from alloc_zeroed with this layout, and no page map names it: a record of its object goes only after its pages left.
        unsafe { alloc::alloc::dealloc(self.at.as_ptr(), LAYOUT) };
    }
}

impl Object {
    #[allow(unsafe_code)]
    pub(crate) fn zero_from(&self, from: u64) {
        let at = within_page(from);
        if at != 0 {
            if let Some(p) = self.resident(from / PAGE) {
                // SAFETY: a frame is a page, and at lies in it.
                unsafe { core::ptr::write_bytes(p.add(at), 0, PAGE_BYTES.saturating_sub(at)) };
            }
        }
    }
    // Zeroes the bytes of [from, to) that pages of the object hold.
    #[allow(unsafe_code)]
    pub(crate) fn zero(&self, from: u64, to: u64) {
        for index in self.residents(from / PAGE, to.div_ceil(PAGE)) {
            let Some(p) = self.resident(index) else { continue };
            let base = index.saturating_mul(PAGE);
            let (lo, hi) = (page_offset(from.saturating_sub(base)), page_offset(to.saturating_sub(base)));
            // SAFETY: a frame is a page, and [lo, hi) lies in it.
            unsafe { core::ptr::write_bytes(p.add(lo), 0, hi.saturating_sub(lo)) };
        }
    }
    // A page that was never made reads as zeros.
    #[allow(unsafe_code)]
    pub(crate) fn copy_out(&self, pos: u64, out: &mut [u8]) {
        let mut done = 0usize;
        while done < out.len() {
            let at = pos.saturating_add(byte_count(done));
            let off = within_page(at);
            let take = PAGE_BYTES.saturating_sub(off).min(out.len().saturating_sub(done));
            if let Some(dst) = out.get_mut(done..done.saturating_add(take)) {
                match self.resident(at / PAGE) {
                    // SAFETY: the part ends inside the page, and a frame is a page.
                    Some(p) => unsafe { core::ptr::copy(p.add(off), dst.as_mut_ptr(), dst.len()) },
                    None => dst.fill(0),
                }
            }
            done = done.saturating_add(take);
        }
    }
    // Returns how many bytes were written: fewer when the budget ran out. The size of the object stays.
    #[allow(unsafe_code)]
    pub(crate) fn copy_in(&self, pos: u64, bytes: &[u8]) -> usize {
        let mut done = 0usize;
        while done < bytes.len() {
            let at = pos.saturating_add(byte_count(done));
            let off = within_page(at);
            let take = PAGE_BYTES.saturating_sub(off).min(bytes.len().saturating_sub(done));
            let Some(p) = self.resident(at / PAGE).map_or_else(|| self.make(at / PAGE).ok(), Some) else { break };
            if let Some(src) = bytes.get(done..done.saturating_add(take)) {
                // SAFETY: the part ends inside the page, and a frame is a page.
                unsafe { core::ptr::copy(src.as_ptr(), p.add(off), src.len()) };
            }
            done = done.saturating_add(take);
        }
        done
    }
}

fn page_offset(offset: u64) -> usize {
    usize::try_from(offset.min(PAGE)).unwrap_or(PAGE_BYTES)
}
