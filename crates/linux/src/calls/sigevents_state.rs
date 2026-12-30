#![forbid(unsafe_code)]

use super::hooks::Hooks;
use crate::{After, ArmuLinux, Proc};
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::signals::info::Send;
use armuser_linux_logic::signals::queue::{Slot, Target, QUEUED_COST};
use armuser_linux_logic::signals::{Generation, Signo};

mod descriptor;
mod send;
pub(crate) use armuser_linux_logic::signals::info::{Instance, SI_TKILL};
pub(crate) use armuser_linux_logic::signals::queue::Process;
pub(crate) use descriptor::{frame_mask, unblocked_by_wait_mask, PerThread, SignalFd};

pub(crate) fn queued(p: &Proc) -> bool {
    p.sigevents.queued()
}

pub(crate) fn posted(p: &Proc) -> u64 {
    p.sigevents.posted()
}

#[inline]
fn slot(p: &mut Proc, tid: i64) -> Option<Slot<'_>> {
    if tid == 0 {
        return Some(Slot { pending: &mut p.pending, info: &mut p.info, tails: &mut p.tails });
    }
    let t = p.each_thread_mut().find(|t| t.tid == tid)?;
    Some(Slot { pending: &mut t.pending, info: &mut t.info, tails: &mut t.tails })
}

#[inline]
pub(crate) fn post(p: &mut Proc, tid: i64, sig: u64, instance: Instance) -> i64 {
    generate(p, tid, sig, Some(instance))
}

#[inline]
pub(crate) fn generate(p: &mut Proc, tid: i64, sig: u64, instance: Option<Instance>) -> i64 {
    let Some(sig) = Signo::new(sig) else { return 0 };
    arrive(p, Target { tid, sig }, instance).map_or_else(Errno::negated, |()| 0)
}

// Cancellation applies across all threads, even for a discarded or coalesced signal.
fn job_control(p: &mut Proc, sig: Signo) {
    match sig.generation() {
        Generation::Kill => p.job = crate::proc::Job::Killed,
        Generation::Continue => {
            p.resume_job();
            for stop in 19..=22 {
                discard(p, stop);
            }
        }
        Generation::Stop => discard(p, 18),
        Generation::Ordinary => {}
    }
}

#[inline]
pub(crate) fn arrive(p: &mut Proc, target: Target, instance: Option<Instance>) -> Result<(), Errno> {
    let Target { tid, sig } = target;
    let waiting = *slot(p, tid).ok_or(Errno::ESRCH)?.pending & sig.bit() != 0;
    job_control(p, sig);
    let Some(instance) = instance else { return Ok(()) };
    if tid != 0 && p.sigaction(sig.number())[0] == 1 && p.each_thread().any(|t| t.tid == tid && t.sigmask & sig.bit() == 0) {
        return Ok(());
    }
    if !waiting {
        p.sigevents.arrived();
        if let Some(mut head) = slot(p, tid) {
            head.set(sig, instance);
        }
        return Ok(());
    }
    enqueue(p, target, instance)
}

fn enqueue(p: &mut Proc, target: Target, instance: Instance) -> Result<(), Errno> {
    if !instance.is_timer() {
        if target.sig.number() < 32 {
            return Ok(());
        }
        if p.sigevents.full() || !p.charge(QUEUED_COST) {
            return Err(Errno::EAGAIN);
        }
    }
    p.sigevents.push(target, instance);
    Ok(())
}

pub(crate) fn next(p: &Proc, want: u64) -> Option<u64> {
    let own = p.th.pending & want;
    Signo::first(if own != 0 { own } else { p.pending & want }).map(Signo::number)
}

pub(crate) fn head(p: &mut Proc, tid: i64, sig: u64) -> Option<Instance> {
    slot(p, tid)?.head(Signo::new(sig)?)
}

pub(crate) fn take(p: &mut Proc, want: u64) -> Option<(u64, Instance)> {
    dequeue(p, want).map(|(sig, instance)| (sig.number(), instance))
}

// Only the current thread and its process can supply the next signal.
#[inline]
pub(super) fn dequeue(p: &mut Proc, want: u64) -> Option<(Signo, Instance)> {
    let (tid, mut head) = if p.th.pending & want != 0 {
        let t = &mut *p.th;
        (t.tid, Slot { pending: &mut t.pending, info: &mut t.info, tails: &mut t.tails })
    } else {
        (0, Slot { pending: &mut p.pending, info: &mut p.info, tails: &mut p.tails })
    };
    let (sig, instance) = head.take(want)?;
    if let Some(next) = promoted(&mut p.sigevents, Target { tid, sig }, p.h) {
        head.set(sig, next);
    }
    Some((sig, instance))
}

#[inline]
fn promoted(queue: &mut Process, target: Target, host: crate::host::Host) -> Option<Instance> {
    let next = queue.pop(target)?;
    if !next.is_timer() {
        host.state().release(QUEUED_COST);
    }
    Some(next)
}

pub(crate) fn discard(p: &mut Proc, sig: u64) {
    let Some(sig) = Signo::new(sig) else { return };
    let freed = p.sigevents.remove(|t, _| t.sig == sig);
    p.h.state().release(freed);
    if let Some(mut head) = slot(p, 0) {
        head.clear(sig);
    }
    for t in p.each_thread_mut() {
        Slot { pending: &mut t.pending, info: &mut t.info, tails: &mut t.tails }.clear(sig);
    }
}

pub(crate) fn timer_waits(p: &mut Proc, tid: i64, sig: Signo, id: i32) -> bool {
    slot(p, tid).and_then(|s| s.head(sig)).is_some_and(|i| i.of_timer(id)) || p.sigevents.timer(Target { tid, sig }, id).is_some()
}

pub(crate) fn update_timer(p: &mut Proc, target: Target, id: i32, instance: Instance) -> bool {
    if let Some(mut head) = slot(p, target.tid) {
        if head.head(target.sig).is_some_and(|i| i.of_timer(id)) {
            head.set(target.sig, instance);
            return true;
        }
    }
    let Some(queued) = p.sigevents.timer(target, id) else { return false };
    *queued = instance;
    true
}

pub(crate) fn timer_withdraw(p: &mut Proc, tid: i64, sig: Signo, id: i32) {
    let target = Target { tid, sig };
    if let Some(mut head) = slot(p, tid) {
        if head.head(sig).is_some_and(|i| i.of_timer(id)) {
            head.clear(sig);
            if let Some(next) = promoted(&mut p.sigevents, target, p.h) {
                if let Some(mut head) = slot(p, tid) {
                    head.set(sig, next);
                }
            }
            return;
        }
    }
    let freed = p.sigevents.remove(|t, instance| t == target && instance.of_timer(id));
    p.h.state().release(freed);
}

pub(crate) struct Group;
impl Hooks for Group {
    fn exec(p: &mut Proc) {
        let freed = p.sigevents.exec(p.th.tid, p.pid);
        p.h.state().release(freed);
        p.th.sigevents.suspended = None;
    }
    fn exit(p: &mut Proc, _wstatus: i32) {
        let freed = p.sigevents.remove(|_, _| true);
        p.h.state().release(freed);
    }
    fn thread_exit(p: &mut Proc) {
        let tid = p.th.tid;
        let freed = p.sigevents.remove(|t, _| t.tid == tid);
        p.h.state().release(freed);
    }
    fn kernel(k: &mut ArmuLinux, name: &str, a: Args) -> Option<(i64, After)> {
        let q = match name {
            "rt_sigqueueinfo" => Send::process(a),
            "rt_tgsigqueueinfo" => Send::thread(a),
            _ => return None,
        };
        let result = send::queue_info(k, name, q);
        Some((result.map_or_else(Errno::negated, |()| 0), After::Return))
    }
}

#[cfg(test)]
mod tests;
