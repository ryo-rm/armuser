#![forbid(unsafe_code)]

use super::*;

impl Quiet<'_> {
    pub(crate) fn fault(self, ev: &armuser_core::ffi::RawEvent) -> Handled {
        let run = self.into_run();
        let Some(p) = run.procs.get(run.cur) else { return Handled::Stopped };
        Handled::Faulted(if run.resolve_fault(ev, p.core) {
            Faulted::Continues
        } else if run.state.source.fetch.wanting() {
            Faulted::Refetch
        } else {
            Faulted::Over
        })
    }

    pub(crate) fn signal_return(self) -> Handled {
        self.into_run().syscall::<false>(Entry::Trampoline)
    }
}

impl Company<'_> {
    pub(crate) fn svc(self, _ev: &armuser_core::ffi::RawEvent) -> Handled {
        let run = self.into_run();
        #[cfg(feature = "aarch32")]
        if run.procs.get(run.cur).is_some_and(|p| !p.core.native()) {
            if let Some(handled) = run.arm_svc(_ev) {
                return handled;
            }
            return run.syscall::<true>(Entry::Svc);
        }
        run.syscall::<false>(Entry::Svc)
    }
}

use armuser_core::ffi::{
    ARMU_FAULT_ALIGN, ARMU_FAULT_BRK, ARMU_FAULT_FETCH, ARMU_FAULT_PROT, ARMU_FAULT_READ, ARMU_FAULT_SYSREG, ARMU_FAULT_UNDEFINED, ARMU_FAULT_WRITE,
};

struct Fault<'a> {
    ev: &'a armuser_core::ffi::RawEvent,
    #[cfg(feature = "aarch32")]
    core: Core,
    kind: u32,
    pc: u64,
    addr: u64,
    text: String,
}
enum Resolution {
    Retry,
    Over,
    Signal(Option<u64>),
}
type Diagnosis = (u64, i32, u64, u64, String);
impl Fault<'_> {
    fn unsupported(&self) -> bool {
        arm_only!(self.core.state_ptr().is_null() && self.ev.reserved[2] != 0, false)
            || self.text.starts_with("internal error")
            || self.text.contains("undecodable")
            || self.text.contains("not implemented")
            || self.text.contains("unclassified")
    }

    fn range(&self) -> (u64, u64) {
        if self.kind == ARMU_FAULT_FETCH && arm_only!(self.core.native(), true) {
            (self.pc, 4)
        } else {
            (self.addr, u64::from(self.ev.size).max(1))
        }
    }
}
impl ArmuLinux {
    fn resolve_fault(&mut self, ev: &armuser_core::ffi::RawEvent, core: Core) -> bool {
        let kind = ev.code & 0xff;
        // The core leaves its text alone for a page without a frame: if the access turns out to be a fault, it is named as the core names it.
        let no_frame = ev.kind == armuser_core::ffi::ARMU_EV_NO_FRAME;
        let (pc, text) = match (no_frame, kind) {
            (false, _) => (core.pc(), arm_only!(core.fault_text(ev), core.event_text())),
            (true, ARMU_FAULT_FETCH) => (core.pc(), "instruction fetch outside mapped memory".to_string()),
            (true, ARMU_FAULT_WRITE) => (core.pc(), "data write".to_string()),
            (true, _) => (core.pc(), "data read".to_string()),
        };

        if kind == ARMU_FAULT_SYSREG {
            #[cfg(feature = "aarch32")]
            if self.procs.get(self.cur).is_some_and(|p| p.mem.is_arm()) {
                return self.arm_counter(ev);
            }
            if let Some(done) = self.counter(ev, pc) {
                return done;
            }
        }
        // An address with bit 55 clear ignores its top byte (cpu.h), and Linux reports it without the tag.
        let addr = if ev.addr >> 55 & 1 == 0 { ev.addr & 0x00ff_ffff_ffff_ffff } else { ev.addr };

        let fault = Fault {
            ev,
            #[cfg(feature = "aarch32")]
            core,
            kind,
            pc,
            addr,
            text,
        };
        let beyond = match self.restart(&fault) {
            Resolution::Retry => return true,
            Resolution::Over => return false,
            Resolution::Signal(page) => page,
        };
        // A missing frame retains the monitor until we know the instruction really faulted.
        if no_frame {
            core.clear_exclusive();
        }
        let access = self.access_code(&fault);
        let Some(signal) = self.diagnose(&fault, beyond, access) else { return false };
        self.force_signal(&fault, signal)
    }
    #[cfg(feature = "aarch32")]
    fn arm_counter(&mut self, ev: &armuser_core::ffi::RawEvent) -> bool {
        let thumb = self.procs.get(self.cur).and_then(|p| p.core.arm()).is_some_and(|s| s.cpsr() & 32 != 0);
        let word = if thumb { ev.insn.rotate_left(16) } else { ev.insn };
        let (low, high, now) =
            (word >> 12 & 15, word >> 16 & 15, self.procs.get(self.cur).map_or(-1, |p| p.h.clock(host::ARMU_HOST_CLOCK_MONOTONIC)));
        let counter = match word & 0x0ff0_0fff {
            0x0e10_0f10 if word >> 16 & 15 == 14 => Some((1_000_000_000u64, false)),
            0x0c50_0f1e if now >= 0 => Some((now.cast_unsigned(), true)),
            _ => None,
        };
        if let (Some((value, wide)), Some(p)) = (counter, self.procs.get_mut(self.cur)) {
            p.core.update_arm(|s| {
                if let Some(r) = s.r.get_mut(usize::try_from(low).unwrap_or(16)) {
                    *r = uint(value);
                }
                if wide {
                    if let Some(r) = s.r.get_mut(usize::try_from(high).unwrap_or(16)) {
                        *r = uint(value >> 32);
                    }
                }
                s.step_over(uint(ev.reserved[1]));
            });
            return true;
        }
        // The counters are the only registers a 32-bit program's mrc or mrrc reaches this way.
        self.stop(ARMU_STOP_HOST, "the host has no monotonic clock for the counter");
        false
    }
    // The virtual counter counts nanoseconds of the host monotonic clock.
    fn counter(&mut self, ev: &armuser_core::ffi::RawEvent, pc: u64) -> Option<bool> {
        let (reg, rt) = (ev.insn & 0xffff_ffe0, usize::try_from(ev.insn & 31).unwrap_or(31));
        let now = self.procs.get(self.cur).map_or(-1, |p| p.h.clock(host::ARMU_HOST_CLOCK_MONOTONIC));
        if reg == 0xd53b_e040 && now < 0 {
            self.stop(ARMU_STOP_HOST, "the host has no monotonic clock for the counter");
            return Some(false);
        }
        let value = match reg {
            0xd53b_e000 => Some(1_000_000_000),       // mrs Xt, CNTFRQ_EL0
            0xd53b_e040 => Some(now.cast_unsigned()), // mrs Xt, CNTVCT_EL0
            _ => None,
        };
        if let (Some(v), Some(p)) = (value, self.procs.get_mut(self.cur)) {
            if rt != 31 {
                p.core.set_x(rt, v);
            }
            p.core.set_pc(pc.wrapping_add(4));
            return Some(true);
        }

        None
    }
    fn restart(&mut self, fault: &Fault<'_>) -> Resolution {
        let Fault { kind, addr, ev, .. } = *fault;
        // The first store to a page of a shared mapping of a file: the page gets dirty and the instruction runs again.
        if kind == ARMU_FAULT_WRITE && ev.code & ARMU_FAULT_PROT != 0 {
            if let Some(true) = self.procs.get_mut(self.cur).map(|p| p.first_store(addr, u64::from(ev.size).max(1))) {
                if self.procs.get(self.cur).is_some_and(|p| p.mem.is_short()) {
                    self.out_of_memory(self.cur);
                    return Resolution::Over;
                }
                return Resolution::Retry;
            }
        }

        if !matches!(kind, ARMU_FAULT_READ | ARMU_FAULT_WRITE | ARMU_FAULT_FETCH)
            || ev.code & ARMU_FAULT_PROT != 0
            || (kind == ARMU_FAULT_FETCH && ev.size == 0)
        {
            return Resolution::Signal(None);
        }
        let touched = self.touch_fault(fault);
        self.after_touch(touched, kind, fault.range().0)
    }
    fn touch_fault(&mut self, fault: &Fault<'_>) -> Option<guest::Touch> {
        let (at, n) = fault.range();
        let Fault { kind, pc, .. } = *fault;
        self.procs.get_mut(self.cur).map(|p| {
            if !p.mem.framed() {
                return p.mem.touch(at, n);
            }
            // The instruction has changed nothing and runs again: a page the source does not have at hand is asked for (fetch.rs).
            let fetch = &p.h.state().source.fetch;
            fetch.naming(p.pid);
            // The instruction runs again: with a resident limit the page it is in is one of the pages the step keeps.
            if fetch.keeps.get() && kind != ARMU_FAULT_FETCH {
                p.mem.name(pc, 4);
            }
            let did = p.mem.touch(at, n);
            fetch.over();
            did
        })
    }
    fn after_touch(&mut self, touched: Option<guest::Touch>, kind: u32, at: u64) -> Resolution {
        let mut beyond = None;
        match touched {
            Some(guest::Touch::Fetch) => {
                // A page of a shared file that the host has to fetch is asked for as the file of a call is (fetch.rs).
                if let Some(p) = self.procs.get(self.cur) {
                    let fetch = &p.h.state().source.fetch;
                    if let Some((want, path)) = fetch.take_file() {
                        fetch.want_file(want, path, p.pid);
                    }
                }
                return Resolution::Over;
            }
            Some(guest::Touch::Mapped) => {
                if let Some(p) = self.procs.get_mut(self.cur).filter(|p| p.mem.recording()) {
                    p.record_touches(touch::KIND_INSN, None);
                }
                return Resolution::Retry;
            }
            Some(guest::Touch::Short) => {
                self.out_of_memory(self.cur);
                return Resolution::Over;
            }
            Some(guest::Touch::Failed) => {
                self.stop_for_source();
                return Resolution::Over;
            }
            // As on a kernel, an access that the protection denies is SIGSEGV past the end of a file too.
            Some(guest::Touch::Beyond(page)) if self.procs.get(self.cur).is_some_and(|p| p.mem.shown_allows(page, kind)) => {
                // A file that a restore could not open again has no page to give: that is no fault of the guest.
                if let Some(why) = self.state.stale.take() {
                    self.stop(ARMU_STOP_UNIMPLEMENTED, why);
                    return Resolution::Over;
                }
                beyond = Some(page);
            }
            Some(guest::Touch::Outside | guest::Touch::Beyond(_)) | None => {}
        }

        if self.procs.get_mut(self.cur).is_some_and(|p| p.grow_down(at)) {
            Resolution::Retry
        } else {
            Resolution::Signal(beyond)
        }
    }
    fn access_code(&self, fault: &Fault<'_>) -> i32 {
        let Fault { kind, ev, .. } = *fault;
        // A fault at an address that a mapping holds is one of permission, as from a kernel: a page of a reservation that mprotect has not opened,
        // which is on no page map while first touches are recorded.
        let (at, n) = fault.range();
        let held = matches!(kind, ARMU_FAULT_READ | ARMU_FAULT_WRITE | ARMU_FAULT_FETCH)
            && self.procs.get(self.cur).is_some_and(|p| at.checked_add(n).is_some_and(|end| p.mapped(at & !(PAGE - 1), page_up(end))));
        // The emulation of SWP and SWPB in a kernel signals SEGV_ACCERR for every address, mapped or not.
        let swap = arm_only!(!fault.core.native() && ev.insn >> 28 != 15 && ev.insn & 0x0fb0_0ff0 == 0x0100_0090, false);
        if ev.code & ARMU_FAULT_PROT != 0 || held || swap {
            SEGV_ACCERR
        } else {
            SEGV_MAPERR
        }
    }
    fn diagnose(&mut self, fault: &Fault<'_>, beyond: Option<u64>, access: i32) -> Option<Diagnosis> {
        let Fault { ev, kind, pc, addr, ref text, .. } = *fault;
        #[cfg(feature = "aarch32")]
        let core = fault.core;
        // The syndrome a handler finds in the esr record: the exception class, IL, and for a data abort the write bit and the fault status
        // (a translation or a permission fault of level 3, or an alignment fault).
        let status = if access == SEGV_ACCERR { 0x0f } else { 0x07 };
        let esr = |class: u64, bits: u64| class << 26 | 1 << 25 | bits;
        Some(match kind {
            ARMU_FAULT_READ | ARMU_FAULT_WRITE | ARMU_FAULT_FETCH if beyond.is_some() => {
                let (first, class, write) = match kind {
                    ARMU_FAULT_FETCH => (arm_only!(core.fetch_site(pc, addr), pc), 0x20, 0),
                    ARMU_FAULT_WRITE => (addr, 0x24, 0x40),
                    _ => (addr, 0x24, 0),
                };
                // The first byte of the access that lies there.
                let at = first.max(beyond.unwrap_or(0));
                (SIGBUS, BUS_ADRERR, at, esr(class, write | 0x07), format!("{} at 0x{:x}, pc 0x{:x}", text, at, pc))
            }
            // Reserved encodings and disabled features raise SIGILL. A known implementation gap stops by name.
            // A missing ID register follows the kernel behavior recorded in idreg.c.
            ARMU_FAULT_UNDEFINED if fault.unsupported() => {
                self.stop(ARMU_STOP_UNIMPLEMENTED, &format!("unimplemented instruction {} (0x{:08x}) at pc 0x{:x}", text, ev.insn, pc));
                return None;
            }
            ARMU_FAULT_UNDEFINED => (SIGILL, ILL_ILLOPC, pc, esr(0x00, 0), format!("{} (0x{:08x}) at pc 0x{:x}", text, ev.insn, pc)),
            // An mrs or msr the core refuses, a kernel refuses too.
            ARMU_FAULT_SYSREG => (SIGILL, ILL_ILLOPC, pc, esr(0x00, 0), format!("{} (0x{:08x}) at pc 0x{:x}", text, ev.insn, pc)),
            ARMU_FAULT_BRK => (SIGTRAP, TRAP_BRKPT, pc, 0, format!("{} at pc 0x{:x}", text, pc)),
            ARMU_FAULT_FETCH if text.starts_with("out of memory") => {
                self.stop(ARMU_STOP_MEMORY, &format!("core: {} at pc 0x{:x}", text, pc));
                return None;
            }
            ARMU_FAULT_FETCH if ev.size == 0 => (SIGBUS, BUS_ADRALN, pc, esr(0x22, 0), format!("{} 0x{:x}", text, pc)),
            ARMU_FAULT_FETCH => (SIGSEGV, access, arm_only!(core.fetch_site(pc, addr), pc), esr(0x20, status), format!("{} at pc 0x{:x}", text, pc)),
            ARMU_FAULT_READ => (SIGSEGV, access, addr, esr(0x24, status), format!("{} at 0x{:x}, pc 0x{:x}", text, ev.addr, pc)),
            ARMU_FAULT_WRITE => (SIGSEGV, access, addr, esr(0x24, 0x40 | status), format!("{} at 0x{:x}, pc 0x{:x}", text, ev.addr, pc)),
            ARMU_FAULT_ALIGN => (SIGBUS, BUS_ADRALN, addr, esr(0x24, 0x21), format!("{} at 0x{:x}, pc 0x{:x}", text, ev.addr, pc)),
            _ => {
                self.stop(ARMU_STOP_UNIMPLEMENTED, &format!("unimplemented instruction {} (0x{:08x}) at pc 0x{:x}", text, ev.insn, pc));
                return None;
            }
        })
    }
    fn force_signal(&mut self, fault: &Fault<'_>, (sig, code, at, esr, what): Diagnosis) -> bool {
        let Fault { ev, kind, pc, addr, .. } = *fault;
        let Some(p) = self.procs.get_mut(self.cur) else { return false };
        let info = proc::SigInfo {
            code,
            pid: 0,
            status: 0,
            tail: None,
            fault: Some((at, if sig == SIGILL || (sig == SIGBUS && code == BUS_ADRALN && kind == ARMU_FAULT_FETCH) { 0 } else { at }, esr)),
        };
        let forced = p.th.sigmask & armuser_linux_logic::signals::Signo::new(sig).map_or(0, |s| s.bit()) != 0
            || !matches!(p.arrives(sig), proc::Arrival::Handler);
        // The frame of the handler, or the robust lists of a process that the fault ends, have to be at hand first: the instruction faults again when they are.
        if p.mem.framed() && !(if forced { p.lists_at_hand() } else { p.frame_at_hand(sig) }) {
            // With a resident limit the step keeps what the instruction runs from and reaches too, or it and the pages just named evict each other.
            let fetch = &p.h.state().source.fetch;
            if fetch.keeps.get() {
                fetch.listing(p.pid, || {
                    p.mem.name(pc, 4);
                    p.mem.name(addr, u64::from(ev.size).max(1));
                });
            }
            return false;
        }
        if forced {
            p.fault = Some((uint(sig).cast_signed(), code, at));
            self.detail = Some(what);
            self.exit(self.cur, proc::Exit::Status(uint(sig).cast_signed()));
            return false;
        }
        match p.enter_handler(sig, &info) {
            Ok(true) => return true,
            Ok(false) => {
                self.detail = Some(what);
                self.failed_signal_frame();
            }
            Err(why) => self.stop(ARMU_STOP_UNIMPLEMENTED, &why),
        }
        false
    }

    pub(crate) fn failed_signal_frame(&mut self) {
        if self.procs.get(self.cur).is_some_and(|p| p.mem.is_short()) {
            self.out_of_memory(self.cur);
        } else {
            self.exit(self.cur, proc::Exit::Status(uint(SIGSEGV).cast_signed()));
        }
    }

    // A first touch ran out of guest pages or host memory (linux.h, "Memory").
    pub(crate) fn out_of_memory(&mut self, at: usize) {
        if let Some(p) = self.procs.get_mut(at) {
            p.mem.take_short();
        }
        self.detail = Some("out of memory: it touched more pages than the configured guest memory holds".to_string());
        self.exit(at, proc::Exit::Status(uint(SIGKILL).cast_signed()));
    }
}
