#![forbid(unsafe_code)]
use super::*;
use crate::thread::Thread;

pub(super) fn restore(q: &mut Proc, core: &Parsed) -> Start<()> {
    let threads = &core.threads;
    let note = core.note.as_ref();
    for (i, t) in threads.iter().enumerate() {
        let core = if i == 0 { q.core } else { q.machine.new_cpu().map_err(|_| no_memory())? };
        // Registers a guest could not have: FPCR or FPSR bits that msr does not keep, or DIT in an engine without FEAT_DIT. A core of hardware
        // with features the engine lacks has them; the first step would refuse them.
        if !core.holds(&t.regs) {
            return Err(limit(format!("thread {} has FPCR, FPSR or PSTATE bits the engine does not implement", i)));
        }
        core.set_state(&t.regs);
        let mut th = if i == 0 { core::mem::replace(&mut q.th, Thread::new(0, core)) } else { Thread::new(i64::from(t.tid), core) };
        th.core = core;
        match note.and_then(|n| n.threads.get(i)) {
            Some(n) => {
                th.cpu_ns = n.cpu_ns;
                th.autodisarm = n.autodisarm;
                // SIGKILL and SIGSTOP cannot be blocked.
                (th.tid, th.sigmask, th.pending) = (n.tid, n.sigmask & !(1 << 8 | 1 << 18), n.pending);
                (th.alt, th.clear_tid, th.robust, th.comm) = (n.alt, n.clear_tid, n.robust, comm_of(&n.comm));
            }
            None => {
                th.tid = if t.tid == 0 { q.pid } else { i64::from(t.tid) };
                // SIGKILL and SIGSTOP cannot be blocked.
                (th.sigmask, th.pending) = (t.blocked & !(1 << 8 | 1 << 18), t.pending);
                if i != 0 {
                    th.comm = q.th.comm;
                }
            }
        }
        if i == 0 {
            q.th = th;
        } else {
            q.rest.push_back(th);
        }
    }
    q.core = q.th.core;

    Ok(())
}

// Dispatch by index in record order. Out-of-range targets are ignored.
pub(super) fn signals(q: &mut Proc, n: &RunNote) -> Start<()> {
    for s in &n.infos {
        let (info, tails) = match index(s.thread)? {
            0 => (&mut q.info, &mut q.tails),
            1 => (&mut q.th.info, &mut q.th.tails),
            i => {
                let Some(t) = q.rest.get_mut(i.abs_diff(2)) else { continue };
                (&mut t.info, &mut t.tails)
            }
        };
        let sig = index(s.sig)?;
        *info.get_mut(sig).ok_or_else(|| bad("invalid signal number"))? = s.info;
        *tails.get_mut(sig).ok_or_else(|| bad("invalid signal number"))? = s.tail;
    }
    Ok(())
}

pub(super) fn comm_of(name: &[u8]) -> [u8; 16] {
    let mut out = [0; 16];
    for (to, &byte) in out.iter_mut().take(15).zip(name.iter().take_while(|&&c| c != 0)) {
        *to = byte;
    }
    out
}
