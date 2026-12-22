//! Linux ARM sigframe. SA_SIGINFO prefixes the ucontext and return code with siginfo.
use super::layout;
use crate::{proc::SigInfo, After, Proc};

const INFO: usize = 128;
const FRAME: usize = 752;
const REGS: usize = 32;
const MASK: usize = 104;
// uc_regspace starts after the 128-byte mask reservation. The VFP record
// contains a header, 32 D registers, FPSCR, padding and exception state.
const VFP: usize = 232;
const MAGIC: u32 = 0x56465001;
const SIZE: u32 = 288;

pub(crate) fn size(flags: u64) -> u64 {
    (if flags & 4 != 0 { FRAME + INFO } else { FRAME }) as u64
}

pub(crate) fn place(top: u64, flags: u64) -> u64 {
    top.wrapping_sub(size(flags)) & !7
}

fn put(buf: &mut [u8], at: usize, value: u32) {
    buf[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

impl Proc {
    pub(crate) fn arm_stack(&self, addr: u64) -> Option<[u8; 24]> {
        self.mem.read_array(addr).map(layout::widen_stack)
    }

    pub(crate) fn arm_frame(&mut self, addr: u64, sig: u32, info: &SigInfo, handler: u32, lr: Option<u32>, mask: u64) -> Option<()> {
        let mut state = self.core.arm()?;
        let rt = self.sigaction(sig.into())[1] & 4 != 0;
        let offset = if rt { INFO } else { 0 };
        let mut bytes = [0; INFO + FRAME];
        let (si, uc) = bytes[..offset + FRAME].split_at_mut(offset);
        if rt {
            put(si, 0, sig);
            put(si, 8, info.code as u32);
            if let Some((at, _, _)) = info.fault {
                put(si, 12, at as u32);
            } else if let Some(tail) = info.tail {
                si[12..24].copy_from_slice(&tail[..12]);
            } else {
                put(si, 12, info.pid);
                put(si, 16, self.uid);
                put(si, 20, info.status);
            }
            uc[8..20].copy_from_slice(&layout::stack(&self.altstack()));
        } else {
            put(uc, 0, 0x5ac3_c35a);
        }
        put(uc, 28, mask as u32);
        for (i, value) in state.r.iter().enumerate() {
            put(uc, REGS + 4 * i, *value);
        }
        put(uc, 96, state.cpsr());
        if let Some((_, fault, _)) = info.fault {
            put(uc, 100, fault as u32);
        }
        uc[MASK..MASK + 8].copy_from_slice(&mask.to_le_bytes());
        put(uc, VFP, MAGIC);
        put(uc, VFP + 4, SIZE);
        for (dst, d) in uc[VFP + 8..VFP + 264].as_chunks_mut::<8>().0.iter_mut().zip(state.d) {
            dst.copy_from_slice(&d.to_le_bytes());
        }
        put(uc, VFP + 264, state.fpscr());
        put(uc, VFP + 272, 1 << 30); // FPEXC.EN
        let thumb = handler & 1;
        let mut r = state.r;
        r[0] = sig;
        r[13] = u32::try_from(addr).ok()?;
        if rt {
            r[1] = r[13];
            r[2] = r[13].checked_add(INFO as u32)?;
        }
        let trampoline = 0xffff0500 + 12 * u32::from(rt) + 9 * thumb;
        if lr.is_none() {
            let start = (trampoline & 0xffe) as usize;
            let len = if thumb == 0 { 8 } else { 4 };
            uc[744..744 + len].copy_from_slice(&super::HELPERS[start..start + len]);
        }
        r[14] = lr.unwrap_or(trampoline);
        r[15] = handler & !1;
        state.restore(r, (state.cpsr() & !0x0600_fc20) | (thumb << 5)).ok()?;
        self.put(addr, &bytes[..offset + FRAME])?;
        self.core.restore_arm(state);
        Some(())
    }

    pub(crate) fn name_arm_sigreturn(&self) {
        let rt = self.th.call.is_none_or(|call| call.original != 119);
        self.mem.name(self.stack_pointer(), (FRAME + if rt { INFO } else { 0 }) as u64);
    }

    fn restore_signal(&mut self) -> Option<u64> {
        let mut state = self.core.arm()?;
        let sp = u64::from(state.r[13]);
        if sp & 7 != 0 {
            return None;
        }
        let rt = self.th.call.is_none_or(|call| call.original != 119);
        let offset = if rt { INFO } else { 0 };
        let bytes = self.mem.read_vec(sp, (offset + FRAME) as u64)?;
        let uc = bytes.get(offset..)?;
        let get = |at: usize| u32::from_le_bytes(uc[at..at + 4].try_into().unwrap_or_default());
        if get(VFP) != MAGIC || get(VFP + 4) != SIZE || get(VFP + SIZE as usize) != 0 {
            return None;
        }
        let regs = std::array::from_fn(|i| get(REGS + 4 * i));
        let d = std::array::from_fn(|i| u64::from(get(VFP + 8 + 8 * i)) | (u64::from(get(VFP + 12 + 8 * i)) << 32));
        state.restore(regs, get(96)).ok()?;
        state.restore_vfp(d, get(VFP + 264)).ok()?;
        self.core.restore_arm(state);
        if rt {
            let _ = self.set_altstack(get(8).into(), get(12), get(16).into());
        }
        Some(u64::from(get(MASK)) | (u64::from(get(MASK + 4)) << 32))
    }

    pub(crate) fn arm_sigreturn(&mut self, unblockable: u64) -> i64 {
        if let Some(mask) = self.restore_signal() {
            self.th.sigmask = mask & !unblockable;
            self.after = After::Resume;
        } else {
            self.after = After::Exit(11);
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{host::Shared, ARMU_LINUX_MEMORY_BYTES_MIN, GUEST_LO, PAGE};

    #[test]
    fn interrupted_it_and_vfp_and_invalid_returns() {
        let host = Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
        p.make_arm().unwrap();
        assert!(p.mem.take(GUEST_LO, PAGE));
        p.mem.protect(GUEST_LO, GUEST_LO + PAGE, 3);
        let top = GUEST_LO + PAGE;
        let info = SigInfo { code: 1, pid: 0, status: 0, tail: None, fault: Some((0x1234, 0x1234, 0)) };
        let flags = 4 | 0x40000000 | 0x80000000u64;
        for corrupt in [None, Some((96, 0x13)), Some((VFP, 0)), Some((VFP + 4, u32::MAX)), Some((VFP + 264, u32::MAX))] {
            p.core.update_arm(|s| {
                let mut regs = s.r;
                regs[13] = top as u32;
                regs[15] = 0x10002;
                s.restore(regs, 0x40000830).unwrap();
                s.restore_vfp([0xabcdef; 32], 0x40000000).unwrap();
            });
            p.th.sigmask = 1 << 59;
            p.sigactions[8][..8].copy_from_slice(&0x10000u64.to_le_bytes());
            p.sigactions[8][8..16].copy_from_slice(&flags.to_le_bytes());
            assert!(p.enter_handler(8, &info).unwrap());
            assert_eq!(p.sigaction(8)[0], 0);
            assert_eq!(p.th.sigmask, 1 << 59);
            let frame = p.stack_pointer();
            assert_eq!(p.mem.read_u32(frame + 12), Some(0x1234));
            assert_eq!(p.core.arm().unwrap().cpsr(), 0x40000010);
            p.core.update_arm(|s| s.restore_vfp([0; 32], 0).unwrap());
            if let Some((at, value)) = corrupt {
                p.put(frame + INFO as u64 + at as u64, &value.to_le_bytes()).unwrap();
            }
            p.rt_sigreturn();
            let state = p.core.arm().unwrap();
            if corrupt.is_some() {
                assert!(matches!(p.after, After::Exit(11)));
                assert_eq!(state.r[15], 0x10000);
                assert_eq!(state.d, [0; 32]);
            } else {
                assert!(matches!(p.after, After::Resume));
                assert_eq!(state.cpsr(), 0x40000830);
                assert_eq!(state.r[15], 0x10002);
                assert_eq!(state.d, [0xabcdef; 32]);
                assert_eq!(state.fpscr(), 0x40000000);
            }
        }
        for sp in [0, GUEST_LO + 1, top - 8, u64::from(u32::MAX)] {
            p.core.update_arm(|s| s.r[13] = sp as u32);
            p.after = After::Return;
            p.rt_sigreturn();
            assert!(matches!(p.after, After::Exit(11)));
        }
    }
}
