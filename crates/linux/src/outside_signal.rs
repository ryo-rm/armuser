// The C entry point that sends a signal from outside the run (linux.h, "Signals from outside").
use crate::inbound::Inbound;
use crate::syscall::calls::sigevents_state::{self, Instance, SI_TKILL};
use crate::{shared_of, ArmuLinux, ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_STATE, ARMU_OK};
use armuser_linux_logic::signals::outside::{Destination, Outside};
use armuser_linux_logic::signals::queue::Target;
use armuser_linux_logic::signals::Signo;

pub(crate) const SIGCONT: u32 = 18;

/// `armu_linux_send_signal`: sends a signal to a process of the run, or to one of its threads, from outside the guest pid namespace.
///
/// # Safety
/// The pointer must meet the requirements of `include/armuser/linux.h`.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_send_signal(p: *mut ArmuLinux, pid: i64, tid: i64, sig: u32) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    let arrival = match crate::proc::StopSignal::checked(sig) {
        Some(stop) => Inbound::SendStop { pid, tid, stop },
        None if sig == SIGCONT => Inbound::SendContinue { pid, tid },
        None => Inbound::SendSignal { pid, tid, sig },
    };
    (*p).inbound(arrival)
}

pub(crate) fn send(k: &mut ArmuLinux, pid: i64, tid: i64, sig: u32) -> i32 {
    if k.result != 0 || k.procs.first().is_none_or(|f| !f.has_program()) {
        return ARMU_ERR_STATE;
    }
    let Some(q) = Outside::parse(pid, tid, sig) else { return ARMU_ERR_ARG };
    match q.destination {
        Destination::Process { pid, tid } => send_to_process(k, pid, tid, q.signal),
        Destination::Group(group) => send_to_group(k, group, q.signal),
    }
}

fn send_to_process(k: &mut ArmuLinux, pid: i64, tid: i64, signal: Option<Signo>) -> i32 {
    let at = if pid == 0 { Some(0) } else { k.procs.iter().position(|p| p.pid == pid) };
    let Some(at) = at else {
        return if (tid == 0 || tid == pid) && k.zombies.iter().any(|z| z.pid == pid) { ARMU_OK } else { ARMU_ERR_ARG };
    };
    let Some(target) = k.procs.get(at) else { return ARMU_ERR_ARG };
    if tid != 0 && !target.each_thread().any(|t| t.tid == tid) {
        return ARMU_ERR_ARG;
    }
    if let Some(sig) = signal {
        deliver(k, at, tid, sig);
    }
    ARMU_OK
}

fn send_to_group(k: &mut ArmuLinux, group: i64, signal: Option<Signo>) -> i32 {
    let mut found = false;
    // Posting cannot change process group membership or remove a process.
    for at in 0..k.procs.len() {
        if k.procs.get(at).is_some_and(|p| p.pgid == group) {
            found = true;
            if let Some(sig) = signal {
                deliver(k, at, 0, sig);
            }
        }
    }
    if found || k.zombies.iter().any(|z| z.pgid == group) {
        ARMU_OK
    } else {
        ARMU_ERR_ARG
    }
}

fn deliver(k: &mut ArmuLinux, at: usize, tid: i64, sig: Signo) {
    let Some(target) = k.procs.get_mut(at) else { return };
    let code = if tid == 0 { 0 } else { SI_TKILL };
    let _ = sigevents_state::arrive(target, Target { tid, sig }, Some(Instance::user(code, 0, 0)));
    #[cfg(armuser_sched_trace)]
    {
        let word = |id: i64| armuser_linux_logic::args::int(id.cast_unsigned()).cast_unsigned();
        let pid = word(target.pid);
        k.trace(crate::trace::SEND, &[pid, word(tid), sig.raw()]);
    }
    k.state.notified.set(true);
}

/// `armu_linux_set_wait_for_signal`: keep waiting when only an outside signal can wake a thread.
///
/// # Safety
/// The pointer must meet the requirements of `include/armuser/linux.h`.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_set_wait_for_signal(p: *mut ArmuLinux, enabled: u32) -> i32 {
    if p.is_null() || enabled > 1 {
        return ARMU_ERR_ARG;
    }
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    (*p).inbound(Inbound::SetWaitForSignal { enabled: enabled != 0 })
}
