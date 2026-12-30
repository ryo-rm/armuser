#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::processes::SetGroup;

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
        if self.procs.iter().any(|p| p.pgid == me) {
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
