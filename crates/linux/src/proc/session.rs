#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::processes::SetGroup;

#[cfg(all(test, not(target_family = "wasm")))]
#[test]
fn setsid_waits_for_the_last_group_member_to_be_reaped() -> Result<(), i32> {
    let mut k = test_kernel()?;
    assert_eq!(k.kernel("clone", [17, 0, 0, 0, 0, 0]).0, 101);
    k.cur = 1;
    assert_eq!(k.kernel("setpgid", [0; 6]).0, 0);
    assert_eq!(k.kernel("clone", [17, 0, 0, 0, 0, 0]).0, 102);
    k.exit(2, Exit::Status(0));
    assert_eq!(k.kernel("setpgid", [0, 100, 0, 0, 0, 0]).0, 0);
    assert_eq!(k.kernel("setsid", [0; 6]).0, Errno::EPERM.negated());
    assert_eq!(k.kernel("wait4", [102, 0, 0, 0, 0, 0]).0, 102);
    assert_eq!(k.kernel("setsid", [0; 6]).0, 101);
    Ok(())
}

impl ArmuLinux {
    pub(super) fn session_id(&self, name: &str, [pid, ..]: Args, me: i64) -> Answer {
        let pid = i64::from(int(pid));
        let target = if pid == 0 { me } else { pid };
        // A child that has not been reaped still has a process group and a session.
        let (pgid, sid) = self
            .procs
            .iter()
            .find(|p| p.pid == target)
            .map(|p| (p.pgid, p.sid))
            .or_else(|| self.zombies.iter().find(|p| p.pid == target).map(|p| (p.pgid, p.sid)))
            .ok_or(Errno::ESRCH)?;
        Ok(if name == "getpgid" { pgid } else { sid }.cast_unsigned())
    }

    pub(super) fn new_session(&mut self, me: i64) -> Answer {
        if self.procs.iter().any(|p| p.pgid == me) || self.zombies.iter().any(|z| z.pgid == me) {
            return Err(Errno::EPERM.into());
        }
        if let Some(p) = self.procs.get_mut(self.cur) {
            (p.pgid, p.sid) = (me, me);
            p.terminal = None;
        }
        Ok(me.cast_unsigned())
    }

    pub(super) fn setpgid(&mut self, args: Args, me: i64) -> Answer {
        let SetGroup { target, group } = SetGroup::parse(args, me)?;
        let caller = self.procs.get(self.cur).ok_or(Errno::ESRCH)?.sid;
        let (sid, execed) = self
            .procs
            .iter()
            .find(|p| p.pid == target && (p.pid == me || p.ppid == me))
            .map(|p| (p.sid, p.execed))
            .or_else(|| self.zombies.iter().find(|z| z.pid == target && z.ppid == me).map(|z| (z.sid, z.execed)))
            .ok_or(Errno::ESRCH)?;
        if target != me && sid != caller {
            return Err(Errno::EPERM.into());
        }
        if target != me && execed {
            return Err(Errno::EACCES.into());
        }
        if sid == target
            || group != target
                && !self.procs.iter().any(|p| p.pgid == group && p.sid == caller)
                && !self.zombies.iter().any(|z| z.pgid == group && z.sid == caller)
        {
            return Err(Errno::EPERM.into());
        }
        if let Some(t) = self.procs.iter_mut().find(|p| p.pid == target) {
            t.pgid = group;
        } else if let Some(z) = self.zombies.iter_mut().find(|z| z.pid == target) {
            z.pgid = group;
        }
        Ok(0)
    }
}
