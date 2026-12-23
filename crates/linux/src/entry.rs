//! A system call retains its decoded operation and arguments until the calling thread returns.
use crate::table::Call;
use crate::*;

#[derive(Clone, Copy)]
pub(crate) struct Decoded {
    pub original: u64,
    pub pc: u64,
    pub len: u64,
    pub thumb: bool,
    pub it: u8,
    pub post_it: u8,
    pub row: Option<&'static Call>,
    pub args: [u64; 6],
    pub arm: Option<crate::a32::calls::Eabi>,
    pub error: Option<i64>,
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
    pub(crate) fn call_args<const ARM: bool>(&mut self) -> [u64; 6] {
        if ARM {
            self.pending_call().args
        } else {
            std::array::from_fn(|i| self.core.x(i))
        }
    }
    pub(crate) fn retry_call<const ARM: bool>(&self) {
        if ARM {
            self.rewind_svc()
        } else {
            self.core.set_pc(self.core.pc().wrapping_sub(4))
        }
    }
    pub(crate) fn dispatch_arm(&mut self, nr: u64, args: [u64; 6]) -> i64 {
        if let Some(r) = self.th.call.and_then(|c| self.arm_special(c)) {
            return r;
        }
        self.dispatch::<true>(nr, args)
    }
    pub(crate) fn decode_entry(&self) -> Decoded {
        if let Some(state) = self.core.arm() {
            let mut call = crate::a32::calls::decode(state.r[7], &state.r);
            call.thumb = state.cpsr() & 32 != 0;
            call.post_it = (((state.cpsr() >> 25) & 3) | ((state.cpsr() >> 8) & 0xfc)) as u8;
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
            row: crate::fetch::row_of(original),
            args: std::array::from_fn(|i| self.core.x(i)),
            arm: None,
            error: None,
        }
    }
    pub(crate) fn position_svc(&self, call: Decoded, after: bool) {
        let pc = if after { call.pc.wrapping_add(call.len) } else { call.pc };
        if call.arm.is_some() {
            self.core.update_arm(|s| {
                let it = u32::from(if after { call.post_it } else { call.it });
                let cpsr = (s.cpsr() & !0x0600_fc20) | (u32::from(call.thumb) << 5) | ((it & 3) << 25) | ((it & 0xfc) << 8);
                let mut r = s.r;
                r[15] = pc as u32;
                let result = s.restore(r, cpsr);
                debug_assert!(result.is_ok());
            });
            return;
        }
        self.core.set_pc(pc);
    }
    pub(crate) fn resume_svc(&self) {
        if let Some(call) = self.th.call {
            self.position_svc(call, true);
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

        self.core.set_x(0, result as u64);
    }
    pub(crate) fn rewind_svc(&self) {
        if let Some(c) = self.th.call {
            self.position_svc(c, false);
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
        self.put(addr, &v.to_le_bytes()[..self.pointer_size() as usize])
    }
}

impl Proc {
    pub(crate) fn time_values(&self, addr: u64) -> (Option<i64>, Option<i64>) {
        if self.mem.is_arm() {
            return self.arm_timespec(addr).map_or((None, None), |[a, b]| (Some(a), Some(b)));
        }
        (self.mem.read_u64(addr).map(|v| v as i64), addr.checked_add(8).and_then(|a| self.mem.read_u64(a)).map(|v| v as i64))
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
