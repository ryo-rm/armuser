#![forbid(unsafe_code)]

use super::hooks::{Hooks, Kind};
use super::sigevents_state;
use crate::answer::{Answer, Halt};
use crate::events::POLLIN;
use crate::host::Clock;
use crate::proc::Arrival;
use crate::syscall::*;
use crate::Wait;
use crate::{File, Proc, Special};
use alloc::collections::BTreeMap;
use alloc::rc::{Rc, Weak};
use armuser_linux_logic::args::{int, Args};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{byte_count, Buffer};
use armuser_linux_logic::signals::Signo;
use armuser_linux_logic::timers::{Alarm, CreateFd, CreateFlags, Notify, Set, SetFlags, Setting};
use core::cell::{Cell, RefCell};

pub(crate) mod calls;
mod wake;
pub(crate) use wake::{armed, fire, interval_signal, wake_deadline};
use wake::{post, Target};

const SIGALRM: u64 = 14;
const COST: u64 = 128;
pub(crate) const MAX_TIMERS: usize = 4096;
const OVERRUN_MAX: i64 = 2_147_483_647;

// A blocked call holds a reference for each timerfd it reads or watches for input. The file
// holds only a weak reference, so ending the wait also cancels it on every shared descriptor.
#[derive(Default)]
pub(crate) struct Interests {
    readers: Vec<Rc<()>>,
    pub signals: u64, // rt_sigtimedwait and reads or polls of signalfds, even with the signal masked
}

// A timerfd: the state of the open file (Special::Timer), shared by dup and fork. The timerfds of a process are the files of its descriptors.
pub(crate) struct TimerFd {
    clock: i32,
    alarm: Cell<Alarm>,
    readers: RefCell<Weak<()>>,
    ticks: Cell<u64>,     // the expirations since the last read or the last time the timer was set
    fired: Cell<u64>,     // the times the timer was found expired so far: the wake-ups of its readers (events::wakes)
    cancel: Cell<bool>,   // set with TFD_TIMER_CANCEL_ON_SET to an absolute time of real time
    canceled: Cell<bool>, // the clock of real time was set since: the next read fails with ECANCELED, once
}

impl TimerFd {
    pub(crate) fn watch(&self, interests: &mut Interests) {
        let mut readers = self.readers.borrow_mut();
        let group = readers.upgrade().unwrap_or_else(|| {
            let group = Rc::new(());
            *readers = Rc::downgrade(&group);
            group
        });
        interests.readers.push(group);
    }

    fn settle(&self, h: Host, now: i64) {
        let mut a = self.alarm.get();
        let n = a.settle(now);
        if n > 0 {
            self.alarm.set(a);
            self.ticks.set(self.ticks.get().saturating_add(n));
            self.fired.set(self.fired.get().wrapping_add(1));
            Target::Readers(self).wake(h);
            self.readers.take(); // another expiry wakes only calls that block again
        }
    }
}

impl Kind for TimerFd {
    fn read(&self, p: &mut Proc, f: &File, Buffer { addr, len: n }: Buffer) -> Answer {
        if n < 8 {
            return Err(Errno::EINVAL.into());
        }
        if self.canceled.take() {
            return Err(Errno::ECANCELED.into());
        }
        self.settle(f.host, f.host.clock(ARMU_HOST_CLOCK_MONOTONIC));
        let ticks = self.ticks.get();
        if ticks == 0 {
            if u64::from(f.status.get()) & O_NONBLOCK != 0 {
                return Err(Errno::EAGAIN.into());
            }
            p.halt(Halt::RETRY);
            self.watch(&mut p.th.timer_wait);
            return Ok(0);
        }
        if p.put(addr, &ticks.to_le_bytes()).is_none() {
            return Err(Errno::EFAULT.into());
        }
        self.ticks.set(0);
        Ok(8)
    }
    fn poll(&self, f: &File, events: u16, _pending: u64) -> u16 {
        self.settle(f.host, f.host.clock(ARMU_HOST_CLOCK_MONOTONIC));
        if self.ticks.get() != 0 || self.canceled.get() {
            events & POLLIN
        } else {
            0
        }
    }
    // Report the edge from the same observation as the level (events::Looked).
    fn wakes(&self, _f: &File, _posted: u64) -> (u64, u64) {
        (self.fired.get(), 0)
    }
    // A timerfd has no position: lseek succeeds and moves nothing.
    fn seek(&self, _p: &mut Proc, _f: &File, _offset: i64, _whence: u64) -> Answer {
        Ok(0)
    }
    fn close(&self, f: &File) {
        f.host.state().release(COST);
        f.host.state().timerfds.set(f.host.state().timerfds.get().saturating_sub(1));
    }
}

#[derive(Clone, Copy)]
struct Posix {
    id: i32,
    clock: i32,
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
    // Even a disarmed SIGEV_THREAD_ID timer can be armed again after its target exits.
    targets: BTreeMap<i64, usize>,
}

impl Process {
    pub(crate) fn holds_thread(&self, tid: i64) -> bool {
        self.targets.contains_key(&tid)
    }

    pub(crate) fn thread_ids(&self) -> impl Iterator<Item = i64> + '_ {
        self.targets.keys().copied()
    }

    pub(crate) fn valid_targets(&self) -> bool {
        let mut targets = BTreeMap::new();
        for t in &self.list {
            if let Notify::Signal { tid: Some(tid), .. } = t.notify {
                if !crate::proc::valid_tid(tid) {
                    return false;
                }
                let count = targets.entry(tid).or_insert(0usize);
                *count = count.saturating_add(1);
            }
        }
        targets == self.targets
    }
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
    let n = byte_count(core::mem::take(&mut p.timers.list).len());
    p.timers.targets.clear();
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
        t.last = i32::try_from(t.overrun.max(0)).unwrap_or(i32::MAX);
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
    let (timer, value_bytes) = tail.split_at_mut(8);
    let (id, overrun) = timer.split_at_mut(4);
    id.copy_from_slice(&t.id.to_le_bytes());
    overrun.copy_from_slice(&(i32::try_from(t.overrun.max(0)).unwrap_or(i32::MAX)).to_le_bytes());
    value_bytes.copy_from_slice(&value.to_le_bytes());
    // The signal that still waits is told of the expiries it missed; otherwise a new one is sent.
    let tid = tid.unwrap_or(0);
    let instance = sigevents_state::Instance::timer(tail);
    let target = armuser_linux_logic::signals::queue::Target { tid, sig };
    if !sigevents_state::update_timer(p, target, t.id, instance) {
        post(p, sig, tid, instance);
    }
}

// A restore is a set of the clock of real time to the guest: the alarms of absolute real time are where the new host's clock puts them, and the timerfds
// that asked to be canceled by such a set are. wall and mono are the clocks of real and of guest monotonic time now.

pub(crate) fn after_restore(p: &mut Proc, wall: i64, mono: i64) {
    for fd in p.fds.iter() {
        if let Some(Special::Timer(t)) = fd.file.as_deref().and_then(|f| f.special.as_ref()) {
            let mut a = t.alarm.get();
            a.rebase(wall, mono);
            t.alarm.set(a);
            if t.cancel.get() && a.wall().is_some() {
                t.canceled.set(true);
                // Waiters and epoll edges see a change, as for an expiry.
                t.fired.set(t.fired.get().wrapping_add(1));
            }
        }
    }
    for t in p.timers.list.iter_mut() {
        t.alarm.rebase(wall, mono);
    }
}

// Whether the process has a POSIX timer, armed or not (a core file of armuser says so: core_note.rs).
pub(crate) fn any(p: &Proc) -> bool {
    !p.timers.list.is_empty()
}

fn timer_of(f: &File) -> Option<&TimerFd> {
    let Some(Special::Timer(timer)) = &f.special else { return None };
    Some(timer)
}
