#![forbid(unsafe_code)]
// Processes: fork, execve, exit, wait and signals. Every process has a machine of its own; ArmuLinux holds them and gives their threads turns (lib.rs).
use crate::event::Delivery;
use crate::host::*;
use crate::program::{self, ProgramFile};
use crate::syscall::calls::{handles_state, hooks, identity_state, sigevents_state};
use crate::syscall::{AT_FDCWD, E2BIG};
use crate::table;
use crate::thread::{Wait, SS_DISABLE, SS_ONSTACK};
use crate::{After, ArmuLinux, Fd, File, Proc, Vforked, Zombie, ARMU_LINUX_EXIT, ARMU_LINUX_SIGNAL, CALLS_PER_TURN, GUEST_LO};
use crate::{ARMU_ERR_NOMEM, ARMU_STOP_MEMORY, ARMU_STOP_UNIMPLEMENTED};
use alloc::rc::Rc;
use armuser_elf::ElfSource;
use armuser_linux_logic::args::{int, uint, Args};
use core::mem::size_of_val;

mod exec;
mod exit;
mod fork;
mod frame;
mod kernel;
mod session;
mod wait;
use crate::answer::{signed_answer, Answer, Halt};
use armuser_linux_logic::errno::Errno;
pub(crate) use armuser_linux_logic::processes::{pid_cursor, valid_id, valid_tid, FIRST_PID, MAX_TASKS, NO_PARENT, PID_LIMIT};

#[derive(Clone, Copy, Default)]
pub(crate) struct TaskStats {
    pub created: u64,
    pub last_pid: i64,
}

use armuser_linux_logic::io::byte_count;

// A charge follows the copy it paid for, including a space lent by vfork. Dropping an
// unfinished child must return the charge just as exiting does.
pub(crate) struct ForkCharge {
    host: Host,
    bytes: u64,
}

impl ForkCharge {
    fn take(p: &Proc, bytes: u64) -> Result<Self, Errno> {
        if !p.charge(bytes) {
            return Err(Errno::ENOMEM);
        }
        Ok(Self { host: p.h, bytes })
    }
}

impl Drop for ForkCharge {
    fn drop(&mut self) {
        self.host.state().release(self.bytes);
    }
}

// Allow for tree nodes, their child pointers and unused slots, including the first node of a small tree.
pub(crate) fn tree_bytes<T>(entries: usize) -> u64 {
    if entries == 0 {
        return 0;
    }
    byte_count(entries).saturating_mul(3).max(12).saturating_mul(byte_count(size_of::<T>().saturating_add(size_of::<usize>())))
}

// What execve runs: the path of the file, the file and the arguments of the program.
pub(crate) type Found = (Vec<u8>, ProgramFile, Vec<Vec<u8>>);

pub(crate) const ENOEXEC: i32 = Errno::ENOEXEC.get();
pub(crate) const LIMIT_RELATIVE_INTERPRETER: &str = "of an interpreter path that is not absolute";
pub(crate) const LIMIT_STATIC_INTERPRETER: &str = "of an interpreter that is not ET_DYN";
pub(crate) const LIMIT_SETID: &str = "of a set-user-id or set-group-id file that gives other ids than the process has";

// Why an interpreter cannot be used: an errno a kernel gives, or a limit of the execve row.
pub(crate) enum Refused {
    Errno(i64),
    Limit(&'static str),
}
const SIGKILL: u64 = 9;
const SIGCHLD: u64 = 17;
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
    Stop(StopSignal),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StopSignal(u8);

impl StopSignal {
    pub(crate) fn checked(sig: u32) -> Option<Self> {
        (19..=22).contains(&sig).then_some(Self(sig.to_le_bytes()[0]))
    }

    pub(crate) fn number(self) -> u32 {
        u32::from(self.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Job {
    Running,
    Stopped(StopSignal),
    Killed,
}

pub(crate) enum ProcessEvent {
    Job { pid: i64, pgid: i64, word: i32 },
    Exit(ArmuHostProcessExit),
}

// SIGKILL and a fatal signal during a held host call or vfork can end a process without dequeuing the signal.
pub(crate) enum Exit {
    Status(i32),
    Pending(u64),
    Delivered(u64, sigevents_state::Instance),
}

#[derive(Default)]
pub(crate) struct JobReports {
    stop: Option<StopSignal>,
    continued: bool,
}

impl Proc {
    // A new transition clears the opposite report, including one seen with WNOWAIT.
    // The parent may consume its report before the child next runs.
    fn job_changed(&mut self, stop: Option<StopSignal>) {
        self.reports.stop = stop;
        self.reports.continued = stop.is_none();
        let word = stop.map_or(0xffff, |sig| i32::from(sig.0) << 8 | 0x7f);
        self.h.state().job_changes.borrow_mut().push(ProcessEvent::Job { pid: self.pid, pgid: self.pgid, word });
    }

    pub(crate) fn leader_comm(&self) -> [u8; 16] {
        self.each_thread().find(|t| t.tid == self.pid).map_or(self.departed_leader_comm, |t| t.comm)
    }

    pub(crate) fn in_rotation(&self) -> bool {
        !matches!(self.job, Job::Stopped(_))
    }

    pub(crate) fn resume_job(&mut self) {
        if matches!(self.job, Job::Stopped(_)) {
            self.job = Job::Running;
            self.job_changed(None);
        }
    }
}

// sigaction flags (include/uapi/asm-generic/signal-defs.h values).
const SA_NOCLDWAIT: u64 = 2;
const UNBLOCKABLE: u64 = (1 << (SIGKILL - 1)) | (1 << 18); // SIGKILL and SIGSTOP

fn word(b: &[u8], at: usize) -> u64 {
    b.get(at..).and_then(|tail| tail.get(..8)).and_then(|w| <[u8; 8]>::try_from(w).ok()).map_or(0, u64::from_le_bytes)
}
fn put(b: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(d) = b.get_mut(at..).and_then(|tail| tail.get_mut(..bytes.len())) {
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
        let a = self.sigactions.get(usize::try_from(sig).unwrap_or(usize::MAX)).copied().unwrap_or([0; 32]);
        [word(&a, 0), word(&a, 8), word(&a, 16), word(&a, 24)]
    }

    // During a system call the caller holds its peers. At signal delivery the run holds the whole list.
    pub(crate) fn orphaned(&self, peers: &[Box<Proc>]) -> bool {
        !core::iter::once(self)
            .chain(peers.iter().map(Box::as_ref))
            .filter(|q| q.pgid == self.pgid)
            .any(|q| peers.iter().any(|parent| parent.pid == q.ppid && parent.sid == self.sid && parent.pgid != self.pgid))
    }

    pub(crate) fn arrives(&self, sig: u64) -> Arrival {
        match (self.sigaction(sig)[0], sig) {
            (1, _) | (0, SIGCHLD | 18 | 23 | 28) => Arrival::Ignored, // SIG_IGN, and what the default ignores: SIGCHLD, SIGCONT, SIGURG, SIGWINCH
            (0, 19..=22) => Arrival::Stop(StopSignal(sig.to_le_bytes()[0])),
            (0, _) => Arrival::Kills,
            _ => Arrival::Handler,
        }
    }

    pub(crate) fn interrupt_retry(&self) -> bool {
        let ready = (self.th.pending | self.pending) & (!self.th.sigmask | UNBLOCKABLE);
        // A terminal retry in the background can generate SIGTTIN and cancel an undelivered SIGCONT.
        ready != 0
            && (self.fatal_pending().is_some()
                || (ready & (1 << 17) != 0 && matches!(self.arrives(18), Arrival::Handler))
                || (19u64..=22).any(|sig| ready & (1 << (sig.saturating_sub(1))) != 0 && matches!(self.arrives(sig), Arrival::Stop(_))))
    }

    // The lowest signal, pending for the current thread or for the process and not blocked by the thread, whose arrival ends the process.
    pub(crate) fn fatal_pending(&self) -> Option<u64> {
        let ready = (self.th.pending | self.pending) & (!self.th.sigmask | UNBLOCKABLE);
        (1..=64u64).find(|&sig| ready & (1 << (sig.saturating_sub(1))) != 0 && matches!(self.arrives(sig), Arrival::Kills))
    }

    // Every signal goes through sigevents_state::post, which says what becomes of one that is sent while another of its number waits; a sender with an
    // error to give for that calls it itself.
    // A signal of kill and pidfd_send_signal: the handler sees the pid and the real user of its sender.
    #[expect(clippy::too_many_arguments, reason = "signal sender adapter for terminals and pidfds")]
    pub(crate) fn post_user(&mut self, sig: u64, code: i32, pid: u32, uid: u32) {
        sigevents_state::post(self, 0, sig, sigevents_state::Instance::user(code, pid, uid));
    }

    // Sends sig with a siginfo the sender fills beyond si_code: tail is its bytes 16 to 32, which a handler, rt_sigtimedwait and a signalfd report as
    // they are (si_pid, si_uid and si_value of sigqueue; si_timerid, si_overrun and si_value of a timer).
    pub(crate) fn post_tail(&mut self, sig: u64, code: i32, tail: [u8; 16]) {
        sigevents_state::post(self, 0, sig, sigevents_state::Instance::tail(code, tail));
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
}

struct ChildReport {
    pid: i64,
    uid: u32,
    wstatus: i32,
    cpu_ns: u64,
    peak: u64,
}

impl ChildReport {
    fn exited(z: &Zombie) -> Self {
        Self { pid: z.pid, uid: z.ids[0].real, wstatus: z.wstatus, cpu_ns: z.cpu_ns, peak: z.peak }
    }

    fn live(p: &Proc, wstatus: i32) -> Self {
        Self {
            pid: p.pid,
            uid: identity_state::creds(p)[0].real,
            wstatus,
            cpu_ns: p.cpu_ns.saturating_add(p.children_cpu_ns),
            peak: p.mem.peak_bytes().max(p.children_peak),
        }
    }

    fn info(&self) -> (i32, [u8; 16]) {
        let (code, status) = match self.wstatus {
            0xffff => (6, 18),
            w if w & 0xff == 0x7f => (5, w >> 8),
            w if w & 0x7f != 0 => (2, w & 0x7f),
            w => (1, (w >> 8) & 0xff),
        };
        let mut tail = [0u8; 16];
        put(&mut tail, 0, &uint(self.pid.cast_unsigned()).to_le_bytes());
        put(&mut tail, 4, &self.uid.to_le_bytes());
        put(&mut tail, 8, &status.to_le_bytes());
        (code, tail)
    }

    fn notify(&self, parent: &mut Proc) {
        let (code, tail) = self.info();
        parent.post_tail(SIGCHLD, code, tail);
    }
}

impl ArmuLinux {
    pub(crate) fn can_stop_job(&self, stop: StopSignal) -> bool {
        self.procs.get(self.cur).is_some_and(|p| p.job != Job::Killed && (stop.0 == 19 || !p.orphaned(&self.procs)))
    }

    pub(crate) fn stop_job(&mut self, stop: StopSignal) {
        self.quiet();
        if let Some(p) = self.procs.get_mut(self.cur) {
            p.freeze_posts();
            for t in p.each_thread_mut() {
                // A stopped waiter cannot run. Its retry after CONT registers again.
                t.timer_wait = Default::default();
                if let Wait::TerminalRead(read) = &mut t.wait {
                    read.recheck = true;
                }
            }
            p.turn = 0;
            p.job = Job::Stopped(stop);
            p.job_changed(Some(stop));
            self.waiting = 0;
        }
    }

    // Held registers belong to the host. Only a default stop may be taken here.
    pub(crate) fn held_stop(&mut self) -> Option<StopSignal> {
        let p = self.procs.get_mut(self.cur)?;
        let open = (!p.th.sigmask | UNBLOCKABLE) & (15 << 18);
        let stops =
            (19u64..=22).fold(0, |set, sig| if matches!(p.arrives(sig), Arrival::Stop(_)) { set | 1 << (sig.saturating_sub(1)) } else { set });
        let (sig, _) = sigevents_state::take(p, open & stops)?;
        StopSignal::checked(uint(sig))
    }

    // A default stop must wait for the scheduler to settle the current call before freezing worker posts.
    #[inline]
    pub(crate) fn deliver(&mut self) -> Option<Delivery> {
        let cur = self.cur;
        let p = self.procs.get(cur)?;
        if (p.pending | p.th.pending) & (!p.th.sigmask | UNBLOCKABLE) == 0 {
            return None;
        }
        let changed = self.deliver_one();
        // The frame of a handler is written by the layer for no call and no instruction: its pages are not charged to whatever runs next.
        if let Some(p) = self.procs.get_mut(cur) {
            p.record_loader_touches();
        }
        changed
    }
    fn deliver_one(&mut self) -> Option<Delivery> {
        let p = self.procs.get_mut(self.cur)?;
        // The order is the one rt_sigtimedwait and a signalfd take signals in: the thread's own before the process's.
        let open = !p.th.sigmask | UNBLOCKABLE;
        // The frame of a handler needs its pages first: the signal stays pending, and the step ends asking for them.
        if p.mem.framed() && sigevents_state::next(p, open).is_some_and(|sig| matches!(p.arrives(sig), Arrival::Handler) && !p.frame_at_hand(sig)) {
            return Some(Delivery::Acted);
        }
        // So does the walk of the robust lists, for a signal that ends the process.
        if p.mem.framed() && sigevents_state::next(p, open).is_some_and(|sig| matches!(p.arrives(sig), Arrival::Kills) && !p.lists_at_hand()) {
            return Some(Delivery::Acted);
        }
        let (sig, instance) = sigevents_state::take(p, open)?;
        match p.arrives(sig) {
            Arrival::Ignored => {}
            Arrival::Kills => self.exit(self.cur, Exit::Delivered(sig, instance)),
            Arrival::Handler => {
                let sigevents_state::Instance { info: [code, pid, status], tail } = instance;
                let info = SigInfo { code: code.cast_signed(), pid, status, tail, fault: None };
                match p.enter_handler(sig, &info) {
                    Ok(true) => {}
                    Ok(false) => self.failed_signal_frame(),
                    Err(why) => self.stop(ARMU_STOP_UNIMPLEMENTED, &why),
                }
            }
            Arrival::Stop(stop) => return Some(Delivery::Stop(stop)),
        }
        Some(Delivery::Acted)
    }
}

#[cfg(all(test, feature = "aarch32"))]
mod tests {
    use super::*;

    #[test]
    fn fork_charges_the_arm_protection_table_even_when_lending_memory() -> Result<(), i32> {
        let shared = Shared::new(Default::default());
        let mut parent = Proc::new(shared.host(), 2 << 20, 0, 0, 32)?;
        assert!(parent.make_arm().is_ok());
        assert!(parent.charge(1 << 20));
        for copy in [false, true] {
            assert!(matches!(parent.snapshot(copy), Err(e) if e == Errno::ENOMEM.negated()));
            assert_eq!(shared.charged.get(), 1 << 20);
        }
        Ok(())
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
fn test_kernel() -> Result<ArmuLinux, i32> {
    let state = Shared::new(Default::default());
    let mut p = Proc::new(state.host(), 16 << 20, 0, 0, 32)?;
    assert!(p.mem.take(GUEST_LO, crate::PAGE));
    Ok(ArmuLinux::test_run(state, p))
}
