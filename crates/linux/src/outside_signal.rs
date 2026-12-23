// The C entry point that sends a signal from outside the run (linux.h, "Signals from outside").
use crate::proc::Arrival;
use crate::syscall::calls::sigevents_state::{self, Instance, SI_TKILL};
use crate::{shared_of, ArmuLinux, ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_STATE, ARMU_ERR_UNIMPL, ARMU_OK};

const MAX_SIGNAL: u32 = 64;

/// `armu_linux_send_signal`: sends a signal to a process of the run, or to one of its threads, as a process outside the pid namespace of the guest does.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_send_signal(p: *mut ArmuLinux, pid: i64, tid: i64, sig: u32) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    let k = &mut *p;
    if k.result != 0 || k.procs.first().is_none_or(|f| !f.has_program()) {
        return ARMU_ERR_STATE;
    }
    if sig > MAX_SIGNAL || pid < 0 || tid < 0 {
        return ARMU_ERR_ARG;
    }
    let at = if pid == 0 { Some(0) } else { k.procs.iter().position(|q| q.pid == pid) };
    let Some(at) = at else {
        return if k.zombies.iter().any(|z| z.pid == pid) && (tid == 0 || tid == pid) { ARMU_OK } else { ARMU_ERR_ARG };
    };
    let Some(target) = k.procs.get_mut(at) else { return ARMU_ERR_ARG };
    if tid != 0 && !target.each_thread().any(|t| t.tid == tid) {
        return ARMU_ERR_ARG;
    }
    if sig == 0 {
        return ARMU_OK;
    }
    if matches!(target.arrives(u64::from(sig)), Arrival::Unimplemented(_)) {
        return ARMU_ERR_UNIMPL;
    }
    let code = if tid == 0 { 0 } else { SI_TKILL };
    sigevents_state::post(target, tid, u64::from(sig), Instance::user(code, 0, 0));
    #[cfg(armuser_sched_trace)]
    {
        let pid = k.procs[at].pid;
        k.trace(crate::trace::SEND, &[pid as u32, tid as u32, sig]);
    }
    k.state.notified.set(true);
    ARMU_OK
}

/// `armu_linux_set_wait_for_signal`: a run whose threads all wait for what only a signal of the embedder can end waits, instead of stopping as a deadlock.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_set_wait_for_signal(p: *mut ArmuLinux, enabled: u32) -> i32 {
    if p.is_null() || enabled > 1 {
        return ARMU_ERR_ARG;
    }
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    (*p).wait_for_signal = enabled != 0;
    ARMU_OK
}
