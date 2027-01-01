#![forbid(unsafe_code)]
use super::*;

impl Proc {
    // The signal return paths ignore installation errors.
    pub(crate) fn set_altstack(&mut self, sp: u64, flags: u32, size: u64) -> Result<(), Errno> {
        if self.th.on_alt(crate::abi!(self, self.stack_pointer(), self.core.x(31))) {
            return Err(Errno::EPERM);
        }
        match flags & !SS_AUTODISARM {
            SS_DISABLE => self.th.alt = (0, 0),
            0 | SS_ONSTACK => {
                if size < crate::abi!(self, 2048, MINSIGSTKSZ) {
                    return Err(Errno::ENOMEM);
                }
                self.th.alt = (sp, size);
            }
            _ => return Err(Errno::EINVAL),
        }
        self.th.autodisarm = flags & SS_AUTODISARM != 0;
        Ok(())
    }

    // The stack_t of the current thread: ss_sp, ss_flags, ss_size.
    pub(crate) fn altstack(&self) -> [u8; 24] {
        let flags = if self.th.autodisarm {
            SS_AUTODISARM
        } else if self.th.alt.1 == 0 {
            SS_DISABLE
        } else if self.th.on_alt(crate::abi!(self, self.stack_pointer(), self.core.x(31))) {
            SS_ONSTACK
        } else {
            0
        };
        let mut k = [0u8; 24];
        for (dst, v) in k.as_chunks_mut::<8>().0.iter_mut().zip([self.th.alt.0, u64::from(flags), self.th.alt.1]) {
            dst.copy_from_slice(&v.to_le_bytes());
        }
        k
    }

    pub(crate) fn sigaltstack(&mut self, new: u64, old: u64) -> Answer {
        let next = if new == 0 {
            None
        } else {
            let b = crate::abi!(self, self.arm_stack(new), self.mem.read_array::<24>(new)).ok_or(Errno::EFAULT)?;
            let [sp, flags, size] = b.as_chunks::<8>().0 else { return Err(Errno::EFAULT.into()) };
            Some((u64::from_le_bytes(*sp), uint(u64::from_le_bytes(*flags)), u64::from_le_bytes(*size)))
        };
        let before = self.altstack();
        if let Some((sp, flags, size)) = next {
            self.set_altstack(sp, flags, size)?;
        }
        if old != 0 {
            crate::abi!(self, self.put(old, &crate::a32::layout::stack(&before)), self.put(old, &before)).ok_or(Errno::EFAULT)?;
        }
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_output_does_not_undo_installation() -> Result<(), i32> {
        let state = Shared::new(Default::default());
        let mut p = Proc::new(state.host(), 16 << 20, 0, 0, 32)?;
        let at = crate::GUEST_LO;
        assert!(p.mem.take(at, crate::PAGE));
        assert!(p.put(at, &at.to_le_bytes()).is_some());
        assert!(p.put(at + 16, &MINSIGSTKSZ.to_le_bytes()).is_some());
        assert!(matches!(p.sigaltstack(at, 1), Err(crate::answer::Halt::Errno(Errno::EFAULT))));
        assert_eq!(p.sigaltstack(0, at).ok(), Some(0));
        assert_eq!(p.mem.read_u64(at), Some(at));
        assert_eq!(p.mem.read_u64(at + 16), Some(MINSIGSTKSZ));
        assert!(p.put(at + 8, &SS_AUTODISARM.to_le_bytes()).is_some());
        assert_eq!(p.sigaltstack(at, at).ok(), Some(0));
        assert_eq!(p.mem.read_u32(at + 8), Some(0));
        assert_eq!(p.sigaltstack(0, at).ok(), Some(0));
        assert_eq!(p.mem.read_u32(at + 8), Some(SS_AUTODISARM));
        Ok(())
    }
}
