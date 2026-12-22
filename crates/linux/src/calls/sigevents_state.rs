// The state of the signal events: signalfd4, rt_sigsuspend, rt_sigqueueinfo and rt_tgsigqueueinfo (rows in signals.rs). The layer has no source of the
// file-change events of inotify (rows in signals.rs): one needs a notice from every handler that changes a file, which the host table cannot stand in for.
// The shared code holds one value of each type below and calls the hooks (hooks.rs describes the seam).
use super::hooks::{Hooks, Kind};
use crate::events::POLLIN;
use crate::host::*;
use crate::syscall::err;
use crate::table;
use crate::thread::Wait;
use crate::ARMU_STOP_UNIMPLEMENTED;
use crate::{After, ArmuLinux, File, Proc};
use std::cell::Cell;
use std::collections::VecDeque;

const ESRCH: i32 = 3;
// SIGKILL and SIGSTOP can be neither blocked nor waited for.
const UNBLOCKABLE: u64 = (1 << 8) | (1 << 18);
// The first real-time signal of the kernel: the numbers below it are queued once.
const SIGRTMIN: u64 = 32;
pub(crate) const SI_TKILL: i32 = -6;
const SI_TIMER: i32 = -2;
const SI_SIGIO: i32 = -5;
const SIGCHLD: u64 = 17;
// The size of a struct signalfd_siginfo and of a struct siginfo.
const SSI_SIZE: u64 = 128;
const SIGINFO_SIZE: u64 = 128;
// The sigval a queued instance carries is at 24 of the siginfo, so its bytes 16 to 32 are what a sender gives (Proc::post_tail).
const TAIL: usize = 16;
// What only a timer's signal has in the pid word of its instance (a tail instance reports no pid from it): rt_sigqueueinfo lets a guest choose any
// si_code, SI_TIMER too, so the code alone cannot say that a timer sent the instance.
const TIMER_MARK: u32 = 0x7469_6d72;

// A signal a process may have queued at once, with the charge of each against the memory budget (Proc::charge). A kernel limits them by
// RLIMIT_SIGPENDING, which depends on the machine, so no program can rely on a particular number; sending one more answers EAGAIN, as the kernel does.
const MAX_QUEUED: usize = 1024;
const QUEUED_COST: u64 = 64;

// One instance of a signal as its receiver will see it: si_code, si_pid and si_status, or, when the sender gave them whole, bytes 16 to 32 of the
// siginfo in place of the last two (si_pid, si_uid and si_value of sigqueue; si_timerid, si_overrun and si_value of a timer).
#[derive(Clone, Copy)]
pub(crate) struct Instance {
    pub info: [u32; 3],
    pub tail: Option<[u8; TAIL]>,
}
impl Instance {
    pub(crate) fn tail(code: i32, tail: [u8; TAIL]) -> Instance {
        Instance { info: [code as u32, 0, 0], tail: Some(tail) }
    }
    // A signal of kill, tkill and pidfd_send_signal: the receiver sees the pid and the real user of its sender.
    pub(crate) fn user(code: i32, pid: u32, uid: u32) -> Instance {
        let mut tail = [0u8; TAIL];
        tail[..4].copy_from_slice(&pid.to_le_bytes());
        tail[4..8].copy_from_slice(&uid.to_le_bytes());
        Instance::tail(code, tail)
    }
    // The signal of a POSIX timer: only timers_state makes one, whatever code a guest sends.
    pub(crate) fn timer(tail: [u8; TAIL]) -> Instance {
        Instance { info: [SI_TIMER as u32, TIMER_MARK, 0], tail: Some(tail) }
    }
    fn is_timer(&self) -> bool {
        self.info == [SI_TIMER as u32, TIMER_MARK, 0] && self.tail.is_some()
    }
    // Whether this is the signal of the POSIX timer id (its siginfo starts with si_timerid).
    fn of_timer(&self, id: i32) -> bool {
        self.is_timer() && self.tail.is_some_and(|t| t[..4] == id.to_le_bytes())
    }
}

// One instance of a signal that waits behind the one of the same number that is pending: an instance of a real-time signal, or the signal of a
// POSIX timer, that was sent while another was pending. tid is the thread it was sent to, or 0 for the process. The pending instance is in
// Proc::pending, info and tails (Thread's for a thread), so the order of delivery is the order of sending (unset below posts the next).
struct Queued {
    sig: u64,
    tid: i64,
    instance: Instance,
    // Whether the entry took QUEUED_COST of the budget. The signal of a timer does not: a timer has one at most, and the timer is charged.
    charged: bool,
}

// What one process keeps about its signals beyond the pending set and its siginfo (Proc::pending, info and tails): Proc::sigevents. Every entry is
// charged to the budget, and an entry is there only while a signal of its number is pending for the same target.
#[derive(Default)]
pub(crate) struct Process {
    queued: VecDeque<Queued>,
    // The instances that arrived so far, pending or queued: one that was not sent again because its number was pending is not counted.
    posted: u64,
}

// Whether instances of real-time signals wait in the queue behind a pending one (a core file of armuser says so: core_note.rs).
pub(crate) fn queued(p: &Proc) -> bool {
    !p.sigevents.queued.is_empty()
}

// The count of the signals that arrived for the process and its threads so far.
pub(crate) fn posted(p: &Proc) -> u64 {
    p.sigevents.posted
}

// The same for one thread: Thread::sigevents (p.th.sigevents is the calling thread's). A new thread starts with an empty one.
#[derive(Default)]
pub(crate) struct PerThread {
    // The mask a call that waits under a mask of its own (rt_sigsuspend, ppoll, pselect6, epoll_pwait) replaced, until a handler's frame or the end of the call takes it back.
    suspended: Option<u64>,
}

impl PerThread {
    // The mask the thread has outside the call that waits: what a core file records, since a run from it makes the call again and replaces the mask again.
    pub(crate) fn mask_outside_wait(&self, sigmask: u64) -> u64 {
        self.suspended.unwrap_or(sigmask)
    }
}

// A signalfd: the state of the open file (Special::Signal). Kind::poll is given the signals pending for the caller. The mask is the signals it reports.
pub(crate) struct SignalFd {
    mask: Cell<u64>,
}

// What a signalfd reads is the signalfd_siginfo of each signal, which is not the siginfo a handler gets: the fields depend on the layout of the siginfo
// the code names (the kernel's siginfo_layout). A signal sent by kill or tgkill has the sender and its user; one sent by a sigqueue call has the
// sender, the user and the value as the sender gave them; a timer has its id and overrun; a child has its status.
fn signalfd_siginfo(sig: u64, code: i32, pid: u32, status: u32, tail: Option<[u8; TAIL]>, uid: u32) -> [u8; SSI_SIZE as usize] {
    let mut b = [0u8; SSI_SIZE as usize];
    let mut put = |at: usize, bytes: &[u8]| b[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, &(sig as u32).to_le_bytes());
    put(8, &code.to_le_bytes());
    match tail {
        Some(t) if code == SI_TIMER => {
            put(24, &t[0..4]); // ssi_tid
            put(32, &t[4..8]); // ssi_overrun
            put(44, &t[8..12]); // ssi_int
            put(48, &t[8..16]); // ssi_ptr
        }
        Some(t) if code == SI_SIGIO => {
            put(28, &t[0..4]); // ssi_band
            put(20, &t[8..12]); // ssi_fd
        }
        Some(t) if code < 0 => {
            put(12, &t[0..4]); // ssi_pid
            put(16, &t[4..8]); // ssi_uid
            put(44, &t[8..12]); // ssi_int
            put(48, &t[8..16]); // ssi_ptr
        }
        Some(t) => {
            put(12, &t[0..4]);
            put(16, &t[4..8]);
            if sig == SIGCHLD && code > 0 {
                put(40, &t[8..12]); // ssi_status of a child
            }
        }
        None => {
            put(12, &pid.to_le_bytes());
            put(16, &uid.to_le_bytes());
            if sig == SIGCHLD && code > 0 {
                put(40, &status.to_le_bytes());
            }
        }
    }
    b
}

impl Kind for SignalFd {
    // A read takes the signals of the mask that are pending for the thread or its process, the thread's own first and the lowest number first, one
    // record each, as many as fit. It waits for the first when none is pending, unless the descriptor does not block. A signal is taken before its
    // record is written, so a bad buffer fails with EFAULT and the signal is gone, as in a kernel.
    fn read(&self, p: &mut Proc, f: &File, addr: u64, n: u64) -> i64 {
        if n < SSI_SIZE {
            return err(ARMU_ERRNO_EINVAL);
        }
        let mut done = 0u64;
        while done + SSI_SIZE <= n {
            let want = self.mask.get();
            let Some((sig, Instance { info: [code, pid, status], tail })) = take(p, want) else { break };
            let record = signalfd_siginfo(sig, code as i32, pid, status, tail, p.uid);
            if p.put(addr.wrapping_add(done), &record).is_none() {
                return if done == 0 { err(ARMU_ERRNO_EFAULT) } else { done as i64 };
            }
            done += SSI_SIZE;
        }
        if done > 0 {
            return done as i64;
        }
        if f.status.get() as u64 & O_NONBLOCK != 0 {
            err(ARMU_ERRNO_EAGAIN)
        } else {
            p.wait_for(Wait::Retry, None)
        }
    }
    // Every signal that arrives for the process of the reader wakes the readers of a signalfd; the poll says whether one of its set is there.
    fn wakes(&self, _f: &File, posted: u64) -> (u64, u64) {
        (posted, 0)
    }
    fn poll(&self, _f: &File, events: u16, pending: u64) -> u16 {
        if pending & self.mask.get() != 0 {
            events & POLLIN
        } else {
            0
        }
    }
    // A signalfd has no position: lseek answers the position, which stays 0 (the kernel's noop_llseek).
    fn seek(&self, _p: &mut Proc, _f: &File, _offset: i64, _whence: u64) -> i64 {
        0
    }
}

const O_NONBLOCK: u64 = 0o4000;
const O_CLOEXEC: u64 = 0o2000000;

// signalfd4: a descriptor that reports the signals of a set (SFD_NONBLOCK and SFD_CLOEXEC are the flags), or, with fd of an existing signalfd, a new set for
// it. SIGKILL and SIGSTOP are never in the set. The checks are in the order of the kernel: the size of the set, the set, the flags, the descriptor.
pub(crate) fn signalfd4(p: &mut Proc, fd: u64, set: u64, size: u64, flags: u64) -> i64 {
    if size != 8 {
        return err(ARMU_ERRNO_EINVAL);
    }
    let Some(mask) = p.mem.read_u64(set).map(|m| m & !UNBLOCKABLE) else { return err(ARMU_ERRNO_EFAULT) };
    if flags & !(O_NONBLOCK | O_CLOEXEC) != 0 {
        return err(ARMU_ERRNO_EINVAL);
    }
    if !p.takes("signalfd4", "flags", flags) {
        return 0;
    }
    let fd = fd as u32 as i32;
    if fd == -1 {
        let mut f = File::new(p.h, -1, 2 | (flags & O_NONBLOCK) as u32);
        f.special = Some(crate::Special::Signal(SignalFd { mask: Cell::new(mask) }));
        return p.install(std::rc::Rc::new(f), flags & O_CLOEXEC != 0, 0);
    }
    let Some(file) = u64::try_from(fd).ok().and_then(|fd| p.file(fd)) else { return err(ARMU_ERRNO_EBADF) };
    let Some(crate::Special::Signal(s)) = &file.special else { return err(ARMU_ERRNO_EINVAL) };
    s.mask.set(mask);
    fd as i64
}

impl Proc {
    // The mask of ppoll, pselect6 and epoll_pwait: a null set keeps the thread's mask. A call that runs again does not take it again.
    pub(crate) fn wait_sigmask(&mut self, set: u64, size: u64) -> Result<(), i64> {
        if set == 0 {
            return Ok(());
        }
        self.replace_sigmask(set, size)
    }

    fn replace_sigmask(&mut self, set: u64, size: u64) -> Result<(), i64> {
        if self.th.resumed {
            return Ok(());
        }
        if size != 8 {
            return Err(err(ARMU_ERRNO_EINVAL));
        }
        let Some(mask) = self.mem.read_u64(set) else { return Err(err(ARMU_ERRNO_EFAULT)) };
        self.th.sigevents.suspended = Some(self.th.sigmask);
        self.th.sigmask = mask & !UNBLOCKABLE;
        Ok(())
    }
}

// rt_sigsuspend: replaces the signal mask of the thread with the set and waits for a signal that is acted on (a handler or the end of the process; one that
// is ignored does not end the wait). The call fails with EINTR after the handler, and the mask the thread had comes back with rt_sigreturn, because the frame
// of the handler saves it (frame_mask). A signal that is pending and not blocked by the new mask ends the call at once.
pub(crate) fn suspend(p: &mut Proc, set: u64, size: u64) -> i64 {
    if let Err(e) = p.replace_sigmask(set, size) {
        return e;
    }
    p.wait_for(Wait::Poll, None)
}

// The signal mask the frame of a handler saves, and rt_sigreturn puts back, when it is not the mask the thread has now: a call that waits under a
// mask of its own sets the thread's mask and answers here with the one it replaced, once.
pub(crate) fn frame_mask(p: &mut Proc) -> Option<u64> {
    p.th.sigevents.suspended.take()
}

// Whether a signal is pending that the mask of a call that waits under a mask of its own lets through: a call whose time has passed fails with EINTR
// then, as do_poll and core_sys_select look for a signal before they answer 0.
pub(crate) fn unblocked_by_wait_mask(p: &Proc) -> bool {
    p.th.sigevents.suspended.is_some() && (p.th.pending | p.pending) & !p.th.sigmask != 0
}

// The pending set, the siginfo words and the siginfo tails of the process (tid 0) or of its thread tid.
#[allow(clippy::type_complexity)]
fn slot(p: &mut Proc, tid: i64) -> Option<(&mut u64, &mut [[u32; 3]; 65], &mut [Option<[u8; TAIL]>; 65])> {
    if tid == 0 {
        return Some((&mut p.pending, &mut p.info, &mut p.tails));
    }
    let t = p.each_thread_mut().find(|t| t.tid == tid)?;
    Some((&mut t.pending, &mut t.info, &mut t.tails))
}

// Makes the instance the pending one of its number.
fn set(p: &mut Proc, tid: i64, sig: u64, instance: Instance) {
    if let Some((pending, info, tails)) = slot(p, tid) {
        if let (Some(words), Some(tail)) = (info.get_mut(sig as usize), tails.get_mut(sig as usize)) {
            (*words, *tail) = (instance.info, instance.tail);
            *pending |= 1 << (sig - 1);
        }
    }
}

// The pending instance of sig, if there is one.
fn head(p: &mut Proc, tid: i64, sig: u64) -> Option<Instance> {
    let (pending, info, tails) = slot(p, tid)?;
    if !(1..=64).contains(&sig) || *pending & (1 << (sig - 1)) == 0 {
        return None;
    }
    Some(Instance { info: *info.get(sig as usize)?, tail: *tails.get(sig as usize)? })
}

// Takes the pending instance of sig away. The next queued instance of the number, if there is one, becomes the pending one.
fn unset(p: &mut Proc, tid: i64, sig: u64) {
    if let Some((pending, _, tails)) = slot(p, tid) {
        *pending &= !(1 << (sig - 1));
        if let Some(tail) = tails.get_mut(sig as usize) {
            *tail = None;
        }
    }
    let Some(at) = p.sigevents.queued.iter().position(|q| q.sig == sig && q.tid == tid) else { return };
    let Some(next) = p.sigevents.queued.remove(at) else { return };
    if next.charged {
        p.h.state().release(QUEUED_COST);
    }
    set(p, tid, sig, next.instance);
}

// The one way a signal arrives: at the process (tid 0), where the first thread that does not block it takes it, or at its thread tid. The process
// acts on it at its next turn, or when it unblocks the signal.
// A signal below SIGRTMIN that is already pending for the same target is not sent again: the instance that waits stays as it is. A real-time
// signal waits behind the instances of its number, and so does the signal of a POSIX timer, which a kernel keeps apart from the others whatever
// its number. Returns 0, or EAGAIN when the real-time instance does not fit (MAX_QUEUED, the budget): the callers that have no such error (kill,
// which a kernel lets lose the instance, and the signals the layer sends itself) ignore it.
pub(crate) fn post(p: &mut Proc, tid: i64, sig: u64, instance: Instance) -> i64 {
    if !(1..=64).contains(&sig) {
        return 0;
    }
    let bit = 1u64 << (sig - 1);
    let Some(waiting) = slot(p, tid).map(|(pending, _, _)| *pending & bit != 0) else { return err(ESRCH) };
    if !waiting {
        p.sigevents.posted = p.sigevents.posted.wrapping_add(1);
        set(p, tid, sig, instance);
        return 0;
    }
    if instance.is_timer() {
        p.sigevents.posted = p.sigevents.posted.wrapping_add(1);
        p.sigevents.queued.push_back(Queued { sig, tid, instance, charged: false });
        return 0;
    }
    if sig < SIGRTMIN {
        return 0;
    }
    if p.sigevents.queued.iter().filter(|q| q.charged).count() >= MAX_QUEUED || !p.charge(QUEUED_COST) {
        return err(ARMU_ERRNO_EAGAIN);
    }
    p.sigevents.posted = p.sigevents.posted.wrapping_add(1);
    p.sigevents.queued.push_back(Queued { sig, tid, instance, charged: true });
    0
}

// The signals a kernel takes before any other when several are pending: those a fault raises (SIGILL, SIGTRAP, SIGBUS, SIGFPE, SIGSEGV, SIGSYS).
const SYNCHRONOUS: u64 = 1 << 3 | 1 << 4 | 1 << 6 | 1 << 7 | 1 << 10 | 1 << 30;

// Takes one pending signal of the set `want` for the calling thread, to be acted on (a handler, the default action, rt_sigtimedwait, a signalfd): one
// sent to the thread before one sent to its process, a signal of a fault before the others, and the lowest number first, which is the order a kernel
// dequeues in. The next queued instance of the number becomes the pending one.
pub(crate) fn take(p: &mut Proc, want: u64) -> Option<(u64, Instance)> {
    let (tid, sig) = first(p, want)?;
    let instance = head(p, tid, sig)?;
    unset(p, tid, sig);
    Some((sig, instance))
}

// The signal take would take, and for whom (the thread, or 0 for its process).
fn first(p: &Proc, want: u64) -> Option<(i64, u64)> {
    let (own, shared) = (p.th.pending & want, p.pending & want);
    let (tid, among) = if own != 0 { (p.th.tid, own) } else { (0, shared) };
    if among == 0 {
        return None;
    }
    let first = if among & SYNCHRONOUS != 0 { among & SYNCHRONOUS } else { among };
    Some((tid, first.trailing_zeros() as u64 + 1))
}
// The signal take would take, which stays pending.
pub(crate) fn next(p: &Proc, want: u64) -> Option<u64> {
    first(p, want).map(|(_, sig)| sig)
}

// The action of sig became to ignore it (SIG_IGN, or SIG_DFL for a signal whose default is to be ignored): the instances that wait are discarded,
// for the process and for every thread, blocked or not, as POSIX requires.
pub(crate) fn discard(p: &mut Proc, sig: u64) {
    if !(1..=64).contains(&sig) {
        return;
    }
    drop_queued(p, |q| q.sig == sig);
    let bit = 1u64 << (sig - 1);
    p.pending &= !bit;
    if let Some(tail) = p.tails.get_mut(sig as usize) {
        *tail = None;
    }
    for t in p.each_thread_mut() {
        t.pending &= !bit;
        if let Some(tail) = t.tails.get_mut(sig as usize) {
            *tail = None;
        }
    }
}

// The signal of the POSIX timer id, sent as sig to tid, while it waits to be taken: the pending instance of the number or one behind it.
pub(crate) fn timer_waits(p: &mut Proc, tid: i64, sig: u64, id: i32) -> bool {
    head(p, tid, sig).is_some_and(|i| i.of_timer(id)) || p.sigevents.queued.iter().any(|q| q.sig == sig && q.tid == tid && q.instance.of_timer(id))
}

// Gives the waiting signal of the timer a new tail (its overrun count grew). False when it does not wait.
pub(crate) fn timer_update(p: &mut Proc, tid: i64, sig: u64, id: i32, tail: [u8; TAIL]) -> bool {
    if head(p, tid, sig).is_some_and(|i| i.of_timer(id)) {
        set(p, tid, sig, Instance::timer(tail));
        return true;
    }
    match p.sigevents.queued.iter_mut().find(|q| q.sig == sig && q.tid == tid && q.instance.of_timer(id)) {
        Some(q) => {
            q.instance = Instance::timer(tail);
            true
        }
        None => false,
    }
}

// Takes the waiting signal of the timer back, and no other: an instance of the same number that another sender left stays, and one that waited
// behind the timer's becomes the pending one.
pub(crate) fn timer_withdraw(p: &mut Proc, tid: i64, sig: u64, id: i32) {
    if head(p, tid, sig).is_some_and(|i| i.of_timer(id)) {
        unset(p, tid, sig);
    } else {
        drop_queued(p, |q| q.sig == sig && q.tid == tid && q.instance.of_timer(id));
    }
}

// Gives back what the entries of the process that satisfy `gone` held.
fn drop_queued(p: &mut Proc, gone: impl Fn(&Queued) -> bool) {
    let charged = |p: &Proc| p.sigevents.queued.iter().filter(|q| q.charged).count() as u64;
    let before = charged(p);
    p.sigevents.queued.retain(|q| !gone(q));
    let freed = before - charged(p);
    p.h.state().release(freed * QUEUED_COST);
}

pub(crate) struct Group;
impl Hooks for Group {
    // The signals that wait are not inherited by a child (the slot of the child is empty) and are kept by execve, except those of the threads that it ends.
    fn exec(p: &mut Proc) {
        // Called before the caller takes the pid as its tid (Proc::only_this_thread): the instances queued for the threads that go are dropped, those of
        // the caller stay under its new tid.
        let (tid, pid) = (p.th.tid, p.pid);
        drop_queued(p, |q| q.tid != 0 && q.tid != tid);
        for q in p.sigevents.queued.iter_mut().filter(|q| q.tid == tid) {
            q.tid = pid;
        }
        p.th.sigevents.suspended = None;
    }
    fn exit(p: &mut Proc, _wstatus: i32) {
        drop_queued(p, |_| true);
    }
    fn thread_exit(p: &mut Proc) {
        let tid = p.th.tid;
        drop_queued(p, |q| q.tid == tid);
    }
    fn kernel(k: &mut ArmuLinux, name: &str, a: [u64; 6]) -> Option<(i64, After)> {
        match name {
            "rt_sigqueueinfo" => Some(queue_info(k, a[0] as i32 as i64, None, a[1] as u32 as u64, a[2])),
            "rt_tgsigqueueinfo" => Some(queue_info(k, a[0] as i32 as i64, Some(a[1] as i32 as i64), a[2] as u32 as u64, a[3])),
            _ => None,
        }
    }
}

// rt_sigqueueinfo (to the process pid) and rt_tgsigqueueinfo (to the thread tid of the process pid): sends a signal with the siginfo the caller gives.
// The order of the checks is the kernel's: the siginfo is read, ids of 0 or less are refused (rt_tgsigqueueinfo), a code that only the kernel may give
// (zero or above, or SI_TKILL) goes to the calling thread alone, then the target is found, then the number is checked. The siginfo that arrives has the
// number of the call and the rest as given. The layer keeps si_code
// and bytes 16 to 32 of it (Proc::post_tail): a siginfo with an errno or with bytes past them, or with a positive code on a signal whose siginfo has a
// layout of its own, stops the run by name. A signal below SIGRTMIN is not queued twice; the instances of the others wait in order (post).
fn queue_info(k: &mut ArmuLinux, pid: i64, tid: Option<i64>, sig: u64, uinfo: u64) -> (i64, After) {
    let reply = |r: i64| (r, After::Return);
    let Some(me) = k.procs.get(k.cur) else { return reply(err(ESRCH)) };
    let Some(raw) = me.mem.read_vec(uinfo, SIGINFO_SIZE) else { return reply(err(ARMU_ERRNO_EFAULT)) };
    let raw = crate::abi!(me, crate::a32::layout::widen_info(raw.as_slice()), raw.as_slice().to_vec());
    let raw = raw.as_slice();
    let (code, errno) = (i32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]), [raw[4], raw[5], raw[6], raw[7]]);
    // The ids are those of threads: rt_sigqueueinfo names the thread of the caller by its pid argument, rt_tgsigqueueinfo by its tid argument.
    if tid.is_some_and(|t| t <= 0) || (tid.is_some() && pid <= 0) {
        return reply(err(ARMU_ERRNO_EINVAL));
    }
    if (code >= 0 || code == SI_TKILL) && tid.unwrap_or(pid) != me.th.tid {
        return reply(err(ARMU_ERRNO_EPERM));
    }
    let tid_of = tid.unwrap_or(0);
    let Some(i) = k.procs.iter().position(|p| p.pid == pid && (tid.is_none() || p.each_thread().any(|t| t.tid == tid_of))) else {
        // A child that exited and was not waited for still takes signals, without effect.
        if tid.is_some() || !k.zombies.iter().any(|z| z.pid == pid) {
            return reply(err(ESRCH));
        }
        return reply(if sig > 64 { err(ARMU_ERRNO_EINVAL) } else { 0 });
    };
    if sig > 64 {
        return reply(err(ARMU_ERRNO_EINVAL));
    }
    if !k.procs.get(i).is_some_and(|t| crate::syscall::calls::identity_state::may_signal(me, t)) {
        return reply(err(ARMU_ERRNO_EPERM));
    }
    if sig == 0 {
        return reply(0);
    }
    let own_layout = matches!(sig, 4 | 5 | 7 | 8 | 11 | SIGCHLD | 29 | 31);
    let why = if errno != [0; 4] || raw[32..].iter().any(|&b| b != 0) {
        Some("with an si_errno or bytes of the siginfo past its value")
    } else if (1..0x80).contains(&code) && own_layout {
        Some("with a positive si_code on a fault, child or I/O signal")
    } else {
        None
    };
    if let Some(why) = why {
        let call = if tid.is_some() { "rt_tgsigqueueinfo" } else { "rt_sigqueueinfo" };
        k.stop(ARMU_STOP_UNIMPLEMENTED, &table::limit(call, why, ""));
        return reply(0);
    }
    let mut tail = [0u8; TAIL];
    tail.copy_from_slice(&raw[16..32]);
    let Some(target) = k.procs.get_mut(i) else { return reply(err(ESRCH)) };
    let r = post(target, tid_of, sig, Instance::tail(code, tail));
    // The turn of the sender ends, so that the other process acts on the signal before the sender does anything more to it (as for kill).
    if i != k.cur {
        k.calls = crate::CALLS_PER_TURN;
    }
    reply(r)
}
