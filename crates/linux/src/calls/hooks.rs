#![forbid(unsafe_code)]

// The seam between the shared code of the layer and the groups of calls that keep state of their own (the <group>_state.rs files beside this one).
// The shared code holds one value of each type a group declares and calls the hooks below; a group fills its types and overrides the hooks it needs,
// and changes little outside its own files: the shared code names a group's state types and calls its read-only queries and per-kind helpers directly, and what a group does at fork, exec, exit and thread exit, in a call of a `kernel!` row, or for its kind of descriptor (`Kind`) goes through the hooks. What is not a hook is already there for a group to use:
//   - to wait: Proc::wait_for(Wait::Retry, None) runs the call again at every turn of the thread (a handler with SA_RESTART restarts it), and
//     Proc::park(deadline) does the same up to a time on the monotonic clock (Proc::deadline), which the host is asked to sleep until
//     (timeout_ns of the outcome), and fails with EINTR after any handler; a descriptor that becomes ready is seen at the next turn of the threads that
//     poll it (Kind::poll); a time no thread waits for is timers_state::next;
//   - a call that concerns other processes has the row kernel!("name") and is answered by Hooks::kernel;
//   - a signal with a siginfo of its own is posted by Proc::post_tail and Thread::post_tail (proc.rs);
//   - the snapshot is the memory the layer allocates from (linux.h): whatever a group keeps is in it, as long as it keeps no handle of the host.
use super::{handles_state, identity_state, processes, queues_state, sigevents_state, timers_state};
// The sockets keep nothing per process and need no hook: a descriptor is shared by fork as every open file is, and its close tells its kind.
use crate::answer::Answer;
use crate::events::{POLLIN, POLLOUT};
use crate::host::*;
use crate::syscall::ANON_INODE_FS_MAGIC;
use crate::{After, ArmuLinux, File, Proc, Special};
use armuser_linux_logic::args::Args;
use armuser_linux_logic::descriptors::handles::Transfer;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::Buffer;
use armuser_linux_logic::mm::map::Map;

// The life of a process, told to every group. A hook finds the group's slot of the process at p.<group>, and the slot of the run, where the group has
// one, at p.h.state().<group>.
pub(crate) trait Hooks {
    // fork made child from parent, with the group's slot empty and the descriptors shared: copy what a child inherits. Err returns a negative errno before the child is visible.
    fn fork(_parent: &Proc, _child: &mut Proc) -> Result<(), i64> {
        Ok(())
    }
    // execve passed the point of no return: the descriptors with close-on-exec are closed, the mappings are gone and the caller is the only thread.
    fn exec(_p: &mut Proc) {}
    // The process ends with this wait status and is dropped next. The exit of the initial process ends the run and calls no hook.
    fn exit(_p: &mut Proc, _wstatus: i32) {}
    // The current thread of p ends and the process lives on.
    fn thread_exit(_p: &mut Proc) {}
    // A call whose row is kernel!(name), with every process in reach (the caller is k.procs[k.cur]). None: the call is not this group's.
    fn kernel(_k: &mut ArmuLinux, _name: &str, _a: Args) -> Option<(i64, After)> {
        None
    }
}

// A kind of descriptor that a group adds: a variant of Special (lib.rs) whose value is the state of the open file, shared by dup and by fork, which
// therefore have no hook. f is the open file (its status flags hold O_NONBLOCK) and p the calling process. The default of an operation is the answer of
// an anonymous inode that does not have it. The other calls on a descriptor answer for every kind alike, as they do for an eventfd.
pub(crate) trait Kind {
    // read of n bytes to addr, as the guest gave them: the whole call, count of 0 and bad address included.
    fn read(&self, _p: &mut Proc, _f: &File, _buf: Buffer) -> Answer {
        Err(Errno::EINVAL.into())
    }
    // write of n bytes from addr, as the guest gave them.
    fn write(&self, _p: &mut Proc, _f: &File, _buf: Buffer) -> Answer {
        Err(Errno::EINVAL.into())
    }
    // The poll events, of those asked, that the file is ready for (ppoll, pselect6, epoll). pending is the signals pending for the calling thread.
    fn poll(&self, _f: &File, events: u16, _pending: u64) -> u16 {
        events & (POLLIN | POLLOUT)
    }
    // The wake-ups of the file so far, of its readers and of its writers (events::wakes): what an edge-triggered watch of epoll compares. The default
    // is for a kind the layer sees no wake-up of: the calls the guest made on the file. posted is the count of the signals the asking process was sent.
    fn wakes(&self, f: &File, _posted: u64) -> (u64, u64) {
        (f.touched.get(), f.touched.get())
    }
    // fstat and statx. None is an anonymous inode: no type bits, the mode 0600.
    fn stat(&self, _p: &Proc, _f: &File) -> Option<ArmuHostStat> {
        None
    }
    // The f_type of fstatfs; the rest is a file system of no files and no blocks.
    fn fs_magic(&self) -> u64 {
        ANON_INODE_FS_MAGIC
    }
    // lseek, with a whence the row of lseek takes.
    #[expect(clippy::too_many_arguments, reason = "the shared descriptor interface is also implemented by other call groups")]
    fn seek(&self, _p: &mut Proc, _f: &File, _offset: i64, _whence: u64) -> Answer {
        Err(Errno::ESPIPE.into())
    }
    // pread64 (is_write false) and pwrite64 at an offset that is not negative. The vectored calls at an offset answer ESPIPE for every kind.
    #[expect(
        clippy::too_many_arguments,
        clippy::fn_params_excessive_bools,
        reason = "the shared descriptor interface is also implemented by other call groups"
    )]
    fn at(&self, _p: &mut Proc, _f: &File, _is_write: bool, _q: Transfer) -> Answer {
        Err(Errno::ESPIPE.into())
    }
    // ftruncate to a length that is not negative.
    fn truncate(&self, _p: &mut Proc, _f: &File, _length: i64) -> Answer {
        Err(Errno::EINVAL.into())
    }
    fn mmap(&self, _p: &mut Proc, _f: &File, _q: Map) -> Answer {
        Err(Errno::ENODEV.into())
    }
    // The last descriptor of the file is closed in every process: the file is dropped next. No process is at hand; f.host.state() is.
    fn close(&self, _f: &File) {}
}

impl Special {
    // The group's side of a descriptor. None for the kinds the shared code answers itself.
    pub(crate) fn kind(&self) -> Option<&dyn Kind> {
        match self {
            Special::Event(_) | Special::Epoll(_) => None,
            Special::Timer(k) => Some(k),
            Special::Signal(k) => Some(k),
            Special::Pid(k) => Some(k),
            Special::Mem(k) => Some(k),
            Special::Proc(k) => Some(k),
            Special::Queue(k) => Some(k),
            Special::Socket(k) => Some(k),
            Special::Terminal(k) => Some(k),
        }
    }
}

// Every group is told, in this order.
pub(crate) fn fork(parent: &Proc, child: &mut Proc) -> Result<(), i64> {
    timers_state::Group::fork(parent, child)?;
    sigevents_state::Group::fork(parent, child)?;
    identity_state::Group::fork(parent, child)?;
    handles_state::Group::fork(parent, child)?;
    queues_state::Group::fork(parent, child)
}
pub(crate) fn exec(p: &mut Proc) {
    timers_state::Group::exec(p);
    sigevents_state::Group::exec(p);
    identity_state::Group::exec(p);
    handles_state::Group::exec(p);
    queues_state::Group::exec(p);
}
pub(crate) fn exit(p: &mut Proc, wstatus: i32) {
    timers_state::Group::exit(p, wstatus);
    sigevents_state::Group::exit(p, wstatus);
    identity_state::Group::exit(p, wstatus);
    handles_state::Group::exit(p, wstatus);
    queues_state::Group::exit(p, wstatus);
}
pub(crate) fn thread_exit(p: &mut Proc) {
    timers_state::Group::thread_exit(p);
    sigevents_state::Group::thread_exit(p);
    identity_state::Group::thread_exit(p);
    handles_state::Group::thread_exit(p);
    queues_state::Group::thread_exit(p);
}
// Whether the descriptor fd of p is open with O_NONBLOCK.
pub(crate) fn pidfd_nonblock(p: &Proc, fd: i64) -> bool {
    p.file(fd.cast_unsigned()).is_some_and(|f| u64::from(f.status.get()) & crate::syscall::O_NONBLOCK != 0)
}

pub(crate) use handles_state::pid_of;
pub(crate) use processes::scheduling;

// The first group that knows the call answers it.
pub(crate) fn kernel(k: &mut ArmuLinux, name: &str, a: Args) -> Option<(i64, After)> {
    None.or_else(|| timers_state::Group::kernel(k, name, a))
        .or_else(|| sigevents_state::Group::kernel(k, name, a))
        .or_else(|| identity_state::Group::kernel(k, name, a))
        .or_else(|| handles_state::Group::kernel(k, name, a))
        .or_else(|| queues_state::Group::kernel(k, name, a))
}

// The budget of host memory. What the layer keeps for the guest outside guest memory (the bytes of a queue, of a file in memory) is at most the size
// of guest memory, the System V objects included (calls/ipc.rs), so that a guest cannot make the layer allocate without bound.
impl Proc {
    // Takes bytes of the budget. False when they do not fit: the caller keeps nothing and answers ENOMEM, or the errno of the kernel limit it stands for.
    // Not to be called while the System V table is borrowed.
    pub(crate) fn charge(&self, bytes: u64) -> bool {
        self.h.state().charge(self.size, bytes)
    }
    // What is left of the budget for the System V objects.
    pub(crate) fn ipc_cap(&self) -> u64 {
        self.size.saturating_sub(self.h.state().charged.get())
    }
}
impl HostState {
    // Takes bytes of the budget, which is size (the guest memory of a process) less what the System V objects hold. The calls of the guest take through
    // Proc::charge; the calls of the host, which has no process at hand, take here.
    pub(crate) fn charge(&self, size: u64, bytes: u64) -> bool {
        let Ok(ipc) = self.ipc.try_borrow() else { return false };
        let Some(sum) = self.charged.get().checked_add(bytes).filter(|s| s.saturating_add(ipc.held()) <= size) else { return false };
        self.charged.set(sum);
        true
    }
    // Gives back bytes that Proc::charge took. A method of the state of the run, so that the close of a descriptor can call it (f.host.state()).
    pub(crate) fn release(&self, bytes: u64) {
        self.charged.set(self.charged.get().saturating_sub(bytes));
    }
}

#[cfg(test)]
mod tests {
    use crate::host::HostState;

    #[test]
    fn rejected_reservations_do_not_change_the_balance() {
        let state = HostState::default();
        assert!(state.charge(20, 17));
        assert!(!state.charge(20, 4));
        assert!(!state.charge(u64::MAX, u64::MAX));
        let held = state.ipc.borrow_mut();
        assert!(!state.charge(20, 1));
        drop(held);
        assert_eq!(state.charged.get(), 17);
        state.release(17);
        assert_eq!(state.charged.get(), 0);
    }
}
