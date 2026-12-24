// The state of the timers: timerfd_create, timerfd_settime, timerfd_gettime and the timer_* calls of POSIX timers (rows in async_events.rs).
// The shared code holds one value of each type below and calls the hooks (hooks.rs describes the seam).
//
// A timer is an Alarm: the time of its next expiry on the monotonic clock of the host, and its interval. The expirations that are due are counted when
// someone looks (a read, a poll, timer_gettime) and when the scheduler says the time has come (fire), by the same function, so that none is counted twice
// or lost. A clock of real time is read once, when the timer is armed with an absolute time, and turned into the monotonic one: no call of the layer sets
// the clock, so the two stay apart by a constant.
use super::hooks::{Hooks, Kind};
use super::sigevents_state;
use crate::events::POLLIN;
use crate::syscall::*;
use crate::{File, Proc, Special, Wait};
use std::cell::Cell;
use std::rc::Rc;

const NS: i64 = 1_000_000_000;
const SIGALRM: u64 = 14;
const EOPNOTSUPP: i32 = 95;
const ECANCELED: i32 = 125;
const TFD_TIMER_ABSTIME: u64 = 1;
const TFD_TIMER_CANCEL_ON_SET: u64 = 2;
const TIMER_ABSTIME: u64 = 1;
const CLOCK_REALTIME: u64 = 0;
const CLOCK_TAI: u64 = 11;
// What one timer or timerfd takes of the memory budget (Proc::charge), and how many timers one process may have: next() looks at each at every turn.
const COST: u64 = 128;
pub(crate) const MAX_TIMERS: usize = 4096;
const OVERRUN_MAX: i64 = i32::MAX as i64;

// When a timer next expires and how often after that. at is None for a timer that is not armed.
#[derive(Clone, Copy, Default)]
struct Alarm {
    at: Option<i64>,
    interval: i64,
    // For an alarm set to an absolute time of a clock of real time: that time on the clock of real time. A restore puts the alarm where the new host's clock
    // of real time says it is (after_restore), as a kernel does when the clock is set.
    wall: Option<i64>,
}

impl Alarm {
    // The expirations that are due at now (monotonic ns). The next one is set after now, or the timer is disarmed when it has no interval.
    fn settle(&mut self, now: i64) -> u64 {
        let Some(at) = self.at.filter(|&at| now >= 0 && at <= now) else { return 0 };
        if self.interval <= 0 {
            self.at = None;
            self.wall = None;
            return 1;
        }
        let n = (now - at) / self.interval + 1;
        self.at = Some(at.saturating_add(n.saturating_mul(self.interval)));
        self.wall = self.wall.map(|w| w.saturating_add(n.saturating_mul(self.interval)));
        n as u64
    }

    // The itimerspec that timerfd_gettime and timer_gettime report: the interval, then the time left (zero for a timer that is not armed).
    fn spec(&self, now: i64) -> [u8; 32] {
        let mut out = [0u8; 32];
        let left = self.at.map_or(0, |at| at.saturating_sub(now).max(0));
        let interval = if self.at.is_some() { self.interval } else { 0 };
        for (i, ns) in [interval, left].into_iter().enumerate() {
            out[16 * i..16 * i + 8].copy_from_slice(&(ns / NS).to_le_bytes());
            out[16 * i + 8..16 * i + 16].copy_from_slice(&(ns % NS).to_le_bytes());
        }
        out
    }
}

// A clock whose absolute times are read on the clock of real time.
fn real_time(clock: u64) -> bool {
    matches!(clock, CLOCK_REALTIME | 8 | CLOCK_TAI)
}

// The new setting of a timer: an itimerspec from the guest (setting reads it) that is valid when no time is negative and none has 10^9 ns or more; a time
// that overflows is as far as the clock goes.
struct Setting {
    interval: i64,
    value: i64,
    zero: bool, // the value is 0 s 0 ns: the timer is disarmed
}
fn setting(p: &Proc, addr: u64) -> Result<[i64; 4], i64> {
    let raw = crate::abi!(p, return p.arm_timer_pair(addr), p.mem.read_array::<32>(addr)).ok_or(err(ARMU_ERRNO_EFAULT))?;
    let word = |i: usize| i64::from_le_bytes(raw[8 * i..8 * i + 8].try_into().unwrap_or([0; 8]));
    Ok([word(0), word(1), word(2), word(3)])
}
fn valid(w: [i64; 4]) -> Option<Setting> {
    if w[0] < 0 || w[2] < 0 || !(0..NS).contains(&w[1]) || !(0..NS).contains(&w[3]) {
        return None;
    }
    let ns = |s: i64, n: i64| s.saturating_mul(NS).saturating_add(n);
    Some(Setting { interval: ns(w[0], w[1]), value: ns(w[2], w[3]), zero: w[2] == 0 && w[3] == 0 })
}

// The alarm a setting makes at the clock now. Err is the error of the host's clock.
fn arm(p: &Proc, clock: u64, absolute: bool, s: &Setting) -> Result<Alarm, i64> {
    let now = p.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
    if now < 0 {
        return Err(now);
    }
    if s.zero {
        return Ok(Alarm::default());
    }
    let mut wall = None;
    let at = if !absolute {
        now.saturating_add(s.value)
    } else if real_time(clock) {
        wall = Some(s.value);
        let wall = p.h.clock(ARMU_HOST_CLOCK_REALTIME);
        if wall < 0 {
            return Err(wall);
        }
        now.saturating_add(s.value.saturating_sub(wall))
    } else {
        s.value
    };
    Ok(Alarm { at: Some(at), interval: s.interval, wall })
}

// ---- timerfd

// A timerfd: the state of the open file (Special::Timer), shared by dup and fork. The timerfds of a process are the files of its descriptors.
pub(crate) struct TimerFd {
    clock: u64,
    alarm: Cell<Alarm>,
    ticks: Cell<u64>,     // the expirations since the last read or the last time the timer was set
    fired: Cell<u64>,     // the times the timer was found expired so far: the wake-ups of its readers (events::wakes)
    cancel: Cell<bool>,   // set with TFD_TIMER_CANCEL_ON_SET to an absolute time of real time
    canceled: Cell<bool>, // the clock of real time was set since: the next read fails with ECANCELED, once
}

impl TimerFd {
    fn settle(&self, now: i64) {
        let mut a = self.alarm.get();
        let n = a.settle(now);
        if n > 0 {
            self.alarm.set(a);
            self.ticks.set(self.ticks.get().saturating_add(n));
            self.fired.set(self.fired.get().wrapping_add(1));
        }
    }
}

impl Kind for TimerFd {
    fn read(&self, p: &mut Proc, f: &File, addr: u64, n: u64) -> i64 {
        if n < 8 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if self.canceled.take() {
            return err(ECANCELED);
        }
        self.settle(f.host.clock(ARMU_HOST_CLOCK_MONOTONIC));
        let ticks = self.ticks.get();
        if ticks == 0 {
            return if f.status.get() as u64 & O_NONBLOCK != 0 { err(ARMU_ERRNO_EAGAIN) } else { p.wait_for(Wait::Retry, None) };
        }
        if p.put(addr, &ticks.to_le_bytes()).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        self.ticks.set(0);
        8
    }
    fn poll(&self, f: &File, events: u16, _pending: u64) -> u16 {
        self.settle(f.host.clock(ARMU_HOST_CLOCK_MONOTONIC));
        if self.ticks.get() != 0 || self.canceled.get() {
            events & POLLIN
        } else {
            0
        }
    }
    fn wakes(&self, f: &File, _posted: u64) -> (u64, u64) {
        self.settle(f.host.clock(ARMU_HOST_CLOCK_MONOTONIC));
        (self.fired.get(), 0)
    }
    // A timerfd has no position: lseek succeeds and moves nothing.
    fn seek(&self, _p: &mut Proc, _f: &File, _offset: i64, _whence: u64) -> i64 {
        0
    }
    fn close(&self, f: &File) {
        f.host.state().release(COST);
        f.host.state().timerfds.set(f.host.state().timerfds.get().saturating_sub(1));
    }
}

pub(crate) fn timerfd_create(p: &mut Proc, clock: u64, flags: u64) -> i64 {
    if flags & !(O_NONBLOCK | O_CLOEXEC) != 0 || !matches!(clock as i32, 0 | 1 | 7 | 8 | 9) {
        return err(ARMU_ERRNO_EINVAL);
    }
    if !p.takes("timerfd_create", "clock", clock) || !p.takes("timerfd_create", "flags", flags) {
        return 0;
    }
    if !p.charge(COST) {
        return err(ARMU_ERRNO_ENOMEM);
    }
    let mut f = File::new(p.h, -1, 2 | (flags & O_NONBLOCK) as u32);
    p.h.state().timerfds.set(p.h.state().timerfds.get().saturating_add(1));
    f.special = Some(Special::Timer(TimerFd {
        clock,
        alarm: Cell::new(Alarm::default()),
        ticks: Cell::new(0),
        fired: Cell::new(0),
        cancel: Cell::new(false),
        canceled: Cell::new(false),
    }));
    // A file that no descriptor takes is dropped, and Kind::close gives the charge back.
    p.install(Rc::new(f), flags & O_CLOEXEC != 0, 0)
}

// The timerfd of a descriptor: EBADF for a descriptor that is not open and EINVAL for a file of another kind.
fn timerfd_of(p: &Proc, fd: u64) -> Result<Rc<File>, i64> {
    let f = p.file(fd).ok_or(err(ARMU_ERRNO_EBADF))?;
    match f.special {
        Some(Special::Timer(_)) => Ok(f.clone()),
        _ => Err(err(ARMU_ERRNO_EINVAL)),
    }
}
fn timer_of(f: &File) -> Option<&TimerFd> {
    match &f.special {
        Some(Special::Timer(t)) => Some(t),
        _ => None,
    }
}

pub(crate) fn timerfd_settime(p: &mut Proc, fd: u64, flags: u64, new: u64, old: u64) -> i64 {
    let w = match setting(p, new) {
        Ok(w) => w,
        Err(e) => return e,
    };
    if flags & !(TFD_TIMER_ABSTIME | TFD_TIMER_CANCEL_ON_SET) != 0 {
        return err(ARMU_ERRNO_EINVAL);
    }
    let Some(s) = valid(w) else { return err(ARMU_ERRNO_EINVAL) };
    let f = match timerfd_of(p, fd) {
        Ok(f) => f,
        Err(e) => return e,
    };
    let Some(t) = timer_of(&f) else { return err(ARMU_ERRNO_EINVAL) };
    // TFD_TIMER_CANCEL_ON_SET ends a read with ECANCELED when the clock of real time is set. No call of the layer sets it (clock_settime and settimeofday stop
    // the run); a restore does, to the guest's eyes (after_restore).
    let alarm = match arm(p, t.clock, flags & TFD_TIMER_ABSTIME != 0, &s) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let now = p.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
    t.settle(now);
    let before = t.alarm.get().spec(now);
    t.alarm.set(alarm);
    t.ticks.set(0);
    t.cancel.set(flags & TFD_TIMER_CANCEL_ON_SET != 0 && alarm.wall.is_some());
    t.canceled.set(false);
    // The new time is set whether or not the old one can be written.
    if old != 0 && crate::wire!(p, Time32, p.put_arm_timer_pair(old, &before), p.put(old, &before)).is_none() {
        return err(ARMU_ERRNO_EFAULT);
    }
    0
}

pub(crate) fn timerfd_gettime(p: &mut Proc, fd: u64, addr: u64) -> i64 {
    let f = match timerfd_of(p, fd) {
        Ok(f) => f,
        Err(e) => return e,
    };
    let Some(t) = timer_of(&f) else { return err(ARMU_ERRNO_EINVAL) };
    let now = p.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
    t.settle(now);
    if crate::wire!(p, Time32, p.put_arm_timer_pair(addr, &t.alarm.get().spec(now)), p.put(addr, &t.alarm.get().spec(now))).is_some() {
        0
    } else {
        err(ARMU_ERRNO_EFAULT)
    }
}

// ---- POSIX timers

// What a POSIX timer does when it expires.
#[derive(Clone, Copy)]
enum Notify {
    None,
    // The signal, the value its siginfo carries, and the thread it is sent to (None: the process).
    Signal { sig: u64, value: u64, tid: Option<i64> },
}

#[derive(Clone, Copy)]
struct Posix {
    id: i32,
    clock: u64,
    alarm: Alarm,
    notify: Notify,
    queued: bool, // its signal was sent and has not been taken yet
    overrun: i64, // the expirations since that signal was sent, less the first: what its siginfo reports
    last: i32,    // the overrun of the signal that was taken last: timer_getoverrun
}

// The POSIX timers of one process: Proc::timers. The child of a fork starts with an empty one, and execve ends them all.
#[derive(Default)]
pub(crate) struct Process {
    list: Vec<Posix>,
    next_id: i32,
}

pub(crate) struct Group;
impl Hooks for Group {
    // The timers end as timer_delete ends them: the signal of each that still waits is taken back. Its instance is not charged (the timer was), so
    // one left queued would outlive the charge.
    fn exec(p: &mut Proc) {
        for i in 0..p.timers.list.len() {
            if let Some(mut t) = p.timers.list.get(i).copied() {
                unqueue(p, &mut t);
            }
        }
        release_all(p);
    }
    fn exit(p: &mut Proc, _wstatus: i32) {
        release_all(p);
    }
}

fn release_all(p: &mut Proc) {
    let n = std::mem::take(&mut p.timers.list).len() as u64;
    p.h.state().release(n.saturating_mul(COST));
}

// Whether the signal of t is still waiting to be taken: by the process, or by the thread it was sent to. It is told from the signals of the same
// number that others sent by the timer id its siginfo carries.
fn waiting(p: &mut Proc, t: &Posix) -> bool {
    let Notify::Signal { sig, tid, .. } = t.notify else { return false };
    sigevents_state::timer_waits(p, tid.unwrap_or(0), sig, t.id)
}

// A signal that was taken since the timer was looked at last ends: its overrun is the one timer_getoverrun reports.
fn settle_signal(p: &mut Proc, t: &mut Posix) {
    if t.queued && !waiting(p, t) {
        t.queued = false;
        t.last = t.overrun.clamp(0, OVERRUN_MAX) as i32;
    }
}

// Takes back the signal of t if it still waits: a timer that is set again, disarmed or deleted does not deliver the expiry it had counted. A signal
// of the same number from another sender is not the timer's and stays.
fn unqueue(p: &mut Proc, t: &mut Posix) {
    if let Notify::Signal { sig, tid, .. } = t.notify {
        sigevents_state::timer_withdraw(p, tid.unwrap_or(0), sig, t.id);
    }
    t.queued = false;
}

fn send(p: &mut Proc, t: &Posix) {
    let Notify::Signal { sig, value, tid } = t.notify else { return };
    let mut tail = [0u8; 16];
    tail[0..4].copy_from_slice(&t.id.to_le_bytes());
    tail[4..8].copy_from_slice(&(t.overrun.clamp(0, OVERRUN_MAX) as i32).to_le_bytes());
    tail[8..16].copy_from_slice(&value.to_le_bytes());
    // The signal that still waits is told of the expiries it missed; otherwise a new one is sent.
    let tid = tid.unwrap_or(0);
    if !sigevents_state::timer_update(p, tid, sig, t.id, tail) {
        sigevents_state::post(p, tid, sig, sigevents_state::Instance::timer(tail));
    }
}

// A restore is a set of the clock of real time to the guest: the alarms of absolute real time are where the new host's clock puts them, and the timerfds
// that asked to be canceled by such a set are. wall and mono are the clocks of real and of guest monotonic time now.
pub(crate) fn after_restore(p: &mut Proc, wall: i64, mono: i64) {
    let rebase = |a: &mut Alarm| {
        if let (Some(w), Some(_)) = (a.wall, a.at) {
            a.at = Some(mono.saturating_add(w.saturating_sub(wall)));
        }
    };
    for fd in p.fds.iter() {
        if let Some(Special::Timer(t)) = fd.file.as_deref().and_then(|f| f.special.as_ref()) {
            let mut a = t.alarm.get();
            rebase(&mut a);
            t.alarm.set(a);
            if t.cancel.get() && a.wall.is_some() {
                t.canceled.set(true);
                // Waiters and epoll edges see a change, as for an expiry.
                t.fired.set(t.fired.get().wrapping_add(1));
            }
        }
    }
    for t in p.timers.list.iter_mut() {
        rebase(&mut t.alarm);
    }
}

// The earliest time, in ns of the host's monotonic clock, at which a timer or a timerfd of p expires. The scheduler calls fire when it has come, and when
// every thread waits the host is asked to sleep no longer than until then (timeout_ns of the outcome), as for the interval timer.
pub(crate) fn next(p: &Proc) -> Option<i64> {
    let files = p.fds.iter().filter_map(|fd| match fd.file.as_deref()?.special {
        Some(Special::Timer(ref t)) => t.alarm.get().at,
        _ => None,
    });
    files.chain(p.timers.list.iter().filter_map(|t| t.alarm.at)).min()
}

// Whether the process has a POSIX timer, armed or not (a core file of armuser says so: core_note.rs).
pub(crate) fn any(p: &Proc) -> bool {
    !p.timers.list.is_empty()
}

// Whether next(p) has a time: it stops at the first timer that is armed, where next reads every descriptor to find the earliest. The scheduler asks
// this between two stretches of every process, so the descriptors are read only while some process of the run has a timerfd open.
pub(crate) fn armed(p: &Proc) -> bool {
    p.timers.list.iter().any(|t| t.alarm.at.is_some())
        || p.h.state().timerfds.get() != 0
            && p.fds
                .iter()
                .any(|fd| matches!(fd.file.as_deref().and_then(|f| f.special.as_ref()), Some(Special::Timer(t)) if t.alarm.get().at.is_some()))
}

// The time now has come, and next(p) is not after it: count the expirations and post the signals. After the host slept, now is the time it was asked to
// sleep until, which the layer takes as passed whatever the clock reads: what is due at now has expired.
pub(crate) fn fire(p: &mut Proc, now: i64) {
    for fd in p.fds.iter() {
        if let Some(Special::Timer(t)) = fd.file.as_deref().and_then(|f| f.special.as_ref()) {
            t.settle(now);
        }
    }
    for i in 0..p.timers.list.len() {
        let Some(mut t) = p.timers.list.get(i).copied() else { break };
        let n = t.alarm.settle(now);
        if n == 0 {
            continue;
        }
        settle_signal(p, &mut t);
        if matches!(t.notify, Notify::Signal { .. }) {
            // A signal that waits still stands for the expiries since: its siginfo is told how many it missed.
            t.overrun = if t.queued { t.overrun.saturating_add(n as i64).min(OVERRUN_MAX) } else { (n as i64 - 1).min(OVERRUN_MAX) };
            t.queued = true;
            send(p, &t);
        }
        if let Some(slot) = p.timers.list.get_mut(i) {
            *slot = t;
        }
    }
}

// Counts what is due on the clock before a call looks at a timer, so that a call never sees a time that has passed as one to come.
fn catch_up(p: &mut Proc) {
    let now = p.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
    if now >= 0 {
        fire(p, now);
    }
}

fn index(p: &Proc, id: u64) -> Option<usize> {
    let id = id as i32;
    p.timers.list.iter().position(|t| t.id == id)
}

pub(crate) fn timer_create(p: &mut Proc, clock: u64, sevp: u64, idp: u64) -> i64 {
    let clock = match clock_id(clock) {
        ClockId::Table(id @ (0 | 1 | 2 | 3 | 7 | 8 | 9 | 11)) => id,
        ClockId::Table(4..=6) => return err(EOPNOTSUPP),
        // The id clock_getcpuclockid gives is a clock of CPU time as 2 and 3 are, and stops the run under the same name.
        ClockId::Cpu { per_thread, .. } => 2 + per_thread as u64,
        _ => return err(ARMU_ERRNO_EINVAL),
    };
    if matches!(clock, 2 | 3) {
        return p.limit("timer_create", "with a clock of CPU time", "");
    }
    if !p.takes("timer_create", "clock", clock) {
        return 0;
    }
    let notify = if sevp == 0 {
        Notify::Signal { sig: SIGALRM, value: 0, tid: None } // the value is the id, which is not chosen yet
    } else {
        // A struct sigevent is 64 bytes: the value at 0, the signal at 8, the notification at 12 and the thread at 16.
        let Some(raw) = crate::abi!(p, p.arm_sigevent(sevp), p.mem.read_array::<64>(sevp)) else { return err(ARMU_ERRNO_EFAULT) };
        let int = |at: usize| i32::from_le_bytes(raw[at..at + 4].try_into().unwrap_or([0; 4]));
        let value = u64::from_le_bytes(raw[0..8].try_into().unwrap_or([0; 8]));
        let (signo, notify, tid) = (int(8), int(12), int(16));
        match notify {
            1 => Notify::None, // SIGEV_NONE: no signal, so none is checked
            0 | 2 | 4 if (1..=64).contains(&signo) => {
                // SIGEV_SIGNAL, SIGEV_THREAD (a signal as far as the kernel is concerned) and SIGEV_THREAD_ID, which names a thread of this process.
                if notify == 4 && !p.each_thread().any(|t| t.tid == tid as i64) {
                    return err(ARMU_ERRNO_EINVAL);
                }
                Notify::Signal { sig: signo as u64, value, tid: if notify == 4 { Some(tid as i64) } else { None } }
            }
            _ => return err(ARMU_ERRNO_EINVAL),
        }
    };
    if p.timers.list.len() >= MAX_TIMERS {
        return p.limit("timer_create", "more timers than the layer keeps for one process", "");
    }
    if !p.charge(COST) {
        return err(ARMU_ERRNO_ENOMEM);
    }
    // The ids count up from 0 in each process, and a deleted one is not given again until the count wraps.
    let mut id = p.timers.next_id;
    while p.timers.list.iter().any(|t| t.id == id) {
        id = id.wrapping_add(1) & i32::MAX;
    }
    p.timers.next_id = id.wrapping_add(1) & i32::MAX;
    let notify = match notify {
        Notify::Signal { sig, tid, .. } if sevp == 0 => Notify::Signal { sig, value: id as u64, tid },
        n => n,
    };
    if p.put(idp, &id.to_le_bytes()).is_none() {
        p.h.state().release(COST);
        return err(ARMU_ERRNO_EFAULT);
    }
    p.timers.list.push(Posix { id, clock, alarm: Alarm::default(), notify, queued: false, overrun: 0, last: 0 });
    0
}

pub(crate) fn timer_settime(p: &mut Proc, id: u64, flags: u64, new: u64, old: u64) -> i64 {
    if new == 0 {
        return err(ARMU_ERRNO_EINVAL);
    }
    let w = match setting(p, new) {
        Ok(w) => w,
        Err(e) => return e,
    };
    let Some(s) = valid(w) else { return err(ARMU_ERRNO_EINVAL) };
    catch_up(p);
    let Some(i) = index(p, id) else { return err(ARMU_ERRNO_EINVAL) };
    let Some(mut t) = p.timers.list.get(i).copied() else { return err(ARMU_ERRNO_EINVAL) };
    // The kernel looks at the one flag it knows and ignores the others.
    let alarm = match arm(p, t.clock, flags & TIMER_ABSTIME != 0, &s) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let now = p.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
    let before = t.alarm.spec(now);
    unqueue(p, &mut t);
    t.alarm = alarm;
    t.overrun = 0;
    t.last = 0;
    if let Some(slot) = p.timers.list.get_mut(i) {
        *slot = t;
    }
    // The new time is set whether or not the old one can be written.
    if old != 0 && p.put(old, &before).is_none() {
        return err(ARMU_ERRNO_EFAULT);
    }
    0
}

pub(crate) fn timer_gettime(p: &mut Proc, id: u64, addr: u64) -> i64 {
    catch_up(p);
    let Some(i) = index(p, id) else { return err(ARMU_ERRNO_EINVAL) };
    let Some(t) = p.timers.list.get(i).copied() else { return err(ARMU_ERRNO_EINVAL) };
    let now = p.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
    if crate::wire!(p, Time32, p.put_arm_timer_pair(addr, &t.alarm.spec(now)), p.put(addr, &t.alarm.spec(now))).is_some() {
        0
    } else {
        err(ARMU_ERRNO_EFAULT)
    }
}

pub(crate) fn timer_getoverrun(p: &mut Proc, id: u64) -> i64 {
    catch_up(p);
    let Some(i) = index(p, id) else { return err(ARMU_ERRNO_EINVAL) };
    let Some(mut t) = p.timers.list.get(i).copied() else { return err(ARMU_ERRNO_EINVAL) };
    settle_signal(p, &mut t);
    if let Some(slot) = p.timers.list.get_mut(i) {
        *slot = t;
    }
    t.last as i64
}

pub(crate) fn timer_delete(p: &mut Proc, id: u64) -> i64 {
    let Some(i) = index(p, id) else { return err(ARMU_ERRNO_EINVAL) };
    let Some(mut t) = p.timers.list.get(i).copied() else { return err(ARMU_ERRNO_EINVAL) };
    unqueue(p, &mut t);
    p.timers.list.remove(i);
    p.h.state().release(COST);
    0
}
