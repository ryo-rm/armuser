#![forbid(unsafe_code)]
//! Register state inherited by a new thread and the ARM signal-frame boundary.
use armuser_core::__private::a32::State;
use armuser_linux_logic::a32::wire::Field;
use armuser_linux_logic::args::{int, uint};
use core::ptr;

pub(crate) fn child(parent: &State, stack: u64, tls: Option<u64>) -> State {
    let mut state = parent.clone();
    state.r[0] = 0;
    if stack != 0 {
        state.r[13] = uint(stack);
    }
    if let Some(tls) = tls {
        state.tpidruro = uint(tls);
    }
    state
}
impl crate::guest::Core {
    pub(crate) fn inherit_arm(&self, parent: &Self, stack: u64, tls: Option<u64>) -> bool {
        let Some(s) = parent.arm() else { return false };
        self.restore_arm(child(&s, stack, tls));
        true
    }
}

pub(crate) fn head(first: u64, offset: u64, pending: u64) -> [u64; 3] {
    [first, i64::from(int(offset)).cast_unsigned(), pending]
}

// AAPCS32 uses a different register layout. Keep one view per parked
// thread until its next unheld turn, including across a job stop.
impl crate::thread::Thread {
    pub(crate) fn arm_hostcall_view(&mut self) -> *mut armuser_core::CpuState {
        if self.arm_hostcall.is_none() {
            let Some(s) = self.core.arm() else { return ptr::null_mut() };
            let mut view = Box::new(armuser_core::CpuState {
                x: [0; 32],
                pc: s.r[15].into(),
                pstate: s.cpsr(),
                tpidrro_el0: s.tpidruro.into(),
                tpidr_el0: 0,
                fpcr: 0,
                fpsr: s.fpscr(),
                v: [[0; 16]; 32],
                pad: [0; 3],
                reserved: [0; 26],
            });
            for (dst, src) in view.x.iter_mut().zip(s.r.iter().take(13)) {
                *dst = u64::from(*src);
            }
            view.x[14] = s.r[14].into();
            view.set_sp(s.r[13].into());
            for (q, pair) in view.v.iter_mut().zip(s.d.as_chunks::<2>().0) {
                Field::<0, 8>::write(q, pair[0].to_le_bytes());
                Field::<8, 8>::write(q, pair[1].to_le_bytes());
            }
            self.arm_hostcall = Some(view);
        }
        self.arm_hostcall.as_deref_mut().map_or(ptr::null_mut(), ptr::from_mut)
    }

    pub(crate) fn finish_arm_hostcall(&mut self) {
        let Some(view) = self.arm_hostcall.take() else { return };
        self.core.update_arm(|s| {
            for (dst, src) in s.r.iter_mut().take(13).zip(&view.x) {
                *dst = uint(*src);
            }
            s.r[13] = uint(view.sp());
            s.r[14] = uint(view.x[14]);
            for (pair, q) in s.d.as_chunks_mut::<2>().0.iter_mut().zip(&view.v) {
                pair[0] = u64::from_le_bytes(Field::<0, 8>::read(q));
                pair[1] = u64::from_le_bytes(Field::<8, 8>::read(q));
            }
        });
    }
}

#[cfg(kani)]
mod proofs {
    #[kani::proof]
    fn arm_robust_signed_lock_offset() {
        let (link, offset, pending): (u32, i32, u32) = kani::any();
        let [at, distance, last] = super::head(link.into(), u64::from(offset.cast_unsigned()), pending.into());
        let lock = (at & !1).wrapping_add(distance);
        assert_eq!(last, u64::from(pending));
        assert_eq!(lock.cast_signed(), i64::from(link & !1) + i64::from(offset));
        kani::cover!(offset < 0 && link & 1 != 0 && lock == 0x10000);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parked_arm_register_view_round_trip() {
        let host = crate::host::Shared::new(Default::default());
        let mut p = crate::Proc::bare(host.host(), crate::ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
        p.make_arm().unwrap();
        p.core.update_arm(|s| {
            s.r[13] = 0x2000;
            s.d[31] = 17;
        });
        let view = p.th.arm_hostcall_view();
        assert!(!view.is_null());
        let regs = p.th.arm_hostcall.as_mut().unwrap();
        assert_eq!(regs.sp(), 0x2000);
        assert_eq!(regs.v[15][8], 17);
        regs.x[0] = 0x1_0000_002a;
        regs.v[15][8] = 21;
        assert_eq!(view, p.th.arm_hostcall_view());
        p.th.finish_arm_hostcall();
        let s = p.core.arm().unwrap();
        assert_eq!((s.r[0], s.d[31]), (42, 21));
        assert!(p.th.arm_hostcall.is_none());
    }

    #[test]
    fn pending_calls_and_registers_follow_the_thread() {
        let host = crate::host::Shared::new(Default::default());
        let mut p = crate::Proc::bare(host.host(), crate::ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
        p.make_arm().unwrap();
        let mut parent = State::default();
        parent.r[7] = 180;
        parent.r[4] = 41;
        parent.r[5] = 7;
        parent.tpidruro = 12;
        let next = crate::thread::Thread::new(101, p.machine.new_cpu().unwrap());
        p.core.restore_arm(parent);
        assert!(next.core.inherit_arm(&p.core, 8192, Some(90)));
        p.rest.push_back(next);
        let expected = p.pending_call();
        p.core.update_arm(|s| s.r[7] = 4);
        assert!(p.rotate());
        assert!(p.th.call.is_none());
        assert_eq!(p.core.arm().unwrap().tpidruro, 90);
        assert_eq!(p.stack_pointer(), 8192);
        assert!(matches!(p.after, crate::After::Return));
        assert!(!p.rotate());
        assert_eq!(p.core.arm().unwrap().tpidruro, 12);
        let retry = p.pending_call();
        assert_eq!((retry.name(), retry.original, retry.args[3]), ("pread64", expected.original, 7 << 32 | 41));
        p.complete_call(17);
        assert_eq!(p.core.arm().unwrap().r[0], 17);
        assert!(p.th.call.is_none());
    }

    #[test]
    fn miri_arm_robust_exit_uses_a_three_word_arm_head_and_signed_offset() {
        let host = crate::host::Shared::new(Default::default());
        let mut p = crate::Proc::bare(host.host(), crate::ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
        p.make_arm().unwrap();
        const HEAD: u64 = crate::GUEST_LO;
        const ENTRY: u64 = HEAD + 20;

        assert!(p.mem.take(HEAD, crate::PAGE));
        p.mem.protect(HEAD, HEAD + crate::PAGE, 3);
        p.th.robust = HEAD;
        for (addr, value) in [
            (HEAD, uint(ENTRY)),
            (HEAD + 4, (-4i32).cast_unsigned()),
            (HEAD + 8, 0),
            (ENTRY - 4, u32::try_from(p.th.tid).unwrap() | 0x8000_0000),
            (ENTRY, uint(HEAD)),
        ] {
            p.put(addr, &value.to_le_bytes()).unwrap();
        }
        p.thread_leaves();
        assert_eq!(p.mem.read_u32(ENTRY - 4), Some(0xc000_0000));
    }

    #[test]
    fn robust_exit_handles_tagged_entries_up_to_a_broken_link_and_leaves_the_pending_one() {
        let host = crate::host::Shared::new(Default::default());
        let mut p = crate::Proc::bare(host.host(), crate::ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
        p.make_arm().unwrap();
        const HEAD: u64 = crate::GUEST_LO;
        assert!(p.mem.take(HEAD, crate::PAGE));
        p.mem.protect(HEAD, HEAD + crate::PAGE, 3);
        p.th.robust = HEAD;
        let owner = u32::try_from(p.th.tid).unwrap();
        let first = uint(HEAD + 12);
        let second = uint(HEAD + 20);
        let pending = uint(HEAD + 28);
        // Each lock follows its four-byte link. The pending lock is outside the list.
        let words = [first | 1, 4, pending, second, owner, 0xffff_fffc, owner.checked_add(1).unwrap(), 0, owner | 0x8000_0000];
        for (addr, word) in (HEAD..).step_by(4).zip(words) {
            p.put(addr, &word.to_le_bytes()).unwrap();
        }
        p.thread_leaves();
        assert_eq!(p.mem.read_u32(HEAD + 16), Some(0x4000_0000));
        assert_eq!(p.mem.read_u32(HEAD + 24), Some(owner.checked_add(1).unwrap()));
        assert_eq!(p.mem.read_u32(HEAD + 32), Some(owner | 0x8000_0000));
    }

    #[test]
    fn child_state_has_independent_registers_stack_and_tls() {
        let mut parent = State::default();
        parent.r[0] = 9;
        parent.tpidruro = 11;
        let mut registers = parent.r;
        registers[13] = 0x1000;
        parent.restore(registers, 0x60000030).unwrap();
        let child = child(&parent, 0x2000, Some(15));
        assert_eq!((child.r[0], child.r[13], child.tpidruro, child.cpsr()), (0, 0x2000, 15, 0x60000030));
        assert_eq!((parent.r[0], parent.r[13], parent.tpidruro), (9, 0x1000, 11));
    }
}
