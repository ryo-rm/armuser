// Waiting for events: the readiness of a file as poll sees it, the waits with a timeout (ppoll, epoll_pwait), eventfd and epoll.
use crate::host::*;
use crate::syscall::err;
use crate::thread::Wait;
use crate::{Epoll, EventFd, File, Pipe, Proc, Special, Watch};
use std::collections::BTreeMap;
use std::rc::Rc;

pub(crate) const POLLIN: u16 = 1;
pub(crate) const POLLOUT: u16 = 4;
const POLLERR: u16 = 8;
const POLLHUP: u16 = 16;
const POLLRDHUP: u16 = 0x2000;
pub(crate) const PIPE_CAP: usize = 65536;
// A write of at most this many bytes goes into a pipe whole or not at all (syscall.rs, pipe_write). The write end is writable while that much fits,
// as on a kernel, whose pipe is not writable once it has no free page.
pub(crate) const PIPE_BUF: usize = 4096;
// What a watch of an epoll set takes of the budget of host memory: more than the size of the entry, for the room a growing list leaves empty.
pub(crate) const WATCH_COST: u64 = 128;
const O_NONBLOCK: u64 = 0o4000;
const O_CLOEXEC: u64 = 0o2000000;
const EFD_SEMAPHORE: u64 = 1;
const EPOLL_CTL_ADD: u64 = 1;
const EPOLL_CTL_DEL: u64 = 2;
const EPOLL_CTL_MOD: u64 = 3;
const EPOLLEXCLUSIVE: u32 = 1 << 28;
const EPOLLWAKEUP: u32 = 1 << 29;
pub(crate) const EPOLLONESHOT: u32 = 1 << 30;
const EPOLLET: u32 = 1 << 31;
// The events that ask about writing; the others that are not an error or a hang-up ask about reading.
const WRITE_EVENTS: u32 = 4 | 0x100 | 0x200; // EPOLLOUT, EPOLLWRNORM, EPOLLWRBAND
const READ_EVENTS: u32 = 1 | 2 | 0x40 | 0x80 | 0x400 | 0x2000; // EPOLLIN, EPOLLPRI, EPOLLRDNORM, EPOLLRDBAND, EPOLLMSG, EPOLLRDHUP
const EPOLL_EVENT: u64 = 16; // struct epoll_event on AArch64: events, then the 64-bit data at 8
                             // The most sets one inside the other that a kernel accepts, counting the outermost and the innermost (epoll_ctl(2): a deeper nesting is ELOOP).
const MAX_NEST: u32 = 5;
// A watch of an epoll descriptor is always told of these, whatever the caller asked for.
const ALWAYS: u32 = (POLLERR | POLLHUP) as u32;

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

// What one call that looks at readiness has found of the epoll sets it met: each set is looked at once, however many sets watch it, so that the
// work of a call grows with the number of watches and not with the number of ways through them.
pub(crate) type Looked = BTreeMap<usize, bool>;

// The poll events the file is ready for, of the events asked. A file with nothing to wait for (a host file, a standard stream) is always ready.
// who is the thread that asks: its pending signals are what a descriptor of signals reports. looked is shared by all the files one call asks about.
pub(crate) fn readiness_in(f: &File, events: u16, who: Asker, looked: &mut Looked) -> u16 {
    let pending = who.pending;
    if let Some(pipe) = &f.pipe {
        let held = pipe.buf.try_borrow().map_or(0, |b| b.len());
        return if f.writes() {
            (if held <= PIPE_CAP - PIPE_BUF { events & POLLOUT } else { 0 }) | (if pipe.readers.get() == 0 { POLLERR } else { 0 })
        } else {
            (if held != 0 { events & POLLIN } else { 0 }) | (if pipe.writers.get() == 0 { POLLHUP } else { 0 })
        };
    }
    match &f.special {
        // Readable when the counter is not zero, and writable when a write of 1 would go in.
        Some(Special::Event(e)) => {
            (if e.count.get() != 0 { events & POLLIN } else { 0 }) | (if e.count.get() < u64::MAX - 1 { events & POLLOUT } else { 0 })
        }
        Some(Special::Epoll(ep)) => {
            if set_ready(f, ep, who, looked) {
                events & POLLIN
            } else {
                0
            }
        }
        // A descriptor of a group's kind answers for itself (calls/hooks.rs).
        Some(other) => other.kind().map_or(events & (POLLIN | POLLOUT), |k| k.poll(f, events, pending)),
        // A stream of the host (a standard stream: the layer opened it by no path) is ready when the host says so, and so is a device of the host. A
        // file opened by its path is otherwise a regular file or a device the layer serves, which never waits.
        None if !f.reopen && f.hfd.get() >= 0 => f.host.poll(f.hfd.get(), events),
        None if f.is_host_device() => match f.handle() {
            hfd if hfd >= 0 => f.host.poll(hfd, events),
            _ => events & (POLLIN | POLLOUT),
        },
        None => events & (POLLIN | POLLOUT),
    }
}

// Whether an epoll set has an event to report. The sets form no cycle (epoll_ctl refuses one); a set met again while it is being looked at counts as
// having none, so that a state that is not so cannot run away.
fn set_ready(f: &File, ep: &Epoll, who: Asker, looked: &mut Looked) -> bool {
    let key = f as *const File as usize;
    if let Some(&known) = looked.get(&key) {
        return known;
    }
    looked.insert(key, false);
    let any = ep.watches.try_borrow().is_ok_and(|ws| ws.iter().any(|w| w.armed && w.file.upgrade().is_some_and(|t| due(w, &t, who, looked).1 != 0)));
    looked.insert(key, any);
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
        if now.0 <= PIPE_CAP - PIPE_BUF && was.0 > PIPE_CAP - PIPE_BUF {
            w = w.wrapping_add(1);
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
    if w.events & EPOLLEXCLUSIVE == 0 || w.claimed {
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
    taken.0 += u64::from(reads && now.0 > taken.0);
    taken.1 += u64::from(writes && now.1 > taken.1);
    f.taken.set(Some(taken));
    w.claimed = true;
}

// What a watch has to say now: the events its file is ready for (the level), and those of them it reports. A level-triggered watch reports its
// level. An edge-triggered one reports it when it was just added or modified, when the level has an event it did not have when the set was last
// waited on, or when a wake-up it asked about came since its last report.
fn due(w: &Watch, f: &File, who: Asker, looked: &mut Looked) -> (u16, u16) {
    // An end of the file, by a close or a shutdown of the other end, is for every waiter: a kernel wakes all of them.
    const ENDED: u16 = ALWAYS as u16 | POLLRDHUP;
    if taken_by_another_set(w, f, who) && readiness_in(f, ENDED, who, looked) & ENDED == 0 {
        return (0, 0);
    }
    let wanted = (w.events | ALWAYS) as u16;
    let level = readiness_in(f, wanted, who, looked) & wanted;
    if level == 0 || w.events & EPOLLET == 0 || w.fresh || level & !w.last != 0 {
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
    let key = f as *const File as usize;
    if let Some(&n) = seen.get(&key) {
        return n;
    }
    let mut most = 0;
    if depth < 2 * MAX_NEST {
        let inner: Vec<Rc<File>> = set.watches.try_borrow().map(|w| w.iter().filter_map(|w| w.file.upgrade()).collect()).unwrap_or_default();
        most = inner.iter().map(|i| nest_below(i, seen, depth + 1)).max().unwrap_or(0);
    }
    seen.insert(key, most + 1);
    most + 1
}

// The same, counted up from f through the sets that watch it.
fn nest_above(f: &File, seen: &mut BTreeMap<usize, u32>, depth: u32) -> u32 {
    let Some(Special::Epoll(set)) = &f.special else { return 0 };
    let key = f as *const File as usize;
    if let Some(&n) = seen.get(&key) {
        return n;
    }
    let mut most = 0;
    if depth < 2 * MAX_NEST {
        let outer: Vec<Rc<File>> = set.parents.try_borrow().map(|w| w.iter().filter_map(|w| w.upgrade()).collect()).unwrap_or_default();
        most = outer.iter().map(|o| nest_above(o, seen, depth + 1)).max().unwrap_or(0);
    }
    seen.insert(key, most + 1);
    most + 1
}

// Whether `needle` is f or a set nested in f. `seen` holds the sets that were walked and do not hold it, so each is walked once.
fn nests(f: &File, needle: &File, seen: &mut BTreeMap<usize, u32>, depth: u32) -> bool {
    if std::ptr::eq(f, needle) {
        return true;
    }
    let Some(Special::Epoll(set)) = &f.special else { return false };
    if depth >= 2 * MAX_NEST || seen.insert(f as *const File as usize, 0).is_some() {
        return false;
    }
    let inner: Vec<Rc<File>> = set
        .watches
        .try_borrow()
        .map(|w| w.iter().filter_map(|w| w.file.upgrade()).filter(|i| matches!(i.special, Some(Special::Epoll(_)))).collect())
        .unwrap_or_default();
    inner.iter().any(|i| nests(i, needle, seen, depth + 1))
}

impl Proc {
    // r is what the host answered to a read or a write of f. ARMU_ERRNO_EAGAIN is "not now" (host.h): on a descriptor without O_NONBLOCK the thread waits,
    // the call runs again at every turn of the thread, and when every thread waits the step returns to the host (ArmuLinux::idle). Some is the
    // result of the system call that waits; None leaves r to the caller.
    pub(crate) fn host_waits(&mut self, f: &File, r: i32) -> Option<i64> {
        // A file opened by its path never waits for the host (host.h), as readiness() takes it, unless it is a device of the host.
        if r != -ARMU_ERRNO_EAGAIN || (f.reopen && !f.is_host_device()) || f.status.get() as u64 & O_NONBLOCK != 0 {
            return None;
        }
        self.h.state().host_wait.set(true);
        Some(self.wait_for(Wait::Retry, None))
    }

    // The calling thread, as a file that is asked what it is ready for sees it.
    pub(crate) fn asker(&self) -> Asker {
        Asker { pending: self.th.pending | self.pending, posted: crate::syscall::calls::sigevents_state::posted(self) }
    }

    // The deadline of a wait that is given a time to wait. The first run of the call sets it from the clock; a run again finds it in the thread.
    pub(crate) fn deadline(&self, span: i64) -> i64 {
        if self.th.resumed {
            self.th.deadline.unwrap_or(0)
        } else {
            self.h.clock(ARMU_HOST_CLOCK_MONOTONIC).saturating_add(span)
        }
    }

    // A wait for events that found none: until the deadline, or for ever with None. The call runs again at every turn until it finds an event or the
    // deadline passes; the scheduler may end the wait (done) at the deadline whatever the clock reads.
    pub(crate) fn park(&mut self, until: Option<i64>) -> Parked {
        let Some(deadline) = until else {
            self.wait_for(Wait::Poll, None);
            return Parked::Waiting;
        };
        if self.th.done.take().is_some() || self.h.clock(ARMU_HOST_CLOCK_MONOTONIC) >= deadline {
            return Parked::Expired;
        }
        self.wait_for(Wait::Poll, Some(deadline));
        Parked::Waiting
    }

    // park for a call that fails with EINTR when its time has passed and its mask lets a pending signal through: it waits one more turn, in which the
    // scheduler acts on the signal.
    pub(crate) fn park_for_signal(&mut self, until: Option<i64>) -> Parked {
        let parked = self.park(until);
        match (&parked, until) {
            (Parked::Expired, Some(deadline)) if crate::syscall::calls::sigevents_state::unblocked_by_wait_mask(self) => {
                self.wait_for(Wait::Poll, Some(deadline));
                Parked::Waiting
            }
            _ => parked,
        }
    }

    // The calls that wait with a timespec give back the time they did not use (a kernel does, whatever the C library shows of it).
    pub(crate) fn leave_time(&mut self, addr: u64, deadline: i64) {
        let left = deadline.saturating_sub(self.h.clock(ARMU_HOST_CLOCK_MONOTONIC)).max(0);
        let mut ts = [0u8; 16];
        ts[0..8].copy_from_slice(&((left / 1_000_000_000) as u64).to_le_bytes());
        ts[8..16].copy_from_slice(&((left % 1_000_000_000) as u64).to_le_bytes());
        let _ = crate::abi!(self, self.arm_wait_time(addr, &mut ts), self.put(addr, &ts));
    }

    fn new_special(&mut self, special: Special, status: u32, cloexec: bool) -> i64 {
        let mut f = File::new(self.h, -1, status);
        f.special = Some(special);
        self.install(Rc::new(f), cloexec, 0)
    }

    pub(crate) fn eventfd2(&mut self, initval: u64, flags: u64) -> i64 {
        const KNOWN: u64 = EFD_SEMAPHORE | O_NONBLOCK | O_CLOEXEC;
        if flags & !KNOWN != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if !self.takes("eventfd2", "flags", flags) {
            return 0;
        }
        let e = EventFd { count: std::cell::Cell::new(initval as u32 as u64), semaphore: flags & EFD_SEMAPHORE != 0, wakes: Default::default() };
        self.new_special(Special::Event(e), 2 | (flags & O_NONBLOCK) as u32, flags & O_CLOEXEC != 0)
    }

    // A read takes the counter, or one of it for a semaphore, and waits for it to be more than zero.
    pub(crate) fn event_read(&mut self, f: &File, e: &EventFd, addr: u64, n: u64) -> i64 {
        if n < 8 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let held = e.count.get();
        if held == 0 {
            return if f.status.get() as u64 & O_NONBLOCK != 0 { err(ARMU_ERRNO_EAGAIN) } else { self.wait_for(Wait::Retry, None) };
        }
        let value = if e.semaphore { 1 } else { held };
        if self.put(addr, &value.to_le_bytes()).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        e.count.set(held - value);
        // A read wakes the writers, whatever room there was.
        e.wakes.set((e.wakes.get().0, e.wakes.get().1.wrapping_add(1)));
        8
    }

    // A write adds the 8 bytes it carries to the counter, and waits when the sum would pass u64::MAX - 1. A buffer of any other length is refused,
    // a longer one too: the pinned kernel answers EINVAL to it (tests/e2e/linux/events.c), whatever eventfd(2) says of shorter ones only.
    pub(crate) fn event_write(&mut self, f: &File, e: &EventFd, addr: u64, n: u64) -> i64 {
        if n != 8 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(v) = self.mem.read_u64(addr) else { return err(ARMU_ERRNO_EFAULT) };
        if v == u64::MAX {
            return err(ARMU_ERRNO_EINVAL);
        }
        match e.count.get().checked_add(v) {
            Some(sum) if sum < u64::MAX => {
                e.count.set(sum);
                // Every write wakes the readers, also one that leaves the counter readable as it was.
                e.wakes.set((e.wakes.get().0.wrapping_add(1), e.wakes.get().1));
                8
            }
            _ if f.status.get() as u64 & O_NONBLOCK != 0 => err(ARMU_ERRNO_EAGAIN),
            _ => self.wait_for(Wait::Retry, None),
        }
    }

    pub(crate) fn epoll_create1(&mut self, flags: u64) -> i64 {
        if flags & !O_CLOEXEC != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if !self.takes("epoll_create1", "flags", flags) {
            return 0;
        }
        self.new_special(Special::Epoll(Epoll::default()), 2, flags & O_CLOEXEC != 0)
    }

    pub(crate) fn epoll_ctl(&mut self, epfd: u64, op: u64, fd: u64, event: u64) -> i64 {
        let (mut events, mut data) = (0u32, 0u64);
        if op != EPOLL_CTL_DEL {
            let Some(raw) = self.mem.read_array::<16>(event) else { return err(ARMU_ERRNO_EFAULT) };
            events = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
            data = u64::from_le_bytes([raw[8], raw[9], raw[10], raw[11], raw[12], raw[13], raw[14], raw[15]]);
        }
        let (Some(ep), Some(target)) = (self.file(epfd).cloned(), self.file(fd).cloned()) else { return err(ARMU_ERRNO_EBADF) };
        // A file with no readiness to report (a host file, a directory) cannot be watched.
        if target.reopen && !target.is_host_device() {
            return err(ARMU_ERRNO_EPERM);
        }
        let Some(Special::Epoll(set)) = &ep.special else { return err(ARMU_ERRNO_EINVAL) };
        if Rc::ptr_eq(&ep, &target) {
            return err(ARMU_ERRNO_EINVAL);
        }
        if !matches!(op, EPOLL_CTL_ADD | EPOLL_CTL_DEL | EPOLL_CTL_MOD) {
            return err(ARMU_ERRNO_EINVAL);
        }
        if op != EPOLL_CTL_DEL && !self.takes("epoll_ctl", "events", events as u64) {
            return 0;
        }
        // EPOLLEXCLUSIVE is for a new watch of a file that is no epoll set, and goes with the events of reading and writing alone.
        const WITH_EXCLUSIVE: u32 = 1 | 4 | ALWAYS | EPOLLWAKEUP | EPOLLET | EPOLLEXCLUSIVE;
        if op != EPOLL_CTL_DEL
            && events & EPOLLEXCLUSIVE != 0
            && (op == EPOLL_CTL_MOD || events & !WITH_EXCLUSIVE != 0 || matches!(target.special, Some(Special::Epoll(_))))
        {
            return err(ARMU_ERRNO_EINVAL);
        }
        let mut watches = set.watches.borrow_mut();
        // A closed file leaves the set; the others are told apart by the file and the number it was added under.
        watches.retain(|w| w.file.strong_count() > 0);
        let at = watches.iter().position(|w| w.fd == fd && w.file.upgrade().is_some_and(|f| Rc::ptr_eq(&f, &target)));
        match (op, at) {
            (EPOLL_CTL_ADD, Some(_)) => err(ARMU_ERRNO_EEXIST),
            (EPOLL_CTL_ADD, None) => {
                // A kernel answers ENOSPC when a user has as many watches as max_user_watches allows; here the limit is the budget of host memory. The
                // watch gives its cost back when it is dropped, so a refusal below needs no release of its own.
                if !self.charge(WATCH_COST) {
                    return err(ARMU_ERRNO_ENOSPC);
                }
                let watch = Watch {
                    fd,
                    file: Rc::downgrade(&target),
                    events,
                    data,
                    armed: true,
                    fresh: true,
                    queued: None,
                    last: 0,
                    seen: (0, 0),
                    claimed: events & EPOLLEXCLUSIVE != 0 && readiness_in(&target, (events | ALWAYS) as u16, self.asker(), &mut Looked::new()) != 0,
                    blocked: (0, 0),
                    host: self.h,
                };
                // A set in a set must not lead back to the set (a poll would never end), nor nest deeper than a kernel accepts.
                if let Some(Special::Epoll(inner)) = &target.special {
                    let (below, above) = (nest_below(&target, &mut BTreeMap::new(), 0), nest_above(&ep, &mut BTreeMap::new(), 0));
                    if nests(&target, &ep, &mut BTreeMap::new(), 0) || below + above > MAX_NEST {
                        return err(ARMU_ERRNO_ELOOP);
                    }
                    if let Ok(mut parents) = inner.parents.try_borrow_mut() {
                        parents.retain(|p| p.strong_count() > 0);
                        parents.push(Rc::downgrade(&ep));
                    }
                }
                watches.push(watch);
                0
            }
            (_, None) => err(ARMU_ERRNO_ENOENT),
            (EPOLL_CTL_DEL, Some(i)) => {
                watches.remove(i);
                if let Some(Special::Epoll(inner)) = &target.special {
                    if let Ok(mut parents) = inner.parents.try_borrow_mut() {
                        if let Some(at) = parents.iter().position(|p| std::ptr::eq(p.as_ptr(), Rc::as_ptr(&ep))) {
                            parents.remove(at);
                        }
                    }
                }
                0
            }
            (_, Some(i)) => {
                let Some(w) = watches.get_mut(i) else { return err(ARMU_ERRNO_ENOENT) };
                // A watch that was added with EPOLLEXCLUSIVE cannot be modified.
                if w.events & EPOLLEXCLUSIVE != 0 {
                    return err(ARMU_ERRNO_EINVAL);
                }
                // The modified watch reports what its file is ready for now, as a new one does, edge-triggered or disarmed as it may have been.
                (w.events, w.data, w.armed, w.fresh, w.queued) = (events, data, true, true, None);
                0
            }
        }
    }

    // Return ready watches in discovery order, rotating reported level events to the back.
    // EPOLLONESHOT disarms on delivery. Edge events rejoin at the next edge.
    pub(crate) fn epoll_pwait(&mut self, epfd: u64, events: u64, max: u64, timeout: u64, sigmask: u64, size: u64) -> i64 {
        #[cfg(feature = "aarch32")]
        let span = match self.arm_epoll_span(timeout) {
            Ok(span) => span,
            Err(e) => return e,
        };
        let max = max as i32;
        if let Err(e) = self.wait_sigmask(sigmask, size) {
            return e;
        }
        if max <= 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        // A kernel checks only that the buffer is user addresses, and writes events until one faults: the events that fit in guest memory are
        // reported, the others stay ready, as with a smaller max. A first event that does not fit is EFAULT.
        let fit = self.mem.reach_to_write(events, max as u64 * EPOLL_EVENT) / EPOLL_EVENT;
        if fit == 0 || events.checked_add(max as u64 * EPOLL_EVENT).is_none_or(|end| end > crate::syscall::USER_END) {
            return err(ARMU_ERRNO_EFAULT);
        }
        let max = max.min(fit as i32);
        let Some(ep) = self.file(epfd).cloned() else { return err(ARMU_ERRNO_EBADF) };
        let Some(Special::Epoll(set)) = &ep.special else { return err(ARMU_ERRNO_EINVAL) };
        let mut out = Vec::new();
        let who = self.asker();
        {
            let mut looked = Looked::new();
            let mut watches = set.watches.borrow_mut();
            watches.retain(|w| w.file.strong_count() > 0);
            let mut next = set.seq.get();
            let mut take = || {
                next = next.saturating_add(1);
                next
            };
            // (place in the list, index of the watch, events, wake-ups of the file)
            let mut list: Vec<(u64, usize, u16, (u64, u64))> = Vec::new();
            for (i, w) in watches.iter_mut().enumerate().filter(|(_, w)| w.armed) {
                let Some(f) = w.file.upgrade() else { continue };
                let (level, ready) = due(w, &f, who, &mut looked);
                w.last = level;
                w.claimed &= level != 0;
                if ready == 0 && w.queued.is_none() {
                    continue;
                }
                // A watch on the list whose file is not ready any more leaves it; an edge that was not reported yet stays while the file is ready.
                if level == 0 {
                    w.queued = None;
                    continue;
                }
                let place = *w.queued.get_or_insert_with(&mut take);
                list.push((place, i, level, wakes(&f, who)));
            }
            list.sort_unstable_by_key(|e| e.0);
            for &(_, i, ready, counts) in list.iter().take(max as usize) {
                let Some(w) = watches.get_mut(i) else { continue };
                (w.fresh, w.seen) = (false, counts);
                // Elsewhere events::wakes counts system calls, not wake-ups: every set is told.
                if w.events & EPOLLEXCLUSIVE != 0 && self.th.resumed {
                    let counted = |f: &&std::rc::Rc<File>| {
                        f.pipe.is_some() || matches!(f.special, Some(Special::Event(_))) || f.socket().is_some_and(|s| !s.carried(self.h.state()))
                    };
                    if let Some(f) = w.file.upgrade().as_ref().filter(counted) {
                        claim(w, f, counts);
                    }
                }
                if w.events & EPOLLONESHOT != 0 {
                    (w.armed, w.queued) = (false, None);
                } else if w.events & EPOLLET != 0 {
                    w.queued = None;
                } else {
                    w.queued = Some(take());
                }
                let mut e = [0u8; 16];
                e[0..4].copy_from_slice(&(ready as u32).to_le_bytes());
                e[8..16].copy_from_slice(&w.data.to_le_bytes());
                out.push(e);
            }
            set.seq.set(next);
        }
        if out.is_empty() {
            let ms = timeout as i32;
            let until = crate::abi!(self, span.map(|ns| self.deadline(ns)), (ms >= 0).then(|| self.deadline(i64::from(ms) * 1_000_000)));
            for w in set.watches.borrow_mut().iter_mut().filter(|w| w.events & EPOLLEXCLUSIVE != 0) {
                if let Some(f) = w.file.upgrade() {
                    w.blocked = wakes(&f, who);
                }
            }
            self.park(until);
            return 0;
        }
        let flat: Vec<u8> = out.iter().flatten().copied().collect();
        if self.put(events, &flat).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        out.len() as i64
    }
}

// fd_set of select: bit i of the little-endian words is descriptor i.
fn bit(set: &[u8], i: usize) -> bool {
    set.get(i / 8).is_some_and(|b| b >> (i % 8) & 1 != 0)
}
impl Proc {
    // pselect6 leaves only ready descriptors in each set. No descriptor reports exceptions.
    pub(crate) fn pselect6(&mut self, nfds: u64, sets: [u64; 3], timeout: u64, mask: u64) -> i64 {
        if (nfds as i32) < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let n = (nfds as u32 as usize).min(1024);
        let limit = if timeout == 0 {
            None
        } else {
            Some(match self.timespec(timeout) {
                Ok(ns) => ns,
                Err(e) => return e,
            })
        };
        if mask != 0 && !self.th.resumed {
            let (Some(ptr), Some(size)) = crate::arm_only!(
                (self.user_word(mask), mask.checked_add(self.pointer_size()).and_then(|a| self.user_word(a))),
                (self.mem.read_u64(mask), mask.checked_add(8).and_then(|a| self.mem.read_u64(a)))
            ) else {
                return err(ARMU_ERRNO_EFAULT);
            };
            if let Err(e) = self.wait_sigmask(ptr, size) {
                return e;
            }
        }
        let bytes = crate::abi!(self, n.div_ceil(32) * 4, n.div_ceil(64) * 8);
        let mut input: [Vec<u8>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for (set, at) in input.iter_mut().zip(sets) {
            if at != 0 {
                let Some(raw) = self.mem.read_vec(at, bytes as u64) else { return err(ARMU_ERRNO_EFAULT) };
                *set = raw;
            }
        }
        let deadline = limit.map(|span| self.deadline(span));
        let mut out = [vec![0u8; bytes], vec![0u8; bytes], vec![0u8; bytes]];
        let mut ready = 0i64;
        let who = self.asker();
        let mut looked = Looked::new();
        for fd in 0..n {
            if !input.iter().any(|s| bit(s, fd)) {
                continue;
            }
            let Some(f) = self.file(fd as u64).cloned() else { return err(ARMU_ERRNO_EBADF) };
            let readable = bit(&input[0], fd) && readiness_in(&f, POLLIN, who, &mut looked) & (POLLIN | POLLHUP | POLLERR) != 0;
            let writable = bit(&input[1], fd) && readiness_in(&f, POLLOUT, who, &mut looked) & (POLLOUT | POLLERR) != 0;
            for (set, on) in out.iter_mut().zip([readable, writable, false]) {
                if on {
                    if let Some(b) = set.get_mut(fd / 8) {
                        *b |= 1 << (fd % 8);
                    }
                    ready += 1;
                }
            }
        }
        if ready == 0 {
            if let Parked::Waiting = self.park_for_signal(deadline) {
                return 0;
            }
        }
        for (set, at) in out.iter().zip(sets) {
            if at != 0 && self.put(at, set).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
        }
        if let (Some(d), true) = (deadline, timeout != 0) {
            self.leave_time(timeout, d);
        }
        ready
    }
}
