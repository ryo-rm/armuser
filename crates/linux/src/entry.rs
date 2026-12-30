#![forbid(unsafe_code)]
//! A system call retains its decoded operation and arguments until the calling thread returns.
use crate::table::Call;
use crate::*;
use armuser_linux_logic::args::{uint, Args};

#[derive(Clone, Copy)]
pub(crate) struct Decoded {
    pub original: u64,
    pub pc: u64,
    pub len: u64,
    pub thumb: bool,
    pub it: u8,
    pub post_it: u8,
    pub row: Option<&'static Call>,
    pub args: Args,
    pub arm: Option<crate::a32::calls::Eabi>,
}
impl Decoded {
    pub fn name(self) -> &'static str {
        if let Some(name) = self.arm.and_then(|abi| abi.name()) {
            return name;
        }
        self.row.map_or("a system call", |r| r.name)
    }
}
impl Proc {
    pub(crate) fn call_args<const ARM: bool>(&mut self) -> Args {
        if ARM {
            self.pending_call().args
        } else {
            core::array::from_fn(|i| self.core.x(i))
        }
    }
    pub(crate) fn dispatch_arm(&mut self, nr: u64, args: Args) -> i64 {
        if let Some(r) = self.th.call.and_then(|c| self.arm_special(c)) {
            return r;
        }
        self.dispatch::<true>(nr, args)
    }
    pub(crate) fn decode_entry(&self) -> Decoded {
        if let Some(state) = self.core.arm() {
            let mut call = crate::a32::calls::decode(state.r[7], &state.r);
            call.thumb = state.cpsr() & 32 != 0;
            call.post_it = (((state.cpsr() >> 25) & 3) | ((state.cpsr() >> 8) & 0xfc)).to_le_bytes()[0];
            call.len = if call.thumb { 2 } else { 4 };
            call.pc = u64::from(state.r[15]).wrapping_sub(call.len);
            return call;
        }
        let original = self.core.x(8);
        Decoded {
            original,
            pc: self.core.pc().wrapping_sub(4),
            len: 4,
            thumb: false,
            it: 0,
            post_it: 0,
            row: crate::table::numbered(original),
            args: core::array::from_fn(|i| self.core.x(i)),
            arm: None,
        }
    }
    fn position_svc(&self, call: Decoded, pc: u64, it: u8) {
        if call.arm.is_some() {
            self.core.update_arm(|s| {
                let it = u32::from(it);
                let cpsr = (s.cpsr() & !0x0600_fc20) | (u32::from(call.thumb) << 5) | ((it & 3) << 25) | ((it & 0xfc) << 8);
                let mut r = s.r;
                r[15] = uint(pc);
                // The core supplied both IT states at the SVC.
                let _ = s.restore(r, cpsr);
            });
            return;
        }
        self.core.set_pc(pc);
    }
    pub(crate) fn resume_svc(&self) {
        if let Some(call) = self.th.call {
            self.position_svc(call, call.pc.wrapping_add(call.len), call.post_it);
        }
    }
    pub(crate) fn pending_call(&mut self) -> Decoded {
        let call = self.th.call.unwrap_or_else(|| self.decode_entry());
        self.th.call = Some(call);
        call
    }
    pub(crate) fn complete_call(&mut self, result: i64) {
        let call = self.th.call.take();
        if let Some(call) = call.filter(|c| c.arm.is_some()) {
            let r = self.arm_finish(call, result);
            self.arm_result(r);
            return;
        }

        self.core.set_x(0, result.cast_unsigned());
    }
    pub(crate) fn rewind_svc(&self) {
        if let Some(c) = self.th.call {
            self.position_svc(c, c.pc, c.it);
        }
    }
}
impl Proc {
    pub(crate) fn finish_fork_registers(&mut self, stack: u64) {
        if let Some(parent) = self.core.arm() {
            self.core.restore_arm(crate::a32::thread::child(&parent, stack, None));
            return;
        }
        if stack != 0 {
            self.core.set_sp(stack);
        }
        self.core.set_x(0, 0);
    }
    pub(crate) fn stack_pointer(&self) -> u64 {
        if let Some(state) = self.core.arm() {
            return u64::from(state.r[13]);
        }
        self.core.x(31)
    }
    pub(crate) fn pointer_size(&self) -> u64 {
        crate::abi!(self, 4, 8)
    }
    pub(crate) fn user_word(&self, addr: u64) -> Option<u64> {
        crate::abi!(self, self.mem.read_u32(addr).map(u64::from), self.mem.read_u64(addr))
    }
    pub(crate) fn put_word(&mut self, addr: u64, v: u64) -> Option<()> {
        crate::abi!(self, self.put(addr, &uint(v).to_le_bytes()), self.put(addr, &v.to_le_bytes()))
    }
}

pub(crate) fn wait_name(t: &Thread) -> Option<&'static str> {
    if t.core.native() {
        crate::syscall::syscall_name(t.core.x(8))
    } else {
        t.call.map(|c| c.name())
    }
}
impl Core {
    pub(crate) fn native(&self) -> bool {
        !self.state_ptr().is_null()
    }
    pub(crate) fn fetch_site(&self, pc: u64, addr: u64) -> u64 {
        if self.native() {
            pc
        } else {
            addr
        }
    }
}

#[cfg(armuser_sched_trace)]
impl ArmuLinux {
    pub(crate) fn trace_call(&mut self, code: u32, ran: &Result<armuser_core::ffi::RawEvent, i32>) -> Option<Decoded> {
        let p = self.procs.get_mut(self.cur)?;
        if code != 1 || (p.mem.is_arm() && ran.as_ref().ok()?.code != 0) {
            return None;
        }
        Some(if p.core.native() { p.decode_entry() } else { p.pending_call() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Shared;

    #[test]
    fn thumb_retry_restores_both_instruction_positions() {
        let host = Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
        p.make_arm().unwrap();
        p.core.update_arm(|s| {
            let mut regs = s.r;
            regs[15] = 0x10002;
            regs[7] = 20;
            s.restore(regs, 0x30).unwrap();
        });
        let mut call = p.pending_call();
        assert_eq!((call.name(), call.pc, call.len, call.post_it), ("getpid", 0x10000, 2, 0));
        call.it = 8;
        p.th.call = Some(call);
        p.rewind_svc();
        let before = p.core.arm().unwrap();
        assert_eq!((before.r[15], before.cpsr()), (0x10000, 0x830));
        p.resume_svc();
        let after = p.core.arm().unwrap();
        assert_eq!((after.r[15], after.cpsr()), (0x10002, 0x30));
    }

    #[test]
    fn writing_a_pointer_overwrites_only_the_arm_word() {
        let host = Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
        p.make_arm().unwrap();
        assert!(p.mem.take(GUEST_LO, PAGE));
        p.mem.protect(GUEST_LO, GUEST_LO + PAGE, 3);
        p.put(GUEST_LO, &[0xa5; 8]).unwrap();
        p.put_word(GUEST_LO, 0xffff_ffff_8000_0007).unwrap();
        assert_eq!(p.user_word(GUEST_LO), Some(0x8000_0007));
        assert_eq!(p.mem.read_u64(GUEST_LO), Some(0xa5a5_a5a5_8000_0007));
    }
}
