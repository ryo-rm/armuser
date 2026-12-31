#![forbid(unsafe_code)]
use super::*;

impl Proc {
    fn report_exit(&mut self, exit: Exit, wstatus: u32) {
        if self.h.state().table.process_exit.is_none() {
            return;
        }
        // SIGKILL ends the group before a thread takes its pending signals. Only a thread-directed kill has a recipient.
        let sig = u64::from(wstatus & 0x7f);
        let receiver = match sig {
            0 => None,
            SIGKILL => self.each_thread().find(|t| t.pending & (1 << (SIGKILL - 1)) != 0),
            _ => Some(&*self.th),
        };
        let (tid, mut thread_comm) = receiver.map_or((0, [0; 16]), |t| (int(t.tid.cast_unsigned()), t.comm));
        let (signal_code, fault_address, sender_pid, sender_uid) = self.exit_signal(exit, sig, receiver.map(|t| (t.pending, t.tid)));
        let mut comm = self.leader_comm();
        comm[15] = 0;
        thread_comm[15] = 0;
        self.h.state().job_changes.borrow_mut().push(ProcessEvent::Exit(ArmuHostProcessExit {
            size: uint(byte_count(size_of::<ArmuHostProcessExit>())),
            pid: int(self.pid.cast_unsigned()),
            tid,
            wstatus,
            signal_code,
            fault_address,
            sender_pid,
            sender_uid,
            comm,
            thread_comm,
        }));
    }

    fn exit_signal(&mut self, exit: Exit, sig: u64, receiver: Option<(u64, i64)>) -> (i32, u64, i32, u32) {
        let instance = match exit {
            Exit::Pending(sig) => {
                let target = receiver.filter(|t| t.0 & (1u64.wrapping_shl(uint(sig.wrapping_sub(1)))) != 0).map_or(0, |t| t.1);
                sigevents_state::head(self, target, sig)
            }
            Exit::Delivered(_, instance) => Some(instance),
            // A signal forced by the layer has no sender or guest fault address.
            Exit::Status(_) if sig != 0 && self.fault.is_none() => Some(sigevents_state::Instance::user(0x80, 0, 0)), // SI_KERNEL
            Exit::Status(_) => None,
        };
        if let Some(instance) = instance {
            let (pid, uid) = instance.sender(self.uid);
            (instance.info[0].cast_signed(), 0, pid, uid)
        } else {
            self.fault.map_or((0, 0, 0, 0), |(_, code, addr)| (code, addr, 0, 0))
        }
    }
}
const ROBUST_NOT_AT_HAND: &str = "the end of a process whose robust list is not at hand (linux.h, \"Fetch\")";

// Only exit creates a zombie. SA_NOCLDWAIT controls reaping independently of stop notifications.
fn tell(parent: &mut Proc, z: &Zombie) -> bool {
    if z.clone_child {
        return true;
    }
    ChildReport::exited(z).notify(parent);
    let [handler, flags, ..] = parent.sigaction(SIGCHLD);
    handler != 1 && flags & SA_NOCLDWAIT == 0
}

impl ArmuLinux {
    // Generation may run while a syscall holds the peer list. Resolve parents only once
    // the scheduler owns all processes again, including any children just adopted.
    #[inline]
    pub(crate) fn announce_jobs(&mut self) {
        if !self.state.job_changes.borrow().is_empty() {
            self.publish_jobs();
        }
    }

    #[cold]
    fn publish_jobs(&mut self) {
        for event in self.state.job_changes.borrow_mut().drain(..) {
            let (pid, pgid, word) = match event {
                ProcessEvent::Exit(event) => {
                    self.state.host().process_exit(&event);
                    continue;
                }
                ProcessEvent::Job { pid, pgid, word } => (pid, pgid, word),
            };
            self.waiting = 0;
            self.state.host().job_change(int(pid.cast_unsigned()), int(pgid.cast_unsigned()), word.cast_unsigned());
            let Some(child) = self.procs.iter().find(|p| p.pid == pid) else { continue };
            let report = ChildReport::live(child, word);
            let ppid = child.ppid;
            if let Some(parent) = self.procs.iter_mut().find(|p| p.pid == ppid) {
                let [handler, flags, ..] = parent.sigaction(SIGCHLD);
                if handler != 1 && flags & 1 == 0 {
                    report.notify(parent);
                }
            }
        }
    }

    // The thread `by` of the process at index i ran execve, which ends every other thread and gives the caller the pid as its tid.
    pub(crate) fn parent_execed(&mut self, i: usize, by: i64) {
        let Some(pid) = self.procs.get(i).map(|p| p.pid) else { return };
        self.parent_thread_left(i, |maker| maker != by && maker != NO_PARENT, pid);
        for child in self.procs.iter_mut().filter(|c| c.ppid == pid && c.maker == by) {
            child.maker = pid;
        }
    }

    // Threads of the process at index i go, those `left` picks by tid: the children they made take heir for their maker, and each gets the signals
    // that its threads asked for with PR_SET_PDEATHSIG, when the parent may signal it.
    pub(crate) fn parent_thread_left(&mut self, i: usize, left: impl Fn(i64) -> bool, heir: i64) {
        let Some(parent) = self.procs.get(i) else { return };
        let (pid, uid, parent_sid) = (parent.pid, identity_state::creds(parent)[0].real, parent.sid);
        for k in 0..self.procs.len() {
            let Some(child) = self.procs.get(k).filter(|c| c.ppid == pid && left(c.maker)) else { continue };
            let asked = child.each_thread().fold(0u64, |all, t| all | 1u64.checked_shl(u32::from(t.pdeathsig).wrapping_sub(1)).unwrap_or(0));
            let allowed = self.procs.get(i).is_some_and(|parent| identity_state::may_signal(parent, child, 0));
            if let Some(child) = self.procs.get_mut(k) {
                child.maker = heir;
                let same_session = parent_sid == child.sid;
                for sig in (1..=64u64).filter(|sig| (allowed || (*sig == 18 && same_session)) && asked >> sig.saturating_sub(1) & 1 != 0) {
                    child.post_user(sig, 0, uint(pid.cast_unsigned()), uid); // SI_USER
                }
            }
        }
    }

    fn linked_stopped_groups(&self) -> Vec<(i64, i64)> {
        let mut groups = Vec::new();
        for p in &self.procs {
            if matches!(p.job, Job::Stopped(_)) && !groups.contains(&(p.sid, p.pgid)) && !p.orphaned(&self.procs) {
                groups.push((p.sid, p.pgid));
            }
        }
        groups
    }

    // Reparenting can preserve a link. Terminal hangup can already have continued the group.
    fn orphaned_groups(&mut self, groups: Vec<(i64, i64)>) {
        for (sid, group) in groups {
            let member = |p: &Proc| p.sid == sid && p.pgid == group;
            if !self.procs.iter().any(|p| member(p) && matches!(p.job, Job::Stopped(_)) && p.orphaned(&self.procs)) {
                continue;
            }
            for sig in [1, 18] {
                for p in self.procs.iter_mut().filter(|p| member(p)) {
                    p.post_user(sig, 0x80, 0, 0);
                }
            }
        }
    }

    // Ends the process at index i with a wait status: its files close and its machine goes. Its parent can wait for the status. Its children lose
    // their parent, and nobody waits for them. The exit of the initial process ends the run and drops every other process.
    pub(crate) fn exit(&mut self, i: usize, exit: Exit) {
        // No worker runs a cpu that the end of the process frees (workers.rs).
        self.quiet();
        let wstatus = match exit {
            Exit::Status(word) => word,
            Exit::Pending(sig) | Exit::Delivered(sig, _) => int(sig),
        };
        if let Some(p) = self.procs.get_mut(i) {
            p.report_exit(exit, wstatus.cast_unsigned());
        }
        // The initial process survives for core dumps. Consume the group latch and all its sources together.
        if let Some(p) = self.procs.get_mut(i).filter(|p| p.job == Job::Killed) {
            sigevents_state::discard(p, SIGKILL);
            p.job = Job::Running;
        }
        // An exit changes what the others wait for: pipe ends close and a zombie appears. Their turns count again from none.
        self.waiting = 0;
        let detail = self.detail.take();
        // The initial process is the first, with the pid of its program or of the core the run started from.
        let first = self.procs.first().map_or(FIRST_PID, |p| p.pid);
        if i == 0 {
            return self.exit_initial(first, wstatus, detail);
        }
        let Some((zombie, linked)) = self.exit_child(i, wstatus) else { return };
        if self.state.lost_write.take() {
            return self.stop(crate::ARMU_STOP_HOST, crate::shared_file::LOST_WRITE);
        }
        if i < self.cur {
            self.cur = self.cur.saturating_sub(1);
        } else if self.cur >= self.procs.len() {
            self.cur = 0;
        }
        self.calls = 0;
        self.reparent(&zombie, linked);
        let Some(parent) = self.procs.iter_mut().find(|p| p.pid == zombie.ppid) else { return };
        if tell(parent, &zombie) {
            self.zombies.push(zombie);
        }
        debug_assert!(self.zombies.iter().all(|z| self.procs.iter().any(|p| p.pid == z.ppid) && self.procs.iter().all(|p| p.pid != z.pid)));
        debug_assert!(self.procs.first().is_some_and(|p| p.pid == first));
    }

    fn exit_child(&mut self, i: usize, wstatus: i32) -> Option<(Zombie, Vec<(i64, i64)>)> {
        let p = self.procs.get_mut(i)?;
        p.flush_threads(usize::MAX);
        let linked = self.linked_stopped_groups();
        self.parent_thread_left(i, |_| true, NO_PARENT);
        let mut gone = self.procs.remove(i);
        gone.h.state().flight.loosen();
        self.release_threads(&mut gone);
        let zombie = self.release_process(gone, wstatus);
        Some((zombie, linked))
    }

    fn exit_initial(&mut self, first: i64, wstatus: i32, detail: Option<String>) {
        for p in &mut self.procs {
            p.flush_threads(usize::MAX);
        }
        // The other processes go with the run: only a file keeps what the walk marks.
        let mut unmarked = false;
        if let Some(p) = self.procs.first_mut().filter(|p| p.mem.shows_files()) {
            unmarked = p.mem.framed() && !p.lists_at_hand();
            if !unmarked {
                p.process_leaves();
            }
        }
        self.end_of_files();
        self.procs.truncate(1);
        self.zombies.clear();
        self.cur = 0;
        // What the mappings stored did not reach its file: the run has no status to report.
        let unopened = self.state.stale.take();
        let lost = self.state.lost_write.take();
        if let Some(why) = unopened.filter(|_| lost) {
            return self.stop(crate::ARMU_STOP_UNIMPLEMENTED, why);
        }
        if lost {
            return self.stop(crate::ARMU_STOP_HOST, crate::shared_file::LOST_WRITE);
        }
        if unmarked {
            return self.stop(crate::ARMU_STOP_UNIMPLEMENTED, ROBUST_NOT_AT_HAND);
        }
        if wstatus & 0x7f != 0 {
            let fault = detail.map_or(String::new(), |d| format!(" ({})", d));
            self.set_message(&format!("the program was killed by signal {}{}", wstatus & 0x7f, fault));
            self.signal = wstatus & 0x7f;
            self.core_dumped = wstatus & 0x80 != 0;
            self.ended_pid = first;
            self.result = ARMU_LINUX_SIGNAL;
            return;
        }
        self.status = (wstatus >> 8) & 0xff;
        self.result = ARMU_LINUX_EXIT;
    }

    fn release_threads(&mut self, gone: &mut Proc) {
        if gone.walks_at_end() {
            if gone.mem.framed() && !gone.lists_at_hand() {
                self.stop(ARMU_STOP_UNIMPLEMENTED, ROBUST_NOT_AT_HAND);
            }
            gone.world =
                crate::procfs::World { peers: core::mem::take(&mut self.procs), zombies: core::mem::take(&mut self.zombies), tasks: self.tasks };
            gone.process_leaves();
            let world = core::mem::take(&mut gone.world);
            (self.procs, self.zombies) = (world.peers, world.zombies);
        }
    }

    fn release_process(&mut self, mut gone: Box<Proc>, wstatus: i32) -> Zombie {
        self.terminal_exit(&gone);
        hooks::exit(&mut gone, wstatus);
        let detached = if gone.vforked == Vforked::Borrows { Vec::new() } else { gone.mem.objects_in(0, u64::MAX) };
        let ended = (gone.pid, gone.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0) / 1_000_000_000);
        let (pid, ppid, pgid, sid, ran) = (gone.pid, gone.ppid, gone.pgid, gone.sid, gone.cpu_ns.saturating_add(gone.children_cpu_ns));
        let ids = identity_state::creds(&gone);
        let comm = gone.th.comm;
        let clone_child = gone.clone_child;
        let execed = gone.execed;
        let (started_ns, children_cpu_ns) = (gone.started_ns, gone.children_cpu_ns);
        let peak = gone.mem.peak_bytes().max(gone.children_peak);
        let freed = gone.h.state().locks.borrow_mut().release_process(pid);
        gone.h.state().release(freed);
        gone.h.state().shared_maps.borrow_mut().release_process(pid);
        // The parent of a vfork gets its address space back, or only its turn when the child had a copy.
        match gone.vforked {
            Vforked::Borrows => self.vfork_done(pid, Some(gone)),
            Vforked::Copied => {
                drop(gone);
                self.vfork_done(pid, None);
            }
            Vforked::No => drop(gone),
        }
        self.terminal_hangups();
        {
            let mut ipc = self.state.ipc.borrow_mut();
            ipc.forget_waiters(ended.0);
            ipc.stamp_segments(&detached, ended.0, ended.1, false);
            ipc.sweep_segments();
        }
        Zombie { execed, pid, clone_child, ppid, pgid, sid, wstatus, ids, started_ns, cpu_ns: ran, children_cpu_ns, peak, comm }
    }

    fn reparent(&mut self, zombie: &Zombie, linked: Vec<(i64, i64)>) {
        let (pid, ppid) = (zombie.pid, zombie.ppid);
        // The children go to the nearest ancestor that is a child subreaper (PR_SET_CHILD_SUBREAPER), or lose their parent.
        let mut reaper = ppid;
        let heir = loop {
            let Some(p) = self.procs.iter().find(|p| p.pid == reaper) else { break NO_PARENT };
            if p.identity.subreaper {
                break p.pid;
            }
            reaper = p.ppid;
        };
        // A new parent is told of the end of every child.
        for p in self.procs.iter_mut().filter(|p| p.ppid == pid) {
            p.ppid = heir;
            p.clone_child = false;
        }
        self.orphaned_groups(linked);
        self.zombies.retain(|z| z.ppid != pid || heir != NO_PARENT);
        // A zombie that passes to a subreaper is a child of it that exited.
        if let Some(p) = self.procs.iter_mut().find(|p| p.pid == heir) {
            self.zombies.retain_mut(|z| {
                if z.ppid != pid {
                    return true;
                }
                (z.ppid, z.clone_child) = (heir, false);
                tell(p, z)
            });
        }
    }
}
