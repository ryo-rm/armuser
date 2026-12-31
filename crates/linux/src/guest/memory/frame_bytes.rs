// Access stays behind raw pointers because a guest page may be mapped by several engines.
use super::*;
use core::marker::PhantomData;
use core::ptr::NonNull;

/// A live frame held by the borrowed memory. No Rust reference is formed to guest bytes.
pub(super) struct FrameBytes<M> {
    base: NonNull<u8>,
    memory: PhantomData<M>,
}

impl GuestMem {
    pub(super) fn input_frame(&self, page: u64) -> Option<Option<FrameBytes<&Self>>> {
        Some(NonNull::new(self.fr_peek(page).ok()?).map(|base| FrameBytes { base, memory: PhantomData }))
    }

    pub(super) fn output_frame(&mut self, page: u64) -> Option<FrameBytes<&mut Self>> {
        Some(FrameBytes { base: NonNull::new(self.fr_need(page)?)?, memory: PhantomData })
    }
}

impl<M> FrameBytes<M> {
    fn part(&self, offset: usize, len: usize) -> Option<*mut u8> {
        (offset.checked_add(len)? <= PAGE_BYTES).then(|| self.base.as_ptr().wrapping_add(offset))
    }

    #[allow(unsafe_code)]
    pub(super) fn read(&self, offset: usize, out: &mut [u8]) -> Option<()> {
        let src = self.part(offset, out.len())?;
        // SAFETY: part is in the live frame and out is a disjoint host buffer.
        unsafe { core::ptr::copy_nonoverlapping(src, out.as_mut_ptr(), out.len()) };
        Some(())
    }
}

impl FrameBytes<&mut GuestMem> {
    #[allow(unsafe_code)]
    pub(super) fn write(&mut self, offset: usize, data: &[u8]) -> Option<()> {
        let dst = self.part(offset, data.len())?;
        // SAFETY: part is in the live frame and data is a disjoint host buffer.
        unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len()) };
        Some(())
    }

    #[allow(unsafe_code)]
    pub(super) fn fill(&mut self, offset: usize, len: usize, byte: u8) -> Option<()> {
        let dst = self.part(offset, len)?;
        // SAFETY: part checks the complete write against the live frame.
        unsafe { core::ptr::write_bytes(dst, byte, len) };
        Some(())
    }
}
