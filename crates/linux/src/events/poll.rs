#![forbid(unsafe_code)]
use super::*;
use events::{Timeout, EVENT_SIZE};

struct Ready {
    order: u64,
    index: usize,
    events: u16,
    counts: (u64, u64),
}

impl Proc {
    pub(crate) fn epoll_pwait(&mut self, args: Args) -> Answer {
        self.epoll_wait(events::Wait::millis(args))
    }
    pub(crate) fn epoll_pwait2(&mut self, args: Args) -> Answer {
        self.epoll_wait(events::Wait::timespec(args))
    }
    fn epoll_wait(&mut self, q: events::Wait) -> Answer {
        let span = match q.timeout {
            Timeout::Milliseconds(ms) => (ms >= 0).then(|| i64::from(ms).saturating_mul(1_000_000)),
            Timeout::Timespec(at) => self.event_span(at)?,
        };
        self.wait_sigmask(q.mask, q.mask_size)?;
        let bytes = q.bytes?;
        // A kernel checks the user range first, then delivers as many complete events as fit.
        let fit = self.mem.reach_to_write(q.events, bytes) / EVENT_SIZE;
        if fit == 0 || q.events.checked_add(bytes).is_none_or(|end| end > crate::syscall::USER_END) {
            return Err(Errno::EFAULT.into());
        }
        let max = usize::try_from((bytes / EVENT_SIZE).min(fit)).map_err(|_| Errno::EINVAL)?;
        let ep = self.file(descriptor(q.epfd)).cloned().ok_or(Errno::EBADF)?;
        let Some(Special::Epoll(set)) = &ep.special else { return Err(Errno::EINVAL.into()) };
        let who = self.asker();
        let mut looked = Looked::default();
        let out = set.report(self, max, (who, &mut looked));
        if out.is_empty() {
            let until = span.map(|ns| self.deadline(ns));
            set.blocked(who);
            if let Parked::Waiting = self.park(until) {
                self.th.timer_wait = looked.timer_wait;
            }
            return Ok(0);
        }
        // All watch state, including one-shot disarming, is committed before this copy.
        self.put(q.events, &out).ok_or(Errno::EFAULT)?;
        Ok(byte_count(out.len()) / EVENT_SIZE)
    }
}

impl Epoll {
    fn blocked(&self, who: Asker) {
        for w in self.watches.borrow_mut().iter_mut().filter(|w| w.events & EXCLUSIVE != 0) {
            if let Some(f) = w.file.upgrade() {
                w.blocked = wakes(&f, who);
            }
        }
    }

    // Preserve discovery order across short deliveries and rotate reported level events to the back.
    fn report(&self, p: &Proc, max: usize, (who, looked): (Asker, &mut Looked)) -> Vec<u8> {
        let mut watches = self.watches.borrow_mut();
        watches.retain(|w| w.file.strong_count() > 0);
        let mut next = self.seq.get();
        let mut take = || {
            next = next.saturating_add(1);
            next
        };
        let mut list = discover(&mut watches, who, looked, &mut take);
        list.sort_unstable_by_key(|r| r.order);
        let mut out = Vec::new();
        for ready in list.into_iter().take(max) {
            let Some(w) = watches.get_mut(ready.index) else { continue };
            w.report(p, ready.counts, &mut take);
            out.extend_from_slice(&u64::from(ready.events).to_le_bytes());
            out.extend_from_slice(&w.data.to_le_bytes());
        }
        self.seq.set(next);
        out
    }
}

fn discover(watches: &mut [Watch], who: Asker, looked: &mut Looked, take: &mut impl FnMut() -> u64) -> Vec<Ready> {
    let mut list = Vec::new();
    for (index, w) in watches.iter_mut().enumerate().filter(|(_, w)| w.armed) {
        let Some(f) = w.file.upgrade() else { continue };
        let (level, ready) = due(w, &f, who, looked);
        w.last = level;
        w.claimed &= level != 0;
        if ready == 0 && w.queued.is_none() {
            continue;
        }
        // An unreported edge stays queued as long as the file stays ready.
        if level == 0 {
            w.queued = None;
            continue;
        }
        let order = *w.queued.get_or_insert_with(&mut *take);
        list.push(Ready { order, index, events: level, counts: wakes(&f, who) });
    }
    list
}

impl Watch {
    fn report(&mut self, p: &Proc, counts: (u64, u64), take: &mut impl FnMut() -> u64) {
        (self.fresh, self.seen) = (false, counts);
        // Elsewhere wakes counts calls. Only actual wake-ups are claimed.
        if self.events & EXCLUSIVE != 0 && p.th.resumed() {
            if let Some(f) = self
                .file
                .upgrade()
                .filter(|f| f.pipe.is_some() || matches!(f.special, Some(Special::Event(_))) || f.socket().is_some_and(|s| !s.carried(p.h.state())))
            {
                claim(self, &f, counts);
            }
        }
        if self.events & EPOLLONESHOT != 0 {
            (self.armed, self.queued) = (false, None);
        } else if self.events & EDGE != 0 {
            self.queued = None;
        } else {
            self.queued = Some(take());
        }
    }
}
