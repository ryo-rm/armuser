use super::*;
use crate::event::{CallEnd, Delivery, Entry, Faulted, Handled};
use crate::inbound::{DuringCall, Inbound, StepEnd};
use crate::workers::{Company, Origin, Quiet};

#[derive(Default, Clone, Copy)]
pub(crate) enum Startup {
    #[default]
    Unavailable,
    Ready,
    PtyOpened,
}

mod api;
mod call;
mod fault;
mod files;
mod image;
mod piece;
mod process;
mod schedule;
mod setup;
mod start;
mod wait;
use armuser_linux_logic::args::uint;
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::timers::Deadline;
use schedule::Continuation;
use wait::Progress;
#[cfg(all(test, not(target_family = "wasm")))]
mod tests;

pub use api::*;
pub(crate) use files::*;
pub(crate) use image::*;
pub(crate) use piece::*;
pub(crate) use process::*;
pub use setup::*;
pub use start::*;

/// `ArmuLinuxOutcome::kind`: the initial process called `exit` or `exit_group`; `code` is its status.
pub const ARMU_LINUX_EXIT: u32 = 1;
/// `ArmuLinuxOutcome::kind`: a signal ended the initial process; `signal` is its number.
pub const ARMU_LINUX_SIGNAL: u32 = 2;
/// `ArmuLinuxOutcome::kind`: the run cannot go on; `reason` is one of `ARMU_STOP_*` and `armu_linux_message` names what stopped it.
pub const ARMU_LINUX_STOP: u32 = 3;
/// `ArmuLinuxOutcome::kind`: the budget is used up; step again.
pub const ARMU_LINUX_YIELD: u32 = 4;
/// `ArmuLinuxOutcome::kind`: every thread waits for the host; step again when the host has news or `timeout_ns` has passed.
pub const ARMU_LINUX_WAIT: u32 = 5;
/// `ArmuLinuxOutcome::kind`, only for a run with a hostcall region: a thread entered the region; `armu_linux_hostcall` tells which, and the next step returns it to the guest.
pub const ARMU_LINUX_HOSTCALL: u32 = 7;
/// `ArmuLinuxOutcome::flags`: the signal that ended the process dumped core, as the bit of `wait(2)` says.
pub const ARMU_LINUX_CORE_DUMPED: u32 = 1;
/// `ArmuLinuxOutcome::flags`: the run has ended: every later step fills the same outcome.
pub const ARMU_LINUX_ENDED: u32 = 2;
/// `ArmuLinuxOutcome::reason`: the guest asked for what the layer does not implement.
pub const ARMU_STOP_UNIMPLEMENTED: u32 = answer::StopReason::Unimplemented.number();
/// `ArmuLinuxOutcome::reason`: every thread waits for what nothing in the run can end.
pub const ARMU_STOP_DEADLOCK: u32 = answer::StopReason::Deadlock.number();
/// `ArmuLinuxOutcome::reason`: the host or the page source answered what the layer cannot go on with.
pub const ARMU_STOP_HOST: u32 = answer::StopReason::Host.number();
/// `ArmuLinuxOutcome::reason`: the memory of the module ran out where the layer had no errno to answer with.
pub const ARMU_STOP_MEMORY: u32 = answer::StopReason::Memory.number();
/// `ArmuLinuxOutcome::reason`: the core or the layer met a state that its own rules rule out.
pub const ARMU_STOP_INTERNAL: u32 = answer::StopReason::Internal.number();

/// What `armu_linux_step` returns about a step: 64 bytes for good, the library writes `reserved` as 0 (`include/armuser/linux.h`).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ArmuLinuxOutcome {
    /// One of `ARMU_LINUX_EXIT`, `ARMU_LINUX_SIGNAL`, `ARMU_LINUX_STOP`, `ARMU_LINUX_YIELD`, `ARMU_LINUX_WAIT`, `ARMU_LINUX_FETCH` and `ARMU_LINUX_HOSTCALL`.
    pub kind: u32,
    /// For a stop, one of `ARMU_STOP_*`, else 0.
    pub reason: u32,
    /// For an exit, the status of the process, 0 to 255, else 0.
    pub code: i32,
    /// For a signal, its number, else 0.
    pub signal: i32,
    /// For a wait, the nanoseconds to the earliest deadline or -1 when only the host can end it, else 0.
    pub timeout_ns: i64,
    /// The process a signal, a stop, a fetch or a host call concerns, else 0.
    pub pid: i64,
    /// For a fetch, the number of requests `armu_linux_fetch_requests` lists, else 0.
    pub fetches: u32,
    /// `ARMU_LINUX_CORE_DUMPED` for a signal that dumped core, `ARMU_LINUX_ENDED` once the run has ended.
    pub flags: u32,
    /// Written as 0.
    pub reserved: [u64; 3],
}
/// The first address of the hostcall region of an AArch64 process (`ArmuLinuxConfig::hostcall_region_size`).
pub const ARMU_LINUX_HOSTCALL_REGION_LO: u64 = guest::LAZY_HI;
/// What the budget of `armu_linux_step` is charged, in instructions, for a system call, a fault, a signal acted on and the turn of a waiting thread.
pub const ARMU_LINUX_CALL_COST: u64 = 1024;

// The first guest address. Everything below it faults, address 0 included.
pub(crate) const GUEST_LO: u64 = 0x10000;
// The first address of a 32-bit guest: the vm.mmap_min_addr of the oracle machine, which a 64-bit program meets too, but this layer keeps for it GUEST_LO.
#[cfg(feature = "aarch32")]
pub(crate) const A32_LO: u64 = 0x1000;
pub(crate) const PAGE: u64 = 4096;
pub(crate) fn page_up(v: u64) -> u64 {
    v.saturating_add(PAGE - 1) & !(PAGE - 1)
}

/// `armu_linux_config.code_chunk_insns` of 0: the chunk of decoded code of this layer (linux.h says why it is not the core's whole page).
pub const ARMU_LINUX_CODE_CHUNK_INSNS_DEFAULT: u32 = 32;
/// `armu_linux_config.memory_bytes` of 0: 64 MiB.
pub const ARMU_LINUX_MEMORY_BYTES_DEFAULT: u64 = 64 << 20;
/// The least `armu_linux_config.memory_bytes`: 1 MiB.
pub const ARMU_LINUX_MEMORY_BYTES_MIN: u64 = 1 << 20;
/// The most `armu_linux_config.memory_bytes`: 1 TiB.
pub const ARMU_LINUX_MEMORY_BYTES_MAX: u64 = 1 << 40;

/// The configuration of a run (`armu_linux_config`). [`ArmuLinuxConfig::default`] has `size` filled and every other member at its default, with no
/// host table.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ArmuLinuxConfig {
    /// The bytes of the structure as the caller has it: `sizeof(armu_linux_config)`.
    pub size: u32,
    /// `armu_config.code_chunk_insns` of the engine of every process; 0 is `ARMU_LINUX_CODE_CHUNK_INSNS_DEFAULT`.
    pub code_chunk_insns: u32,
    /// The host table, which `armu_linux_new` copies.
    pub host: *const ArmuHost,
    /// The bytes of guest memory each process may hold, a multiple of 65536 from `ARMU_LINUX_MEMORY_BYTES_MIN` to `ARMU_LINUX_MEMORY_BYTES_MAX`; 0 is
    /// `ARMU_LINUX_MEMORY_BYTES_DEFAULT`.
    pub memory_bytes: u64,
    /// The user that `getuid`, the auxiliary vector and `stat` report.
    pub uid: u32,
    /// The group they report.
    pub gid: u32,
    /// 0, or the frames of the call chains with which the run records its first touches of memory (1 to 128).
    pub first_touch_frames: u32,
    /// 0, or 1: every step runs exactly its budget of instructions, so the schedule does not depend on the steps (linux.h says what it costs).
    pub exact_budget: u32,
    /// 0, or the hostcall region size in bytes. At most 2^47 for ELF64 or 0xf000 for ARM EABI.
    pub hostcall_region_size: u64,
    /// The processors the guest is told of, 1 to 64; 0 is 1.
    pub processors: u32,
    /// 0.
    pub reserved: u32,
    /// 0, or the instructions each thread runs between two samples of the profile of the run (at most `i64::MAX`).
    pub profile_period: u64,
    /// 0, or the most bytes of tables the profile holds (0: 64 MiB).
    pub profile_limit: u64,
    /// 0 (default), or 1 to prefer the direct region for eligible anonymous mmap calls (linux.h).
    pub direct_mmap: u64,
    /// 0, or 1: the calls on the devices of the host go to the host table (linux.h, "Devices of the host").
    pub host_devices: u32,
    /// 0.
    pub reserved2: u32,
    /// Null for "/", or the absolute path of the working directory the program starts in.
    pub cwd: *const c_char,
    /// The supplementary groups of the initial process.
    pub groups: *const u32,
    /// The number of them.
    pub groups_len: u32,
    /// 0.
    pub reserved3: u32,
    /// Total bytes reported by sysinfo and /proc/meminfo. Zero uses the process memory size. Does not change any budget.
    pub reported_memory_bytes: u64,
    /// 1 passes the host monotonic clock through unchanged, including after restore.
    pub monotonic_passthrough: u64,
}
// No padding at the end, where a library that predates the next member would take it for nothing (linux.h).
const _: () = {
    assert!(core::mem::size_of::<ArmuLinuxConfig>() == 112usize.saturating_add(2usize.saturating_mul(core::mem::size_of::<usize>())));
    assert!(
        core::mem::offset_of!(ArmuLinuxConfig, monotonic_passthrough)
            == 104usize.saturating_add(2usize.saturating_mul(core::mem::size_of::<usize>()))
    );
    assert!(
        core::mem::offset_of!(ArmuLinuxConfig, reported_memory_bytes) == 96usize.saturating_add(2usize.saturating_mul(core::mem::size_of::<usize>()))
    );
    assert!(core::mem::offset_of!(ArmuLinuxConfig, cwd) == 88);
    assert!(core::mem::offset_of!(ArmuLinuxConfig, host) == 8);
    assert!(core::mem::offset_of!(ArmuLinuxConfig, memory_bytes) == 16);
    assert!(core::mem::offset_of!(ArmuLinuxConfig, hostcall_region_size) == 40);
    assert!(core::mem::offset_of!(ArmuLinuxConfig, reserved) == 52);
    assert!(core::mem::offset_of!(ArmuLinuxConfig, profile_period) == 56);
    assert!(core::mem::offset_of!(ArmuLinuxConfig, profile_limit) == 64);
    assert!(core::mem::offset_of!(ArmuLinuxConfig, direct_mmap) == 72);
    assert!(core::mem::offset_of!(ArmuLinuxConfig, host_devices) == 80);
};
impl Default for ArmuLinuxConfig {
    fn default() -> ArmuLinuxConfig {
        ArmuLinuxConfig {
            size: u32::try_from(core::mem::size_of::<ArmuLinuxConfig>()).unwrap_or(u32::MAX),
            code_chunk_insns: 0,
            host: core::ptr::null(),
            memory_bytes: 0,
            uid: 0,
            gid: 0,
            first_touch_frames: 0,
            exact_budget: 0,
            hostcall_region_size: 0,
            processors: 0,
            reserved: 0,
            profile_period: 0,
            profile_limit: 0,
            direct_mmap: 0,
            host_devices: 0,
            reserved2: 0,
            cwd: core::ptr::null(),
            groups: core::ptr::null(),
            groups_len: 0,
            reserved3: 0,
            reported_memory_bytes: 0,
            monotonic_passthrough: 0,
        }
    }
}

// A pipe: the bytes written and not yet read, and how many open files hold each end.
pub(crate) struct Pipe {
    pub created_ns: i64,
    pub ino: u64, // what stat and the links of /proc/PID/fd report for both ends
    pub buf: RefCell<VecDeque<u8>>,
    // Unread bytes of each occupied page and the unused end of the last mergeable page.
    pub slots: RefCell<VecDeque<usize>>,
    pub tail_room: Cell<usize>,
    pub readers: Cell<u32>,
    pub writers: Cell<u32>,
    // What the pipe holds of the budget of host memory (Proc::charge): its whole capacity, from its making to the close of its last end.
    pub host: Host,
    pub charged: u64,
    // The wake-ups of the readers and of the writers so far, and the state they were counted from: the bytes held and whether each side has no end
    // left (Pipe::note in events.rs).
    pub wakes: Cell<(u64, u64)>,
    pub level: Cell<(usize, bool, bool)>,
}
impl Drop for Pipe {
    fn drop(&mut self) {
        self.host.state().release(self.charged);
    }
}

// An eventfd: a counter that a read takes whole (or by one, with EFD_SEMAPHORE) and a write adds to. It holds at most u64::MAX - 1.
pub(crate) struct EventFd {
    pub count: Cell<u64>,
    pub semaphore: bool,
    pub wakes: Cell<(u64, u64)>, // the writes and the reads so far: what woke the readers and the writers (events::wakes)
}

// What an epoll descriptor watches: an open file by the number it had when it was added. The file is held weakly, since a descriptor of epoll does not
// keep the files it watches open: a watch of a file that is closed everywhere ends with it.
pub(crate) struct Watch {
    pub fd: u64,
    pub file: alloc::rc::Weak<File>,
    pub events: u32,
    pub data: u64,
    pub armed: bool,         // false after an EPOLLONESHOT event, until the next EPOLL_CTL_MOD
    pub fresh: bool,         // added or modified and not reported since: an edge-triggered watch reports what its file is ready for
    pub queued: Option<u64>, // the place of the watch in the list of ready watches (Epoll::seq when it joined); None when it is not on it
    pub last: u16,           // the events the file was ready for when the set was last waited on
    pub seen: (u64, u64),    // the wake-ups of the file (events::wakes) at the last report
    pub claimed: bool,       // with EPOLLEXCLUSIVE: the watch holds an event of its own since the file was last seen not ready
    pub blocked: (u64, u64), // with EPOLLEXCLUSIVE: the wake-ups of the file when a waiter of the set last blocked
    // What the watch holds of the budget of host memory (WATCH_COST, taken by EPOLL_CTL_ADD), given back when the watch ends: by EPOLL_CTL_DEL, with
    // its closed file, or with its set.
    pub host: Host,
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.host.state().release(crate::events::WATCH_COST);
    }
}
#[derive(Default)]
pub(crate) struct Epoll {
    pub watches: RefCell<Vec<Watch>>,
    pub parents: RefCell<Vec<alloc::rc::Weak<File>>>, // the sets that watch this one, for the depth of a nesting (events.rs)
    pub seq: Cell<u64>,                               // counts the places given in the list of ready watches
}

// A file that is neither a host file nor a pipe end.
pub(crate) enum Special {
    Event(EventFd),
    Epoll(Epoll),
    // The kinds of the groups that keep state of their own: the calls on such a descriptor go to the group (Kind in calls/hooks.rs).
    Timer(timers_state::TimerFd),
    Signal(sigevents_state::SignalFd),
    Pid(handles_state::PidFd),
    Mem(handles_state::MemFd),
    Proc(procfs::ProcFile),
    Queue(queues_state::MqFd),
    Socket(sockets_state::Socket),
    Terminal(terminals_state::End),
}

// armu_linux. The first four fields are read by C callers (tests/include/linux/process.h): their order and types are fixed. The rest is private.
// Every piece of state of the layer hangs off this struct, and guest code enters the layer at one place, ArmuLinux::syscall, with exclusive access to
// it: the host threads that run guest code (armu_linux_worker_run) reach the board alone, never this struct (workers.rs).
/// A run: the initial process and its descendants (`armu_linux`). C callers treat it as opaque, apart from the test helpers that read its first fields.
#[repr(C)]
pub struct ArmuLinux {
    /// The copy the run keeps of the host table of the configuration.
    pub host: *const ArmuHost,
    /// The engine of the process whose turn it is.
    pub eng: *mut RawEngine,
    /// The cpu of the thread whose turn it is.
    pub cpu: *mut RawCpu,
    /// The registers of that cpu.
    pub st: *mut CpuState,
    #[cfg(all(target_family = "wasm", target_os = "unknown"))]
    _blocks: guest::blocks::Run,
    // The live processes. The first is the initial one and stays until armu_linux_free.
    pub(crate) procs: Vec<Box<Proc>>,
    pub(crate) cur: usize, // the process whose turn it is; its field th is the thread
    pub(crate) zombies: Vec<Zombie>,
    pub(crate) next_pid: i64, // the next pid or tid: processes and threads share the numbers
    pub(crate) tasks: proc::TaskStats,
    pub(crate) waiting: usize, // turns in a row that ended with the thread waiting
    pub(crate) ran_pid: i64,   // the process whose thread ran last
    pub(crate) calls: u32,     // system calls the current thread made in this turn
    pub(crate) turn_ran: u64,  // instructions the current thread has run in this turn without a system call, to know when its slice is over
    pub(crate) charged: u64,   // what the last armu_linux_step was charged (armu_linux_charged)
    pub(crate) exact: bool,    // armu_linux_config.exact_budget: keep the run on the stepping thread
    pub(crate) wait_for_signal: bool,
    pub(crate) profile: bool,
    continuation: Continuation,
    pub(crate) step_after: Option<StepEnd>,
    pub(crate) detail: Option<String>, // the fault that is about to end a process, for the message of the run
    pub(crate) hostcall: Option<hostcall::ArmuLinuxHostcallEvent>, // the event of the last ARMU_LINUX_HOSTCALL
    pub(crate) result: u32,            // 0 while the guest can run, else ARMU_LINUX_EXIT, ARMU_LINUX_SIGNAL or ARMU_LINUX_STOP
    pub(crate) status: i32,            // after ARMU_LINUX_EXIT: the exit status
    pub(crate) signal: i32,            // after ARMU_LINUX_SIGNAL: the signal
    pub(crate) core_dumped: bool,      // after ARMU_LINUX_SIGNAL: the signal dumped core
    pub(crate) reason: u32,            // after ARMU_LINUX_STOP: ARMU_STOP_*
    pub(crate) ended_pid: i64,         // after ARMU_LINUX_SIGNAL or ARMU_LINUX_STOP: the process it concerns
    pub(crate) msg: [u8; 256],
    pub(crate) board: *const RunBoard, // shared with the workers (armu_linux_worker_run); the handle owns it
    pub(crate) lent: usize,            // slots of the board that hold a cpu or its event (workers.rs)
    pub(crate) refund: i64,            // given to slices that ended and not run, less what they ran past it, not yet taken off (workers.rs)
    cwd: Option<Vec<u8>>,
    // Declared last, so that it is dropped after the processes whose files point at it.
    pub(crate) state: Shared,
}

// What armu_linux_new allocates. The handle a caller holds points at `run`, its first member. `shared` lies behind the run, outside the bytes that
// the exclusive reference of armu_linux_step covers: armu_linux_notify, which a host function calls while that reference is live, reads this
// pointer and nothing of the run.
#[repr(C)]
struct Handle {
    run: ArmuLinux,
    shared: *const HostState,
    board: *const RunBoard, // what the workers reach, outside the run as `shared` is
}

impl ArmuLinux {
    /// Between steps, give the Wasm loader the instruction limit it can also lower from a host import.
    #[cfg(target_family = "wasm")]
    #[doc(hidden)]
    pub fn replay_limit(&self) -> *mut u64 {
        self.state.replay_limit.as_ptr()
    }

    /// Restoring a replay keeps the same host, including its clock and open connections.
    #[cfg(target_family = "wasm")]
    #[doc(hidden)]
    pub fn replay_restore(&self) {
        self.state.replay_restore.set(true);
    }

    /// Instruction count and selected PC between steps of a single-threaded run.
    #[doc(hidden)]
    pub fn position(&self) -> (u64, u64) {
        (self.state.ran_ns.get(), self.procs.get(self.cur).map_or(0, |p| p.core.pc()))
    }

    // Stops the run and records the reason, cut to fit msg with a NUL.
    pub(crate) fn stop(&mut self, reason: u32, why: &str) {
        self.set_message(why);
        self.reason = reason;
        self.ended_pid = self.procs.get(self.cur).map_or(0, |p| p.pid);
        self.result = ARMU_LINUX_STOP;
    }
    pub(crate) fn set_message(&mut self, why: &str) {
        let k = why.len().min(self.msg.len().saturating_sub(1));
        let (msg, end) = self.msg.split_at_mut(k);
        msg.copy_from_slice(why.as_bytes().split_at(k).0);
        if let Some(last) = end.first_mut() {
            *last = 0;
        }
    }
}

// Instructions a thread runs without a system call, and system calls it makes, before the next thread gets its turn.
pub(crate) const SLICE: u64 = 1 << 20;
// The board of a run: its workers run the cpus of its threads (board.rs).
type RunBoard = board::Board<guest::Lent>;
// armu_linux_config.processors above this is refused: sched_getaffinity answers one word of mask.
const MAX_PROCESSORS: u32 = 64;
pub(crate) const CALLS_PER_TURN: u32 = 256;
// Signals and si_code values of a fault (include/uapi/asm-generic/siginfo.h).
const SIGILL: u64 = 4;
const SIGTRAP: u64 = 5;
const SIGBUS: u64 = 7;
const SIGKILL: u64 = 9;
const SIGSEGV: u64 = 11;
const ILL_ILLOPC: i32 = 1;
const TRAP_BRKPT: i32 = 1;
const BUS_ADRALN: i32 = 1;
const SEGV_MAPERR: i32 = 1;
const SEGV_ACCERR: i32 = 2;
const BUS_ADRERR: i32 = 2;
