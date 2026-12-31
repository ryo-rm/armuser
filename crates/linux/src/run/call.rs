#![forbid(unsafe_code)]

use super::*;

struct Entered {
    entry: Entry,
    nr: u64,
    framed: bool,
    waited: Wait,
    hosted: bool,
    wrote: u64,
    read: u64,
}

struct Completion {
    answer: i64,
    after: After,
    progress: Progress,
}

impl Proc {
    // A partial transfer wins before the run looks for a stop or a missing page.
    #[inline]
    fn completion(&mut self, mut r: i64, before: &Entered) -> Completion {
        if matches!(self.after, After::Return) {
            if let Some(progress) = self.write_progress() {
                r = progress.map_or_else(|e| e.negated(), u64::cast_signed);
            }
            self.th.stream = None;
            self.th.send = None;
            self.th.batch_deadline = None;
        }
        let moved = self.th.wrote != before.wrote || self.th.stream.as_ref().map_or(0, |w| w.bytes()) != before.read;
        let after = core::mem::take(&mut self.after);
        // The call asked the host for bytes, for room or for events and the host had none: if the thread waits, the host can end the wait.
        self.th.host = self.h.state().host_wait.replace(false) && matches!(after, After::Block);
        if !matches!(after, After::Block) {
            self.th.wait = Wait::None;
            self.th.timer_wait = Default::default();
            // A call that ends without a handler puts back the mask it replaced.
            if let Some(mask) = sigevents_state::frame_mask(self) {
                self.th.sigmask = mask;
            }
            (self.th.deadline, self.th.done) = (None, None);
        }

        Completion { answer: r, after, progress: if moved { Progress::Moved } else { Progress::None } }
    }

    pub(super) fn return_value<const ARM: bool>(&mut self, value: i64) {
        crate::arm_only!(
            if ARM { self.complete_call(value) } else { self.core.set_x(0, value.cast_unsigned()) },
            self.core.set_x(0, value.cast_unsigned())
        );
    }
}

impl ArmuLinux {
    // Runs a system call of the current process with the other processes of the run at hand, for the files of /proc (procfs).
    pub(crate) fn lending(&mut self, call: impl FnOnce(&mut Proc) -> i64) -> i64 {
        // With no peers or zombies only the task counters need lending.
        if let ([me], []) = (self.procs.as_mut_slice(), self.zombies.as_slice()) {
            me.world.tasks = self.tasks;
            let r = call(me);
            me.world.tasks = Default::default();
            return r;
        }
        if self.cur >= self.procs.len() {
            self.stop(ARMU_STOP_INTERNAL, "no process for the current turn");
            return 0;
        }
        let mut me = self.procs.remove(self.cur);
        me.world = procfs::World { peers: core::mem::take(&mut self.procs), zombies: core::mem::take(&mut self.zombies), tasks: self.tasks };
        let r = call(&mut me);
        let world = core::mem::take(&mut me.world);
        (self.procs, self.zombies) = (world.peers, world.zombies);
        self.procs.insert(self.cur, me);
        r
    }

    // Keep the original ABI and normalized arguments across waits and host fetches.
    pub(super) fn syscall<const ARM: bool>(&mut self, entry: Entry) -> Handled {
        #[cfg(feature = "aarch32")]
        let caller = self.cur;
        let end = self.call::<ARM>(entry);
        #[cfg(feature = "aarch32")]
        match self.procs.get(caller).and_then(|p| p.abi_diagnostic.take()) {
            Some(a32::Diagnostic::CrossClassExec) => self.set_message("execve between ELF32 and ELF64 is unsupported"),
            Some(a32::Diagnostic::UnsupportedCall(nr)) => self.set_message(&format!("unsupported ARM EABI syscall {nr}")),
            None => {}
        }
        if self.state.source.on() {
            self.state.source.fetch.over();
        }
        Handled::Called(end)
    }

    fn call<const ARM: bool>(&mut self, entry: Entry) -> CallEnd {
        let Some(p) = self.procs.get_mut(self.cur) else { return CallEnd::Done };
        let a = crate::arm_only!(p.call_args::<ARM>(), [p.core.x(0), p.core.x(1), p.core.x(2), p.core.x(3), p.core.x(4), p.core.x(5)]);
        let nr = crate::arm_only!(if ARM { p.pending_call().original } else { p.core.x(8) }, p.core.x(8));
        // A run that has a page source names what the call may touch before the handler runs (fetch.rs). Where the source answers "fetch
        // first" the call has not begun: pc goes back to the svc, the thread is as it was, and the step ends asking.
        let framed = p.mem.framed();
        if (framed || p.mem.shows_files()) && !p.name_before(nr, &a) {
            p.rewind::<ARM>(entry);
            return CallEnd::Retry;
        }
        debug_assert!(matches!(p.th.wait, Wait::Retry | Wait::Poll) || p.th.wrote == 0);
        let (waited, hosted) = (p.th.wait.clone(), p.th.host);
        let wrote = p.th.wrote;
        let read = p.th.stream.as_ref().map_or(0, |w| w.bytes());
        let mut before = Entered { entry, nr, framed, waited, hosted, wrote, read };
        let r = self.lending(|p| crate::arm_only!(if ARM { p.dispatch_arm(nr, a) } else { p.dispatch::<false>(nr, a) }, p.dispatch(nr, a)));
        // A call that waits runs again at every turn, so what an exit left unreachable is found by the next one.
        syscall::calls::passing_state::sweep(&self.procs, &self.state);
        #[cfg(armuser_sched_trace)]
        if let Some([shared, lo, hi, woken]) = self.state.traced_key.take() {
            let tid = self.procs.get(self.cur).map_or(0, |p| p.th.tid);
            self.trace(trace::KEY, &[uint(tid.cast_unsigned()), shared, lo, hi, woken]);
        }
        let Some(p) = self.procs.get_mut(self.cur) else { return CallEnd::Done };
        let result = p.completion(r, &before);
        if let Some(end) = self.check_completion::<ARM>(&mut before, &result) {
            return end;
        }
        // Releasing a blocked read's last reference to the master can trigger a hangup.
        drop(before.waited);
        self.after_exec();
        let mut result = result;
        if let After::Kernel(name) = result.after {
            (result.answer, result.after) = self.kernel(name, a);
        }
        self.finish_call::<ARM>(entry, result)
    }

    #[inline]
    fn check_completion<const ARM: bool>(&mut self, before: &mut Entered, result: &Completion) -> Option<CallEnd> {
        let Entered { entry, nr, framed, hosted, .. } = *before;
        let Completion { answer: r, ref after, .. } = *result;
        let Some(p) = self.procs.get_mut(self.cur) else { return Some(CallEnd::Done) };
        let missed = framed && p.name_over();
        if let Some((reason, why)) = p.stopped.take() {
            self.stop(reason, &why);
            return Some(CallEnd::Done);
        }
        // A call that moves bytes in pieces met a piece whose pages are not at hand: it answers the pieces before it, which is what a
        // kernel may answer. Any other answer would tell the guest of a fault that is none.
        if missed && matches!(after, After::Return) && r <= 0 {
            let name = syscall::syscall_name(nr).unwrap_or("a system call");
            self.missing_page(name, r);
            return Some(CallEnd::Done);
        }
        // A function of the host answered "fetch first" (host.h) during the call.
        if p.h.state().source.fetch.file_wanted() {
            let outcome = if matches!(after, After::Return) { crate::fetch::Completion::Returned(r) } else { crate::fetch::Completion::Interrupted };
            match p.retry_file(nr, outcome) {
                Ok(false) => {}
                Ok(true) => {
                    // The call moved nothing and is made again when the embedder has the bytes: the thread is as it was before the call.
                    p.rewind::<ARM>(entry);
                    (p.th.wait, p.th.host) = (core::mem::replace(&mut before.waited, Wait::None), hosted);
                    return Some(CallEnd::Retry);
                }
                Err(why) => {
                    self.stop(ARMU_STOP_HOST, &why);
                    return Some(CallEnd::Done);
                }
            }
            // The call was not made again: an fd held for it is not wanted any more.
            p.close_held();
        }
        if p.h.state().lost_write.take() {
            self.stop(ARMU_STOP_HOST, shared_file::LOST_WRITE);
            return Some(CallEnd::Done);
        }
        // A system call can be the first access to a page.
        if p.mem.take_short() {
            self.out_of_memory(self.cur);
            return Some(CallEnd::Done);
        }
        None
    }

    #[cold]
    fn missing_page(&mut self, name: &str, r: i64) {
        self.stop(
            ARMU_STOP_HOST,
            &format!(
                "{}: pages of its buffer were not at hand and the call answered {} in place of the bytes it moved (linux.h, \"Fetch\")",
                name, r
            ),
        );
    }

    #[inline]
    fn after_exec(&mut self) {
        self.terminal_hangups();
        if let Some(by) = self.procs.get_mut(self.cur).and_then(|p| p.execed_by.take()) {
            self.parent_execed(self.cur, by);
        }
        // The child of a vfork has execed: its parent goes on.
        if let Some(p) = self.procs.get_mut(self.cur).filter(|p| p.vfork_over) {
            p.vfork_over = false;
            let (pid, lent) = (p.pid, p.lent.take());
            self.vfork_done(pid, lent);
        }
    }

    #[inline]
    fn finish_call<const ARM: bool>(&mut self, entry: Entry, result: Completion) -> CallEnd {
        let Completion { answer, after, progress } = result;
        if self.result != 0 {
            return CallEnd::Done;
        }
        #[cfg(feature = "aarch32")]
        if ARM && matches!(after, After::Resume) {
            if let Some(p) = self.procs.get_mut(self.cur) {
                p.th.call = None;
            }
        }
        match after {
            After::Return | After::Kernel(_) | After::Resume | After::Yield => {
                if let Some(p) = self.procs.get_mut(self.cur).filter(|_| !matches!(after, After::Resume)) {
                    p.return_value::<ARM>(answer);
                }
                if matches!(after, After::Yield) || self.call_limit() {
                    CallEnd::Pass
                } else {
                    CallEnd::Keep
                }
            }
            After::Block => self.blocked::<ARM>(entry, progress),
            After::Exit(wstatus) => {
                self.exit(self.cur, proc::Exit::Status(wstatus));
                CallEnd::Done
            }
            After::ExitThread(wstatus) => {
                self.exit_thread(wstatus);
                CallEnd::Done
            }
        }
    }

    fn blocked<const ARM: bool>(&mut self, entry: Entry, progress: Progress) -> CallEnd {
        // pc goes back to the svc, whose arguments are still in the registers: a call that runs again starts there, and a parked one
        // returns from there.
        if let Some(p) = self.procs.get_mut(self.cur) {
            p.rewind::<ARM>(entry);
            if p.th.wait == Wait::None {
                p.th.wait = Wait::Retry;
            }
        }
        // A signal ends the wait: the process ends, or the call fails with EINTR or runs again after the handler. The thread that waits for
        // the child of a vfork is killable only.
        if let Some(delivery) = self.vfork_wait_turn() {
            return CallEnd::Signal(delivery);
        }
        CallEnd::Waiting { count: self.wait_turn(progress, self.rotation_size()), pass: self.result == 0 }
    }
}
#[cfg(all(test, not(target_family = "wasm")))]
impl ArmuLinux {
    pub(crate) fn test_run(state: Shared, first: Box<Proc>) -> Self {
        initial_run(first, state, &ArmuLinuxConfig::default())
    }

    pub(crate) fn test_svc(&mut self) -> CallEnd {
        let Some(core) = self.procs.get(self.cur).map(|p| p.core) else { return CallEnd::Done };
        core.set_pc(core.pc().wrapping_add(4));
        self.call::<false>(Entry::Svc)
    }
}
