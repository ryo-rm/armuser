#![forbid(unsafe_code)]
use super::*;

impl ArmuLinux {
    // Fork appends and reparenting only moves a child to an ancestor or NO_PARENT.
    // Requiring each parent to precede its children also excludes cycles.
    pub(crate) fn valid_task_ids(&self) -> bool {
        if self.threads().saturating_add(self.zombies.len()) > MAX_TASKS {
            return false;
        }
        if self.procs.is_empty() || !(1..=PID_LIMIT).contains(&self.next_pid) || self.tasks.created == 0 || !valid_id(self.tasks.last_pid) {
            return false;
        }
        if !self.held_ids().all(valid_id) {
            return false;
        }
        let mut live = alloc::collections::BTreeSet::new();
        let mut used = alloc::collections::BTreeSet::new();
        for p in &self.procs {
            if p.pid == p.ppid || (p.pid == NO_PARENT && !live.is_empty()) {
                return false;
            }
            if !matches!(p.ppid, 0 | NO_PARENT) && !live.contains(&p.ppid) {
                return false;
            }
            if !live.insert(p.pid) || !p.departed_leader_comm.contains(&0) || !p.timers.valid_targets() {
                return false;
            }
            let mut leader = false;
            for t in p.each_thread() {
                if !valid_tid(t.tid) || !used.insert(t.tid) || !t.comm.contains(&0) {
                    return false;
                }
                leader |= t.tid == p.pid;
            }
            if !leader && !used.insert(p.pid) {
                return false;
            }
        }
        self.zombies.iter().all(|z| z.pid != NO_PARENT && live.contains(&z.ppid) && used.insert(z.pid))
    }

    // A process keeps its pid even when its first thread has exited.
    fn held_ids(&self) -> impl Iterator<Item = i64> + '_ {
        let live = self.procs.iter().flat_map(|p| {
            [p.pid, p.pgid, p.sid].into_iter().chain(p.each_thread().map(|t| t.tid)).chain(p.terminal.as_ref().and_then(|s| s.held_group()))
        });
        live.chain(self.zombies.iter().flat_map(|z| [z.pid, z.pgid, z.sid]))
    }

    pub(crate) fn task_id(&self) -> Option<i64> {
        armuser_linux_logic::processes::available(
            self.next_pid,
            self.threads().saturating_add(self.zombies.len()),
            |id| self.held_ids().any(|held| held == id) || self.procs.iter().any(|p| p.timers.holds_thread(id)),
            self.held_ids().chain(self.procs.iter().flat_map(|p| p.timers.thread_ids())),
        )
    }

    pub(crate) fn task_created(&mut self, id: i64) {
        self.state.places.borrow_mut().reuse_task(id);
        self.next_pid = pid_cursor(id.saturating_add(1));
        self.tasks.last_pid = id;
        self.tasks.created = self.tasks.created.saturating_add(1);
    }

    // Cross-process calls finish after the ordinary syscall result has been consumed.
    fn finish_kernel(&mut self, result: Answer) -> (i64, After) {
        match result {
            Ok(value) => (value.cast_signed(), After::Return),
            Err(Halt::Errno(errno)) => (errno.negated(), After::Return),
            Err(Halt::FetchFirst) => (i64::from(crate::fetch::AGAIN), After::Return),
            Err(Halt::Park { wait: Wait::Vfork { child }, .. }) => {
                let Some(p) = self.procs.get_mut(self.cur) else { return (child, After::Return) };
                (p.th.wait, p.th.deadline, p.th.done) = (Wait::Vfork { child }, None, None);
                (0, After::Block)
            }
            Err(Halt::Park { wait, until }) => {
                if let Some(p) = self.procs.get_mut(self.cur) {
                    p.wait_for(wait, until);
                    p.after = After::Return;
                }
                (0, After::Block)
            }
            Err(halt @ Halt::Stop(_)) => {
                if let Some(p) = self.procs.get_mut(self.cur) {
                    // A kernel stop belongs to the run. Leave the process latch unchanged.
                    let previous = p.stopped.take();
                    p.halt(halt);
                    if let Some((reason, why)) = core::mem::replace(&mut p.stopped, previous) {
                        self.stop(reason, &why);
                    }
                }
                (0, After::Return)
            }
        }
    }

    // The system calls that concern more than the calling process. Returns the result and how the call leaves the caller.
    pub(crate) fn kernel(&mut self, name: &str, a: Args) -> (i64, After) {
        let me = self.procs.get(self.cur).map_or(0, |p| p.pid);
        let result = match name {
            "clone" | "clone3" => self.spawn(name, a),
            "wait4" | "waitid" => self.wait_child(name, a),
            "getpgid" | "getsid" => self.session_id(name, a, me),
            "setsid" => self.new_session(me),
            "setpgid" => self.setpgid(a, me),
            "sched_getparam"
            | "sched_getscheduler"
            | "sched_getaffinity"
            | "sched_setparam"
            | "sched_setscheduler"
            | "sched_setaffinity"
            | "sched_rr_get_interval"
            | "sched_getattr"
            | "sched_setattr" => self.scheduled(name, a, i64::from(int(a[0]))),
            "ioprio_get" | "ioprio_set" => self.scheduled(name, a, if int(a[0]) == 1 { i64::from(int(a[1])) } else { 0 }),
            "capget" => self.query_caps(a),
            "kill" => self.kill_process(me, a),
            "tkill" => self.thread_kill(-1, i64::from(int(a[0])), u64::from(uint(a[1]))),
            "tgkill" => self.thread_kill(i64::from(int(a[0])).max(0), i64::from(int(a[1])), u64::from(uint(a[2]))),
            _ => {
                if let Some(answer) = hooks::kernel(self, name, a) {
                    return answer;
                }
                self.stop(ARMU_STOP_UNIMPLEMENTED, &format!("unimplemented system call {name}"));
                return (0, After::Return);
            }
        };
        self.finish_kernel(result)
    }

    fn query_caps(&mut self, [header, data, ..]: Args) -> Answer {
        let live: Vec<_> = self
            .procs
            .iter()
            .flat_map(|p| core::iter::once(p.pid).chain(p.each_thread().map(|t| t.tid)).map(|id| (id, identity_state::capabilities(p))))
            .collect();
        let p = self.procs.get_mut(self.cur).ok_or(Errno::ESRCH)?;
        p.capget(header, data, &live)
    }

    fn kill_process(&mut self, me: i64, a: Args) -> Answer {
        let (pid, sig) = (i64::from(int(a[0])), u64::from(uint(a[1])));
        if pid <= 0 {
            return self.kill_many(me, pid, sig);
        }
        // The number of a thread that is not the leader names its process too: a kernel finds the thread and signals its thread group.
        let Some(i) = self.procs.iter().position(|p| p.pid == pid).or_else(|| self.procs.iter().position(|p| p.each_thread().any(|t| t.tid == pid)))
        else {
            // A child that exited and was not waited for still takes signals, without effect.
            if !self.zombies.iter().any(|z| z.pid == pid) {
                return self.host_kill(pid, sig);
            }
            return if sig > 64 { Err(Errno::EINVAL.into()) } else { Ok(0) };
        };
        // The signal number is checked once the target is found, before the permission: a target that does not exist is ESRCH.
        if sig > 64 {
            return Err(Errno::EINVAL.into());
        }
        let sender = self.procs.get(self.cur).map_or(0, |p| identity_state::creds(p)[0].real);
        if !self.procs.get(self.cur).zip(self.procs.get(i)).is_some_and(|(s, t)| identity_state::may_signal(s, t, sig)) {
            return Err(Errno::EPERM.into());
        }
        if sig == 0 {
            return Ok(0);
        }
        if let Some(p) = self.procs.get_mut(i) {
            p.post_user(sig, 0, uint(me.cast_unsigned()), sender); // SI_USER
        }
        // The turn of the sender ends, so that the other process acts on the signal before the sender does anything more to it: a process
        // that waits in a system call is interrupted even if the sender goes on to give it what it waits for.
        if i != self.cur {
            self.calls = CALLS_PER_TURN;
        }
        Ok(0)
    }

    pub(crate) fn host_kill(&self, pid: i64, sig: u64) -> Answer {
        let Some(sender) = self.procs.get(self.cur) else { return Err(Errno::ESRCH.into()) };
        let uid = identity_state::creds(sender)[0];
        // Lookup precedes signal validation. Probe an invalid signal's target without sending anything.
        let r = sender.h.kill(&ArmuHostKillCall {
            size: uint(byte_count(size_of::<ArmuHostKillCall>())),
            pid: int(pid.cast_unsigned()),
            sig: if sig > 64 { 0 } else { uint(sig) },
            sender_pid: int(sender.pid.cast_unsigned()),
            sender_uid: uid.real,
            sender_euid: uid.eff,
            sender_cap_kill: u32::from(identity_state::capable(sender, identity_state::CAP_KILL)),
        });
        if sig > 64 && (r == 0 || i64::from(r) == Errno::EPERM.negated()) {
            Err(Errno::EINVAL.into())
        } else {
            signed_answer(i64::from(r))
        }
    }

    // kill of pid 0 (the group of the caller), of a pid below -1 (the group of that number) or of -1 (every process but init and the caller's own). A kernel
    // signals each process it may and answers 0 if there was one, else EPERM when none could be signaled (not for -1, which answers 0 whenever there is a target), ESRCH when there is none.
    // An exited child that was not waited for takes the signal without effect, as it does for a pid.
    fn kill_many(&mut self, me: i64, pid: i64, sig: u64) -> Answer {
        let Some(caller) = self.procs.get(self.cur) else { return Err(Errno::ESRCH.into()) };
        let group = if pid == 0 { caller.pgid } else { pid.saturating_neg() };
        let wanted = |id: i64, pgid: i64| if pid == -1 { id > 1 && id != me } else { pgid == group };
        let targets: Vec<usize> = (0..self.procs.len()).filter(|&i| self.procs.get(i).is_some_and(|p| wanted(p.pid, p.pgid))).collect();
        let mut answer = if self.zombies.iter().any(|z| wanted(z.pid, z.pgid)) { Ok(0) } else { Err(Errno::ESRCH.into()) };
        if sig > 64 {
            return if targets.is_empty() && answer.is_err() { answer } else { Err(Errno::EINVAL.into()) };
        }
        let sender = identity_state::creds(caller)[0].real;
        for &i in &targets {
            let allowed = self.procs.get(self.cur).zip(self.procs.get(i)).is_some_and(|(s, t)| identity_state::may_signal(s, t, sig));
            if !allowed {
                if answer.is_err() {
                    answer = if pid == -1 { Ok(0) } else { Err(Errno::EPERM.into()) };
                }
                continue;
            }
            answer = Ok(0);
            if sig != 0 {
                if let Some(p) = self.procs.get_mut(i) {
                    p.post_user(sig, 0, uint(me.cast_unsigned()), sender); // SI_USER
                }
            }
        }
        // The turn of the sender ends, so that the others act on the signal first (as for a single process).
        if sig != 0 && targets.iter().any(|&i| i != self.cur) {
            self.calls = CALLS_PER_TURN;
        }
        answer
    }

    // A call about the process target (calls/processes.rs, scheduling): the caller asks as if it asked about itself.
    fn scheduled(&mut self, name: &str, mut a: Args, target: i64) -> Answer {
        if target > 0 {
            if !self.procs.iter().any(|p| p.pid == target || p.each_thread().any(|t| t.tid == target))
                && !self.zombies.iter().any(|z| z.pid == target)
            {
                return Err(Errno::ESRCH.into());
            }
            if name.starts_with("ioprio") {
                a[1] = 0;
            } else {
                a[0] = 0;
            }
        }
        let p = self.procs.get_mut(self.cur).ok_or(Errno::ESRCH)?;
        // A local scheduling limit belongs to the caller, even when the kernel selected the target.
        match hooks::scheduling(p, name, a) {
            Err(stop @ Halt::Stop(_)) => {
                p.halt(stop);
                Ok(0)
            }
            result => result,
        }
    }
}
