#![forbid(unsafe_code)]

use super::*;

#[derive(Clone, Copy)]
enum Wake {
    Reader,
    Signal,
}

pub(super) enum Target<'a> {
    Readers(&'a TimerFd),
    Signal { process: &'a Proc, sig: Signo, tid: i64 }, // tid 0 targets the process
}

// An expiry is progress, and a reason to end idle, exactly when it makes a thread runnable.
// Leave the same mark whether the scheduler or a system call settled it. The next waiting
// turn consumes the mark, so even a poll that itself blocks wakes earlier waiters.
impl Target<'_> {
    fn reason(&self) -> Option<Wake> {
        match *self {
            Self::Readers(t) => (t.readers.borrow().strong_count() != 0).then_some(Wake::Reader),
            Self::Signal { process: p, sig, tid } => {
                let bit = sig.bit();
                let sig = sig.number();
                let action = p.arrives(sig);
                p.each_thread()
                    .filter(|t| tid == 0 || tid == t.tid)
                    .any(|t| {
                        if !p.in_rotation() {
                            return matches!(sig, 9 | 18); // KILL and CONT act at generation
                        }
                        if t.wait == Wait::None || t.done.is_some() || (t.pending | p.pending) & bit != 0 {
                            return false;
                        }
                        if t.sigmask & bit != 0 {
                            return t.timer_wait.signals & bit != 0;
                        }
                        match action {
                            Arrival::Ignored => t.timer_wait.signals & bit != 0 && (tid == 0 || p.sigaction(sig)[0] != 1),
                            Arrival::Kills => true,
                            Arrival::Stop(_) => !matches!(t.wait, Wait::Vfork { .. }),
                            Arrival::Handler => !matches!(t.wait, Wait::Vfork { .. } | Wait::Hostcall { held: true }),
                        }
                    })
                    .then_some(Wake::Signal)
            }
        }
    }

    pub(super) fn wake(&self, h: Host) -> bool {
        let wakes = self.reason().is_some();
        if wakes {
            h.state().notified.set(true);
        }
        wakes
    }
}

pub(super) fn post(p: &mut Proc, sig: Signo, tid: i64, instance: sigevents_state::Instance) {
    let wakes = Target::Signal { process: p, sig, tid }.wake(p.h);
    // Keep masked signals pending. An unmasked, ignored signal would otherwise spend a turn
    // being discarded at every period, preventing even a parked thread from passing its turn.
    let bit = sig.bit();
    let sig = sig.number();
    let ignore = !wakes && matches!(p.arrives(sig), Arrival::Ignored) && p.each_thread().any(|t| (tid == 0 || tid == t.tid) && t.sigmask & bit == 0);
    sigevents_state::generate(p, tid, sig, (!ignore).then_some(instance));
}

pub(crate) fn interval_signal(p: &mut Proc, sig: u64) {
    let Some(sig) = Signo::new(sig) else { return };
    post(p, sig, 0, sigevents_state::Instance::user(0x80, 0, 0)); // SI_KERNEL
}

enum Timer<'a> {
    Real,
    Posix(usize),
    File(&'a TimerFd),
}

struct Expiry<'a> {
    at: i64,
    timer: Timer<'a>,
}

// A stopped process still accumulates signals and can hold the file that another process
// watches through epoll. A saturated time is beyond the clock.
fn deadlines(p: &Proc) -> impl Iterator<Item = Expiry<'_>> {
    let real = p.itimer.map(|(at, _)| Expiry { at, timer: Timer::Real });
    let posix = p.timers.list.iter().enumerate().filter_map(move |(i, t)| Some(Expiry { at: t.alarm.deadline().time()?, timer: Timer::Posix(i) }));
    let fds = if p.h.state().timerfds.get() != 0 { p.fds.as_slice() } else { &[] };
    let files = fds.iter().filter_map(|fd| {
        let t = timer_of(fd.file.as_deref()?)?;
        Some(Expiry { at: t.alarm.get().deadline().time()?, timer: Timer::File(t) })
    });
    real.into_iter().chain(posix).chain(files).filter(|d| d.at != i64::MAX)
}

pub(crate) fn wake_deadline(p: &Proc) -> Option<i64> {
    deadlines(p)
        .filter_map(|d| {
            let target = match d.timer {
                Timer::File(t) => Target::Readers(t),
                Timer::Real => Target::Signal { process: p, sig: Signo::new(SIGALRM)?, tid: 0 },
                Timer::Posix(i) => {
                    let Notify::Signal { sig, tid, .. } = p.timers.list.get(i)?.notify else { return None };
                    Target::Signal { process: p, sig, tid: tid.unwrap_or(0) }
                }
            };
            target.reason().is_some().then_some(d.at)
        })
        .min()
}

pub(crate) fn armed(p: &Proc) -> bool {
    deadlines(p).next().is_some()
}

// Signals from different timers can cancel each other. Order the due signals by expiry,
// retaining process and timer order for ties. A period missed more than once posts only once.
pub(crate) fn fire(procs: &mut [impl core::ops::DerefMut<Target = Proc>], now: i64) {
    if now < 0 {
        return;
    }
    let mut due = Vec::new();
    for (i, p) in procs.iter().enumerate() {
        for d in deadlines(p).filter(|d| d.at <= now) {
            match d.timer {
                Timer::File(t) => t.settle(p.h, now),
                Timer::Real => due.push((d.at, i, None)),
                Timer::Posix(index) => due.push((d.at, i, Some(index))),
            }
        }
    }
    due.sort_by_key(|entry| entry.0);
    for (at, i, posix) in due {
        let Some(p) = procs.get_mut(i) else { continue };
        let Some(index) = posix else {
            if let Some((_, interval)) = p.itimer {
                let mut alarm = Alarm::Armed { at, interval, wall: None };
                alarm.settle(now);
                p.itimer = match alarm {
                    Alarm::Off => None,
                    Alarm::Armed { at, .. } => Some((at, interval)),
                };
                interval_signal(p, SIGALRM);
            }
            continue;
        };
        expire(p, index, now);
    }
}

fn expire(p: &mut Proc, index: usize, now: i64) {
    let Some(mut t) = p.timers.list.get(index).copied() else { return };
    let n = t.alarm.settle(now);
    if n == 0 {
        return;
    }
    settle_signal(p, &mut t);
    if matches!(t.notify, Notify::Signal { .. }) {
        t.overrun =
            if t.queued { t.overrun.saturating_add(n.cast_signed()).min(OVERRUN_MAX) } else { (n.cast_signed().saturating_sub(1)).min(OVERRUN_MAX) };
        t.queued = true;
        send(p, &t);
    }
    if let Some(slot) = p.timers.list.get_mut(index) {
        *slot = t;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Shared;

    #[test]
    fn only_an_unfinished_wait_can_be_woken() -> Result<(), i32> {
        let state = Shared::new(Default::default());
        let mut p = Proc::bare(state.host(), crate::ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32)?;
        let sig = Signo::new(SIGALRM).unwrap();
        let wakes = |p: &Proc| Target::Signal { process: p, sig, tid: 0 }.reason().is_some();
        assert!(!wakes(&p));
        p.wait_for(Wait::Retry, None);
        assert!(wakes(&p));
        p.th.sigmask = sig.bit();
        assert!(!wakes(&p));
        p.th.timer_wait.signals = sig.bit();
        assert!(wakes(&p));
        p.pending = sig.bit();
        assert!(!wakes(&p));
        p.pending = 0;
        p.th.done = Some(0);
        assert!(!wakes(&p));
        Ok(())
    }
}
