// Processes: fork, execve, exit, wait and signals. Every process has a machine of its own; ArmuLinux holds them and gives their threads turns (lib.rs).
use crate::host::*;
use crate::program::{self, ProgramFile};
use crate::syscall::calls::{handles_state, hooks, identity_state, sigevents_state};
use crate::syscall::{err, AT_FDCWD, E2BIG, EINTR, ESRCH, ETXTBSY};
use crate::table;
use crate::thread::{Wait, CLONE_CHILD_CLEARTID, CLONE_CHILD_SETTID, CLONE_PARENT_SETTID, CLONE_THREAD, SS_DISABLE, SS_ONSTACK};
use crate::{After, ArmuLinux, Fd, File, Proc, Vforked, Zombie, ARMU_LINUX_EXIT, ARMU_LINUX_SIGNAL, CALLS_PER_TURN, GUEST_LO, PAGE};
use crate::{ARMU_ERR_NOMEM, ARMU_STOP_MEMORY, ARMU_STOP_UNIMPLEMENTED};
use armuser_elf::ElfSource;
use std::rc::Rc;

pub(crate) const FIRST_PID: i64 = 100;
// The pid_max of Linux at its largest (PID_MAX_LIMIT): no process or thread of Linux has an id as large. A core names ids below it.
pub(crate) const PID_LIMIT: i64 = 1 << 22;
pub(crate) const NO_PARENT: i64 = 1; // the parent of the initial process and of an orphan
const MAX_PROCS: usize = 64;
// errno numbers only this file uses (the Linux values).
// What execve runs: the path of the file, the file and the arguments of the program.
pub(crate) type Found = (Vec<u8>, ProgramFile, Vec<Vec<u8>>);

pub(crate) const ENOEXEC: i32 = 8;
pub(crate) const LIMIT_RELATIVE_INTERPRETER: &str = "of an interpreter path that is not absolute";
pub(crate) const LIMIT_STATIC_INTERPRETER: &str = "of an interpreter that is not ET_DYN";
pub(crate) const LIMIT_SETID: &str = "of a set-user-id or set-group-id file that gives other ids than the process has";

// Why an interpreter cannot be used: an errno a kernel gives, or a limit of the execve row.
pub(crate) enum Refused {
    Errno(i64),
    Limit(&'static str),
}
const ECHILD: i32 = 10;
const SIGKILL: u64 = 9;
const SIGCHLD: u64 = 17;
// clone flags (include/uapi/linux/sched.h values).
const CSIGNAL: u64 = 0xff;
const CLONE_PARENT: u64 = 0x8000;
const CLONE_PIDFD: u64 = 0x1000;
const CLONE_DETACHED: u64 = 0x40_0000;
const CLONE_VM: u64 = 0x100;
const CLONE_VFORK: u64 = 0x4000;
const CLONE_SIGHAND: u64 = 0x800;
const CLONE_CLEAR_SIGHAND: u64 = 1 << 32;
const WNOHANG: u64 = 1;
const WSTOPPED: u64 = 2;
const WNOWAIT: u64 = 0x0100_0000;
const WNOTHREAD: u64 = 0x2000_0000;
const WALL: u64 = 0x4000_0000;
const WCLONE: u64 = 0x8000_0000;
const WEXITED: u64 = 4;
const WCONTINUED: u64 = 8;
const MAX_ARG_STRLEN: u64 = 131072;

// What the handler of a signal learns about it. A fault carries si_addr, the fault address of the sigcontext and the syndrome of the esr record (0 for none) in place of the sender.
// tail is bytes 16 to 32 of the siginfo when the sender gave them whole (post_tail), in place of the sender and the status.
pub(crate) struct SigInfo {
    pub code: i32,
    pub pid: u32,
    pub status: u32,
    pub tail: Option<[u8; 16]>,
    pub fault: Option<(u64, u64, u64)>,
}

// What a signal does to the process it arrives at.
pub(crate) enum Arrival {
    Ignored,
    Kills,
    Handler,
    Unimplemented(String), // stopping a process
}

// sigaction flags (include/uapi/asm-generic/signal-defs.h values).
const SA_NOCLDWAIT: u64 = 2;
const SA_RESTORER: u64 = 0x0400_0000;
const SA_ONSTACK: u64 = 0x0800_0000;
const SA_RESTART: u64 = 0x1000_0000;
const SA_NODEFER: u64 = 0x4000_0000;
const SA_RESETHAND: u64 = 0x8000_0000;
const UNBLOCKABLE: u64 = (1 << (SIGKILL - 1)) | (1 << 18); // SIGKILL and SIGSTOP
                                                           // The signal frame of AArch64 Linux (struct rt_sigframe): siginfo, then ucontext with the signal mask at 40 and sigcontext at 176 (fault address,
                                                           // x0 to x30, sp, pc, pstate), whose reserved area at 464 starts with the fpsimd record (magic, size, fpsr, fpcr, v0 to v31). After a memory fault the
                                                           // esr record follows it (magic, size, the syndrome). A zero record ends the area. A frame record follows the frame.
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

fn word(b: &[u8], at: usize) -> u64 {
    b.get(at..at + 8).and_then(|w| <[u8; 8]>::try_from(w).ok()).map_or(0, u64::from_le_bytes)
}
fn put(b: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(d) = b.get_mut(at..at + bytes.len()) {
        d.copy_from_slice(bytes);
    }
}

impl Proc {
    // The first guest address the process may map.
    pub(crate) fn lo(&self) -> u64 {
        crate::abi!(self, crate::A32_LO, GUEST_LO)
    }
    // The handler, the flags, the restorer and the mask of the kernel sigaction of sig.
    pub(crate) fn sigaction(&self, sig: u64) -> [u64; 4] {
        let a = self.sigactions.get(sig as usize).copied().unwrap_or([0; 32]);
        [word(&a, 0), word(&a, 8), word(&a, 16), word(&a, 24)]
    }

    pub(crate) fn arrives(&self, sig: u64) -> Arrival {
        match (self.sigaction(sig)[0], sig) {
            (1, _) | (0, SIGCHLD | 18 | 23 | 28) => Arrival::Ignored, // SIG_IGN, and what the default ignores: SIGCHLD, SIGCONT, SIGURG, SIGWINCH
            (0, 19..=22) => Arrival::Unimplemented(format!("unimplemented signal {}: stopping a process", sig)),
            (0, _) => Arrival::Kills,
            _ => Arrival::Handler,
        }
    }

    // The lowest signal, pending for the current thread or for the process and not blocked by the thread, whose arrival ends the process.
    pub(crate) fn fatal_pending(&self) -> Option<u64> {
        let ready = (self.th.pending | self.pending) & (!self.th.sigmask | UNBLOCKABLE);
        (1..=64u64).find(|&sig| ready & (1 << (sig - 1)) != 0 && matches!(self.arrives(sig), Arrival::Kills))
    }

    // Every signal goes through sigevents_state::post, which says what becomes of one that is sent while another of its number waits; a sender with an
    // error to give for that calls it itself.
    // A signal of kill and pidfd_send_signal: the handler sees the pid and the real user of its sender.
    pub(crate) fn post_user(&mut self, sig: u64, code: i32, pid: u32, uid: u32) {
        sigevents_state::post(self, 0, sig, sigevents_state::Instance::user(code, pid, uid));
    }

    // Sends sig with a siginfo the sender fills beyond si_code: tail is its bytes 16 to 32, which a handler, rt_sigtimedwait and a signalfd report as
    // they are (si_pid, si_uid and si_value of sigqueue; si_timerid, si_overrun and si_value of a timer).
    pub(crate) fn post_tail(&mut self, sig: u64, code: i32, tail: [u8; 16]) {
        sigevents_state::post(self, 0, sig, sigevents_state::Instance::tail(code, tail));
    }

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
        fetch.named("the delivery of a signal", false);
        !fetch.wanting()
    }
    // rt_sigreturn reads the frame at sp.
    pub(crate) fn name_sigreturn(&self) {
        crate::abi!(self, self.name_arm_sigreturn(), self.mem.name(self.core.x(31), FRAME_SIZE));
    }
    // execve reads its path, and the strings of its two arrays through their pointers, as the handler will.
    pub(crate) fn name_execve(&self, path: u64, argv: u64, envp: u64) {
        self.name_process_leaves();
        let _ = self.string(path);
        let (mut used, limit) = (0u64, self.stack_size() / 4);
        if self.string_array(argv, &mut used, limit).is_ok() {
            let _ = self.string_array(envp, &mut used, limit);
        }
    }

    pub(crate) fn enter_handler(&mut self, sig: u64, info: &SigInfo) -> Result<bool, String> {
        let [handler, flags, restorer, mask] = self.sigaction(sig);
        let mut r = crate::arm_only!((!self.mem.is_arm()).then(|| self.core.frame_registers()), self.core.frame_registers());
        let wait = self.th.wait;
        // Linux runs a call again only when it can start over: a sleep and a wait with a timeout have used part of their time.
        let again = flags & SA_RESTART != 0
            && self.th.wrote == 0
            && (wait == Wait::Retry || (matches!(wait, Wait::Futex { .. }) && self.th.deadline.is_none()));
        if wait != Wait::None && !again {
            // Finish a non-restarted call after its SVC, preserving a partial write.
            let value = if self.th.wrote != 0 { self.th.wrote } else { err(EINTR) as u64 };
            crate::arm_only!(self.interrupt_svc(&mut r, value), {
                r.pc = r.pc.wrapping_add(4);
                r.xs[0] = value;
            });
            self.th.wrote = 0;
            if let (Wait::Sleep { rem }, Some(deadline)) = (wait, self.th.deadline) {
                let left = deadline.saturating_sub(self.h.clock(ARMU_HOST_CLOCK_MONOTONIC)).max(0);
                let mut ts = [0u8; 16];
                put(&mut ts, 0, &(left / 1_000_000_000).to_le_bytes());
                put(&mut ts, 8, &(left % 1_000_000_000).to_le_bytes());
                if rem != 0 {
                    let _ = self.put(rem, &ts); // the call fails with EINTR whether or not the time left can be stored
                }
            }
        }
        #[cfg(feature = "aarch32")]
        {
            self.th.call = None;
        }
        (self.th.wait, self.th.deadline, self.th.done, self.th.host) = (Wait::None, None, None, false);
        if let Ok(mut locks) = self.h.state().locks.try_borrow_mut() {
            locks.wait_ends(self.th.tid);
        }
        signal_frame!(r, self.enter_arm_frame(sig, info, flags, handler, restorer), {
            let (alt_lo, alt_size) = self.th.alt;
            let on_alt = self.th.on_alt(r.xs[31]);
            let (frame, record, top, switch) = self.frame_place(flags, r.xs[31]);
            if (switch || on_alt) && (frame < alt_lo || frame > top) {
                return Ok(false); // the alternate stack is too small for the frame
            }
            let mut f = vec![0u8; FRAME_SIZE as usize + 16];
            put(&mut f, 0, &(sig as u32).to_le_bytes());
            put(&mut f, 8, &info.code.to_le_bytes());
            // Without a restorer, put the vDSO trampoline (mov x8, #139; svc #0) in the unused siginfo tail for unwinders.
            let restorer = if flags & SA_RESTORER != 0 {
                restorer
            } else {
                put(&mut f, SIGTRAMP, &TRAMPOLINE[0].to_le_bytes());
                put(&mut f, SIGTRAMP + 4, &TRAMPOLINE[1].to_le_bytes());
                frame.wrapping_add(SIGTRAMP as u64)
            };
            match info.fault {
                Some((addr, fault_address, esr)) => {
                    // si_addr, the fault address of the sigcontext (zero when the fault has no data address), and the esr record after the fpsimd record.
                    put(&mut f, 16, &addr.to_le_bytes());
                    put(&mut f, UC_FAULT, &fault_address.to_le_bytes());
                    if esr != 0 {
                        put(&mut f, UC_ESR, &ESR_MAGIC.to_le_bytes());
                        put(&mut f, UC_ESR + 4, &16u32.to_le_bytes());
                        put(&mut f, UC_ESR + 8, &esr.to_le_bytes());
                    }
                }
                None => {
                    put(&mut f, 16, &info.pid.to_le_bytes());
                    put(&mut f, 20, &self.uid.to_le_bytes());
                    put(&mut f, 24, &info.status.to_le_bytes());
                    if let Some(tail) = info.tail {
                        put(&mut f, 16, &tail);
                    }
                }
            }
            let ss_flags = if alt_size == 0 {
                SS_DISABLE
            } else if on_alt {
                SS_ONSTACK
            } else {
                0
            };
            put(&mut f, UC_STACK, &alt_lo.to_le_bytes());
            put(&mut f, UC_STACK + 8, &ss_flags.to_le_bytes());
            put(&mut f, UC_STACK + 16, &alt_size.to_le_bytes());
            // The mask rt_sigreturn puts back is the thread's, or the one that a call which waits under a mask of its own replaced.
            let saved = sigevents_state::frame_mask(self).unwrap_or(self.th.sigmask);
            put(&mut f, UC_MASK, &saved.to_le_bytes());
            for (i, x) in r.xs.iter().enumerate() {
                put(&mut f, UC_REGS + 8 * i, &x.to_le_bytes());
            }
            put(&mut f, UC_REGS + 256, &r.pc.to_le_bytes());
            put(&mut f, UC_REGS + 264, &(r.pstate as u64).to_le_bytes());
            put(&mut f, UC_FPSIMD, &FPSIMD_MAGIC.to_le_bytes());
            put(&mut f, UC_FPSIMD + 4, &528u32.to_le_bytes());
            put(&mut f, UC_FPSIMD + 8, &r.fpsr.to_le_bytes());
            put(&mut f, UC_FPSIMD + 12, &r.fpcr.to_le_bytes());
            for (i, v) in r.v.iter().enumerate() {
                put(&mut f, UC_FPSIMD + 16 + 16 * i, v);
            }
            put(&mut f, FRAME_SIZE as usize, &r.xs[29].to_le_bytes());
            put(&mut f, FRAME_SIZE as usize + 8, &r.xs[30].to_le_bytes());
            if self.put(frame, &f).is_none() {
                return Ok(false);
            }
            r.xs[0] = sig;
            r.xs[1] = frame;
            r.xs[2] = frame.wrapping_add(UC as u64);
            r.xs[29] = record;
            r.xs[30] = restorer;
            r.xs[31] = frame;
            r.pc = handler;
            self.core.set_frame_registers(&r);
        });
        let own = if flags & SA_NODEFER != 0 { 0 } else { 1 << (sig - 1).min(63) };
        self.th.sigmask = (self.th.sigmask | mask | own) & !UNBLOCKABLE;
        if flags & SA_RESETHAND != 0 {
            // The handler runs once: the next arrival finds the default action.
            if let Some(d) = self.sigactions.get_mut(sig as usize).and_then(|a| a.get_mut(..8)) {
                d.fill(0);
            }
        }
        Ok(true)
    }

    // Whether pc is at a trampoline that enter_handler put in a frame: the one a handler returned to through x30, wherever it moved sp and the frame, or
    // the one in the frame at sp. rt_sigreturn checks the frame at sp.
    pub(crate) fn at_trampoline(&self, pc: u64) -> bool {
        let mut code = [0u8; 8];
        (self.core.x(30) == pc || self.core.x(31).checked_add(SIGTRAMP as u64) == Some(pc))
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
        let mut fpsimd = None;
        let mut at = UC_FPSIMD;
        let well_formed = loop {
            let (magic, size) = (word(f, at) as u32, (word(f, at) >> 32) as usize);
            match (magic, size) {
                (0, 0) => break true,
                (FPSIMD_MAGIC, 528) if fpsimd.is_none() => fpsimd = Some(at),
                (ESR_MAGIC, 16) => {}
                _ => break false,
            }
            at += size;
            if at + 8 > FRAME_SIZE as usize {
                break false;
            }
        };
        let (true, Some(fp), 0) = (well_formed, fpsimd, self.core.x(31) & 15) else {
            self.after = After::Exit(11);
            return 0;
        };
        let mut r = self.core.frame_registers();
        for (i, x) in r.xs.iter_mut().enumerate() {
            *x = word(f, UC_REGS + 8 * i);
        }
        r.pc = word(f, UC_REGS + 256);
        // Of pstate the frame gives back what user code can set: the flags, and DIT on an engine that has it (HWCAP_DIT).
        let settable = if self.core.hwcaps().0 & (1 << 24) != 0 { 0xf100_0000 } else { 0xf000_0000 };
        r.pstate = (r.pstate & !settable) | (word(f, UC_REGS + 264) as u32 & settable);
        r.fpsr = (word(f, fp + 8) as u32) & FPSR_BITS;
        r.fpcr = (word(f, fp + 8) >> 32) as u32 & FPCR_BITS;
        for (i, v) in r.v.iter_mut().enumerate() {
            if let Some(b) = f.get(fp + 16 + 16 * i..fp + 32 + 16 * i) {
                v.copy_from_slice(b);
            }
        }
        let (mask, stack) = (word(f, UC_MASK), [word(f, UC_STACK), word(f, UC_STACK + 8), word(f, UC_STACK + 16)]);
        self.th.sigmask = mask & !UNBLOCKABLE;
        self.core.set_frame_registers(&r);
        // uc_stack is applied as sigaltstack would apply it at the restored sp, and a value it refuses changes nothing, as in Linux.
        if stack[1] as u32 & (1 << 31) == 0 {
            let _ = self.set_altstack(stack[0], stack[1] as u32, stack[2]);
        }
        self.after = After::Resume;
        0
    }

    // Whether the process has a program: a space of its own, or the one it lends to the child of a vfork it waits for.
    pub(crate) fn has_program(&self) -> bool {
        self.image.hi != 0 || matches!(self.th.wait, Wait::Vfork { .. })
    }

    // Exchanges the address spaces of two processes of one thread each: the machine with its memory and cpu, and everything that describes the memory.
    // The registers stay with the thread; the caller copies them to the cpu it now has.
    pub(crate) fn swap_space(&mut self, other: &mut Proc) {
        debug_assert!(self.threads() == 1 && other.threads() == 1);
        std::mem::swap(&mut self.machine, &mut other.machine);
        std::mem::swap(&mut self.mem, &mut other.mem);
        std::mem::swap(&mut self.core, &mut other.core);
        std::mem::swap(&mut self.th.core, &mut other.th.core);
        std::mem::swap(&mut self.size, &mut other.size);
        std::mem::swap(&mut self.image, &mut other.image);
        std::mem::swap(&mut self.brk_lo, &mut other.brk_lo);
        std::mem::swap(&mut self.brk, &mut other.brk);
        std::mem::swap(&mut self.stack_lo, &mut other.stack_lo);
        std::mem::swap(&mut self.maps, &mut other.maps);
        std::mem::swap(&mut self.vm, &mut other.vm);
        std::mem::swap(&mut self.dontfork, &mut other.dontfork);
        std::mem::swap(&mut self.wipefork, &mut other.wipefork);
        std::mem::swap(&mut self.filed, &mut other.filed);
        std::mem::swap(&mut self.shared, &mut other.shared);
        std::mem::swap(&mut self.shared_ro, &mut other.shared_ro);
    }

    // Fork copies registers and open file references. A vfork child borrows the address space.
    pub(crate) fn snapshot(&self, memory: bool) -> Result<Box<Proc>, i64> {
        let mut p = Proc::bare(self.h, self.size, self.uid, self.gid, self.code_chunk_insns).map_err(|_| err(ARMU_ERRNO_ENOMEM))?;
        #[cfg(feature = "aarch32")]
        self.inherit_abi(&mut p)?;
        // What holds memory: the pages of the image with the heap, of the mmap areas and of the stack, and the pages of the lazy areas that were
        // touched. The rest stays zero, and the pages of zeros are not written.
        if memory {
            p.mem.fork_from(&self.mem).ok_or(err(ARMU_ERRNO_ENOMEM))?;
        }
        p.core.copy_registers(&self.core);
        p.umask = self.umask;
        p.no_new_privs = self.no_new_privs;
        p.thp_disable = self.thp_disable;
        (p.auxv, p.psargs) = (self.auxv.clone(), self.psargs.clone());
        (p.args, p.env, p.exe) = (self.args.clone(), self.env.clone(), self.exe.clone());
        p.started_ns = self.uptime_ns();
        p.th.comm = self.th.comm;
        (p.pgid, p.sid) = (self.pgid, self.sid);
        if memory {
            p.image = self.image;
            (p.brk_lo, p.brk, p.stack_lo) = (self.brk_lo, self.brk, self.stack_lo);
            p.maps = self.maps.clone();
            p.vm = self.vm.clone();
            p.filed = self.filed.clone();
            p.shared_ro = self.shared_ro.clone();
            // The advice about what a fork gives the child: the pages of MADV_DONTFORK are not there, and those of MADV_WIPEONFORK are zeros.
            for (lo, hi) in self.dontfork.iter() {
                if lo >= p.mem.lazy_lo() {
                    // Refused when it would leave the child with more areas than a process may have.
                    if !p.mem.lazy_unmap(lo, hi) {
                        return Err(err(ARMU_ERRNO_ENOMEM));
                    }
                } else {
                    // Only the pages that the range has taken are its own: a page of a reservation may hold a lazy area of the child.
                    p.mem.wipe_taken(lo, hi - lo).ok_or(err(ARMU_ERRNO_ENOMEM))?;
                    // The pages of the mmap areas go back to the block; the image, the heap and the stack stay, as zeros.
                    for &(first, second) in p.maps.iter().filter(|m| m.0 < hi && lo < m.1) {
                        p.mem.give(first.max(lo), second.min(hi) - first.max(lo));
                    }
                    p.maps = crate::mm::cut(&p.maps, lo, hi);
                }
                p.filed.cut(lo, hi);
                p.vm.cut(lo, hi);
                p.mem.unguard(lo, hi);
            }
            for (lo, hi) in self.wipefork.iter() {
                if lo >= p.mem.lazy_lo() {
                    p.mem.lazy_drop(lo, hi);
                } else {
                    p.mem.wipe_taken(lo, hi - lo).ok_or(err(ARMU_ERRNO_ENOMEM))?;
                }
            }
            // MADV_WIPEONFORK stays with the mapping in the child, for the children it has in turn (only execve ends it). MADV_DONTFORK has nothing to
            // stay with: the child does not have the mapping.
            p.wipefork = self.wipefork.clone();
            for (lo, hi) in self.dontfork.iter() {
                p.wipefork.cut(lo, hi);
            }
        }
        p.fds = self.fds.clone();
        p.cwd = self.cwd.clone();
        p.program = self.program.clone();
        p.sigactions = self.sigactions;
        // The child has one thread, a copy of the calling one.
        p.th.sigmask = self.th.sigmask;
        p.th.alt = self.th.alt;
        Ok(p)
    }

    // The NULL-terminated array of guest strings at addr (argv or envp). used counts their bytes and words against limit.
    fn string_array(&self, addr: u64, used: &mut u64, limit: u64) -> Result<Vec<Vec<u8>>, i64> {
        let mut out = Vec::new();
        if addr == 0 {
            return Ok(out); // Linux takes a null array as an empty one
        }
        loop {
            let at = (out.len() as u64)
                .checked_mul(crate::abi!(self, 4, 8))
                .and_then(|o| addr.checked_add(o))
                .and_then(|a| crate::abi!(self, self.mem.read_u32(a).map(u64::from), self.mem.read_u64(a)))
                .ok_or(err(ARMU_ERRNO_EFAULT))?;
            if at == 0 {
                return Ok(out);
            }
            let s = self.string_max(at, MAX_ARG_STRLEN, E2BIG)?;
            *used = used.saturating_add(s.len() as u64 + crate::abi!(self, 5, 9));
            if *used > limit {
                return Err(err(E2BIG));
            }
            out.push(s);
        }
    }

    // The errno a kernel answers before it gives up the program that execve replaces, when the files cannot be started: ENOEXEC for what binfmt_elf does not
    // take (another machine, an object file, a header table that is not usable), and ENOMEM for an image that leaves no room in guest memory. What this
    // does not see, the loader finds as it goes and the run stops by name.
    pub(crate) fn exec_refusal(&self, elf: &dyn ElfSource, interp: Option<&dyn ElfSource>) -> Option<i64> {
        let top = GUEST_LO + self.size;
        let stack_lo = top - self.stack_size();
        let errno = |(code, _): (i32, &str)| {
            err(match code {
                armuser_core::ffi::ARMU_ERR_UNMAPPED => ARMU_ERRNO_ENOMEM,
                armuser_core::ffi::ARMU_ERR_HOST => ARMU_ERRNO_EIO,
                _ => ENOEXEC,
            })
        };
        let mut low_end = crate::abi!(self, return self.arm_exec_refusal(elf, interp, stack_lo), stack_lo);
        if let Some(file) = interp {
            let image = crate::interpreter_base(file, self.size, stack_lo).and_then(|base| armuser_elf::check_from(file, base)).map_err(errno);
            match image {
                Ok(i) if i.lo >= GUEST_LO && i.hi <= stack_lo => low_end = i.lo,
                Ok(_) => return Some(err(ARMU_ERRNO_ENOMEM)),
                Err(e) => return Some(e),
            }
        }
        match crate::program_base(elf, self.size).and_then(|base| armuser_elf::check_from(elf, base)).map_err(errno) {
            Ok(i) if i.lo >= GUEST_LO && i.hi <= low_end => None,
            Ok(_) => Some(err(ARMU_ERRNO_ENOMEM)),
            Err(e) => Some(e),
        }
    }

    // Reads all of the file once, so that one that is not at hand, or ends before its size, fails while there is a program to return to.
    // Err is the errno, negated.
    fn open_program(&self, path: &[u8]) -> Result<ProgramFile, i64> {
        let mut st = ArmuHostStat::default();
        let r = self.h.stat(path, 0, &mut st);
        if r < 0 {
            return Err(r as i64);
        }
        // What a regular file needs to run is search permission as its class says (execute for the owner, the group or the others, by the file-system ids),
        // and for the privileged any execute bit; no one may execute what is not a regular file.
        if st.mode & 0o170000 != 0o100000 || !self.permits_fs(&st, 1) {
            return Err(err(ARMU_ERRNO_EACCES));
        }
        if self.h.state().busy.borrow().written(st.ino) {
            return Err(err(ETXTBSY));
        }
        let Some(len) = usize::try_from(st.size).ok().filter(|_| st.size <= self.size) else { return Err(err(ENOEXEC)) };
        let (fetch, epoch) = (&self.h.state().source.fetch, self.h.state().epoch.get());
        // The call is made again after a fetch: the fd it was asked with is read from its start.
        let hfd = match fetch.take_held(path, epoch) {
            Some(hfd) if self.h.seek(hfd, 0, ARMU_HOST_SEEK_SET) == 0 => hfd,
            held => {
                if let Some(hfd) = held {
                    self.h.close(hfd);
                }
                self.h.open(path, ARMU_HOST_O_RDONLY, 0)
            }
        };
        if hfd < 0 {
            return Err(hfd as i64);
        }
        let mut head = vec![0u8; len.min(program::PIECE)];
        let mut after = Vec::new();
        let mut got = 0usize;
        while got < len {
            let into = match head.get_mut(got..).filter(|r| !r.is_empty()) {
                Some(rest) => rest,
                None => {
                    after.resize(program::PIECE, 0);
                    let n = (len - got).min(program::PIECE);
                    after.get_mut(..n).unwrap_or_default()
                }
            };
            let r = self.h.read(hfd, into);
            if r == crate::fetch::AGAIN {
                // The contents are not at hand (host.h, "Fetch first"): the call needs the whole file, and nothing was done yet. The fd stays
                // open, so that the embedder can look the request up by it.
                fetch.file_range(0, st.size, Some(path));
                // An fd held for an earlier call that never came back is closed, unless it belongs to the host before a restore.
                if let Some((old, _)) = fetch.hold(hfd, epoch, path).filter(|&(_, at)| at == epoch) {
                    self.h.close(old);
                }
                return Err(r as i64);
            }
            if r < 0 {
                self.h.close(hfd);
                return Err(r as i64);
            }
            if r == 0 {
                break;
            }
            got += r as usize;
        }
        head.truncate(got);
        Ok(ProgramFile::new(self.h, hfd, got as u64, head))
    }

    // The file of the interpreter that PT_INTERP of an ELF file names. A bad header is ENOEXEC. Two cases the layer does not implement are limits, by
    // the text of the execve row: a path that is not absolute (a kernel resolves it against the working directory) and an interpreter that is not ET_DYN
    // (it would be loaded at its link addresses, which may lie in the stack).
    pub(crate) fn interpreter_of(&self, elf: &dyn ElfSource) -> Result<Option<ProgramFile>, Refused> {
        if crate::arm_only!(self.skip_interpreter(elf)?, !program::head(elf, 4).starts_with(b"\x7fELF")) {
            return Ok(None);
        }
        let Some(path) = program::interpreter(elf).map_err(|()| Refused::Errno(err(ENOEXEC)))? else { return Ok(None) };
        if path.first() != Some(&b'/') {
            return Err(Refused::Limit(LIMIT_RELATIVE_INTERPRETER));
        }
        let out = self.exec_path(&path).map_err(Refused::Errno)?;
        let file = self.open_program(&out).map_err(Refused::Errno)?;
        if program::headers_too_long(&file) {
            return Err(Refused::Errno(err(ENOEXEC)));
        }
        if program::head(&file, 18).get(16..18) != Some(&[3, 0][..]) {
            return Err(Refused::Limit(LIMIT_STATIC_INTERPRETER));
        }
        Ok(Some(file))
    }

    // The absolute normalized path of the program a name of the program's own (the interpreter of a script or of an ELF file) gives, against the working
    // directory, looked up as a path of the guest is, with the search permission of what it goes through checked.
    pub(crate) fn exec_path(&self, name: &[u8]) -> Result<Vec<u8>, i64> {
        let path = self.resolve_name(AT_FDCWD as i64, name)?;
        self.follows(&path, true)?;
        Ok(path)
    }

    // The file that execve of the file at path runs: that file, or the interpreter its #! line names, with the arguments that one gets. given is the name
    // execve was given. Err is the file that cannot be run, as it was named, and the negative errno.
    pub(crate) fn program_of(&mut self, path: Vec<u8>, given: &[u8], args: Vec<Vec<u8>>) -> Result<Found, (Vec<u8>, i64)> {
        // A script names its interpreter on its first line, and the interpreter runs with that line's argument, the name of the script as it was given,
        // and the arguments after the first. The interpreter may itself be a script, up to a depth of 5 as in a kernel.
        let mut args = args;
        let mut path = path;
        let mut named = given.to_vec();
        let mut file = self.open_program(&path).map_err(|e| (named.clone(), e))?;
        // The name of the script, which its interpreter is given; after the first round the interpreter is the script.
        let mut script = given.to_vec();
        let mut depth = 0;
        let mut head = program::head(&file, 256);
        while head.starts_with(b"#!") {
            if depth >= 5 {
                return Err((named, err(ARMU_ERRNO_ELOOP)));
            }
            depth += 1;
            let Some((interpreter, argument)) = shebang(&head) else { return Err((named, err(ENOEXEC))) };
            let mut rewritten = vec![interpreter.clone()];
            rewritten.extend(argument);
            rewritten.push(script);
            rewritten.extend(args.into_iter().skip(1));
            args = rewritten;
            named.clone_from(&interpreter);
            path = self.exec_path(&interpreter).map_err(|e| (named.clone(), e))?;
            file = self.open_program(&path).map_err(|e| (named.clone(), e))?;
            head = program::head(&file, 256);
            script = interpreter;
        }
        if !head.starts_with(b"\x7fELF") {
            return Err((named, err(ENOEXEC)));
        }
        Ok((path, file, args))
    }

    // Whether the file at path has a set-user-id or set-group-id bit that would give ids the process does not have. A process that may not gain
    // privileges (no_new_privs) runs such a file with its own ids, as a kernel does.
    pub(crate) fn gives_ids(&self, path: &[u8]) -> bool {
        let mut st = ArmuHostStat::default();
        let ids = identity_state::creds(self);
        !self.no_new_privs
            && self.h.stat(path, 0, &mut st) >= 0
            && ((st.mode & 0o4000 != 0 && st.uid != ids[0].eff) || (st.mode & 0o2010 == 0o2010 && st.gid != ids[1].eff))
    }

    // The file a program was loaded from: /proc/PID/exe names it, and it is busy while it runs.
    pub(crate) fn started_from(&mut self, path: &[u8]) {
        self.exe = self.real_file(path).map_or_else(|| Rc::from(path), Rc::from);
        let mut st = ArmuHostStat::default();
        self.program = (self.stat_path(path, 0, &mut st) >= 0).then(|| self.h.state().busy.borrow_mut().execute(st.ino, st.mtime_ns));
    }

    // execve: replaces the program of this process with the ELF file at the path, read through the host. The pid, the working directory, the
    // umask, the signal mask, ignored signals and the fds without close-on-exec stay.
    pub(crate) fn execve(&mut self, path_addr: u64, argv: u64, envp: u64) -> i64 {
        let path = match self.resolve_following(AT_FDCWD as i64, path_addr, true) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let given = self.string(path_addr).unwrap_or_default();
        self.execute(path, given, argv, envp)
    }

    pub(crate) fn execute(&mut self, path: Vec<u8>, given: Vec<u8>, argv: u64, envp: u64) -> i64 {
        // Linux allows a quarter of the stack limit for the strings. Each string also takes a word of the tables.
        let (mut used, limit) = (0u64, self.stack_size() / 4);
        let args = match self.string_array(argv, &mut used, limit) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let env = match self.string_array(envp, &mut used, limit) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let (path, file, args) = match self.program_of(path, &given, args) {
            Ok(found) => found,
            Err((_, e)) => return e,
        };
        let head = program::head(&file, 256);
        // The ids come from the file that runs: the interpreter of a script, whose own set-id bits a kernel ignores. A file whose bits would give ids is
        // not run: the program would run with the wrong ids and fail as if the bit were not set.
        if self.gives_ids(&path) {
            return self.limit("execve", LIMIT_SETID, "");
        }
        // The interpreter is read before the old program goes, as a kernel opens it: a missing one fails the call.
        let source: &dyn ElfSource = &file;
        if head.starts_with(b"\x7fELF") && program::headers_too_long(source) {
            return err(ENOEXEC);
        }
        let interp = match self.interpreter_of(source) {
            Ok(i) => i,
            // A header that could not be read says nothing about the file.
            Err(Refused::Errno(_)) if file.unread() => return err(ARMU_ERRNO_EIO),
            Err(Refused::Errno(e)) => return e,
            Err(Refused::Limit(text)) => return self.limit("execve", text, ""),
        };
        if !head.starts_with(b"\x7fELF") {
            return err(ENOEXEC);
        }
        let interp_source = interp.as_ref().map(|i| i as &dyn ElfSource);
        if let Some(refusal) = self.exec_refusal(source, interp_source) {
            let unread = file.unread() || interp.as_ref().is_some_and(ProgramFile::unread);
            return if unread { err(ARMU_ERRNO_EIO) } else { refusal };
        }
        let fresh = if self.vforked == Vforked::Borrows {
            let Ok(fresh) = Proc::bare(self.h, self.size, self.uid, self.gid, self.code_chunk_insns) else { return err(ARMU_ERRNO_ENOMEM) };
            // The borrowed space is the parent's, in its architecture: the program that replaces it is checked against that.
            #[cfg(feature = "aarch32")]
            let fresh = {
                let mut fresh = fresh;
                if let Err(e) = self.inherit_abi(&mut fresh) {
                    return e;
                }
                fresh
            };
            Some(fresh)
        } else {
            None
        };
        self.profile_flush(true);
        self.profile_sync();
        // The locks of the old program are handed on, under the key of the space they are in.
        self.process_leaves();
        self.space = self.h.state().new_space();
        // The mappings of the old program go with its space, unless it is the parent's, which a borrowing child hands back.
        let detached = if fresh.is_none() { self.mem.objects_in(0, u64::MAX) } else { Vec::new() };
        self.h.state().ipc.borrow_mut().forget_waiters(self.pid);
        if let Some(mut fresh) = fresh {
            self.swap_space(&mut fresh);
            self.lent = Some(fresh);
        }
        // From here the old program is gone: a failure cannot return to it.
        let closing: Vec<Rc<File>> = self.fds.iter().filter(|fd| fd.cloexec).filter_map(|fd| fd.file.clone()).collect();
        for f in closing {
            self.release_locks(&f);
        }
        for fd in self.fds.iter_mut().filter(|fd| fd.cloexec) {
            *fd = Fd::default();
        }
        self.h.state().flight.loosen();
        for action in self.sigactions.iter_mut() {
            // A handler does not survive its program: the signal goes back to its default. An ignored signal stays ignored.
            if action.get(..8) != Some(&1u64.to_le_bytes()[..]) {
                *action = [0; 32];
            }
        }
        self.maps.clear();
        self.shared.clear();
        self.shared_ro.clear();
        self.filed.clear();
        self.dontfork.clear();
        self.wipefork.clear();
        // The hooks see the thread that calls under the tid it has, which the next call takes away (the pid): the signals queued for it go with it.
        hooks::exec(self);
        self.execed_by = Some(self.th.tid);
        self.clone_child = false; // the program that starts ends with SIGCHLD
        self.only_this_thread();
        self.core.reset();
        self.core.invalidate(self.lo(), GUEST_LO + self.size - self.lo());
        let loaded = self.exec(source, interp_source, &args, &env, Some(&given));
        if let Err((code, why)) = loaded {
            if !file.unread() && !interp.as_ref().is_some_and(ProgramFile::unread) {
                // The code says whose failure it was: a page source that failed is the host's, no frames is memory, and what is left (a program
                // that does not fit) is a limit the layer has.
                let reason = if code == ARMU_ERR_NOMEM {
                    self.h.state().source.failure().map_or(ARMU_STOP_MEMORY, |(reason, _)| reason)
                } else {
                    ARMU_STOP_UNIMPLEMENTED
                };
                return self.stop(reason, &format!("execve of {}: {}", String::from_utf8_lossy(&path), why));
            }
            // Linux, with no program to return to, kills the process. The call is not made again, so a fetch the host asked for must not stay
            // pending.
            let _ = self.h.state().source.fetch.take_file();
            self.after = After::Exit(11); // SIGSEGV
        } else {
            self.execed = true;
            self.started_from(&path);
        }
        // The old program is gone, whether or not the new one was loaded.
        self.segments_detached(&detached);
        // The parent of a vfork goes on once the call is over.
        if self.vforked != Vforked::No {
            self.vforked = Vforked::No;
            self.vfork_over = true;
        }
        0
    }
}

const ROBUST_NOT_AT_HAND: &str = "the end of a process whose robust list is not at hand (linux.h, \"Fetch\")";

// Sends the parent the SIGCHLD of a child that exited, and returns whether it keeps the zombie: a parent that ignores SIGCHLD, or set
// SA_NOCLDWAIT, does not wait for its children.
fn tell(parent: &mut Proc, z: &Zombie) -> bool {
    let killed = z.wstatus & 0x7f != 0;
    // si_code is CLD_KILLED or CLD_EXITED.
    // The siginfo of a child: its pid, its real user and its status, as si_pid, si_uid and si_status.
    let (code, status) = if killed { (2, (z.wstatus & 0x7f) as u32) } else { (1, ((z.wstatus >> 8) & 0xff) as u32) };
    let mut tail = [0u8; 16];
    tail[0..4].copy_from_slice(&(z.pid as u32).to_le_bytes());
    tail[4..8].copy_from_slice(&z.ids[0].real.to_le_bytes());
    tail[8..12].copy_from_slice(&status.to_le_bytes());
    if z.clone_child {
        return true;
    }
    parent.post_tail(SIGCHLD, code, tail);
    let [handler, flags, ..] = parent.sigaction(SIGCHLD);
    handler != 1 && flags & SA_NOCLDWAIT == 0
}

impl ArmuLinux {
    // The thread `by` of the process at index i ran execve, which ends every other thread and gives the caller the pid as its tid.
    pub(crate) fn parent_execed(&mut self, i: usize, by: i64) {
        let Some(pid) = self.procs.get(i).map(|p| p.pid) else { return };
        self.parent_thread_left(i, |maker| maker != by && maker != NO_PARENT, pid);
        for child in self.procs.iter_mut().filter(|c| c.ppid == pid && c.maker == by) {
            child.maker = pid;
        }
    }

    // Threads of the process at index i go, those `left` picks by tid: the children they made take heir for their maker, and each gets the signals
    // that its threads asked for with PR_SET_PDEATHSIG, when the parent may signal it.
    pub(crate) fn parent_thread_left(&mut self, i: usize, left: impl Fn(i64) -> bool, heir: i64) {
        let Some(parent) = self.procs.get(i) else { return };
        let (pid, uid) = (parent.pid, identity_state::creds(parent)[0].real);
        for k in 0..self.procs.len() {
            let Some(child) = self.procs.get(k).filter(|c| c.ppid == pid && left(c.maker)) else { continue };
            let asked = child.each_thread().fold(0u64, |all, t| all | 1u64.checked_shl(u32::from(t.pdeathsig).wrapping_sub(1)).unwrap_or(0));
            let allowed = self.procs.get(i).is_some_and(|parent| identity_state::may_signal(parent, child));
            if let Some(child) = self.procs.get_mut(k) {
                child.maker = heir;
                for sig in (1..=64u64).filter(|sig| allowed && asked >> (sig - 1) & 1 != 0) {
                    child.post_user(sig, 0, pid as u32, uid); // SI_USER
                }
            }
        }
    }

    // Ends the process at index i with a wait status: its files close and its machine goes. Its parent can wait for the status. Its children lose
    // their parent, and nobody waits for them. The exit of the initial process ends the run and drops every other process.
    pub(crate) fn exit(&mut self, i: usize, wstatus: i32) {
        // No worker runs a cpu that the end of the process frees (workers.rs).
        self.quiesce();
        // An exit changes what the others wait for: pipe ends close and a zombie appears. Their turns count again from none.
        self.waiting = 0;
        let detail = self.detail.take();
        // The initial process is the first, with the pid of its program or of the core the run started from.
        let first = self.procs.first().map_or(FIRST_PID, |p| p.pid);
        for p in self.procs.iter_mut().enumerate().filter(|(k, _)| i == 0 || *k == i).map(|(_, p)| p) {
            p.profile_flush(true);
        }
        if i == 0 {
            // The other processes go with the run: only a file keeps what the walk marks.
            let mut unmarked = false;
            if let Some(p) = self.procs.first_mut().filter(|p| p.mem.shows_files()) {
                unmarked = p.mem.framed() && !p.lists_at_hand();
                if !unmarked {
                    p.process_leaves();
                }
            }
            self.end_of_files();
            self.procs.truncate(1);
            self.zombies.clear();
            self.cur = 0;
            // What the mappings stored did not reach its file: the run has no status to report.
            let unopened = self.state.stale.take();
            let lost = self.state.lost_write.take();
            if let Some(why) = unopened.filter(|_| lost) {
                return self.stop(crate::ARMU_STOP_UNIMPLEMENTED, why);
            }
            if lost {
                return self.stop(crate::ARMU_STOP_HOST, crate::shared_file::LOST_WRITE);
            }
            if unmarked {
                return self.stop(crate::ARMU_STOP_UNIMPLEMENTED, ROBUST_NOT_AT_HAND);
            }
            if wstatus & 0x7f != 0 {
                let fault = detail.map_or(String::new(), |d| format!(" ({})", d));
                self.set_message(&format!("the program was killed by signal {}{}", wstatus & 0x7f, fault));
                self.signal = wstatus & 0x7f;
                self.core_dumped = wstatus & 0x80 != 0;
                self.ended_pid = first;
                self.result = ARMU_LINUX_SIGNAL;
                return;
            }
            self.status = (wstatus >> 8) & 0xff;
            self.result = ARMU_LINUX_EXIT;
            return;
        }
        if i >= self.procs.len() {
            return;
        }
        self.parent_thread_left(i, |_| true, NO_PARENT);
        let mut gone = self.procs.remove(i);
        gone.h.state().flight.loosen();
        if gone.walks_at_end() {
            if gone.mem.framed() && !gone.lists_at_hand() {
                self.stop(ARMU_STOP_UNIMPLEMENTED, ROBUST_NOT_AT_HAND);
            }
            gone.world =
                crate::procfs::World { peers: std::mem::take(&mut self.procs), zombies: std::mem::take(&mut self.zombies), next_pid: self.next_pid };
            gone.process_leaves();
            let world = std::mem::take(&mut gone.world);
            (self.procs, self.zombies) = (world.peers, world.zombies);
        }
        hooks::exit(&mut gone, wstatus);
        let detached = if gone.vforked == Vforked::Borrows { Vec::new() } else { gone.mem.objects_in(0, u64::MAX) };
        let ended = (gone.pid, gone.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0) / 1_000_000_000);
        let (pid, ppid, pgid, sid, ran) = (gone.pid, gone.ppid, gone.pgid, gone.sid, gone.cpu_ns.saturating_add(gone.children_cpu_ns));
        let ids = identity_state::creds(&gone);
        let comm = gone.th.comm;
        let clone_child = gone.clone_child;
        let (started_ns, children_cpu_ns) = (gone.started_ns, gone.children_cpu_ns);
        let peak = gone.mem.peak_bytes().max(gone.children_peak);
        let freed = gone.h.state().locks.borrow_mut().release_process(pid);
        gone.h.state().release(freed);
        gone.h.state().shared_maps.borrow_mut().release_process(pid);
        // The parent of a vfork gets its address space back, or only its turn when the child had a copy.
        match gone.vforked {
            Vforked::Borrows => self.vfork_done(pid, Some(gone)),
            Vforked::Copied => {
                drop(gone);
                self.vfork_done(pid, None);
            }
            Vforked::No => drop(gone),
        }
        {
            let mut ipc = self.state.ipc.borrow_mut();
            ipc.forget_waiters(ended.0);
            ipc.stamp_segments(&detached, ended.0, ended.1, false);
            ipc.sweep_segments();
        }
        if self.state.lost_write.take() {
            return self.stop(crate::ARMU_STOP_HOST, crate::shared_file::LOST_WRITE);
        }
        if i < self.cur {
            self.cur -= 1;
        } else if self.cur >= self.procs.len() {
            self.cur = 0;
        }
        self.calls = 0;
        // The children go to the nearest ancestor that is a child subreaper (PR_SET_CHILD_SUBREAPER), or lose their parent.
        let mut reaper = ppid;
        let heir = loop {
            let Some(p) = self.procs.iter().find(|p| p.pid == reaper) else { break NO_PARENT };
            if p.identity.subreaper {
                break p.pid;
            }
            reaper = p.ppid;
        };
        // A new parent is told of the end of every child.
        for p in self.procs.iter_mut().filter(|p| p.ppid == pid) {
            p.ppid = heir;
            p.clone_child = false;
        }
        self.zombies.retain(|z| z.ppid != pid || heir != NO_PARENT);
        // A zombie that passes to a subreaper is a child of it that exited.
        if let Some(p) = self.procs.iter_mut().find(|p| p.pid == heir) {
            self.zombies.retain_mut(|z| {
                if z.ppid != pid {
                    return true;
                }
                (z.ppid, z.clone_child) = (heir, false);
                tell(p, z)
            });
        }
        let Some(parent) = self.procs.iter_mut().find(|p| p.pid == ppid) else { return };
        let zombie = Zombie { pid, clone_child, ppid, pgid, sid, wstatus, ids, started_ns, cpu_ns: ran, children_cpu_ns, peak, comm };
        if tell(parent, &zombie) {
            self.zombies.push(zombie);
        }
        // A zombie has a live parent and is no live process, and the initial process stays the first.
        debug_assert!(self.zombies.iter().all(|z| self.procs.iter().any(|p| p.pid == z.ppid) && self.procs.iter().all(|p| p.pid != z.pid)));
        debug_assert!(self.procs.first().is_some_and(|p| p.pid == first));
    }

    // Acts on one signal that is pending and not blocked for the current thread: one sent to the thread, or one sent to its process, which the first
    // thread to come by with the signal unblocked takes. Returns whether the process list or the run changed, so that the scheduler looks again
    // before it runs anything.
    pub(crate) fn deliver(&mut self) -> bool {
        let cur = self.cur;
        let changed = self.deliver_one();
        // The frame of a handler is written by the layer for no call and no instruction: its pages are not charged to whatever runs next.
        if let Some(p) = self.procs.get_mut(cur) {
            p.record_loader_touches();
        }
        changed
    }
    fn deliver_one(&mut self) -> bool {
        let Some(p) = self.procs.get_mut(self.cur) else { return false };
        // The order is the one rt_sigtimedwait and a signalfd take signals in: the thread's own before the process's.
        let open = !p.th.sigmask | UNBLOCKABLE;
        // The frame of a handler needs its pages first: the signal stays pending, and the step ends asking for them.
        if p.mem.framed() && sigevents_state::next(p, open).is_some_and(|sig| matches!(p.arrives(sig), Arrival::Handler) && !p.frame_at_hand(sig)) {
            return true;
        }
        // So does the walk of the robust lists, for a signal that ends the process.
        if p.mem.framed() && sigevents_state::next(p, open).is_some_and(|sig| matches!(p.arrives(sig), Arrival::Kills) && !p.lists_at_hand()) {
            return true;
        }
        let Some((sig, sigevents_state::Instance { info: [code, pid, status], tail })) = sigevents_state::take(p, open) else { return false };
        let info = SigInfo { code: code as i32, pid, status, tail, fault: None };
        // Some(signal): the process ends as that signal ends it. A handler whose frame does not fit the stack ends it as SIGSEGV.
        let ends = match p.arrives(sig) {
            Arrival::Ignored => return true,
            Arrival::Kills => Ok(Some(sig)),
            Arrival::Handler => p.enter_handler(sig, &info).map(|entered| if entered { None } else { Some(11) }),
            Arrival::Unimplemented(why) => Err(why),
        };
        match ends {
            Ok(None) => {}
            Ok(Some(by)) => self.exit(self.cur, by as i32),
            Err(why) => self.stop(ARMU_STOP_UNIMPLEMENTED, &why),
        }
        true
    }

    // The child of a vfork has execed or exited: its parent goes on, and with space (what the child held of the parent's address space) gets that back.
    pub(crate) fn vfork_done(&mut self, child: i64, space: Option<Box<Proc>>) {
        let Some(i) = self.procs.iter().position(|p| p.each_thread().any(|t| t.wait == Wait::Vfork { child })) else { return };
        if let Some(mut s) = space {
            let Some(parent) = self.procs.get_mut(i) else { return };
            parent.swap_space(&mut s);
            parent.core.copy_registers(&s.core);
            // The parent has its machine back before the run stops: the head pointers of the run name it. What it got back is checked, not what it gave.
            let shared = parent.shares_memory();
            if shared {
                return self.stop(ARMU_STOP_UNIMPLEMENTED, &table::limit("clone", "of a process with a shared mapping", ""));
            }
        }
        if let Some(t) = self.procs.get_mut(i).and_then(|p| p.each_thread_mut().find(|t| t.wait == Wait::Vfork { child })) {
            t.done = Some(child);
        }
        self.waiting = 0;
    }

    // The system calls that concern more than the calling process. Returns the result and how the call leaves the caller.
    pub(crate) fn kernel(&mut self, name: &str, a: [u64; 6]) -> (i64, After) {
        let me = self.procs.get(self.cur).map_or(0, |p| p.pid);
        let stop = |this: &mut ArmuLinux, why: String| {
            this.stop(ARMU_STOP_UNIMPLEMENTED, &why);
            (0, After::Return)
        };
        match name {
            // "clone_wide" is clone3's way in: only clone3 carries flags above bit 31. The legacy call takes 32 bits and a kernel ignores the rest.
            "clone" | "clone_wide" => {
                let mut a = a;
                if name == "clone" {
                    // The legacy call passes the pidfd where the tid of CLONE_PARENT_SETTID goes.
                    (a[0], a[5]) = (a[0] & 0xffff_ffff, a[2]);
                }
                let pidfd = a[0] & CLONE_PIDFD != 0;
                // A pidfd of a thread is one of a newer kernel than the one reported, as for pidfd_open.
                let clash = a[0] & (CLONE_DETACHED | CLONE_THREAD) != 0 || (a[0] & CLONE_PARENT_SETTID != 0 && a[5] == a[2]);
                if pidfd && clash {
                    return (err(ARMU_ERRNO_EINVAL), After::Return);
                }
                // The low byte is the signal the parent gets at the exit. fork is SIGCHLD alone, vfork adds CLONE_VM and CLONE_VFORK: the child of
                // a vfork runs on the address space of its parent, which waits until the child execs or exits. A parent with other threads cannot
                // lend it: its child gets a copy, and it waits all the same.
                if a[0] & CLONE_THREAD != 0 {
                    // CLONE_CLEAR_SIGHAND resets handlers a thread shares with the others, which no kernel allows.
                    if a[0] & CLONE_CLEAR_SIGHAND != 0 {
                        return (err(ARMU_ERRNO_EINVAL), After::Return);
                    }
                    return self.clone_thread(a);
                }
                // The child of CLONE_CLEAR_SIGHAND starts with the default action for every handler, and keeps the signals that are ignored. It cannot
                // share the handlers of its parent as well.
                let clear = a[0] & CLONE_CLEAR_SIGHAND != 0;
                if clear && a[0] & CLONE_SIGHAND != 0 {
                    return (err(ARMU_ERRNO_EINVAL), After::Return);
                }
                // The child of a fork may ask for its tid at an address of its own memory, and for the word to be cleared when it exits.
                let tid_flags = a[0] & (CLONE_CHILD_SETTID | CLONE_CHILD_CLEARTID);
                let kind = a[0] & !(CSIGNAL | CLONE_PIDFD | tid_flags | CLONE_CLEAR_SIGHAND);
                if let Some(why) = table::arg("clone", "flags").and_then(|f| f.refuse("clone", a[0] & !(CSIGNAL | CLONE_CLEAR_SIGHAND))) {
                    return stop(self, why);
                }
                if !matches!(a[0] & CSIGNAL, 0 | SIGCHLD) || (kind != 0 && kind != CLONE_VM | CLONE_VFORK) {
                    return stop(self, table::limit("clone", "only fork, vfork and threads", &format!("flags 0x{:x}", a[0])));
                }
                // Children nobody waited for count too, so a loop of forks cannot grow the list without end.
                if self.procs.len() + self.zombies.len() >= MAX_PROCS {
                    return (err(ARMU_ERRNO_EAGAIN), After::Return);
                }
                let Some(parent) = self.procs.get(self.cur) else { return (err(ARMU_ERRNO_EAGAIN), After::Return) };
                if parent.shares_memory() {
                    return stop(self, table::limit("clone", "of a process with a shared mapping", ""));
                }
                // What the pidfd needs is checked before there is a child: a free descriptor and a word that can be written.
                if pidfd {
                    let Some(parent) = self.procs.get_mut(self.cur) else { return (err(ARMU_ERRNO_EAGAIN), After::Return) };
                    if !parent.has_free_fd() {
                        return (err(ARMU_ERRNO_EMFILE), After::Return);
                    }
                    if parent.mem.read_vec(a[5], 4).and_then(|old| parent.put(a[5], old.as_slice())).is_none() {
                        return (err(ARMU_ERRNO_EFAULT), After::Return);
                    }
                }
                let Some(parent) = self.procs.get(self.cur) else { return (err(ARMU_ERRNO_EAGAIN), After::Return) };
                let vfork = kind == CLONE_VM | CLONE_VFORK;
                let lend = vfork && parent.threads() == 1;
                let mut child = match parent.snapshot(!lend) {
                    Ok(c) => c,
                    Err(e) => return (e, After::Return),
                };
                let attached = if lend { Vec::new() } else { parent.mem.objects_in(0, u64::MAX) };
                if !attached.is_empty() {
                    let now = parent.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0) / 1_000_000_000;
                    parent.h.state().ipc.borrow_mut().stamp_segments(&attached, parent.pid, now, true);
                }
                child.pid = self.next_pid;
                parent.h.state().shared_maps.borrow_mut().fork(parent.pid, child.pid);
                child.th.tid = child.pid;
                child.ppid = me;
                child.maker = parent.th.tid;
                child.clone_child = a[0] & CSIGNAL == 0;
                // The groups copy what a child inherits of their state, or refuse the fork by name.
                if let Err(why) = hooks::fork(parent, &mut child) {
                    return stop(self, why);
                }
                if clear {
                    for action in child.sigactions.iter_mut() {
                        if action.get(..8) != Some(&1u64.to_le_bytes()[..]) {
                            *action = [0; 32];
                        }
                    }
                }
                self.next_pid = self.next_pid.saturating_add(1);
                // After the copy, so that the child has neither the descriptor nor its number; before the memory is lent, which a vfork child reads.
                if pidfd {
                    let Some(parent) = self.procs.get_mut(self.cur) else { return (err(ARMU_ERRNO_EAGAIN), After::Return) };
                    let fd = handles_state::open_pidfd(parent, child.pid, false, 0);
                    let _ = parent.put(a[5], &(fd as u32).to_le_bytes());
                }
                // The child that borrows takes the memory and the cpu of its parent, which goes on with an empty space and its own registers.
                if lend {
                    let Some(parent) = self.procs.get_mut(self.cur) else { return (err(ARMU_ERRNO_EAGAIN), After::Return) };
                    parent.swap_space(&mut child);
                    parent.core.copy_registers(&child.core);
                    child.vforked = Vforked::Borrows;
                } else if vfork {
                    child.vforked = Vforked::Copied;
                }
                if tid_flags & CLONE_CHILD_SETTID != 0 {
                    let _ = child.put(a[4], &(child.pid as u32).to_le_bytes()); // Linux ignores a failure of this store
                }
                if tid_flags & CLONE_CHILD_CLEARTID != 0 {
                    child.th.clear_tid = a[4];
                }
                #[cfg(feature = "aarch32")]
                child.finish_fork_registers(a[1]);
                #[cfg(not(feature = "aarch32"))]
                {
                    if a[1] != 0 {
                        child.core.set_sp(a[1]);
                    }
                    child.core.set_x(0, 0);
                }
                let pid = child.pid;
                self.procs.push(child);
                #[cfg(armuser_sched_trace)]
                self.trace(crate::trace::NEW, &[pid as u32, 1]);
                if vfork {
                    let Some(parent) = self.procs.get_mut(self.cur) else { return (pid, After::Return) };
                    (parent.th.wait, parent.th.deadline, parent.th.done) = (Wait::Vfork { child: pid }, None, None);
                    return (0, After::Block);
                }
                (pid, After::Return)
            }
            // clone3: clone with its arguments in a struct, and a stack as its lowest address and its size. The call is translated to clone.
            "clone3" => {
                let Some(p) = self.procs.get(self.cur) else { return (err(ARMU_ERRNO_EFAULT), After::Return) };
                if a[1] < 64 {
                    return (err(ARMU_ERRNO_EINVAL), After::Return);
                }
                if a[1] > PAGE {
                    return (err(E2BIG), After::Return);
                }
                // The struct has 11 words (VER2). Bytes of a longer one past them must be zero, so that a newer program does not ask for what is not here.
                let Some(raw) = p.mem.read_vec(a[0], a[1]) else { return (err(ARMU_ERRNO_EFAULT), After::Return) };
                if raw.as_slice().iter().skip(88).any(|&b| b != 0) {
                    return (err(E2BIG), After::Return);
                }
                let mut w = [0u64; 11];
                for (d, c) in w.iter_mut().zip(raw.as_slice().as_chunks::<8>().0) {
                    *d = u64::from_le_bytes(*c);
                }
                let [flags, pidfd, child_tid, parent_tid, exit_signal, stack, stack_size, tls, set_tid, set_tid_size, _cgroup] = w;
                if flags & CSIGNAL != 0 || exit_signal > CSIGNAL || (stack == 0) != (stack_size == 0) {
                    return (err(ARMU_ERRNO_EINVAL), After::Return);
                }
                // A thread, and a child of the caller's parent, send no signal of their own when they exit: clone3, which has a field for the
                // signal, refuses one for them, where clone ignores the low byte of its flags.
                if flags & (CLONE_THREAD | CLONE_PARENT) != 0 && exit_signal != 0 {
                    return (err(ARMU_ERRNO_EINVAL), After::Return);
                }
                if set_tid_size != 0 || set_tid != 0 {
                    return stop(self, table::limit("clone3", "with set_tid", ""));
                }
                self.kernel("clone_wide", [flags | exit_signal, stack.wrapping_add(stack_size), parent_tid, tls, child_tid, pidfd])
            }
            // Process groups and sessions. A process group is named by the pid of its leader; wait4 for a group stays a limit of its row.
            "getpgid" | "getsid" => {
                let pid = a[0] as i32 as i64;
                let target = if pid == 0 { Some(me) } else { Some(pid) };
                match self.procs.iter().find(|p| Some(p.pid) == target) {
                    Some(p) => (if name == "getpgid" { p.pgid } else { p.sid }, After::Return),
                    // A child that exited and was not waited for is in the table of a kernel until then.
                    None => match self.zombies.iter().find(|z| Some(z.pid) == target) {
                        Some(z) => (if name == "getpgid" { z.pgid } else { z.sid }, After::Return),
                        None => (err(ESRCH), After::Return),
                    },
                }
            }
            "setsid" => {
                // A process that leads a group cannot start a session, since its group would then belong to two.
                if self.procs.iter().any(|p| p.pgid == me) {
                    return (err(ARMU_ERRNO_EPERM), After::Return);
                }
                if let Some(p) = self.procs.get_mut(self.cur) {
                    (p.pgid, p.sid) = (me, me);
                }
                (me, After::Return)
            }
            "setpgid" => {
                let (pid, pgid) = (a[0] as i32 as i64, a[1] as i32 as i64);
                let target = if pid == 0 { me } else { pid };
                let group = if pgid == 0 { target } else { pgid };
                if pgid < 0 {
                    return (err(ARMU_ERRNO_EINVAL), After::Return);
                }
                let Some(caller) = self.procs.get(self.cur).map(|p| p.sid) else { return (err(ESRCH), After::Return) };
                // The caller or one of its children, in this order of checks.
                let Some(t) = self.procs.iter().find(|p| p.pid == target && (p.pid == me || p.ppid == me)) else {
                    return (err(ESRCH), After::Return);
                };
                if t.pid != me && t.sid != caller {
                    return (err(ARMU_ERRNO_EPERM), After::Return);
                }
                if t.pid != me && t.execed {
                    return (err(ARMU_ERRNO_EACCES), After::Return);
                }
                if t.sid == t.pid {
                    return (err(ARMU_ERRNO_EPERM), After::Return);
                }
                if group != t.pid && !self.procs.iter().any(|p| p.pgid == group && p.sid == caller) {
                    return (err(ARMU_ERRNO_EPERM), After::Return);
                }
                if let Some(t) = self.procs.iter_mut().find(|p| p.pid == target) {
                    t.pgid = group;
                }
                (0, After::Return)
            }
            "wait4" => {
                let pid = a[0] as i32 as i64; // pid_t is an int: the upper half of the register does not count
                let a = [a[0], a[1], u64::from(a[2] as u32), a[3], a[4], a[5]];
                if a[2] & !(WNOHANG | WSTOPPED | WCONTINUED | WNOTHREAD | WALL | WCLONE) != 0 {
                    return (err(ARMU_ERRNO_EINVAL), After::Return);
                }
                if let Some(why) = table::arg("wait4", "options").and_then(|o| o.refuse("wait4", a[2])) {
                    return stop(self, why);
                }
                // The one number whose group has no number of its own.
                if a[0] as i32 == i32::MIN {
                    return (err(ESRCH), After::Return);
                }
                // 0 is any child in the caller's process group, which setpgid and setsid may have left, and a number below -1 the group of that number.
                let group = match pid {
                    0 => self.procs.get(self.cur).map(|p| p.pgid),
                    p if p < -1 => Some(-p),
                    _ => None,
                };
                let asked = Waited { pid: if pid > 0 { pid } else { -1 }, group, options: a[2] | WEXITED };
                self.wait(me, asked, |p, z| {
                    (a[1] == 0 || p.put(a[1], &z.wstatus.to_le_bytes()).is_some()) && (a[3] == 0 || p.put_rusage(a[3], z.cpu_ns, z.peak))
                })
            }
            "waitid" => {
                // idtype and options are ints.
                let a = [u64::from(a[0] as u32), a[1], a[2], u64::from(a[3] as u32), a[4], a[5]];
                // An options value with none of WEXITED, WSTOPPED and WCONTINUED waits for nothing (waitid(2)), whatever the other arguments are.
                if a[3] & (WEXITED | WSTOPPED | WCONTINUED) == 0
                    || a[3] & !(WNOHANG | WSTOPPED | WEXITED | WCONTINUED | WNOWAIT | WNOTHREAD | WALL | WCLONE) != 0
                    || a[0] > 3
                {
                    return (err(ARMU_ERRNO_EINVAL), After::Return);
                }
                if let Some(why) = table::arg("waitid", "options").and_then(|x| x.refuse("waitid", a[3])) {
                    return stop(self, why);
                }
                // P_PID names one child (an id of 0 or less is none), P_PGID a process group (0 is the caller's), P_PIDFD the process of a pidfd.
                let id = a[1] as i32 as i64;
                let Some(caller) = self.procs.get(self.cur) else { return (err(ESRCH), After::Return) };
                let nonblock = a[0] == 3 && hooks::pidfd_nonblock(caller, id);
                let options = if nonblock { a[3] | WNOHANG } else { a[3] };
                let (pid, group) = match a[0] {
                    1 if id <= 0 => return (err(ARMU_ERRNO_EINVAL), After::Return),
                    1 => (id, None),
                    2 if id < 0 => return (err(ARMU_ERRNO_EINVAL), After::Return),
                    2 => (-1, Some(if id == 0 { caller.pgid } else { id })),
                    3 => match hooks::pidfd_pid(caller, id) {
                        Ok(pid) => (pid, None),
                        Err(e) => return (e, After::Return),
                    },
                    _ => (-1, None),
                };
                let info = |_p: &Proc, z: &Zombie| {
                    // siginfo_t: si_signo, si_errno, si_code (CLD_EXITED 1, CLD_KILLED 2), then si_pid, si_uid and si_status at 16.
                    let mut k = [0u8; 128];
                    let killed = z.wstatus & 0x7f != 0;
                    let words = [
                        SIGCHLD as u32,
                        0,
                        if killed { 2 } else { 1 },
                        0,
                        z.pid as u32,
                        z.ids[0].real,
                        (if killed { z.wstatus & 0x7f } else { (z.wstatus >> 8) & 0xff }) as u32,
                    ];
                    for (d, w) in k.as_chunks_mut::<4>().0.iter_mut().zip(words) {
                        d.copy_from_slice(&w.to_le_bytes());
                    }
                    crate::abi!(_p, crate::a32::layout::wait_info(k), k)
                };
                let (r, after) = self.wait(me, Waited { pid, group, options }, |p, z| {
                    (a[2] == 0 || p.put(a[2], &info(p, z)).is_some()) && (a[4] == 0 || p.put_rusage(a[4], z.cpu_ns, z.peak))
                });
                if r == 0 && matches!(after, After::Return) {
                    // No child to report yet: Linux zeroes si_signo and si_pid, then answers EAGAIN to a pidfd that does not block unless WNOHANG asked.
                    if a[2] != 0 && !self.procs.get_mut(self.cur).is_some_and(|p| p.put(a[2], &[0u8; 128]).is_some()) {
                        return (err(ARMU_ERRNO_EFAULT), After::Return);
                    }
                    return (if nonblock && a[3] & WNOHANG == 0 { err(ARMU_ERRNO_EAGAIN) } else { 0 }, After::Return);
                }
                (if r > 0 { 0 } else { r }, after)
            }
            "sched_getparam"
            | "sched_getscheduler"
            | "sched_getaffinity"
            | "sched_setparam"
            | "sched_setscheduler"
            | "sched_setaffinity"
            | "sched_rr_get_interval"
            | "sched_getattr"
            | "sched_setattr" => self.scheduled(name, a, a[0] as i32 as i64),
            "ioprio_get" | "ioprio_set" => self.scheduled(name, a, if a[0] as i32 == 1 { a[1] as i32 as i64 } else { 0 }),
            // The ids of the processes and of their threads are the ones a capability query can name.
            "capget" => {
                let live: Vec<(i64, [u64; 3])> = self
                    .procs
                    .iter()
                    .flat_map(|p| std::iter::once(p.pid).chain(p.each_thread().map(|t| t.tid)).map(|id| (id, identity_state::capabilities(p))))
                    .collect();
                match self.procs.get_mut(self.cur) {
                    Some(p) => (p.capget(a[0], a[1], &live), After::Return),
                    None => (err(ESRCH), After::Return),
                }
            }
            "kill" => {
                let (pid, sig) = (a[0] as i32 as i64, a[1] as u32 as u64);
                if pid <= 0 {
                    return self.kill_many(me, pid, sig);
                }
                // The number of a thread that is not the leader names its process too: a kernel finds the thread and signals its thread group.
                let Some(i) =
                    self.procs.iter().position(|p| p.pid == pid).or_else(|| self.procs.iter().position(|p| p.each_thread().any(|t| t.tid == pid)))
                else {
                    // A child that exited and was not waited for still takes signals, without effect.
                    if !self.zombies.iter().any(|z| z.pid == pid) {
                        return (err(ESRCH), After::Return);
                    }
                    return (if sig > 64 { err(ARMU_ERRNO_EINVAL) } else { 0 }, After::Return);
                };
                // The signal number is checked once the target is found, before the permission: a target that does not exist is ESRCH.
                if sig > 64 {
                    return (err(ARMU_ERRNO_EINVAL), After::Return);
                }
                let sender = self.procs.get(self.cur).map_or(0, |p| identity_state::creds(p)[0].real);
                if !self.procs.get(self.cur).zip(self.procs.get(i)).is_some_and(|(s, t)| identity_state::may_signal(s, t)) {
                    return (err(ARMU_ERRNO_EPERM), After::Return);
                }
                if sig == 0 {
                    return (0, After::Return);
                }
                if let Some(p) = self.procs.get_mut(i) {
                    p.post_user(sig, 0, me as u32, sender); // SI_USER
                }
                // The turn of the sender ends, so that the other process acts on the signal before the sender does anything more to it: a process
                // that waits in a system call is interrupted even if the sender goes on to give it what it waits for.
                if i != self.cur {
                    self.calls = CALLS_PER_TURN;
                }
                (0, After::Return)
            }
            "tkill" => (self.thread_kill(-1, a[0] as i32 as i64, a[1] as u32 as u64), After::Return),
            "tgkill" => (self.thread_kill((a[0] as i32 as i64).max(0), a[1] as i32 as i64, a[2] as u32 as u64), After::Return),
            // The calls of the groups that keep state of their own (calls/hooks.rs).
            _ => match hooks::kernel(self, name, a) {
                Some(answer) => answer,
                None => stop(self, format!("unimplemented system call {}", name)),
            },
        }
    }

    // kill of pid 0 (the group of the caller), of a pid below -1 (the group of that number) or of -1 (every process but init and the caller's own). A kernel
    // signals each process it may and answers 0 if there was one, else EPERM when none could be signaled (not for -1, which answers 0 whenever there is a target), ESRCH when there is none.
    // An exited child that was not waited for takes the signal without effect, as it does for a pid.
    fn kill_many(&mut self, me: i64, pid: i64, sig: u64) -> (i64, After) {
        let Some(caller) = self.procs.get(self.cur) else { return (err(ESRCH), After::Return) };
        let group = if pid == 0 { caller.pgid } else { -pid };
        let wanted = |id: i64, pgid: i64| if pid == -1 { id > 1 && id != me } else { pgid == group };
        let targets: Vec<usize> = (0..self.procs.len()).filter(|&i| self.procs.get(i).is_some_and(|p| wanted(p.pid, p.pgid))).collect();
        let mut answer = if self.zombies.iter().any(|z| wanted(z.pid, z.pgid)) { 0 } else { err(ESRCH) };
        if sig > 64 {
            return (if targets.is_empty() && answer != 0 { answer } else { err(ARMU_ERRNO_EINVAL) }, After::Return);
        }
        let sender = identity_state::creds(caller)[0].real;
        for &i in &targets {
            let allowed = self.procs.get(self.cur).zip(self.procs.get(i)).is_some_and(|(s, t)| identity_state::may_signal(s, t));
            if !allowed {
                if answer != 0 {
                    answer = if pid == -1 { 0 } else { err(ARMU_ERRNO_EPERM) };
                }
                continue;
            }
            answer = 0;
            if sig != 0 {
                if let Some(p) = self.procs.get_mut(i) {
                    p.post_user(sig, 0, me as u32, sender); // SI_USER
                }
            }
        }
        // The turn of the sender ends, so that the others act on the signal first (as for a single process).
        if sig != 0 && targets.iter().any(|&i| i != self.cur) {
            self.calls = CALLS_PER_TURN;
        }
        (answer, After::Return)
    }

    // A call about the process target (calls/processes.rs, scheduling): the caller asks as if it asked about itself.
    fn scheduled(&mut self, name: &str, mut a: [u64; 6], target: i64) -> (i64, After) {
        if target > 0 {
            if !self.procs.iter().any(|p| p.pid == target || p.each_thread().any(|t| t.tid == target))
                && !self.zombies.iter().any(|z| z.pid == target)
            {
                return (err(ESRCH), After::Return);
            }
            a[usize::from(name.starts_with("ioprio"))] = 0;
        }
        match self.procs.get_mut(self.cur) {
            Some(p) => (hooks::scheduling(p, name, a), After::Return),
            None => (err(ESRCH), After::Return),
        }
    }

    // Takes an exited child of the process me: any child (pid -1) or the one with that pid. report writes its status into the caller's memory before
    // the child is forgotten, and false from it is EFAULT. Returns the pid of the child, 0 with nohang when no child has exited yet, or ECHILD.
    fn wait(&mut self, me: i64, asked: Waited, report: impl FnOnce(&mut Proc, &Zombie) -> bool) -> (i64, After) {
        let Waited { pid, group, options } = asked;
        let wanted = |p: i64, parent: i64, pgid: i64, clone_child: bool| {
            (options & WALL != 0 || clone_child == (options & WCLONE != 0))
                && parent == me
                && (pid == -1 || p == pid)
                && group.is_none_or(|g| g == pgid)
        };
        if let Some(at) = self.zombies.iter().position(|z| options & WEXITED != 0 && wanted(z.pid, z.ppid, z.pgid, z.clone_child)) {
            let (Some(p), Some(z)) = (self.procs.get_mut(self.cur), self.zombies.get(at)) else { return (err(ECHILD), After::Return) };
            if !report(p, z) {
                return (err(ARMU_ERRNO_EFAULT), After::Return);
            }
            if options & WNOWAIT != 0 {
                return (z.pid, After::Return);
            }
            let z = self.zombies.remove(at);
            if let Some(p) = self.procs.get_mut(self.cur) {
                p.children_cpu_ns = p.children_cpu_ns.saturating_add(z.cpu_ns);
                p.children_peak = p.children_peak.max(z.peak);
            }
            return (z.pid, After::Return);
        }
        if !self.procs.iter().any(|p| wanted(p.pid, p.ppid, p.pgid, p.clone_child)) {
            return (err(ECHILD), After::Return);
        }
        if options & WNOHANG != 0 {
            return (0, After::Return);
        }
        if let Some(p) = self.procs.get_mut(self.cur) {
            p.wait_for(Wait::Retry, None);
            p.after = After::Return; // the result below is the call's own: a mark left here would outlive this call and repeat the next one
        }
        (0, After::Block)
    }
}

// What a wait asks for: one child (pid) or any (-1), of one process group or any, with the options of waitid.
#[derive(Clone, Copy)]
struct Waited {
    pid: i64,
    group: Option<i64>,
    options: u64,
}

// The interpreter and the argument that the first line of a script gives: "#!", spaces and tabs, the interpreter, spaces and tabs, and the rest of the
// line without the spaces and tabs at its end as one argument. A line has at most 255 bytes, and none without an interpreter or one with a line that is
// cut short is no script (None).
fn shebang(file: &[u8]) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    const BLANK: [u8; 2] = *b" \t";
    let head = file.get(2..file.len().min(255))?;
    let line = match head.iter().position(|&c| c == b'\n') {
        Some(end) => head.get(..end)?,
        None if file.len() < 256 => head,
        None => return None,
    };
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let end = line.iter().rposition(|c| !BLANK.contains(c)).map_or(0, |i| i + 1);
    let line = line.get(..end)?;
    let start = line.iter().position(|c| !BLANK.contains(c))?;
    let line = line.get(start..)?;
    let split = line.iter().position(|c| BLANK.contains(c)).unwrap_or(line.len());
    let interpreter = line.get(..split)?.to_vec();
    let rest = line.get(split..)?;
    let argument = rest.iter().position(|c| !BLANK.contains(c)).and_then(|i| rest.get(i..)).map(|a| a.to_vec());
    Some((interpreter, argument))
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
            self.arm_result(value as i64);
        }
    }

    fn arm_frame_place(&self, flags: u64) -> (u64, u64, u64, bool) {
        let (_, record, top, switch) = self.frame_place(flags, self.stack_pointer());
        (crate::a32::signal::place(top, flags), record, top, switch)
    }

    fn enter_arm_frame(&mut self, sig: u64, info: &SigInfo, flags: u64, handler: u64, restorer: u64) -> bool {
        let sp = self.stack_pointer();
        let (frame, _, top, switch) = self.arm_frame_place(flags);
        if (switch || self.th.on_alt(sp)) && (frame < self.th.alt.0 || frame > top) {
            return false;
        }
        let saved = sigevents_state::frame_mask(self).unwrap_or(self.th.sigmask);
        let lr = (flags & SA_RESTORER != 0).then_some(restorer as u32);
        self.arm_frame(frame, sig as u32, info, handler as u32, lr, saved).is_some()
    }
}
