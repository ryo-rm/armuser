#![forbid(unsafe_code)]

mod control;
mod counter;
mod poll;
mod select;

use crate::answer::{Answer, Halt};
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::events::{self, Flags, EDGE, EXCLUSIVE};
use armuser_linux_logic::io::byte_count;
// Waiting for events: the readiness of a file as poll sees it, the waits with a timeout (ppoll, epoll_pwait), eventfd and epoll.
use crate::host::*;
use crate::syscall::calls::hooks::Kind;
use crate::syscall::RDEV_RANDOM;
use crate::thread::{Until, Wait};
use crate::{Epoll, EventFd, File, Pipe, Proc, Special, Watch};
use alloc::collections::BTreeMap;
use alloc::rc::Rc;

pub(crate) const POLLIN: u16 = 1;
pub(crate) const POLLPRI: u16 = 2;
pub(crate) const POLLRDNORM: u16 = 0x40;
pub(crate) const POLLWRNORM: u16 = 0x100;
pub(crate) const POLLWRBAND: u16 = 0x200;
pub(crate) const POLLOUT: u16 = 4;
pub(crate) const POLLERR: u16 = 8;
pub(crate) const POLLHUP: u16 = 16;
const POLLRDHUP: u16 = 0x2000;
pub(crate) const PIPE_CAP: usize = 65536;
// A write of at most this many bytes goes into a pipe whole or not at all (syscall.rs, pipe_write). The write end is writable while that much fits,
// as on a kernel, whose pipe is not writable once it has no free page.
pub(crate) const PIPE_BUF: usize = 4096;
// What a watch of an epoll set takes of the budget of host memory: more than the size of the entry, for the room a growing list leaves empty.
pub(crate) const WATCH_COST: u64 = 128;
const O_NONBLOCK: u32 = 0o4000;
pub(crate) const EPOLLONESHOT: u32 = 1 << 30;
// The events that ask about writing; the others that are not an error or a hang-up ask about reading.
const WRITE_EVENTS: u32 = 4 | 0x100 | 0x200; // EPOLLOUT, EPOLLWRNORM, EPOLLWRBAND
const READ_EVENTS: u32 = 1 | 2 | 0x40 | 0x80 | 0x400 | 0x2000; // EPOLLIN, EPOLLPRI, EPOLLRDNORM, EPOLLRDBAND, EPOLLMSG, EPOLLRDHUP

// The most sets one inside the other that a kernel accepts, counting the outermost and the innermost (epoll_ctl(2): a deeper nesting is ELOOP).
const MAX_NEST: u32 = 5;

pub(crate) enum Parked {
    Waiting,
    Expired,
}

// The thread that asks what a file is ready for, as far as a file's answer depends on it: the signals pending for it or its process, and the count
// of the signals its process was sent (the wake-ups of a signalfd).
#[derive(Clone, Copy)]
pub(crate) struct Asker {
    pub pending: u64,
    pub posted: u64,
}

// Visit each epoll set once, however many paths lead to it. Sample each timerfd once too:
// a second entry for output must not settle an expiry after the first checked for input.
#[derive(Default)]
pub(crate) struct Looked {
    readable: BTreeMap<usize, bool>,
    pub timer_wait: crate::timers_state::Interests,
}

// The poll events the file is ready for, of the events asked. A file with nothing to wait for (a host file, a standard stream) is always ready.
// who is the thread that asks: its pending signals are what a descriptor of signals reports. looked is shared by all the files one call asks about.
pub(crate) fn readiness_in(f: &File, events: u16, who: Asker, looked: &mut Looked) -> u16 {
    if let Some(pipe) = &f.pipe {
        return pipe.readiness(f, events);
    }
    match &f.special {
        // Readable when the counter is not zero, and writable when a write of 1 would go in.
        Some(Special::Event(e)) => {
            (if e.count.get() != 0 { events & POLLIN } else { 0 }) | (if e.count.get() < u64::MAX - 1 { events & POLLOUT } else { 0 })
        }
        Some(Special::Epoll(ep)) => {
            if events & POLLIN != 0 && set_ready(f, ep, who, looked) {
                events & POLLIN
            } else {
                0
            }
        }
        Some(Special::Timer(t)) => {
            let ready = *looked.readable.entry(core::ptr::from_ref(f).addr()).or_insert_with(|| t.poll(f, POLLIN, who.pending) != 0);
            // An edge-triggered watch can wait for another expiry even when the timer is readable.
            if events & POLLIN != 0 {
                t.watch(&mut looked.timer_wait);
            }
            if ready {
                events & POLLIN
            } else {
                0
            }
        }
        Some(Special::Signal(s)) => {
            if events & POLLIN != 0 {
                looked.timer_wait.signals |= s.mask.get();
            }
            s.poll(f, events, who.pending)
        }
        // A descriptor of a group's kind answers for itself (calls/hooks.rs).
        Some(other) => other.kind().map_or(events & (POLLIN | POLLOUT), |k| k.poll(f, events, who.pending)),
        // A stream of the host (a standard stream: the layer opened it by no path) is ready when the host says so, and so is a device of the host. A
        // file opened by its path is otherwise a regular file or a device the layer serves, which never waits.
        None if !f.reopen && f.hfd.get() >= 0 => f.host.poll(f.hfd.get(), events),
        None if f.is_host_device() => match f.handle() {
            hfd if hfd >= 0 => f.host.poll(hfd, events),
            _ => events & (POLLIN | POLLOUT),
        },
        None if f.chr && f.rdev == RDEV_RANDOM => events & (POLLIN | POLLRDNORM),
        None => events & (POLLIN | POLLRDNORM | POLLOUT | POLLWRNORM),
    }
}

// Whether an epoll set has an event to report. The sets form no cycle (epoll_ctl refuses one); a set met again while it is being looked at counts as
// having none, so that a state that is not so cannot run away.
fn set_ready(f: &File, ep: &Epoll, who: Asker, looked: &mut Looked) -> bool {
    let key = core::ptr::from_ref(f).addr();
    if let Some(&known) = looked.readable.get(&key) {
        return known;
    }
    looked.readable.insert(key, false);
    let any = ep.watches.try_borrow().is_ok_and(|ws| ws.iter().any(|w| w.armed && w.file.upgrade().is_some_and(|t| due(w, &t, who, looked).1 != 0)));
    looked.readable.insert(key, any);
    any
}

// The wake-ups a file has had so far, counted apart for what concerns a reader (bytes arrived, a connection arrived, the other end closed) and a
// writer (room appeared, the other end closed). An edge-triggered watch reports a file again only after a count it asked about has moved. A kind
// with no count of its own (a stream of the host, a socket the host carries) counts the calls the guest made on the file instead: such a file is
// reported again after the guest read or wrote it, or when it becomes ready after an epoll_pwait saw that it was not.
pub(crate) fn wakes(f: &File, who: Asker) -> (u64, u64) {
    if let Some(pipe) = &f.pipe {
        pipe.note();
        return pipe.wakes.get();
    }
    match &f.special {
        Some(Special::Event(e)) => e.wakes.get(),
        Some(Special::Epoll(_)) => (0, 0),
        Some(other) => other.kind().map_or((0, 0), |k| k.wakes(f, who.posted)),
        None => (f.touched.get(), f.touched.get()),
    }
}

impl Pipe {
    fn readiness(&self, f: &File, events: u16) -> u16 {
        let held = self.buf.try_borrow().map_or(0, |b| b.len());
        if f.writes() {
            (if self.free_space() != 0 { events & (POLLOUT | POLLWRNORM) } else { 0 }) | (if self.readers.get() == 0 { POLLERR } else { 0 })
        } else {
            (if held != 0 { events & (POLLIN | POLLRDNORM) } else { 0 }) | (if self.writers.get() == 0 { POLLHUP } else { 0 })
        }
    }

    pub(crate) fn free_space(&self) -> usize {
        PIPE_CAP.saturating_sub(self.slots.borrow().len().saturating_mul(PIPE_BUF))
    }

    #[expect(clippy::fn_params_excessive_bools, reason = "pipe transfer and restore interface")]
    pub(crate) fn append_pages(&self, mut n: usize, mergeable: bool) {
        let mut slots = self.slots.borrow_mut();
        while n != 0 {
            let part = n.min(PIPE_BUF);
            slots.push_back(part);
            self.tail_room.set(if mergeable { PIPE_BUF.abs_diff(part) } else { 0 });
            n = n.abs_diff(part);
        }
    }

    pub(crate) fn consume(&self, mut n: usize) {
        let mut slots = self.slots.borrow_mut();
        let full = slots.len() == PIPE_CAP / PIPE_BUF;
        while let Some(first) = slots.front_mut() {
            if n < *first {
                *first = first.abs_diff(n);
                break;
            }
            n = n.abs_diff(*first);
            slots.pop_front();
        }
        if slots.is_empty() {
            self.tail_room.set(0);
        }
        if full && slots.len() < PIPE_CAP / PIPE_BUF {
            let (r, w) = self.wakes.get();
            self.wakes.set((r, w.wrapping_add(1)));
        }
    }

    // Counts the wake-ups of a change of the pipe: bytes that arrived wake the readers, room that made the write end writable again wakes the
    // writers, and the close of the last end of one side wakes both. Called after every change; it compares with what it saw last, so a second call counts nothing.
    pub(crate) fn note(&self) {
        let now = (self.buf.try_borrow().map_or(self.level.get().0, |b| b.len()), self.readers.get() == 0, self.writers.get() == 0);
        let was = self.level.replace(now);
        let (mut r, mut w) = self.wakes.get();
        // The counts only ever differ or not: they wrap.
        if now.0 > was.0 {
            r = r.wrapping_add(1);
        }
        if (now.1, now.2) != (was.1, was.2) {
            (r, w) = (r.wrapping_add(1), w.wrapping_add(1));
        }
        self.wakes.set((r, w));
    }
}

// The sides a watch asks about: reading, writing. One that asks about neither is told of both.
fn sides(events: u32) -> (bool, bool) {
    let (reads, writes) = (events & READ_EVENTS != 0, events & WRITE_EVENTS != 0);
    (reads || !writes, writes || !reads)
}

// Whether blocked waiters of other sets have claimed every wake-up the watch asks about.
fn taken_by_another_set(w: &Watch, f: &File, who: Asker) -> bool {
    if w.events & EXCLUSIVE == 0 || w.claimed {
        return false;
    }
    let Some(taken) = f.taken.get() else { return false };
    let (now, (reads, writes)) = (wakes(f, who), sides(w.events));
    (!reads || now.0 <= taken.0) && (!writes || now.1 <= taken.1)
}

// A blocked waiter that reports claims one wake-up of each side it asks about, of those that came after it blocked, and leaves the others to the
// waiters that run after it.
fn claim(w: &mut Watch, f: &File, now: (u64, u64)) {
    let taken = f.taken.get().unwrap_or(w.blocked);
    let mut taken = (taken.0.max(w.blocked.0), taken.1.max(w.blocked.1));
    let (reads, writes) = sides(w.events);
    taken.0 = taken.0.saturating_add(u64::from(reads && now.0 > taken.0));
    taken.1 = taken.1.saturating_add(u64::from(writes && now.1 > taken.1));
    f.taken.set(Some(taken));
    w.claimed = true;
}

// What a watch has to say now: the events its file is ready for (the level), and those of them it reports. A level-triggered watch reports its
// level. An edge-triggered one reports it when it was just added or modified, when the level has an event it did not have when the set was last
// waited on, or when a wake-up it asked about came since its last report.
fn due(w: &Watch, f: &File, who: Asker, looked: &mut Looked) -> (u16, u16) {
    // An end of the file, by a close or a shutdown of the other end, is for every waiter: a kernel wakes all of them.
    const ENDED: u16 = POLLERR | POLLHUP | POLLRDHUP;
    if taken_by_another_set(w, f, who) && readiness_in(f, ENDED, who, looked) & ENDED == 0 {
        return (0, 0);
    }
    let wanted = wanted(w.events);
    let level = readiness_in(f, wanted, who, looked) & wanted;
    if level == 0 || w.events & EDGE == 0 || w.fresh || level & !w.last != 0 {
        return (level, level);
    }
    let (r, wr) = wakes(f, who);
    let (reads, writes) = (w.events & READ_EVENTS != 0, w.events & WRITE_EVENTS != 0);
    let edge = if reads || writes { (reads && r != w.seen.0) || (writes && wr != w.seen.1) } else { (r, wr) != w.seen };
    (level, if edge { level } else { 0 })
}

// The sets nested through f, counted down from f: 1 for a set that watches no set. `seen` holds what is counted already, so each set is walked once.
// The sets form no cycle (epoll_ctl refuses one), and the depth is cut at twice the limit so that a state that is not so cannot run away.
fn nest_below(f: &File, seen: &mut BTreeMap<usize, u32>, depth: u32) -> u32 {
    let Some(Special::Epoll(set)) = &f.special else { return 0 };
    let key = core::ptr::from_ref(f).addr();
    if let Some(&n) = seen.get(&key) {
        return n;
    }
    let mut most = 0;
    if depth < 2 * MAX_NEST {
        let inner: Vec<Rc<File>> = set.watches.try_borrow().map(|w| w.iter().filter_map(|w| w.file.upgrade()).collect()).unwrap_or_default();
        most = inner.iter().map(|i| nest_below(i, seen, depth.saturating_add(1))).max().unwrap_or(0);
    }
    seen.insert(key, most.saturating_add(1));
    most.saturating_add(1)
}

// The same, counted up from f through the sets that watch it.
fn nest_above(f: &File, seen: &mut BTreeMap<usize, u32>, depth: u32) -> u32 {
    let Some(Special::Epoll(set)) = &f.special else { return 0 };
    let key = core::ptr::from_ref(f).addr();
    if let Some(&n) = seen.get(&key) {
        return n;
    }
    let mut most = 0;
    if depth < 2 * MAX_NEST {
        let outer: Vec<Rc<File>> = set.parents.try_borrow().map(|w| w.iter().filter_map(|w| w.upgrade()).collect()).unwrap_or_default();
        most = outer.iter().map(|o| nest_above(o, seen, depth.saturating_add(1))).max().unwrap_or(0);
    }
    seen.insert(key, most.saturating_add(1));
    most.saturating_add(1)
}

// Whether `needle` is f or a set nested in f. `seen` holds the sets that were walked and do not hold it, so each is walked once.
fn nests(f: &File, needle: &File, seen: &mut BTreeMap<usize, u32>, depth: u32) -> bool {
    if core::ptr::eq(f, needle) {
        return true;
    }
    let Some(Special::Epoll(set)) = &f.special else { return false };
    if depth >= 2 * MAX_NEST || seen.insert(core::ptr::from_ref(f).addr(), 0).is_some() {
        return false;
    }
    let inner: Vec<Rc<File>> = set
        .watches
        .try_borrow()
        .map(|w| w.iter().filter_map(|w| w.file.upgrade()).filter(|i| matches!(i.special, Some(Special::Epoll(_)))).collect())
        .unwrap_or_default();
    inner.iter().any(|i| nests(i, needle, seen, depth.saturating_add(1)))
}

impl Proc {
    // r is what the host answered to a read or a write of f. ARMU_ERRNO_EAGAIN is "not now" (host.h): on a descriptor without O_NONBLOCK the thread waits,
    // the call runs again at every turn of the thread, and when every thread waits the step returns to the host (ArmuLinux::idle). Some is the
    // result of the system call that waits; None leaves r to the caller.
    pub(crate) fn host_waits(&mut self, f: &File, r: i32) -> bool {
        // A file opened by its path never waits for the host (host.h), as readiness() takes it, unless it is a device of the host.
        if r != -ARMU_ERRNO_EAGAIN || (f.reopen && !f.is_host_device()) || f.status.get() & O_NONBLOCK != 0 {
            return false;
        }
        self.h.state().host_wait.set(true);
        self.halt(Halt::RETRY);
        true
    }

    // The calling thread, as a file that is asked what it is ready for sees it.
    pub(crate) fn asker(&self) -> Asker {
        Asker { pending: self.th.pending | self.pending, posted: crate::syscall::calls::sigevents_state::posted(self) }
    }

    // The deadline of a wait that is given a time to wait. The first run of the call sets it from the clock; a run again finds it in the thread.
    pub(crate) fn deadline(&self, span: i64) -> i64 {
        if self.th.resumed() {
            self.th.deadline.unwrap_or(0)
        } else {
            self.h.clock(ARMU_HOST_CLOCK_MONOTONIC).saturating_add(span)
        }
    }

    // A wait for events that found none: until the deadline, or for ever with None. The call runs again at every turn until it finds an event or the
    // deadline passes; the scheduler may end the wait (done) at the deadline whatever the clock reads.
    pub(crate) fn park(&mut self, until: Option<i64>) -> Parked {
        self.park_call(Wait::Poll, until.map(|mono| Until { mono, wall: None }))
    }

    pub(crate) fn park_call(&mut self, wait: Wait, until: Option<Until>) -> Parked {
        let Some(halt) = self.poll_halt(wait, until) else { return Parked::Expired };
        self.halt(halt);
        Parked::Waiting
    }

    pub(crate) fn poll_halt(&mut self, wait: Wait, until: Option<Until>) -> Option<Halt> {
        if let Some(end) = until {
            if self.th.done.take().is_some() || self.h.clock(ARMU_HOST_CLOCK_MONOTONIC) >= end.mono {
                return None;
            }
        }
        Some(Halt::Park { wait, until })
    }

    // park for a call that fails with EINTR when its time has passed and its mask lets a pending signal through: it waits one more turn, in which the
    // scheduler acts on the signal.
    pub(crate) fn park_for_signal(&mut self, until: Option<i64>) -> Parked {
        let parked = self.park(until);
        match (&parked, until) {
            (Parked::Expired, Some(deadline)) if crate::syscall::calls::sigevents_state::unblocked_by_wait_mask(self) => {
                self.halt(Halt::Park { wait: Wait::Poll, until: Some(Until { mono: deadline, wall: None }) });
                Parked::Waiting
            }
            _ => parked,
        }
    }

    // The calls that wait with a timespec give back the time they did not use (a kernel does, whatever the C library shows of it).
    pub(crate) fn leave_time(&mut self, addr: u64, deadline: i64) {
        let left = deadline.saturating_sub(self.h.clock(ARMU_HOST_CLOCK_MONOTONIC)).max(0);
        let mut ts = [0u8; 16];
        let (s, ns) = ts.split_at_mut(8);
        s.copy_from_slice(&(left / 1_000_000_000).to_le_bytes());
        ns.copy_from_slice(&(left % 1_000_000_000).to_le_bytes());
        let _ = crate::abi!(self, self.arm_wait_time(addr, &mut ts), self.put(addr, &ts));
    }
}

fn wanted(events: u32) -> u16 {
    let [a, b, ..] = events.to_le_bytes();
    u16::from_le_bytes([a, b]) | POLLERR | POLLHUP
}

fn descriptor(fd: i32) -> u64 {
    u64::from(fd.cast_unsigned())
}

#[cfg(test)]
mod tests;
