#![forbid(unsafe_code)]

mod locks;
mod memory;
mod pid;
#[cfg(test)]
mod tests;

pub(crate) use armuser_linux_logic::descriptors::handles::Seals;
pub(crate) use locks::{file_closed, flock};
pub(crate) use memory::{memfd_create, seals, MemFd};
pub(crate) use pid::{open_pidfd, pid_of, PidFd};

use super::hooks::Hooks;
use crate::{After, ArmuLinux, Proc};
use alloc::rc::Weak;
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;

pub(crate) const F_SEALS_AGAINST_WRITING: u32 = Seals::AGAINST_WRITING;

// No strong file references. Files dropped with the run still release their own locks.
#[derive(Default)]
pub(crate) struct Global {
    pids: Vec<(i64, Weak<pid::PidState>)>,
    locks: Vec<locks::Held>,
    next_ino: u64,
}

pub(crate) struct Group;

impl Hooks for Group {
    fn fork(parent: &Proc, child: &mut Proc) -> Result<(), i64> {
        // A pidfd still names an unreaped child. Reuse must sever that association.
        parent.h.state().handles.borrow_mut().pids.retain(|(id, state)| {
            if *id != child.pid {
                return state.strong_count() > 0;
            }
            if let Some(old) = state.upgrade() {
                old.status.set(pid::Status::Reused);
            }
            false
        });
        Ok(())
    }

    fn exit(p: &mut Proc, _wstatus: i32) {
        if let Ok(g) = p.h.state().handles.try_borrow() {
            for (pid, state) in &g.pids {
                if *pid == p.pid {
                    if let Some(s) = state.upgrade() {
                        s.status.set(pid::Status::Exited);
                    }
                }
            }
        }
    }

    fn kernel(k: &mut ArmuLinux, name: &str, a: Args) -> Option<(i64, After)> {
        let result = match name {
            "pidfd_open" => pid::open(k, a),
            "pidfd_send_signal" => pid::send(k, a),
            "pidfd_getfd" => pid::get(k, a),
            _ => return None,
        };
        let raw = match result {
            Ok(n) => n.cast_signed(),
            Err(halt) => k.procs.get_mut(k.cur).map_or(Errno::ESRCH.negated(), |p| p.halt(halt)),
        };
        Some((raw, After::Return))
    }
}
