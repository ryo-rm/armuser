#![forbid(unsafe_code)]
use super::*;

const SA_RESTORER: u64 = 0x0400_0000;
const SA_ONSTACK: u64 = 0x0800_0000;
const SA_RESTART: u64 = 0x1000_0000;
const SA_NODEFER: u64 = 0x4000_0000;
const SA_RESETHAND: u64 = 0x8000_0000;
// The frame record with the saved FP and LR follows the Linux rt_sigframe.
const FRAME_BYTES: usize = 4688;
const FRAME_SIZE: u64 = 4688;
const UC: usize = 128;
const SIGTRAMP: usize = 112; // in the tail of the siginfo
const TRAMPOLINE: [u32; 2] = [0xd280_1168, 0xd400_0001]; // mov x8, #139; svc #0
const UC_STACK: usize = UC + 16;
const UC_MASK: usize = UC + 40;
const UC_FAULT: usize = UC + 176;
const UC_REGS: usize = UC + 184;
const UC_FPSIMD: usize = UC + 464;
const UC_ESR: usize = UC_FPSIMD + 528;
const FPSIMD_MAGIC: u32 = 0x4650_8001;
const ESR_MAGIC: u32 = 0x4553_5201;
const FPSR_BITS: u32 = 0x0800_009f; // the bits of FPSR the core implements
const FPCR_BITS: u32 = armuser_core::__private::state::FPCR_BITS; // and of FPCR: a frame restores what an msr would store

struct Frame {
    bytes: Vec<u8>,
    address: u64,
    record: u64,
    restorer: u64,
}

fn fpsimd_offset(f: &[u8]) -> Option<usize> {
    let mut fpsimd = None;
    let mut at = UC_FPSIMD;
    loop {
        let (magic, size) = (uint(word(f, at)), usize::try_from(word(f, at) >> 32).ok()?);
        match (magic, size) {
            (0, 0) => return fpsimd,
            (FPSIMD_MAGIC, 528) if fpsimd.is_none() => fpsimd = Some(at),
            (ESR_MAGIC, 16) => {}
            _ => return None,
        }
        at = at.checked_add(size)?;
        if byte_count(at.checked_add(8)?) > FRAME_SIZE {
            return None;
        }
    }
}

impl Proc {
    // Place the interrupted state on the regular or alternate stack. The handler returns through its restorer.
    // A waiting call either fails with EINTR or restarts under SA_RESTART.
    fn frame_place(&self, flags: u64, sp: u64) -> (u64, u64, u64, bool) {
        let (alt_lo, alt_size) = self.th.alt;
        let switch = flags & SA_ONSTACK != 0 && alt_size != 0 && !self.th.on_alt(sp);
        let top = if switch { alt_lo.wrapping_add(alt_size) } else { sp };
        let record = top.wrapping_sub(16) & !15;
        (record.wrapping_sub(FRAME_SIZE), record, top, switch)
    }
    // Before a handler of sig is entered, in a run that has a page source: whether the pages enter_handler writes are at hand, which are
    // the frame and, for a sleep that the signal interrupts, the time left. Where they are not they are on the list of the step, the
    // signal stays pending and nothing of the delivery is done (linux.h, "Fetch").
    pub(crate) fn frame_at_hand(&self, sig: u64) -> bool {
        let fetch = &self.h.state().source.fetch;
        let [_, flags, ..] = self.sigaction(sig);
        let (frame, ..) = crate::abi!(self, self.arm_frame_place(flags), self.frame_place(flags, self.core.frame_registers().xs[31]));
        fetch.naming(self.pid);
        self.mem.name(frame, crate::abi!(self, crate::a32::signal::size(flags), FRAME_SIZE + 16));
        if let Wait::Sleep { rem } = self.th.wait {
            self.mem.name(rem, 16);
        }
        self.name_stream_result();
        fetch.enter("the delivery of a signal", crate::fetch::Mode::Strict);
        !fetch.wanting()
    }
    // rt_sigreturn reads the frame at sp.
    pub(crate) fn name_sigreturn(&self) {
        crate::abi!(self, self.name_arm_sigreturn(), self.mem.name(self.core.x(31), FRAME_SIZE));
    }

    pub(crate) fn enter_handler(&mut self, sig: u64, info: &SigInfo) -> Result<bool, String> {
        let action @ [handler, flags, _, mask] = self.sigaction(sig);
        let mut r = crate::arm_only!((!self.mem.is_arm()).then(|| self.core.frame_registers()), self.core.frame_registers());
        let interrupted = self.interrupt_wait(flags);
        if let Some((value, wait)) = interrupted {
            crate::arm_only!(self.interrupt_svc(&mut r, value), {
                r.pc = r.pc.wrapping_add(4);
                r.xs[0] = value;
            });
            self.th.wrote = 0;
            if let (Wait::Sleep { rem }, Some(deadline)) = (wait, self.th.deadline) {
                self.sleep_remaining(rem, deadline);
            }
        }
        self.end_handler_wait();
        signal_frame!(r, self.enter_arm_frame(sig, info, action), {
            let Some(frame) = self.native_frame(r.xs[31], action, (sig, info)) else { return Ok(false) };
            let Frame { mut bytes, address, record, restorer } = frame;
            for (i, x) in r.xs.iter().enumerate() {
                put(&mut bytes, UC_REGS.saturating_add(i.saturating_mul(8)), &x.to_le_bytes());
            }
            put(&mut bytes, UC_REGS + 256, &r.pc.to_le_bytes());
            put(&mut bytes, UC_REGS + 264, &u64::from(r.pstate).to_le_bytes());
            save_fpsimd(&mut bytes, r.fpsr, r.fpcr, &r.v);
            put(&mut bytes, FRAME_BYTES, &r.xs[29].to_le_bytes());
            put(&mut bytes, FRAME_BYTES + 8, &r.xs[30].to_le_bytes());
            if self.put(address, &bytes).is_none() {
                return Ok(false);
            }
            (r.xs[0], r.xs[1], r.xs[2]) = (sig, address, address.wrapping_add(byte_count(UC)));
            (r.xs[29], r.xs[30], r.xs[31]) = (record, restorer, address);
            r.pc = handler;
            self.core.set_frame_registers(&r);
        });
        self.handler_mask(sig, flags, mask);
        Ok(true)
    }

    fn end_handler_wait(&mut self) {
        #[cfg(feature = "aarch32")]
        {
            self.th.call = None;
        }
        self.th.send = None;
        self.th.batch_deadline = None;
        (self.th.deadline, self.th.done, self.th.host) = (None, None, false);
        if let Ok(mut locks) = self.h.state().locks.try_borrow_mut() {
            locks.wait_ends(self.th.tid);
        }
    }

    fn interrupt_wait(&mut self, flags: u64) -> Option<(u64, Wait)> {
        let wait = core::mem::replace(&mut self.th.wait, Wait::None);
        self.th.timer_wait = Default::default();
        // Linux runs a call again only when it can start over: a sleep and a wait with a timeout have used part of their time.
        let again = flags & SA_RESTART != 0
            && self.th.wrote == 0
            && self.th.partial_send.is_none()
            && self.th.stream.as_ref().is_none_or(|w| w.restartable())
            && (wait == Wait::Retry || (matches!(wait, Wait::Futex { .. } | Wait::TerminalRead(_)) && self.th.deadline.is_none()));
        if wait == Wait::Poll {
            self.h.state().ipc.borrow_mut().interrupt(self.pid, self.th.tid);
        }
        let stream = self.th.stream.take();
        if wait != Wait::None && !again {
            let value = if let Some(stream) = stream {
                self.interrupt_stream(stream).cast_unsigned()
            } else {
                self.interrupted().unwrap_or_else(|errno| errno.negated().cast_unsigned())
            };

            return Some((value, wait));
        }
        None
    }

    fn handler_mask(&mut self, sig: u64, flags: u64, mask: u64) {
        let own = if flags & SA_NODEFER != 0 { 0 } else { 1 << sig.saturating_sub(1).min(63) };
        self.th.sigmask = (self.th.sigmask | mask | own) & !UNBLOCKABLE;
        if flags & SA_RESETHAND != 0 {
            // The handler runs once: the next arrival finds the default action.
            if let Some(d) = self.sigactions.get_mut(usize::try_from(sig).unwrap_or(usize::MAX)).and_then(|a| a.get_mut(..8)) {
                d.fill(0);
            }
        }
    }

    fn native_frame(&mut self, sp: u64, [_, flags, restorer, _]: [u64; 4], (sig, info): (u64, &SigInfo)) -> Option<Frame> {
        let (address, record, top, switch) = self.frame_place(flags, sp);
        if (switch || self.th.on_alt(sp)) && (address < self.th.alt.0 || address > top) {
            return None;
        }
        let mut bytes = vec![0; FRAME_BYTES + 16];
        put(&mut bytes, 0, &uint(sig).to_le_bytes());
        put(&mut bytes, 8, &info.code.to_le_bytes());
        let restorer = if flags & SA_RESTORER != 0 {
            restorer
        } else {
            put(&mut bytes, SIGTRAMP, &TRAMPOLINE[0].to_le_bytes());
            put(&mut bytes, SIGTRAMP + 4, &TRAMPOLINE[1].to_le_bytes());
            address.wrapping_add(byte_count(SIGTRAMP))
        };
        self.frame_info(&mut bytes, info);
        self.frame_stack(&mut bytes, sp);
        Some(Frame { bytes, address, record, restorer })
    }

    fn frame_info(&self, f: &mut [u8], info: &SigInfo) {
        match info.fault {
            Some((addr, fault_address, esr)) => {
                // si_addr, the fault address of the sigcontext (zero when the fault has no data address), and the esr record after the fpsimd record.
                put(f, 16, &addr.to_le_bytes());
                put(f, UC_FAULT, &fault_address.to_le_bytes());
                if esr != 0 {
                    put(f, UC_ESR, &ESR_MAGIC.to_le_bytes());
                    put(f, UC_ESR + 4, &16u32.to_le_bytes());
                    put(f, UC_ESR + 8, &esr.to_le_bytes());
                }
            }
            None => {
                put(f, 16, &info.pid.to_le_bytes());
                put(f, 20, &self.uid.to_le_bytes());
                put(f, 24, &info.status.to_le_bytes());
                if let Some(tail) = info.tail {
                    put(f, 4, &info.status.to_le_bytes());
                    put(f, 16, &tail);
                }
            }
        }
    }

    fn frame_stack(&mut self, f: &mut [u8], sp: u64) {
        let (alt_lo, alt_size) = self.th.alt;
        let on_alt = self.th.on_alt(sp);
        let ss_flags = if alt_size == 0 {
            SS_DISABLE
        } else if on_alt {
            SS_ONSTACK
        } else {
            0
        };
        put(f, UC_STACK, &alt_lo.to_le_bytes());
        put(f, UC_STACK + 8, &ss_flags.to_le_bytes());
        put(f, UC_STACK + 16, &alt_size.to_le_bytes());
        // The mask rt_sigreturn puts back is the thread's, or the one that a call which waits under a mask of its own replaced.
        let saved = sigevents_state::frame_mask(self).unwrap_or(self.th.sigmask);
        put(f, UC_MASK, &saved.to_le_bytes());
    }

    // Whether pc is at a trampoline that enter_handler put in a frame: the one a handler returned to through x30, wherever it moved sp and the frame, or
    // the one in the frame at sp. rt_sigreturn checks the frame at sp.
    pub(crate) fn at_trampoline(&self, pc: u64) -> bool {
        let mut code = [0u8; 8];
        (self.core.x(30) == pc || self.core.x(31).checked_add(byte_count(SIGTRAMP)) == Some(pc))
            && self.mem.read(pc, &mut code).is_some()
            && u64::from_le_bytes(code) == u64::from(TRAMPOLINE[0]) | u64::from(TRAMPOLINE[1]) << 32
    }

    // Restore one checked copy of the guest signal frame.
    pub(crate) fn rt_sigreturn(&mut self) -> i64 {
        let Some(frame) = crate::abi!(self, return self.arm_sigreturn(UNBLOCKABLE), self.mem.read_vec(self.core.x(31), FRAME_SIZE)) else {
            self.after = After::Exit(11); // SIGSEGV, as Linux ends a process whose frame is gone
            return 0;
        };
        // The ARM codec validates its own frame before committing registers.
        // A malformed A64 frame ends the process with SIGSEGV.
        let f = frame.as_slice();
        // A frame a kernel refuses ends the process as SIGSEGV too: an sp that is not a multiple of 16, and a reserved area that is not the
        // records the layer writes (the fpsimd record, which must be there once, an esr record, and the zero record that ends them).
        let (Some(fp), 0) = (fpsimd_offset(f), self.core.x(31) & 15) else {
            self.after = After::Exit(11);
            return 0;
        };
        let mut r = self.core.frame_registers();
        for (i, x) in r.xs.iter_mut().enumerate() {
            *x = word(f, UC_REGS.saturating_add(i.saturating_mul(8)));
        }
        r.pc = word(f, UC_REGS + 256);
        // Of pstate the frame gives back what user code can set: the flags, and DIT on an engine that has it (HWCAP_DIT).
        let settable = if self.core.hwcaps().0 & (1 << 24) != 0 { 0xf100_0000 } else { 0xf000_0000 };
        r.pstate = (r.pstate & !settable) | (uint(word(f, UC_REGS + 264)) & settable);
        r.fpsr = (uint(word(f, fp.saturating_add(8)))) & FPSR_BITS;
        r.fpcr = uint(word(f, fp.saturating_add(8)) >> 32) & FPCR_BITS;
        for (i, v) in r.v.iter_mut().enumerate() {
            let start = fp.saturating_add(16).saturating_add(i.saturating_mul(16));
            if let Some(b) = f.get(start..).and_then(|b| b.get(..16)) {
                v.copy_from_slice(b);
            }
        }
        let (mask, stack) = (word(f, UC_MASK), [word(f, UC_STACK), word(f, UC_STACK + 8), word(f, UC_STACK + 16)]);
        self.th.sigmask = mask & !UNBLOCKABLE;
        self.core.set_frame_registers(&r);
        // uc_stack is applied as sigaltstack would apply it at the restored sp, and a value it refuses changes nothing, as in Linux.
        if uint(stack[1]) & (1 << 31) == 0 {
            let _ = self.set_altstack(stack[0], uint(stack[1]), stack[2]);
        }
        self.after = After::Resume;
        0
    }
}
// Keep the native frame's allocations in their original scope in single-ABI builds.
#[cfg(feature = "aarch32")]
macro_rules! signal_frame {
    ($r:ident, $arm:expr, $native:block) => {
        if let Some(mut $r) = $r $native else if !$arm { return Ok(false); }
    };
}
#[cfg(not(feature = "aarch32"))]
macro_rules! signal_frame {
    ($r:ident, $arm:expr, { $($native:tt)* }) => { $($native)* };
}
use signal_frame;

#[cfg(feature = "aarch32")]
impl Proc {
    fn interrupt_svc(&mut self, native: &mut Option<crate::guest::FrameRegisters>, value: u64) {
        if let Some(r) = native {
            r.pc = r.pc.wrapping_add(4);
            r.xs[0] = value;
        } else {
            self.resume_svc();
            self.arm_result(value.cast_signed());
        }
    }

    fn arm_frame_place(&self, flags: u64) -> (u64, u64, u64, bool) {
        let (_, record, top, switch) = self.frame_place(flags, self.stack_pointer());
        (crate::a32::signal::place(top, flags), record, top, switch)
    }

    fn enter_arm_frame(&mut self, sig: u64, info: &SigInfo, [handler, flags, restorer, _]: [u64; 4]) -> bool {
        let sp = self.stack_pointer();
        let (frame, _, top, switch) = self.arm_frame_place(flags);
        if (switch || self.th.on_alt(sp)) && (frame < self.th.alt.0 || frame > top) {
            return false;
        }
        let saved = sigevents_state::frame_mask(self).unwrap_or(self.th.sigmask);
        let lr = (flags & SA_RESTORER != 0).then_some(uint(restorer));
        self.arm_frame(frame, uint(sig), info, uint(handler), lr, saved).is_some()
    }
}

fn save_fpsimd(bytes: &mut [u8], fpsr: u32, fpcr: u32, vectors: &[[u8; 16]]) {
    put(bytes, UC_FPSIMD, &FPSIMD_MAGIC.to_le_bytes());
    put(bytes, UC_FPSIMD + 4, &528u32.to_le_bytes());
    put(bytes, UC_FPSIMD + 8, &fpsr.to_le_bytes());
    put(bytes, UC_FPSIMD + 12, &fpcr.to_le_bytes());
    for (i, v) in vectors.iter().enumerate() {
        put(bytes, (UC_FPSIMD + 16).saturating_add(i.saturating_mul(16)), v);
    }
}
