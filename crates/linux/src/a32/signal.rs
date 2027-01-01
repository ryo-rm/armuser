//! Linux ARM sigframe. SA_SIGINFO prefixes the ucontext and return code with siginfo.
#![forbid(unsafe_code)]

use super::layout;
use crate::{proc::SigInfo, After, Proc};
use armuser_core::__private::a32::State;
use armuser_linux_logic::a32::wire::Field;
use armuser_linux_logic::args::uint;

const INFO: usize = 128;
const FRAME: usize = 752;
const REGS: usize = 32;
const MASK: usize = 104;
// The VFP record follows the 128-byte mask reservation in uc_regspace.
const VFP: usize = 232;
const MAGIC: u32 = 0x56465001;
const SIZE: u32 = 288;
type Context = [u8; FRAME];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Legacy,
    Realtime,
}

impl Kind {
    fn from_flags(flags: u64) -> Self {
        if flags & 4 != 0 {
            Self::Realtime
        } else {
            Self::Legacy
        }
    }

    fn offset(self) -> usize {
        match self {
            Self::Legacy => 0,
            Self::Realtime => INFO,
        }
    }

    fn len(self) -> u64 {
        match self {
            Self::Legacy => armuser_linux_logic::io::byte_count(FRAME),
            Self::Realtime => armuser_linux_logic::io::byte_count(FRAME + INFO),
        }
    }

    fn trampoline(self, handler: u32) -> u32 {
        match (self, handler & 1) {
            (Self::Legacy, 0) => 0xffff0500,
            (Self::Legacy, _) => 0xffff0509,
            (Self::Realtime, 0) => 0xffff050c,
            (Self::Realtime, _) => 0xffff0515,
        }
    }
}

pub(crate) fn size(flags: u64) -> u64 {
    Kind::from_flags(flags).len()
}

pub(crate) fn place(top: u64, flags: u64) -> u64 {
    top.wrapping_sub(size(flags)) & !7
}

struct Handler<'a> {
    sig: u32,
    info: &'a SigInfo,
    handler: u32,
    lr: Option<u32>,
    mask: u64,
}

impl Handler<'_> {
    fn siginfo(&self, si: &mut [u8; INFO], uid: u32) {
        use armuser_linux_logic::a32::layout::Signal;
        let payload = if let Some((at, _, _)) = self.info.fault {
            Signal::Fault(uint(at))
        } else if let Some(tail) = self.info.tail {
            Signal::Queued { status: self.info.status, tail }
        } else {
            Signal::Sender { pid: self.info.pid, uid, status: self.info.status }
        };
        *si = payload.info(self.sig, self.info.code);
    }

    fn save(&self, uc: &mut Context, state: &State) {
        Field::<28, 4>::write(uc, uint(self.mask).to_le_bytes());
        for (word, value) in uc.as_chunks_mut::<4>().0.iter_mut().skip(REGS / 4).zip(state.r) {
            *word = value.to_le_bytes();
        }
        Field::<96, 4>::write(uc, state.cpsr().to_le_bytes());
        if let Some((_, fault, _)) = self.info.fault {
            Field::<100, 4>::write(uc, uint(fault).to_le_bytes());
        }
        Field::<MASK, 8>::write(uc, self.mask.to_le_bytes());
        Field::<VFP, 4>::write(uc, MAGIC.to_le_bytes());
        Field::<{ VFP + 4 }, 4>::write(uc, SIZE.to_le_bytes());
        for (slot, d) in uc.as_chunks_mut::<8>().0.iter_mut().skip((VFP + 8) / 8).zip(state.d) {
            *slot = d.to_le_bytes();
        }
        Field::<{ VFP + 264 }, 4>::write(uc, state.fpscr().to_le_bytes());
        Field::<{ VFP + 272 }, 4>::write(uc, (1u32 << 30).to_le_bytes()); // FPEXC.EN
    }

    fn enter(&self, state: &mut State, sp: u32, kind: Kind) -> Option<()> {
        let mut r = state.r;
        r[0] = self.sig;
        r[13] = sp;
        if kind == Kind::Realtime {
            r[1] = sp;
            r[2] = sp.checked_add(u32::try_from(INFO).ok()?)?;
        }
        r[14] = self.lr.unwrap_or_else(|| kind.trampoline(self.handler));
        r[15] = self.handler & !1;
        let thumb = self.handler & 1;
        state.restore(r, (state.cpsr() & !0x0600_fc20) | (thumb << 5)).ok()
    }
}

fn copy_trampoline(uc: &mut Context, trampoline: u32) -> Option<()> {
    let start = usize::try_from(trampoline & 0xffe).ok()?;
    let code = super::HELPERS.get(start..)?;
    if trampoline & 1 == 0 {
        Field::<744, 8>::write(uc, *code.first_chunk()?);
    } else {
        Field::<744, 4>::write(uc, *code.first_chunk()?);
    }
    Some(())
}

impl Proc {
    pub(crate) fn arm_stack(&self, addr: u64) -> Option<[u8; 24]> {
        self.mem.read_array(addr).map(layout::widen_stack)
    }

    #[expect(clippy::too_many_arguments, reason = "the process signal path passes the handler fields separately")]
    pub(crate) fn arm_frame(&mut self, addr: u64, sig: u32, info: &SigInfo, handler: u32, lr: Option<u32>, mask: u64) -> Option<()> {
        self.deliver_arm(addr, Handler { sig, info, handler, lr, mask })
    }

    fn deliver_arm(&mut self, addr: u64, action: Handler<'_>) -> Option<()> {
        let mut state = self.core.arm()?;
        let kind = Kind::from_flags(self.sigaction(action.sig.into())[1]);
        let mut bytes = [0; INFO + FRAME];
        let (si, rest) = bytes.split_at_mut(kind.offset());
        let uc = rest.first_chunk_mut::<FRAME>()?;
        match kind {
            Kind::Realtime => {
                action.siginfo(si.try_into().ok()?, self.uid);
                Field::<8, 12>::write(uc, layout::stack(&self.altstack()));
            }
            Kind::Legacy => Field::<0, 4>::write(uc, 0x5ac3_c35au32.to_le_bytes()),
        }
        action.save(uc, &state);
        action.enter(&mut state, u32::try_from(addr).ok()?, kind)?;
        if action.lr.is_none() {
            copy_trampoline(uc, state.r[14])?;
        }
        // The interrupted registers stay live if copying the frame fails.
        self.put(addr, bytes.get(..usize::try_from(kind.len()).ok()?)?)?;
        self.core.restore_arm(state);
        Some(())
    }

    fn return_kind(&self) -> Kind {
        if self.arm_number() == Some(119) {
            Kind::Legacy
        } else {
            Kind::Realtime
        }
    }

    pub(crate) fn name_arm_sigreturn(&self) {
        self.mem.name(self.stack_pointer(), self.return_kind().len());
    }

    fn restore_signal(&mut self) -> Option<u64> {
        let mut state = self.core.arm()?;
        let sp = u64::from(state.r[13]);
        if sp & 7 != 0 {
            return None;
        }
        let kind = self.return_kind();
        let bytes = self.mem.read_vec(sp, kind.len())?;
        let uc: &Context = bytes.get(kind.offset()..)?.try_into().ok()?;
        restore_registers(uc, &mut state)?;
        self.core.restore_arm(state);
        if kind == Kind::Realtime {
            // The restored SP decides stack eligibility. A refusal still restores the signal mask.
            let old = layout::widen_stack(Field::<8, 12>::read(uc));
            let base = u64::from_le_bytes(Field::<0, 8>::read(&old));
            let flags = u32::from_le_bytes(Field::<8, 4>::read(&old));
            let len = u64::from_le_bytes(Field::<16, 8>::read(&old));
            let _ = self.set_altstack(base, flags, len);
        }
        Some(u64::from_le_bytes(Field::<MASK, 8>::read(uc)))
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

fn restore_registers(uc: &Context, state: &mut State) -> Option<()> {
    let magic = u32::from_le_bytes(Field::<VFP, 4>::read(uc));
    let size = u32::from_le_bytes(Field::<{ VFP + 4 }, 4>::read(uc));
    let end = u32::from_le_bytes(Field::<{ VFP + 288 }, 4>::read(uc));
    if magic != MAGIC || size != SIZE || end != 0 {
        return None;
    }
    let mut regs = [0; 16];
    for (value, word) in regs.iter_mut().zip(uc.as_chunks::<4>().0.iter().skip(REGS / 4)) {
        *value = u32::from_le_bytes(*word);
    }
    let mut d = [0; 32];
    for (value, word) in d.iter_mut().zip(uc.as_chunks::<8>().0.iter().skip((VFP + 8) / 8)) {
        *value = u64::from_le_bytes(*word);
    }
    state.restore(regs, u32::from_le_bytes(Field::<96, 4>::read(uc))).ok()?;
    state.restore_vfp(d, u32::from_le_bytes(Field::<{ VFP + 264 }, 4>::read(uc))).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{host::Shared, ARMU_LINUX_MEMORY_BYTES_MIN, GUEST_LO, PAGE};

    const TOP: u64 = GUEST_LO + PAGE;
    const RT: u64 = 128;

    fn process(test: impl FnOnce(&mut Proc)) {
        let host = Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
        p.make_arm().unwrap();
        assert!(p.mem.take(GUEST_LO, PAGE));
        p.mem.protect(GUEST_LO, TOP, 3);
        test(&mut p);
    }

    fn interrupt(p: &mut Proc) -> u64 {
        let info = SigInfo { code: 1, pid: 0, status: 0, tail: None, fault: Some((0x1234, 0x1234, 0)) };
        let flags = 4 | 0x40000000 | 0x80000000u64;
        p.core.update_arm(|s| {
            let mut regs = s.r;
            regs[13] = u32::try_from(TOP).unwrap();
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
        assert_eq!(p.mem.read_u32(frame.checked_add(12).unwrap()), Some(0x1234));
        assert_eq!(p.core.arm().unwrap().cpsr(), 0x40000010);
        p.core.update_arm(|s| s.restore_vfp([0; 32], 0).unwrap());
        frame.checked_add(RT).unwrap()
    }

    #[test]
    fn interrupted_it_and_vfp_and_invalid_returns() {
        process(|p| {
            for corrupt in [None, Some((96, 0x13)), Some((VFP, 0)), Some((VFP + 4, u32::MAX)), Some((VFP + 264, u32::MAX)), Some((VFP + 288, 1))] {
                let uc = interrupt(p);
                if let Some((at, value)) = corrupt {
                    p.put(uc.checked_add(u64::try_from(at).unwrap()).unwrap(), &value.to_le_bytes()).unwrap();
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
            for sp in [0, GUEST_LO + 1, TOP - 8, u64::from(u32::MAX)] {
                p.core.update_arm(|s| s.r[13] = uint(sp));
                p.after = After::Return;
                p.rt_sigreturn();
                assert!(matches!(p.after, After::Exit(11)));
            }
        });
    }

    #[test]
    fn autodisarm_return_restores_stack_registers_and_mask() {
        process(|p| {
            let uc = interrupt(p);
            p.put(uc.checked_add(8).unwrap(), &0x10000u32.to_le_bytes()).unwrap();
            p.put(uc.checked_add(12).unwrap(), &0x8000_0000u32.to_le_bytes()).unwrap();
            p.put(uc.checked_add(16).unwrap(), &8192u32.to_le_bytes()).unwrap();
            p.th.sigmask = 0;
            p.rt_sigreturn();
            assert!(p.stopped.is_none());
            assert_eq!(p.altstack()[8..12], 0x8000_0000u32.to_le_bytes());
            assert!(matches!(p.after, After::Resume));
            assert_eq!(p.th.sigmask, 1 << 59);
            assert_eq!(p.stack_pointer(), TOP);
            assert_eq!(p.core.arm().unwrap().d, [0xabcdef; 32]);
        });
    }

    #[test]
    fn failed_copy_keeps_interrupted_registers() {
        process(|p| {
            let before = p.core.arm().unwrap();
            let info = SigInfo { code: 0, pid: 100, status: 0, tail: None, fault: None };
            assert!(p.arm_frame(0, 8, &info, 0x10001, None, 0).is_none());
            let after = p.core.arm().unwrap();
            assert_eq!(before.r, after.r);
            assert_eq!(before.cpsr(), after.cpsr());
        });
    }
}
