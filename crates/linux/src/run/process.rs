#![forbid(unsafe_code)]

use super::*;

// How a system call left its process, when it did more than return a value.
#[derive(Default)]
pub(crate) enum After {
    #[default]
    Return,
    Block,                // nothing to return yet: the thread waits (Proc::wait_for says for what)
    Resume,               // the call set the registers itself (rt_sigreturn): x0 keeps its value
    Yield,                // the call returns and the next thread gets the turn (sched_yield)
    Exit(i32),            // the process ends with this wait status
    ExitThread(i32),      // the calling thread ends; the last thread ends the process with this wait status
    Kernel(&'static str), // the call concerns other processes: ArmuLinux handles it
}

// Where the child of a vfork stands: its parent waits for it (ArmuLinux::vfork_done).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Vforked {
    No,
    Copied,  // the child has a copy of the memory of its parent, which has other threads
    Borrows, // the child runs on the address space of its parent
}

pub(crate) struct Proc {
    #[cfg(feature = "aarch32")]
    pub(crate) abi_diagnostic: Cell<Option<a32::Diagnostic>>,
    pub space: u64,
    pub prof_seen: Cell<(u64, u64)>,
    pub pid: i64,
    pub ppid: i64,
    pub maker: i64,        // the thread of the parent whose exit sends the signal of PR_SET_PDEATHSIG
    pub clone_child: bool, // made with no exit signal: its end tells the parent nothing, and only a wait with __WCLONE or __WALL takes it
    pub h: Host,
    pub core: Core,                     // the cpu of th: the system calls act on the current thread
    pub departed_leader_comm: [u8; 16], // retained when the leader exits before its last sibling
    pub th: Box<Thread>,                // the thread whose turn it is
    pub rest: VecDeque<Box<Thread>>,    // the others: first the ones still to run in this round, in order, then the ones that ran
    pub turn: usize,                    // how many threads of the process have had their turn in this round
    pub futex_seq: u64,                 // counts futex waits, to wake them in the order they began
    pub(crate) machine: Machine,        // declared before mem: the engine goes before the memory it points at
    pub mem: GuestMem,
    pub size: u64,
    pub code_chunk_insns: u32, // armu_linux_config.code_chunk_insns, with the default filled in: what the engine of a child is made with
    pub uid: u32,
    pub gid: u32,
    pub umask: u32,
    pub no_new_privs: bool,
    pub program: Option<Rc<()>>,             // held while the process runs the file it execed (lock.rs, Busy)
    pub itimer: Option<(i64, i64)>, // the real-time interval timer: when it fires (the monotonic clock) and its interval, both in ns. A fork does not copy it.
    pub cpu_ns: u64,                // the host time the threads of the process have run, ended threads too: CLOCK_PROCESS_CPUTIME_ID
    pub cpu_itimer: [Option<(u64, u64)>; 2], // ITIMER_VIRTUAL and ITIMER_PROF: the cpu_ns at which each expires, and its interval in ns. A fork does not copy them.
    pub children_cpu_ns: u64, // the same for the children the process has waited for and their own waited-for children: RUSAGE_CHILDREN, times
    pub children_peak: u64,   // the most bytes of guest memory one of those children held at a time: ru_maxrss of RUSAGE_CHILDREN
    pub thp_disable: bool,    // PR_SET_THP_DISABLE: a fork and an exec keep it. The layer has no huge pages, so it only remembers the answer.
    pub pgid: i64,            // the process group, and the session the group belongs to: a fork inherits both
    pub sid: i64,
    pub execed: bool,            // the process has run execve: its parent can no longer move it to another group
    pub execed_by: Option<i64>,  // the tid of the thread whose execve is under way: the scheduler tells the children after the call
    pub vforked: Vforked,        // the child of a vfork whose parent still waits: with a copy, or on the parent's address space
    pub lent: Option<Box<Proc>>, // the address space a child that borrowed gave up at execve, until the scheduler hands it back
    pub vfork_over: bool,        // the child of a vfork has execed: the scheduler tells the parent after the call
    pub image: ArmuElfImage,
    pub layout: report::ExecLayout,
    pub auxv: Vec<u8>,   // the auxiliary vector the program started with, as on its stack: NT_AUXV of a core file (dump.rs)
    pub psargs: Vec<u8>, // its arguments joined by spaces, at most 80 bytes: pr_psargs of NT_PRPSINFO
    // The arguments and the environment the program started with, each string with its NUL: /proc/PID/cmdline and environ.
    pub args: Rc<[u8]>,
    pub env: Rc<[u8]>,
    pub exe: Rc<[u8]>,   // the path of the program; empty when the first program, which was given as bytes, is no file of its name
    pub started_ns: u64, // when the process was made, in ns since the run began
    pub world: procfs::World,
    pub fault: Option<(i32, i32, u64)>, // the signal, si_code and si_addr of the fault that killed the process: NT_SIGINFO
    // Address space, low to high: the image, the brk heap growing up, free space, mmap areas allocated downward from stack_lo, the stack.
    pub brk_lo: u64,
    pub brk: u64,
    pub stack_lo: u64,
    pub fork_maps: Option<proc::ForkCharge>,
    pub fork_tables: Option<proc::ForkCharge>,
    pub maps: Vec<(u64, u64)>, // mmap areas [first, second), sorted by address, disjoint
    pub vm: report::Vm,        // what the guest asked for each mapping: protection, file, offset (report.rs)
    pub dontfork: mm::Ranges,  // MADV_DONTFORK: the child of a fork does not have these pages
    pub wipefork: mm::Ranges,  // MADV_WIPEONFORK: the child has them, as zeros
    pub filed: mm::Ranges,     // the parts of them that were mapped from a file: madvise cannot make them zero
    pub shared: mm::Ranges, // the parts of them that were mapped MAP_SHARED and can be written: a fork would have to share them with the child (mm.rs)
    pub shared_ro: mm::Ranges, // those mapped MAP_SHARED that cannot be written yet: a child's copy is as good, until mprotect allows writing
    pub fds: Vec<Fd>,
    pub cwd: Rc<place::Place>,      // shared with the descriptor fchdir was given, and with the child of a fork
    pub sigactions: [[u8; 32]; 65], // the kernel sigaction of each signal, as rt_sigaction stored it
    pub after: After,
    pub pending: u64, // the signals sent to the process and not acted on yet, bit sig - 1: the first thread that does not block one takes it
    pub info: [[u32; 3]; 65], // si_code, si_pid and si_status of each pending signal
    pub tails: [Option<[u8; 16]>; 65], // bytes 16 to 32 of its siginfo, when the sender gave them whole (post_tail in proc.rs)
    pub job: proc::Job,
    pub reports: proc::JobReports,
    pub stopped: Option<(u32, String)>, // set by stop(): ARMU_STOP_* and the message of why the whole run cannot continue
    // What the groups of calls keep per process (calls/hooks.rs). Empty in a new process and in the child of a fork, until the group's fork hook fills
    // it.
    pub timers: timers_state::Process,
    pub sigevents: sigevents_state::Process,
    pub identity: identity_state::Process,
    pub terminal: Option<Rc<terminals_state::Session>>,
}

// An exited child its parent has not waited for yet.
pub(crate) struct Zombie {
    pub execed: bool,
    pub pid: i64,
    pub clone_child: bool,
    pub ppid: i64,
    pub pgid: i64,
    pub sid: i64, // its session: getsid still answers for a child that was not waited for
    pub wstatus: i32,
    pub ids: [identity_state::Cred; 2], // the user and group ids of the child when it exited: the real user is si_uid of waitid
    pub started_ns: u64,
    pub cpu_ns: u64, // what the child and its waited-for descendants ran: the parent adds it to its children's time when it waits
    pub children_cpu_ns: u64, // the part of cpu_ns its descendants ran
    pub peak: u64,   // the most bytes of guest memory the child or one of those descendants held at a time
    pub comm: [u8; 16], // the name of its first thread
}

impl Proc {
    // Stops the run with a reason. Returns 0 so that a system call can return it.
    pub(crate) fn stop(&mut self, reason: u32, why: &str) -> i64 {
        self.stopped = Some((reason, why.to_string()));
        0
    }
    // Writes guest memory and drops the decoded code the bytes overlap.
    pub(crate) fn put(&mut self, addr: u64, data: &[u8]) -> Option<()> {
        if self.mem.user_write(addr, data).is_none() {
            // A kernel's store grows a mapping that grows down, as a store of the guest does.
            if !self.grow_down(addr) {
                return None;
            }
            self.mem.user_write(addr, data)?;
        }
        self.wrote(addr, data)
    }
    // The same for the embedder, whom the protection does not keep out.
    pub(crate) fn put_for_embedder(&mut self, addr: u64, data: &[u8]) -> Option<()> {
        self.mem.embedder_write(addr, data)?;
        self.wrote(addr, data)
    }
    fn wrote(&mut self, addr: u64, data: &[u8]) -> Option<()> {
        if data.is_empty() {
            return Some(());
        }
        self.core.invalidate(addr, byte_count(data.len()));
        Some(())
    }
}

impl Proc {
    // A process with empty guest memory, no program, and the host's standard streams as fds 0, 1 and 2. Err is the ARMU_ERR_* code.
    #[expect(clippy::too_many_arguments, reason = "process creation and restore interface")]
    pub(crate) fn new(h: Host, size: u64, uid: u32, gid: u32, code_chunk_insns: u32) -> Result<Box<Proc>, i32> {
        let fds = (0..3).map(|fd| Fd { file: Some(Rc::new(File::new(h, fd, if fd == 0 { 0 } else { 1 }))), cloexec: false }).collect();
        let mut p = Self::bare(h, size, uid, gid, code_chunk_insns)?;
        p.fds = fds;
        Ok(p)
    }

    // A process with nothing in it: zeroed memory and registers, no fd.
    #[expect(clippy::too_many_arguments, reason = "process creation and restore interface")]
    pub(crate) fn bare(h: Host, size: u64, uid: u32, gid: u32, code_chunk_insns: u32) -> Result<Box<Proc>, i32> {
        // The block is zero, and no page of it is written before something takes it (guest.rs).
        // In a run that has a page source the memory of a new process is frames, as that of its parent (source.rs).
        let mut mem =
            if h.state().source.on() { GuestMem::alloc_frames(GUEST_LO, size, h) } else { GuestMem::alloc(GUEST_LO, size) }.ok_or(ARMU_ERR_NOMEM)?;
        if h.state().touch.borrow().frames != 0 {
            mem.set_recording();
        }
        let machine = arm_only!(Machine::fresh, Machine::new)(&mut mem, code_chunk_insns, h.state().hostcall_region_size.get())?;
        let space = h.state().new_space();
        #[rustfmt::skip]
        let process = Proc {
            space,
            #[cfg(feature = "aarch32")]
            abi_diagnostic: Cell::new(None),
            prof_seen: Cell::new((0, 0)),
            pid: proc::FIRST_PID, ppid: proc::NO_PARENT, maker: proc::NO_PARENT, clone_child: false, h,
            core: machine.core(), th: Thread::new(proc::FIRST_PID, machine.core()),
            departed_leader_comm: [0; 16], rest: VecDeque::new(), turn: 0, futex_seq: 0, machine, mem,
            size, code_chunk_insns, uid, gid, umask: 0o22, no_new_privs: false, thp_disable: false,
            program: None, itimer: None, cpu_ns: 0, cpu_itimer: [None; 2], children_cpu_ns: 0,
            children_peak: 0, pgid: proc::FIRST_PID, sid: proc::FIRST_PID, execed: false,
            execed_by: None, vforked: Vforked::No, lent: None, vfork_over: false,
            layout: report::ExecLayout::default(), image: ArmuElfImage::default(), auxv: Vec::new(),
            psargs: Vec::new(), args: Rc::from(&b""[..]), env: Rc::from(&b""[..]),
            exe: Rc::from(&b""[..]), started_ns: 0, world: Default::default(), fault: None, brk_lo: 0,
            brk: 0, stack_lo: 0, fork_maps: None, fork_tables: None, maps: Vec::new(),
            vm: Default::default(), shared: Default::default(), shared_ro: Default::default(),
            filed: Default::default(), dontfork: Default::default(), wipefork: Default::default(),
            fds: Vec::new(), cwd: place::Place::new(h, b"/".to_vec(), true, false),
            sigactions: [[0; 32]; 65], after: After::Return, pending: 0, info: [[0; 3]; 65],
            tails: [None; 65], job: proc::Job::Running, reports: Default::default(), stopped: None,
            timers: Default::default(), sigevents: Default::default(), identity: Default::default(),
            terminal: None,
        };
        jit::made_proc(Box::new(process))
    }

    // The size of the stack of a program that starts now: the soft limit of the stack in whole pages, between one page and the default (an eighth of guest
    // memory, at most 8 MiB). The layer reserves the stack, which a kernel does not, so an unlimited or a larger limit must not take the address space of mmap and brk.
    pub(crate) fn stack_size(&self) -> u64 {
        (identity_state::stack(self) & !(PAGE - 1)).clamp(PAGE, default_stack_limit(self.size).max(PAGE))
    }
}
