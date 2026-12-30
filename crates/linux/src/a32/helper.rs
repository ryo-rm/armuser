//! Traps in the fixed kuser page. Each exchange finishes before the scheduler switches threads.
#![forbid(unsafe_code)]
use crate::event::{CallEnd, Entry, Faulted, Handled};
use crate::guest::Touch;
use crate::{ArmuLinux, Core, Proc};
use armuser_core::ffi::{RawEvent, ARMU_EV_FAULT, ARMU_FAULT_ALIGN, ARMU_FAULT_PROT, ARMU_FAULT_READ, ARMU_FAULT_WRITE};
use armuser_linux_logic::args::uint;
use core::sync::atomic::{fence, Ordering};

const fn helpers() -> [u8; 4096] {
    let mut page = [0; 4096];
    let words = [
        // ARM and Thumb sigreturn and rt_sigreturn (mov r7, #nr; svc #0).
        (0x500, 0xe3a07077u32),
        (0x504, 0xef000000),
        (0x508, 0xdf002777),
        (0x50c, 0xe3a070ad),
        (0x510, 0xef000000),
        (0x514, 0xdf0027ad),
        (0xf60, 0xef000001),
        (0xf64, 0xe2700000),
        (0xf68, 0xe12fff1e),
        (0xfa0, 0xef000001),
        (0xfa4, 0xe12fff1e),
        (0xfc0, 0xef000001),
        (0xfc4, 0xe2700000),
        (0xfc8, 0xe12fff1e),
        (0xfe0, 0xee1d0f70),
        (0xfe4, 0xe12fff1e),
        (0xffc, 5),
    ];
    let mut remaining = words.as_slice();
    while let Some((&(at, word), tail)) = remaining.split_first() {
        page.split_at_mut(at).1.split_at_mut(4).0.copy_from_slice(&word.to_le_bytes());
        remaining = tail;
    }
    page
}
pub(super) const HELPERS: [u8; 4096] = helpers();

#[derive(Clone, Copy)]
pub(super) enum Exchange {
    Word,
    Double,
}

pub(super) enum Failure {
    Backing,
    Fault(RawEvent),
}

enum Fault {
    Alignment,
    Permission,
    Beyond,
}

impl Exchange {
    fn size(self) -> u32 {
        match self {
            Self::Word => 4,
            Self::Double => 8,
        }
    }

    pub(super) fn pc(self) -> u32 {
        match self {
            Self::Word => 0xffff0fc0,
            Self::Double => 0xffff0f60,
        }
    }

    fn fault(self, addr: u64, access: u32, why: Fault) -> Failure {
        let mut e = RawEvent::default();
        e.kind = ARMU_EV_FAULT;
        e.code = match why {
            Fault::Alignment => ARMU_FAULT_ALIGN,
            Fault::Permission => access | ARMU_FAULT_PROT,
            Fault::Beyond => access,
        };
        e.addr = addr;
        e.size = self.size();
        e.insn = 0xef000001;
        e.reserved = [u64::from(self.pc()), 4, 0, access.into()];
        Failure::Fault(e)
    }

    // The wide helper takes pointers. Probe each input before touching its backing.
    fn operand(self, p: &mut Proc, word: u32) -> Result<u64, Failure> {
        let addr = u64::from(word);
        if matches!(self, Self::Word) {
            return Ok(addr);
        }
        let size = u64::from(self.size());
        if !addr.is_multiple_of(size) {
            return Err(self.fault(addr, ARMU_FAULT_READ, Fault::Alignment));
        }
        let denied = || self.fault(addr, ARMU_FAULT_READ, Fault::Permission);
        p.mem.permit(addr, size, 1).ok_or_else(denied)?;
        if matches!(p.mem.touch(addr, size), Touch::Short | Touch::Failed | Touch::Fetch) {
            return Err(Failure::Backing);
        }
        p.mem.read_u64(addr).ok_or_else(denied)
    }

    pub(super) fn apply(self, p: &mut Proc, [old, new, dest]: [u32; 3]) -> Result<u32, Failure> {
        let old = self.operand(p, old)?;
        let new = self.operand(p, new)?;
        let addr = u64::from(dest);
        let size = u64::from(self.size());
        if !addr.is_multiple_of(size) {
            return Err(self.fault(addr, ARMU_FAULT_WRITE, Fault::Alignment));
        }
        p.mem.permit(addr, size, 3).ok_or_else(|| self.fault(addr, ARMU_FAULT_WRITE, Fault::Permission))?;
        match p.mem.touch(addr, size) {
            Touch::Short | Touch::Failed | Touch::Fetch => return Err(Failure::Backing),
            // Past the end of a shared object the fault handler must deliver SIGBUS.
            Touch::Beyond(_) => return Err(self.fault(addr, ARMU_FAULT_WRITE, Fault::Beyond)),
            Touch::Mapped | Touch::Outside => {}
        }
        let value = p.mem.kuser_cas(crate::guest::GuestAddr::new(addr), size, [old, new]).ok_or(Failure::Backing)?;
        if value == old {
            p.core.invalidate(addr, size);
            return Ok(0);
        }
        // RSBS negates the difference. The wide helper compares the low word first.
        match self {
            Self::Word => Ok(uint(value).wrapping_sub(uint(old))),
            Self::Double => {
                let diff = value ^ old;
                Ok(if uint(diff) != 0 { uint(diff) } else { uint(diff >> 32) })
            }
        }
    }
}

impl ArmuLinux {
    // An SVC outside a helper address is a system call regardless of its immediate.
    pub(crate) fn arm_svc(&mut self, ev: &RawEvent) -> Option<Handled> {
        let p = self.procs.get_mut(self.cur)?;
        let [pc, len, _, it] = ev.reserved;
        let op = match (ev.code, len, pc) {
            (1, 4, 0xffff0fa0) => {
                fence(Ordering::SeqCst);
                return Some(Handled::Called(CallEnd::Done));
            }
            (1, 4, 0xffff0fc0) => Exchange::Word,
            (1, 4, 0xffff0f60) => Exchange::Double,
            _ => {
                let mut call = p.pending_call();
                call.pc = pc;
                call.len = len;
                call.it = it.to_le_bytes()[0];
                p.th.call = Some(call);
                return None;
            }
        };
        let Some(state) = p.core.arm() else { return Some(Handled::Called(CallEnd::Done)) };
        let [old, new, dest, ..] = state.r;
        Some(self.exchange(op, [old, new, dest]))
    }

    fn exchange(&mut self, op: Exchange, regs: [u32; 3]) -> Handled {
        let Some(p) = self.procs.get_mut(self.cur) else { return Handled::Stopped };
        let entry = Entry::Helper(op.pc());
        let fetch = &self.state.source.fetch;
        let framed = p.mem.framed();
        if framed {
            fetch.naming(p.pid);
            if fetch.keeps.get() {
                p.mem.name(u64::from(op.pc()), 4);
            }
        }
        // End the fetch round before interpreting a backing failure or publishing r0.
        let result = op.apply(p, regs);
        if framed {
            fetch.over();
            if fetch.wanting() {
                p.rewind::<true>(entry);
                return Handled::Faulted(Faulted::Refetch);
            }
            if self.state.source.failure().is_some() {
                self.stop_for_source();
                return Handled::Called(CallEnd::Done);
            }
        }
        match result {
            Ok(diff) => p.arm_result(i64::from(diff)),
            Err(Failure::Backing) => self.out_of_memory(self.cur),
            Err(Failure::Fault(fault)) => {
                p.rewind::<true>(entry);
                return self.quiet().fault(&fault);
            }
        }
        Handled::Called(CallEnd::Done)
    }
}

impl Core {
    pub(crate) fn fault_text(&self, ev: &armuser_core::ffi::RawEvent) -> String {
        if !self.native() && ev.insn == 0xef000001 && matches!(ev.reserved[0], 0xffff0f60 | 0xffff0fc0) {
            let action = if ev.reserved[3] == u64::from(ARMU_FAULT_READ) { "read" } else { "write" };
            let prefix = if ev.code == ARMU_FAULT_ALIGN { "unaligned " } else { "" };
            return format!("{prefix}data {action}");
        }
        self.event_text()
    }
}
