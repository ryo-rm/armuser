//! ARM address bounds and the aligned atomic operations of the kuser helpers.
use super::*;

impl GuestMem {
    #[allow(unsafe_code)]
    pub(crate) fn kuser_cas(&mut self, addr: u64, size: u64, old: u64, new: u64) -> Option<u64> {
        self.permit(addr, size, 3)?;
        if !matches!(size, 4 | 8) || !addr.is_multiple_of(size) {
            return None;
        }
        // The address-space check has already acquired the page. Use the backing
        // word itself for both direct and lent pages.
        let ptr = if let Some(shared) = self.share_frame(addr) {
            if self.holds_unwritable(addr, size) {
                return None;
            }
            let at = shared.ok()?.wrapping_add((addr % PAGE) as usize);
            self.mark_at(addr);
            at
        } else if self.framed() {
            // An aligned word fits in one frame. fr_need also clears the clean bit.
            self.fr_need(addr / PAGE)?.wrapping_add((addr % PAGE) as usize)
        } else {
            match self.direct(addr, size)? {
                Some(off) => self.materialize(off)?,
                None => self.far_run(addr, size)?,
            }
        };
        // The checked span stays live for the duration of the atomic access.
        unsafe { Self::cas_word(ptr, size, old, new) }
    }

    // Safety: ptr names a writable span of size 4 or 8, as checked above.
    #[allow(unsafe_code)]
    unsafe fn cas_word(ptr: *mut u8, size: u64, old: u64, new: u64) -> Option<u64> {
        use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::SeqCst};
        if !(ptr as usize).is_multiple_of(size as usize) {
            return None;
        }
        // The checked span contains the aligned word and the mapping stays live through the CAS.
        Some(unsafe {
            if size == 4 {
                let value = AtomicU32::from_ptr(ptr.cast()).compare_exchange((old as u32).to_le(), (new as u32).to_le(), SeqCst, SeqCst);
                u64::from(u32::from_le(value.unwrap_or_else(|v| v)))
            } else {
                let value = AtomicU64::from_ptr(ptr.cast()).compare_exchange(old.to_le(), new.to_le(), SeqCst, SeqCst);
                u64::from_le(value.unwrap_or_else(|v| v))
            }
        })
    }
}
use armuser_core::__private::a32::State;
use std::sync::atomic::Ordering::Relaxed;

impl Book {
    pub(super) fn lazy_hi(&self) -> u64 {
        if self.rights.is_empty() {
            LAZY_HI
        } else {
            crate::a32::USER_TOP
        }
    }
}
impl GuestMem {
    pub(crate) fn is_arm(&self) -> bool {
        self.book.as_ref().is_some_and(|b| !b.rights.is_empty())
    }
    pub(crate) fn arm_pages(&mut self) -> Result<(), i32> {
        let b = self.book.as_mut().ok_or(crate::ARMU_ERR_NOMEM)?;
        b.rights.try_reserve_exact(1 << 20).map_err(|_| crate::ARMU_ERR_NOMEM)?;
        if self.frames.is_none() {
            self.frames = Backing::Arm;
        }
        b.rights.resize_with(1 << 20, Default::default);
        Ok(())
    }
    #[allow(unsafe_code)]
    pub(super) unsafe fn create_engine(&self, cc: &armuser_core::ffi::RawConfig, eng: &mut *mut RawEngine) -> i32 {
        if let Some(b) = self.book.as_ref().filter(|b| !b.rights.is_empty()) {
            // Never resized after creation. The process drops the machine before the book.
            *eng = armuser_core::__private::a32::Engine::linux_a32(&b.rights);
            if eng.is_null() {
                crate::ARMU_ERR_NOMEM
            } else {
                crate::ARMU_OK
            }
        } else {
            armuser_core::ffi::armu_engine_new(cc, eng)
        }
    }
    #[allow(unsafe_code)]
    pub(crate) fn protect(&self, lo: u64, hi: u64, prot: u8) {
        if let Some(pages) = self.book.as_ref().and_then(|b| b.rights.get((lo / PAGE) as usize..(hi / PAGE) as usize)) {
            let mut lost = false;
            for p in pages {
                lost |= p.swap(prot, Relaxed) & !prot & 4 != 0;
            }
            if lost {
                if let Some(b) = self.book.as_ref().filter(|b| !b.eng.is_null()) {
                    unsafe { armuser_core::ffi::armu_code_invalidate(b.eng, lo, hi.saturating_sub(lo)) };
                }
            }
        }
    }
    #[inline(always)]
    pub(super) fn use_frames(&self, addr: u64, n: u64, need: u8) -> Option<bool> {
        match self.frames {
            Backing::Direct => Some(false),
            Backing::Frames(_) if self.is_arm() => self.permit(addr, n, need).map(|()| true),
            Backing::Frames(_) => Some(true),
            Backing::Arm => self.permit(addr, n, need).map(|()| false),
        }
    }
    pub(crate) fn permit(&self, addr: u64, n: u64, need: u8) -> Option<()> {
        if n == 0 {
            return Some(());
        }
        let end = addr.checked_add(n).filter(|&v| v <= 1 << 32)?;
        self.book
            .as_ref()?
            .rights
            .get((addr / PAGE) as usize..end.div_ceil(PAGE) as usize)?
            .iter()
            .all(|p| p.load(Relaxed) & need == need)
            .then_some(())
    }
    pub(crate) fn helpers(&mut self, bytes: &[u8]) -> Option<()> {
        let at = crate::a32::USER_TOP;
        self.book.as_mut()?.insert(at, at + PAGE);
        self.write(at, bytes)?;
        self.protect(at, at + PAGE, 5);
        Some(())
    }
}

#[allow(unsafe_code)]
impl Core {
    pub(crate) fn arm(&self) -> Option<State> {
        // The stepping thread owns the CPU between runs.
        unsafe { armuser_core::__private::a32::Engine::arm_regs(self.cpu) }
    }
    pub(crate) fn restore_arm(&self, state: State) {
        // All inputs are validated images or updates to a stopped CPU.
        let result = unsafe { armuser_core::__private::a32::Engine::restore_arm(self.cpu, state) };
        debug_assert!(result.is_ok());
    }
    pub(crate) fn update_arm(&self, update: impl FnOnce(&mut State)) {
        if let Some(mut state) = self.arm() {
            update(&mut state);
            self.restore_arm(state);
        }
    }
}
impl GuestMem {
    pub(crate) fn copy_rights(&self, src: &Self) {
        if let (Some(a), Some(b)) = (&self.book, &src.book) {
            for (out, input) in a.rights.iter().zip(&b.rights) {
                out.store(input.load(Relaxed), Relaxed);
            }
        }
    }
}

impl GuestMem {
    pub(super) fn lazy_hi(&self) -> u64 {
        self.book.as_ref().map_or(LAZY_HI, |b| b.lazy_hi())
    }
    pub(super) fn arm_lazy_lo(&self) -> u64 {
        if self.is_arm() {
            self.lo + self.size
        } else {
            (self.lo.saturating_add(self.size).saturating_add((1 << 30) - 1) & !((1 << 30) - 1)).max(1 << 40)
        }
    }
    // Probe the destination without requiring read access to a write-only
    // mapping. The host copy must fetch every reachable page before writing.
    pub(crate) fn probe_write(&self, addr: u64) -> Option<()> {
        self.permit(addr, 1, 2)?;
        self.fr_check(addr, 1)?;
        self.fr_peek(addr / PAGE).ok().map(|_| ())
    }

    pub(crate) fn user_write(&mut self, addr: u64, data: &[u8]) -> Option<()> {
        if self.is_arm() {
            self.permit(addr, data.len() as u64, 2)?;
        }
        self.write(addr, data)
    }
}

// Both architectures share the frame backing.
#[derive(Default)]
pub(super) enum Backing {
    #[default]
    Direct,
    Frames(Box<Frames>),
    Arm,
}
impl Backing {
    pub(super) fn is_some(&self) -> bool {
        matches!(self, Self::Frames(_))
    }
    pub(super) fn is_none(&self) -> bool {
        !self.is_some()
    }
    pub(super) fn as_ref(&self) -> Option<&Frames> {
        if let Self::Frames(f) = self {
            Some(f)
        } else {
            None
        }
    }
    pub(super) fn as_mut(&mut self) -> Option<&mut Frames> {
        if let Self::Frames(f) = self {
            Some(f)
        } else {
            None
        }
    }
}

#[cfg(kani)]
#[allow(unsafe_code)]
mod proofs {
    use super::*;

    #[kani::proof]
    fn arm_kuser_compares_only_the_selected_word() {
        let (initial, old, new, wide): (u64, u64, u64, bool) = kani::any();
        let mut word = initial.to_le();
        let mask = if wide { u64::MAX } else { u64::from(u32::MAX) };
        let mismatch = initial & mask != old & mask;
        // One aligned host word backs either operation.
        let result = unsafe { GuestMem::cas_word((&raw mut word).cast(), if wide { 8 } else { 4 }, old, new) };
        assert_eq!(result, Some(initial & mask));
        assert_eq!(u64::from_le(word), if mismatch { initial } else { (initial & !mask) | (new & mask) });
        kani::cover!(wide && !mismatch);
        kani::cover!(!wide && !mismatch && initial != old);
    }
}

impl Machine {
    pub(crate) fn fresh(mem: &mut GuestMem, chunk: u32, region: u64) -> Result<Self, i32> {
        Self::new(mem, chunk, region, None)
    }
}
