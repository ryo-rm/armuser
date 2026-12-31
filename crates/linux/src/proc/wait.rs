#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::processes::wait::{Family, Invalid, Options, Output, Target, WaitFor};

impl ArmuLinux {
    pub(super) fn wait_child(&mut self, name: &str, args: Args) -> Answer {
        let caller = self.procs.get(self.cur).ok_or(Errno::ESRCH)?;
        let parsed = if name == "wait4" { WaitFor::wait4(args, caller.pgid) } else { WaitFor::waitid(args, caller.pgid) };
        let mut request = match parsed {
            Ok(request) => request,
            Err(Invalid::Error(errno)) => return Err(errno.into()),
            Err(Invalid::NotThread(bits)) => {
                Proc::check_arg(name, "options", u64::from(bits))?;
                return Err(Halt::internal("wait options disagree with the call table"));
            }
        };
        let mut again = false;
        if let Target::Descriptor(fd) = request.target {
            if hooks::pidfd_nonblock(caller, fd) {
                again = !request.options.contains(Options::NOHANG);
                request.options = request.options.union(Options::NOHANG);
            }
            request.target = Target::Process(hooks::pid_of(caller, fd)?);
        }
        let pid = self.wait(caller.pid, request)?;
        let Output::Info(at) = request.output else { return Ok(pid) };
        if pid == 0 {
            // A nonblocking pidfd still clears the siginfo before reporting EAGAIN.
            if at != 0 {
                self.procs.get_mut(self.cur).and_then(|p| p.put(at, &[0; 128])).ok_or(Errno::EFAULT)?;
            }
            if again {
                return Err(Errno::EAGAIN.into());
            }
        }
        Ok(0)
    }

    fn wait(&mut self, me: i64, request: WaitFor) -> Answer {
        let options = request.options;
        if options.contains(Options::EXITED) {
            if let Some(at) = self.zombies.iter().position(|z| request.matches(me, z.family())) {
                return self.wait_zombie(at, request);
            }
        }
        let mut found = false;
        for (index, child) in self.procs.iter().enumerate() {
            if !request.matches(me, child.family()) {
                continue;
            }
            found = true;
            let word = if let Some(sig) = child.reports.stop.filter(|_| options.contains(Options::STOPPED)) {
                i32::from(sig.0) << 8 | 0x7f
            } else if options.contains(Options::CONTINUED) && child.reports.continued {
                0xffff
            } else {
                continue;
            };
            let event = ChildReport::live(child, word);
            let copied = self.copy_report(request, &event);
            // A bad destination consumes a live event. A peek or a pending retry must leave it in place.
            if !options.contains(Options::NOWAIT) && !self.state.source.fetch.wanting() {
                if let Some(child) = self.procs.get_mut(index) {
                    if word == 0xffff {
                        child.reports.continued = false;
                    } else {
                        child.reports.stop = None;
                    }
                }
            }
            return copied;
        }
        if !found {
            return Err(Errno::ECHILD.into());
        }
        if options.contains(Options::NOHANG) {
            return Ok(0);
        }
        Err(Halt::RETRY)
    }

    fn wait_zombie(&mut self, at: usize, request: WaitFor) -> Answer {
        let event = ChildReport::exited(self.zombies.get(at).ok_or(Errno::ECHILD)?);
        // A zombie survives either failed store, even after status reached guest memory.
        let pid = self.copy_report(request, &event)?;
        if !request.options.contains(Options::NOWAIT) {
            let z = self.zombies.remove(at);
            if let Some(p) = self.procs.get_mut(self.cur) {
                p.children_cpu_ns = p.children_cpu_ns.saturating_add(z.cpu_ns);
                p.children_peak = p.children_peak.max(z.peak);
            }
        }
        Ok(pid)
    }

    fn copy_report(&mut self, request: WaitFor, event: &ChildReport) -> Answer {
        let p = self.procs.get_mut(self.cur).ok_or(Errno::EFAULT)?;
        match request.output {
            Output::Status(0) | Output::Info(0) => {}
            Output::Status(at) => p.put(at, &event.wstatus.to_le_bytes()).ok_or(Errno::EFAULT)?,
            Output::Info(at) => {
                let (code, tail) = event.info();
                let mut info = [0; 128];
                put(&mut info, 0, &uint(SIGCHLD).to_le_bytes());
                put(&mut info, 8, &code.to_le_bytes());
                put(&mut info, 16, &tail);
                let info = crate::abi!(p, crate::a32::layout::wait_info(info), info);
                p.put(at, &info).ok_or(Errno::EFAULT)?;
            }
        }
        if request.usage != 0 && !p.put_rusage(request.usage, event.cpu_ns, event.peak) {
            return Err(Errno::EFAULT.into());
        }
        Ok(event.pid.cast_unsigned())
    }
}

impl Proc {
    fn family(&self) -> Family {
        Family { pid: self.pid, parent: self.ppid, group: self.pgid, clone_child: self.clone_child }
    }
}

impl Zombie {
    fn family(&self) -> Family {
        Family { pid: self.pid, parent: self.ppid, group: self.pgid, clone_child: self.clone_child }
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;

    #[test]
    fn failed_usage_store_keeps_status_and_zombie() -> Result<(), i32> {
        let mut k = test_kernel()?;
        assert_eq!(k.kernel("clone", [17, 0, 0, 0, 0, 0]).0, 101);
        k.exit(1, Exit::Status(42 << 8));
        assert_eq!(k.kernel("wait4", [101, GUEST_LO, 0, 1, 0, 0]).0, Errno::EFAULT.negated());
        assert_eq!(k.procs[0].mem.read_u32(GUEST_LO), Some(42 << 8));
        assert_eq!(k.zombies.len(), 1);
        assert_eq!(k.kernel("waitid", [1, 101, GUEST_LO, 0x1000004, 0, 0]).0, 0);
        assert_eq!(k.procs[0].mem.read_u32(GUEST_LO + 16), Some(101));
        assert_eq!(k.kernel("wait4", [101, 0, 0, 0, 0, 0]).0, 101);
        assert!(k.zombies.is_empty());
        Ok(())
    }

    #[test]
    fn failed_live_report_is_consumed_unless_peeked() -> Result<(), i32> {
        let mut k = test_kernel()?;
        assert_eq!(k.kernel("clone", [17, 0, 0, 0, 0, 0]).0, 101);
        k.procs[1].reports.continued = true;
        assert_eq!(k.kernel("waitid", [1, 101, 1, 0x1000008, 0, 0]).0, Errno::EFAULT.negated());
        assert!(k.procs[1].reports.continued);
        assert_eq!(k.kernel("waitid", [1, 101, 1, 8, 0, 0]).0, Errno::EFAULT.negated());
        assert!(!k.procs[1].reports.continued);
        Ok(())
    }

    #[test]
    fn blocked_wait_leaves_no_after_mark() -> Result<(), i32> {
        let mut k = test_kernel()?;
        assert_eq!(k.kernel("clone", [17, 0, 0, 0, 0, 0]).0, 101);
        assert!(matches!(k.kernel("wait4", [101, 0, 0, 0, 0, 0]), (0, After::Block)));
        assert!(matches!(k.procs[0].after, After::Return));
        assert!(matches!(k.procs[0].th.wait, Wait::Retry));
        Ok(())
    }
}
