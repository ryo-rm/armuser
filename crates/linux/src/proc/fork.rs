#![forbid(unsafe_code)]
use super::*;
use armuser_linux_logic::processes::{Creation, Fork, Handlers, Notification, Refusal, Spawn};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Memory {
    Copy,
    Lend,
}

impl ArmuLinux {
    pub(super) fn spawn(&mut self, name: &str, args: Args) -> Answer {
        let request = if name == "clone3" {
            let [at, size, ..] = args;
            let p = self.procs.get(self.cur).ok_or(Errno::EFAULT)?;
            let bytes = p.mem.read_vec(at, Spawn::size(size)?).ok_or(Errno::EFAULT)?;
            Spawn::clone3(bytes.as_slice())
        } else {
            Spawn::legacy(args)
        };
        match request {
            Ok(Spawn::Thread(thread)) => self.new_thread(thread),
            Ok(Spawn::Process(fork)) => self.fork(fork),
            Err(refusal) => self.refuse_clone(refusal),
        }
    }

    #[cold]
    fn refuse_clone(&self, refusal: Refusal) -> Answer {
        let p = self.procs.get(self.cur).ok_or(Errno::EAGAIN)?;
        let (limit, flags) = match refusal {
            Refusal::Thread(flags) => ("a thread shares the memory, the files and the signal handlers", flags),
            Refusal::Process(flags) => ("only fork, vfork and threads", flags),
            Refusal::SetTid => return Err(p.limit_halt("clone3", "with set_tid", "")),
            Refusal::Error(err) => return Err(err.into()),
            Refusal::Unknown(bits) => {
                Proc::check_arg("clone", "flags", bits)?;
                return Err(Halt::internal("clone flags disagree with the call table"));
            }
        };
        Err(p.limit_halt("clone", limit, &format!("flags 0x{flags:x}")))
    }

    fn fork(&mut self, request: Fork) -> Answer {
        let pid = self.task_id().ok_or(Errno::EAGAIN)?;
        let parent = self.procs.get_mut(self.cur).ok_or(Errno::EAGAIN)?;
        if parent.shares_memory() {
            return Err(parent.limit_halt("clone", "of a process with a shared mapping", ""));
        }
        if let Some(at) = request.pidfd {
            parent.probe_pidfd(at)?;
        }
        // A parent with other threads cannot lend its memory. It still waits for exec or exit.
        let vfork = request.creation == Creation::Vfork;
        let memory = if vfork && parent.threads() == 1 { Memory::Lend } else { Memory::Copy };
        let mut child = parent.copy_process(memory)?;
        child.pid = pid;
        child.th.tid = pid;
        child.ppid = parent.pid;
        child.maker = parent.th.tid;
        child.clone_child = request.notification == Notification::None;
        hooks::fork(parent, &mut child).map_err(Halt::from_error)?;
        parent.attach_child(&mut child, memory, request);
        self.procs.push(child);
        self.task_created(pid);
        #[cfg(armuser_sched_trace)]
        self.trace(crate::trace::NEW, &[uint(pid.cast_unsigned()), 1]);
        if vfork {
            return Err(Halt::Park { wait: Wait::Vfork { child: pid }, until: None });
        }
        Ok(pid.cast_unsigned())
    }
}

impl Proc {
    fn probe_pidfd(&mut self, at: u64) -> Result<(), Errno> {
        if !self.has_free_fd() {
            return Err(Errno::EMFILE);
        }
        let old = self.mem.read_vec(at, 4).ok_or(Errno::EFAULT)?;
        self.put(at, old.as_slice()).ok_or(Errno::EFAULT)
    }

    fn attach_child(&mut self, child: &mut Proc, memory: Memory, request: Fork) {
        if memory == Memory::Copy {
            let attached = self.mem.objects_in(0, u64::MAX);
            if !attached.is_empty() {
                let now = self.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0) / 1_000_000_000;
                self.h.state().ipc.borrow_mut().stamp_segments(&attached, self.pid, now, true);
            }
        }
        self.h.state().shared_maps.borrow_mut().fork(self.pid, child.pid);
        if request.handlers == Handlers::Reset {
            child.reset_handlers();
        }
        // Copy before installing the descriptor, but publish its number before lending memory.
        if let Some(at) = request.pidfd {
            let fd = handles_state::open_pidfd(self, child.pid);
            let _ = self.put(at, &uint(fd.cast_unsigned()).to_le_bytes());
        }
        if memory == Memory::Lend {
            self.swap_space(child);
            self.core.copy_registers(&child.core);
            child.vforked = Vforked::Borrows;
        } else if request.creation == Creation::Vfork {
            child.vforked = Vforked::Copied;
        }
        if let Some(at) = request.child.set_tid {
            let _ = child.put(at, &uint(child.pid.cast_unsigned()).to_le_bytes());
        }
        child.th.clear_tid = request.child.clear_tid.unwrap_or(0);
        #[cfg(feature = "aarch32")]
        child.finish_fork_registers(request.child.stack);
        #[cfg(not(feature = "aarch32"))]
        {
            if request.child.stack != 0 {
                child.core.set_sp(request.child.stack);
            }
            child.core.set_x(0, 0);
        }
    }

    pub(super) fn reset_handlers(&mut self) {
        for action in self.sigactions.iter_mut() {
            if !action.starts_with(&1u64.to_le_bytes()) {
                *action = [0; 32];
            }
        }
    }
}

impl Proc {
    #[cfg(test)]
    #[expect(clippy::fn_params_excessive_bools, reason = "snapshot callers in the mapping and handle tests pass a copy flag")]
    pub(crate) fn snapshot(&self, memory: bool) -> Result<Box<Proc>, i64> {
        self.copy_process(if memory { Memory::Copy } else { Memory::Lend }).map_err(Errno::negated)
    }

    fn copy_process(&self, memory: Memory) -> Result<Box<Proc>, Errno> {
        let tables = byte_count(size_of_val(self.fds.as_slice()));
        #[cfg(feature = "aarch32")]
        let tables = tables.saturating_add(self.mem.rights_bytes());
        let tables = ForkCharge::take(self, tables)?;
        let maps = ForkCharge::take(self, self.mapping_charge(memory))?;
        let mut p = Proc::bare(self.h, self.size, self.uid, self.gid, self.code_chunk_insns).map_err(|_| Errno::ENOMEM)?;
        p.fork_tables = Some(tables);
        p.fork_maps = Some(maps);
        #[cfg(feature = "aarch32")]
        self.inherit_abi(&mut p).map_err(|_| Errno::ENOMEM)?;
        if memory == Memory::Copy {
            if self.mem.paged() {
                p.use_page_map().map_err(|_| Errno::ENOMEM)?;
            }
            p.mem.fork_from(&self.mem).ok_or(Errno::ENOMEM)?;
        }
        p.core.copy_registers(&self.core);
        p.umask = self.umask;
        p.no_new_privs = self.no_new_privs;
        p.thp_disable = self.thp_disable;
        (p.auxv, p.psargs) = (self.auxv.clone(), self.psargs.clone());
        (p.args, p.env, p.exe) = (self.args.clone(), self.env.clone(), self.exe.clone());
        p.started_ns = self.uptime_ns();
        p.th.comm = self.th.comm;
        (p.pgid, p.sid) = (self.pgid, self.sid);
        p.terminal = self.terminal.clone();
        if memory == Memory::Copy {
            self.copy_mappings(&mut p)?;
        }
        p.fds = self.fds.clone();
        p.cwd = self.cwd.clone();
        p.program = self.program.clone();
        p.sigactions = self.sigactions;
        p.th.sigmask = self.th.sigmask;
        p.th.alt = self.th.alt;
        p.th.autodisarm = self.th.autodisarm;
        Ok(p)
    }

    fn mapping_charge(&self, memory: Memory) -> u64 {
        let bytes = self.h.state().shared_maps.borrow().fork_bytes(self.pid);
        if memory == Memory::Lend {
            return bytes;
        }
        // Each omitted range can split a mapping and its advice in two.
        let cuts = self.dontfork.len();
        let mut total = bytes
            .saturating_add(byte_count(size_of_val(self.maps.as_slice())))
            .saturating_add(byte_count(cuts.saturating_mul(size_of::<(u64, u64)>())))
            .saturating_add(self.mem.fork_bytes())
            .saturating_add(self.vm.fork_bytes(cuts))
            .saturating_add(tree_bytes::<(u64, u64)>(self.shared_ro.len()));
        for ranges in [&self.filed, &self.wipefork] {
            if !ranges.is_empty() {
                total = total.saturating_add(tree_bytes::<(u64, u64)>(ranges.len().saturating_add(cuts)));
            }
        }
        total
    }

    fn copy_mappings(&self, p: &mut Proc) -> Result<(), Errno> {
        p.image = self.image;
        p.layout = self.layout;
        (p.brk_lo, p.brk, p.stack_lo) = (self.brk_lo, self.brk, self.stack_lo);
        p.maps = self.maps.clone();
        p.vm = self.vm.clone();
        p.filed = self.filed.clone();
        p.shared_ro = self.shared_ro.clone();
        for (lo, hi) in self.dontfork.iter() {
            p.omit_range(lo, hi)?;
        }
        for (lo, hi) in self.wipefork.iter() {
            if lo >= p.mem.lazy_lo() {
                if !p.mem.lazy_drop(lo, hi) {
                    return Err(Errno::ENOMEM);
                }
            } else {
                p.mem.wipe_taken(lo, hi.abs_diff(lo)).ok_or(Errno::ENOMEM)?;
            }
        }
        // MADV_WIPEONFORK survives for descendants wherever the mapping itself survives.
        p.wipefork = self.wipefork.clone();
        for (lo, hi) in self.dontfork.iter() {
            p.wipefork.cut(lo, hi);
        }
        Ok(())
    }

    fn omit_range(&mut self, lo: u64, hi: u64) -> Result<(), Errno> {
        if !self.mem.lazy_vacant(lo, hi) && !self.mem.lazy_unmap(lo, hi) {
            return Err(Errno::ENOMEM);
        }
        if lo < self.mem.lazy_lo() {
            // Wipe only taken pages. A reservation can hold a lazy area of the child.
            self.mem.wipe_taken(lo, hi.abs_diff(lo)).ok_or(Errno::ENOMEM)?;
            for &(first, second) in self.maps.iter().filter(|m| m.0 < hi && lo < m.1) {
                self.mem.give(first.max(lo), second.min(hi).abs_diff(first.max(lo)));
            }
            self.maps = crate::mm::cut(&self.maps, lo, hi);
        }
        self.filed.cut(lo, hi);
        self.vm.cut(lo, hi);
        self.mem.unguard(lo, hi);
        Ok(())
    }
}

impl Proc {
    // Whether the process has a program: a space of its own, or the one it lends to the child of a vfork it waits for.
    pub(crate) fn has_program(&self) -> bool {
        self.image.hi != 0 || matches!(self.th.wait, Wait::Vfork { .. })
    }

    // Exchanges the address spaces of two processes of one thread each: the machine with its memory and cpu, and everything that describes the memory.
    // The registers stay with the thread; the caller copies them to the cpu it now has.
    pub(crate) fn swap_space(&mut self, other: &mut Proc) {
        debug_assert!(self.threads() == 1 && other.threads() == 1);
        core::mem::swap(&mut self.machine, &mut other.machine);
        core::mem::swap(&mut self.mem, &mut other.mem);
        core::mem::swap(&mut self.core, &mut other.core);
        core::mem::swap(&mut self.th.core, &mut other.th.core);
        core::mem::swap(&mut self.size, &mut other.size);
        core::mem::swap(&mut self.image, &mut other.image);
        core::mem::swap(&mut self.layout, &mut other.layout);
        core::mem::swap(&mut self.brk_lo, &mut other.brk_lo);
        core::mem::swap(&mut self.brk, &mut other.brk);
        core::mem::swap(&mut self.stack_lo, &mut other.stack_lo);
        core::mem::swap(&mut self.fork_maps, &mut other.fork_maps);
        core::mem::swap(&mut self.maps, &mut other.maps);
        core::mem::swap(&mut self.vm, &mut other.vm);
        core::mem::swap(&mut self.dontfork, &mut other.dontfork);
        core::mem::swap(&mut self.wipefork, &mut other.wipefork);
        core::mem::swap(&mut self.filed, &mut other.filed);
        core::mem::swap(&mut self.shared, &mut other.shared);
        core::mem::swap(&mut self.shared_ro, &mut other.shared_ro);
    }
}
impl ArmuLinux {
    // The child of a vfork has execed or exited: its parent goes on, and with space (what the child held of the parent's address space) gets that back.
    pub(crate) fn vfork_done(&mut self, child: i64, space: Option<Box<Proc>>) {
        let Some(i) = self.procs.iter().position(|p| p.each_thread().any(|t| t.wait == Wait::Vfork { child })) else { return };
        if let Some(mut s) = space {
            let Some(parent) = self.procs.get_mut(i) else { return };
            parent.swap_space(&mut s);
            parent.core.copy_registers(&s.core);
            // The parent has its machine back before the run stops: the head pointers of the run name it. What it got back is checked, not what it gave.
            let shared = parent.shares_memory();
            if shared {
                return self.stop(ARMU_STOP_UNIMPLEMENTED, &table::limit("clone", "of a process with a shared mapping", ""));
            }
        }
        if let Some(t) = self.procs.get_mut(i).and_then(|p| p.each_thread_mut().find(|t| t.wait == Wait::Vfork { child })) {
            t.done = Some(child);
        }
        self.waiting = 0;
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;

    #[test]
    fn parent_store_fault_prevents_creation_but_child_store_fault_does_not() -> Result<(), i32> {
        let mut k = test_kernel()?;
        let next = k.next_pid;
        assert_eq!(k.kernel("clone", [0x110f00, 0, 1, 0, 0, 0]).0, Errno::EFAULT.negated());
        assert_eq!((k.threads(), k.next_pid), (1, next));
        assert_eq!(k.kernel("clone", [0x1110f00, 0, GUEST_LO, 0, 1, 0]).0, next);
        assert_eq!(k.procs[0].mem.read_u32(GUEST_LO), Some(uint(next.cast_unsigned())));
        assert_eq!(k.threads(), 2);
        Ok(())
    }

    #[test]
    fn fork_copies_before_pidfd_install_and_child_tid_store() -> Result<(), i32> {
        let mut k = test_kernel()?;
        let pid = k.kernel("clone", [0x1001011, 0, GUEST_LO, 0, GUEST_LO, 0]).0;
        assert_eq!(pid, 101);
        assert_eq!(k.procs[0].mem.read_u32(GUEST_LO), Some(3));
        assert_eq!(k.procs[1].mem.read_u32(GUEST_LO), Some(101));
        assert!(k.procs[1].file(3).is_none());
        Ok(())
    }

    #[test]
    fn vfork_keeps_the_parent_parked_until_the_space_is_returned() -> Result<(), i32> {
        let mut k = test_kernel()?;
        assert!(matches!(k.kernel("clone", [0x4111, 0, 0, 0, 0, 0]), (0, After::Block)));
        assert!(matches!(k.procs[0].th.wait, Wait::Vfork { child: 101 }));
        assert!(k.procs[1].put(GUEST_LO, &42u32.to_le_bytes()).is_some());
        k.exit(1, Exit::Status(0));
        assert_eq!(k.procs[0].th.done, Some(101));
        assert_eq!(k.procs[0].mem.read_u32(GUEST_LO), Some(42));
        Ok(())
    }
}
