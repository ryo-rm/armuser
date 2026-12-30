use super::arrive;
use crate::syscall::calls::identity_state::may_signal;
use crate::{table, ArmuLinux, ARMU_STOP_UNIMPLEMENTED};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::signals::info::Send;
use armuser_linux_logic::signals::queue::Target;

pub(super) fn queue_info(k: &mut ArmuLinux, name: &str, q: Send) -> Result<(), Errno> {
    let me = k.procs.get(k.cur).ok_or(Errno::ESRCH)?;
    let raw = me.mem.read_array::<128>(q.addr).ok_or(Errno::EFAULT)?;
    let info = crate::abi!(me, q.read(&crate::a32::layout::widen_info(&raw), me.th.tid), q.read(&raw, me.th.tid))?;
    let Some(i) = k.procs.iter().position(|p| p.pid == q.pid && q.tid.is_none_or(|tid| p.each_thread().any(|t| t.tid == tid))) else {
        // An unreaped child takes process signals without effect.
        if q.tid.is_some() || !k.zombies.iter().any(|z| z.pid == q.pid) {
            return Err(Errno::ESRCH);
        }
        return q.signal.map(|_| ());
    };
    let signal = q.signal?;
    if !k.procs.get(i).is_some_and(|t| may_signal(me, t, signal.map_or(0, |s| s.number()))) {
        return Err(Errno::EPERM);
    }
    let Some(sig) = signal else { return Ok(()) };
    let instance = match info.instance(sig) {
        Ok(instance) => instance,
        Err(why) => {
            k.stop(ARMU_STOP_UNIMPLEMENTED, &table::limit(name, why, ""));
            return Ok(());
        }
    };
    let target = k.procs.get_mut(i).ok_or(Errno::ESRCH)?;
    let result = arrive(target, Target { tid: q.tid.unwrap_or(0), sig }, Some(instance));
    // Even a failed post to another process ends the sender's turn.
    if i != k.cur {
        k.calls = crate::CALLS_PER_TURN;
    }
    result
}
