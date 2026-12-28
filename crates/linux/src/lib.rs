//! The Linux user-mode layer of armuser: it runs an AArch64 or ARM EABI5 Linux program, and the processes and threads it makes, on `armuser-core` engines.
//! System calls, signals, the guest's memory and descriptors are inside the layer; files, time, random numbers and the network come from a table of
//! functions that the embedder supplies ([`host::ArmuHost`]). A system call the layer does not implement stops the run by name.
//!
//! The interface is the C API of `include/armuser/linux.h`, `paging.h`, `diagnostics.h` and `host.h`, and the headers hold the contract; they are in `include/armuser/` of the armuser repository, not in this package. This crate has no safe
//! Rust API: what it names in Rust are those C declarations under their C names (`armu_linux_config` is [`ArmuLinuxConfig`]), for a Rust caller
//! that is ready to write `unsafe` as a C caller would, such as the WebAssembly entry of this repository. Fill a host table and an
//! [`ArmuLinuxConfig`], make a run with [`armu_linux_new`], give it a program with [`armu_linux_exec`], and call [`armu_linux_step`] until the outcome is
//! [`ARMU_LINUX_EXIT`], [`ARMU_LINUX_SIGNAL`] or [`ARMU_LINUX_STOP`].
//!
//! ```
//! use armuser_linux::{armu_linux_new, ArmuLinuxConfig};
//!
//! // A configuration without a host table is refused by code; nothing is made.
//! let config = ArmuLinuxConfig::default();
//! let mut run = std::ptr::null_mut();
//! let code = unsafe { armu_linux_new(&config, &mut run) };
//! assert!(code < 0 && run.is_null());
//! ```
//!
//! A program that depends on this crate sets `[profile.release.package.armuser-linux] overflow-checks = true` (and the same for `armuser-elf`):
//! Cargo ignores a dependency's profile, and without it guest-controlled arithmetic wraps instead of stopping.
// A guest must not be able to panic the module: every guest-controlled value is validated and becomes an errno or a named stop, range arithmetic is
// checked, and guest memory is reached only through guest::GuestMem. Unsafe code is confined to the C entry points and the accessor types of guest.rs
// and host.rs.
// core::arch::wasm64 (memory.grow for the blocks of guest.rs) is unstable; the wasm64 build already needs the nightly and -Zbuild-std.
#![cfg_attr(target_arch = "wasm64", feature(simd_wasm64))]
#![deny(unsafe_code)]

mod board;
mod core_note;
mod device;
pub use device::{armu_linux_device_mappings, armu_linux_ioctl_read, armu_linux_ioctl_write, ArmuDeviceMapping};
mod dump;
mod events;
mod fetch;
mod guest;
pub mod host;
mod inbound;
mod lock;
mod mm;
mod outside_signal;
mod place;
mod proc;
mod procfs;
mod profile;
mod program;
mod report;
mod resume;
#[cfg(armuser_sched_trace)]
mod sched_log;
#[cfg(armuser_sched_trace)]
mod share_log;
mod shared;
mod shared_file;
mod source;
mod syscall;
mod table;
mod thread;
mod touch;
#[cfg(armuser_sched_trace)]
mod trace;
mod workers;
pub use inbound::*;
pub use outside_signal::*;
mod hostcall;
pub use dump::armu_linux_core_write;
pub use fetch::{
    armu_linux_fetch_path, armu_linux_fetch_requests, ArmuFetchRequest, ARMU_FETCH_FILE, ARMU_FETCH_PAGES, ARMU_FETCH_REQUESTS_MAX,
    ARMU_HOST_FETCH_FIRST, ARMU_LINUX_FETCH,
};
pub use hostcall::*;
pub use profile::{armu_linux_profile_clear, armu_linux_profile_write};
pub use report::{
    armu_linux_memory_mapping_name, armu_linux_memory_mappings, armu_linux_memory_process, armu_linux_memory_run, ArmuMemoryMapping,
    ArmuMemoryProcess, ArmuMemoryRun,
};
pub use resume::armu_linux_exec_core;
pub use source::{
    armu_linux_block_read, armu_linux_page_source_totals, armu_linux_set_page_source, armu_linux_set_resident_limit, armu_linux_set_swap_out,
    ArmuPageSourceFn, ArmuPageSourceTotals, ArmuSwapOutFn, ARMU_PAGE_SOURCE_COUNT_MAX,
};
pub use table::coverage;
pub use touch::{armu_linux_first_touch_chain, armu_linux_first_touch_totals, ArmuFirstTouchChain, ArmuFirstTouchTotals};
#[rustfmt::skip]
mod generated {
    pub mod syscalls;
}

use armuser_core::ffi::{
    RawCpu, RawEngine, ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_FORMAT, ARMU_ERR_HOST, ARMU_ERR_NOMEM, ARMU_ERR_SIZE, ARMU_ERR_STATE, ARMU_ERR_UNIMPL,
    ARMU_ERR_UNMAPPED, ARMU_EV_FAULT, ARMU_EV_HOSTCALL, ARMU_EV_NO_FRAME, ARMU_EV_SYSCALL, ARMU_EV_YIELD, ARMU_OK, ARMU_YIELD_BUDGET,
};
use armuser_core::CpuState;
use armuser_elf::{ArmuElfImage, ElfSource};
use guest::{Core, GuestMem, Machine};
use host::{
    ArmuHost, ArmuHostStat, Host, HostState, Shared, ARMU_ERRNO_EAGAIN, ARMU_ERRNO_EIO, ARMU_HOST_CLOCK_MONOTONIC, ARMU_HOST_O_APPEND,
    ARMU_HOST_O_CREAT, ARMU_HOST_O_EXCL, ARMU_HOST_O_TRUNC, ARMU_HOST_SEEK_CUR, ARMU_HOST_SEEK_SET,
};
pub use program::ArmuProgramReadFn;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::ffi::{c_char, CStr};
use std::rc::Rc;
use syscall::calls::{handles_state, identity_state, queues_state, sigevents_state, sockets_state, timers_state};
use syscall::O_PATH;
use thread::{Thread, Wait};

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
pub const ARMU_STOP_UNIMPLEMENTED: u32 = 1;
/// `ArmuLinuxOutcome::reason`: every thread waits for what nothing in the run can end.
pub const ARMU_STOP_DEADLOCK: u32 = 2;
/// `ArmuLinuxOutcome::reason`: the host or the page source answered what the layer cannot go on with.
pub const ARMU_STOP_HOST: u32 = 3;
/// `ArmuLinuxOutcome::reason`: the memory of the module ran out where the layer had no errno to answer with.
pub const ARMU_STOP_MEMORY: u32 = 4;
/// `ArmuLinuxOutcome::reason`: the core or the layer met a state that its own rules rule out.
pub const ARMU_STOP_INTERNAL: u32 = 5;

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

const NR_RT_SIGRETURN: u64 = 139;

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
}
// No padding at the end, where a library that predates the next member would take it for nothing (linux.h).
const _: () = {
    assert!(core::mem::size_of::<ArmuLinuxConfig>() == 96 + 2 * core::mem::size_of::<usize>());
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
            size: core::mem::size_of::<ArmuLinuxConfig>() as u32,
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
        }
    }
}

// A pipe: the bytes written and not yet read, and how many open files hold each end.
pub(crate) struct Pipe {
    pub ino: u64, // what stat and the links of /proc/PID/fd report for both ends
    pub buf: RefCell<VecDeque<u8>>,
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
    pub file: std::rc::Weak<File>,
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
    pub parents: RefCell<Vec<std::rc::Weak<File>>>, // the sets that watch this one, for the depth of a nesting (events.rs)
    pub seq: Cell<u64>,                             // counts the places given in the list of ready watches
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
}

// One open file: a host file, or one end of a pipe. Guest fds made by dup and the fds a child inherits at fork share it, with its position and its
// status flags. The host fd closes, and the pipe loses the end, when the last guest fd goes away.
// A host file keeps what it takes to open it again: its path, its open flags and its position, so that the host fd is only a cache. A restore bumps
// the epoch of the host state (host.rs), and a file whose epoch is older opens again at its first use (handle). The standard streams are the host's
// own and are never opened again.
pub(crate) const RESTORE_FILE_CHANGED: &str =
    "unimplemented restore of a file that was removed, renamed or replaced since the snapshot (the host cannot reopen it by its path)";
const RESTORE_DIR_UNIDENTIFIED: &str = "unimplemented restore of a directory without a persistent host file identity";
const RESTORE_DIR_REMOVED: &str = "unimplemented restore of a directory that was removed while a descriptor held it";
const RESTORE_FILE_UNIDENTIFIED: &str = "unimplemented restore of a regular file without a persistent host file identity";

pub(crate) struct File {
    pub host: Host,
    pub hfd: Cell<i32>, // the host fd, valid while epoch is the epoch of the host state; -1 for a pipe end
    pub epoch: Cell<u32>,
    pub reopen: bool,            // a host file the layer opened, as opposed to a standard stream or a pipe end
    pub hflags: Cell<u32>,       // the ARMU_HOST_O_* flags of an open again: the flags of the first open without O_CREAT, O_EXCL and O_TRUNC
    pub pos: Cell<i64>,          // the position of a file, as the host has it. The layer follows every call that moves it.
    pub entries: Cell<u64>,      // the host records a directory has returned: its position
    pub skip: Cell<u64>,         // the records an opened-again directory still has to pass over to be where it was
    pub held: RefCell<Vec<u8>>, // records the host gave a directory that getdents64 has not returned yet: a buffer too small for them leaves them here
    pub owner: Cell<(u32, i32)>, // F_SETOWN and F_SETOWN_EX: the kind and the id, kept for the get
    pub signum: Cell<i32>,      // F_SETSIG, kept for F_GETSIG
    pub status: Cell<u32>,      // the O_* status flags F_GETFL reports. The access mode tells the ends of a pipe apart.
    pub dir: bool,
    pub link: bool,                 // a symbolic link opened as itself (O_PATH with O_NOFOLLOW)
    pub chr: bool, // a character device, which the host serves: its position never moves and a read or a write leaves it where it was
    pub rdev: u64, // the device number of a character device, in the encoding of struct stat (host.h)
    pub file_identity: Option<u64>, // the first fstat of a regular file or directory, zero if unknown
    reopened: Cell<bool>, // a path-based operation must confirm the path still names the file reopened after restore
    pub ino: u64, // the inode number the host reported at the first open (a restore opens the path again and the file must be the same one); of a file
    // without a handle of the host, a number of the run
    pub extra: Cell<u64>,               // the entries the layer has added to a listing of a directory of the host
    pub name: Option<Rc<place::Place>>, // the guest path of a host file or of a file of the tree; for a directory it is the base of openat
    seen: Cell<u32>,                    // the moves of name that the host handle of a directory has followed
    pub dots: Cell<u32>,                // how many of "." and ".." getdents64 has returned
    pub cookie: Cell<u64>,              // d_off of the last entry returned
    pub pipe: Option<Rc<Pipe>>,
    pub special: Option<Special>, // an eventfd, an epoll descriptor or a descriptor of a group's kind (a socket is one)
    pub writing: Option<Rc<()>>,  // held while the file is open for writing (lock.rs, Busy)
    pub touched: Cell<u64>, // the system calls the guest made on a descriptor of the file: what stands for wake-ups where the layer sees none (events::wakes)
    pub charged: Cell<u64>, // the bytes of the budget of host memory that the file holds (its path, and what a directory keeps of the host's records), given back when it closes
    pub ofd: Cell<i64>,     // the holder number of the record locks of the open file (F_OFD_SETLK), 0 before its first
    pub taken: Cell<Option<(u64, u64)>>, // the wake-ups (events::wakes) that blocked waiters of watches with EPOLLEXCLUSIVE have claimed
}
impl File {
    pub fn new(host: Host, hfd: i32, status: u32) -> File {
        File {
            host,
            hfd: Cell::new(hfd),
            epoch: Cell::new(host.state().epoch.get()),
            reopen: false,
            hflags: Cell::new(0),
            pos: Cell::new(0),
            entries: Cell::new(0),
            skip: Cell::new(0),
            held: RefCell::new(Vec::new()),
            owner: Cell::new((0, 0)),
            signum: Cell::new(0),
            status: Cell::new(status),
            dir: false,
            link: false,
            chr: false,
            rdev: 0,
            ino: if hfd < 0 { host.state().new_ino() } else { 0 },
            extra: Cell::new(0),
            file_identity: None,
            reopened: Cell::new(false),
            name: None,
            seen: Cell::new(0),
            dots: Cell::new(0),
            cookie: Cell::new(0),
            pipe: None,
            special: None,
            writing: None,
            touched: Cell::new(0),
            charged: Cell::new(0),
            ofd: Cell::new(0),
            taken: Cell::new(None),
        }
    }
    // A host file opened at path with the host flags hflags.
    pub fn opened(host: Host, hfd: i32, status: u32, path: Vec<u8>, hflags: u32) -> File {
        let mut f = File::new(host, hfd, status);
        f.reopen = true;
        f.hflags.set(hflags & !(ARMU_HOST_O_CREAT | ARMU_HOST_O_EXCL | ARMU_HOST_O_TRUNC));
        f.name = Some(place::Place::new(host, path, false, false));
        f
    }
    // The path of the file: its last one when the name is gone, and empty for a file that has none.
    pub fn path(&self) -> Vec<u8> {
        self.name.as_ref().map_or_else(Vec::new, |p| p.path())
    }
    // The name of an open directory no longer names it.
    fn nameless_dir(&self) -> bool {
        self.dir && self.name.as_ref().is_some_and(|p| p.state() != place::State::Named)
    }
    // status holds O_WRONLY for the write end and O_RDONLY for the read end.
    pub fn pipe_end(host: Host, pipe: &Rc<Pipe>, status: u32) -> File {
        let mut f = File::new(host, -1, status);
        f.pipe = Some(pipe.clone());
        // A descriptor with O_PATH names the pipe and is no end of it.
        if status as u64 & O_PATH != 0 {
            return f;
        }
        let ends = f.ends(pipe);
        ends.set(ends.get().saturating_add(1));
        // A new end is no wake-up: the count starts from the pipe as it is now.
        pipe.level.set((pipe.level.get().0, pipe.readers.get() == 0, pipe.writers.get() == 0));
        f
    }
    // The pipe a write to this file goes to: the write end of a pipe.
    pub fn out_pipe(&self) -> Option<&Rc<Pipe>> {
        if self.writes() {
            self.pipe.as_ref()
        } else {
            None
        }
    }
    pub fn writes(&self) -> bool {
        self.status.get() & 3 == 1
    }
    fn ends<'a>(&self, pipe: &'a Pipe) -> &'a Cell<u32> {
        if self.writes() {
            &pipe.writers
        } else {
            &pipe.readers
        }
    }
    fn current(&self) -> bool {
        !self.reopen || self.epoch.get() == self.host.state().epoch.get()
    }
    // The host fd to use now, or a negated errno. After a restore the file opens again here, at the position the layer kept.
    pub fn handle(&self) -> i32 {
        if self.current() {
            if let Some(place) = self.name.as_ref().filter(|p| self.dir && !self.nameless_dir() && p.moves() != self.seen.get()) {
                let refused = self.follow_move(place);
                if refused < 0 {
                    return refused;
                }
            }
            return self.hfd.get();
        }
        if self.nameless_dir() {
            self.host.state().stale.set(Some(RESTORE_DIR_REMOVED));
            return -ARMU_ERRNO_EIO;
        }
        let fd = self.host.open(&self.path(), self.hflags.get(), 0);
        if fd < 0 {
            self.host.state().stale.set(Some(RESTORE_FILE_CHANGED));
            return -ARMU_ERRNO_EIO;
        }
        // The path must name the file it named: a handle of another file would read and write what the process never opened.
        if let Some(reason) = self.identity_failure(fd) {
            self.host.close(fd);
            self.host.state().stale.set(Some(reason));
            return -ARMU_ERRNO_EIO;
        }
        if self.dir {
            self.rewind();
            self.seen.set(self.name.as_ref().map_or(0, |p| p.moves()));
        } else if self.pos.get() != 0 && self.host.seek(fd, self.pos.get(), ARMU_HOST_SEEK_SET) < 0 {
            // A file that cannot be put back where the process left it is no more the file it had than one that cannot be opened.
            self.host.close(fd);
            self.host.state().stale.set(Some(RESTORE_FILE_CHANGED));
            return -ARMU_ERRNO_EIO;
        }
        self.hfd.set(fd);
        self.reopened.set(true);
        self.epoch.set(self.host.state().epoch.get());
        fd
    }
    // A directory opened again passes over the records it had returned.
    fn rewind(&self) {
        self.skip.set(self.entries.get());
        self.extra.set(0);
        self.held.borrow_mut().clear();
    }
    // A rename took the directory elsewhere: a host may hold a directory by its path, so it is opened again by the new one. A negative errno of
    // the host is the call's answer, and the next use asks again. Another file at the path (a change from outside the run) leaves the directory
    // without a name.
    fn follow_move(&self, place: &place::Place) -> i32 {
        let fd = self.host.open(&place.path(), self.hflags.get(), 0);
        if fd < 0 {
            return fd;
        }
        let mut s = ArmuHostStat::default();
        let r = self.host.fstat(fd, &mut s);
        if r < 0 {
            self.host.close(fd);
            return r;
        }
        self.seen.set(place.moves());
        if s.ino != self.ino {
            self.host.close(fd);
            place.lose();
            return 0;
        }
        self.host.close(self.hfd.get());
        self.hfd.set(fd);
        self.rewind();
        0
    }
    fn identity_failure(&self, fd: i32) -> Option<&'static str> {
        let mut s = ArmuHostStat::default();
        if self.host.fstat(fd, &mut s) < 0 || s.ino != self.ino {
            return Some(RESTORE_FILE_CHANGED);
        }
        let identity = self.file_identity?;
        let kind = if self.dir { 0o040000 } else { 0o100000 };
        if s.mode & 0o170000 != kind {
            Some(RESTORE_FILE_CHANGED)
        } else if identity == 0 || s.file_identity == 0 {
            Some(if self.dir { RESTORE_DIR_UNIDENTIFIED } else { RESTORE_FILE_UNIDENTIFIED })
        } else {
            (identity != s.file_identity).then_some(RESTORE_FILE_CHANGED)
        }
    }
    // The host takes O_APPEND at an open alone. False, with the handle kept, where the path no longer leads to the file.
    pub fn reopen_append(&self, on: bool) -> bool {
        let old = self.handle();
        let path = self.path();
        if old < 0 || path.is_empty() {
            return false;
        }
        let hflags = self.hflags.get() & !ARMU_HOST_O_APPEND | if on { ARMU_HOST_O_APPEND } else { 0 };
        let fd = self.host.open(&path, hflags, 0);
        if fd < 0 {
            return false;
        }
        let at = self.pos.get();
        if self.identity_failure(fd).is_some() || (at != 0 && self.host.seek(fd, at, ARMU_HOST_SEEK_SET) < 0) {
            self.host.close(fd);
            return false;
        }
        self.host.close(old);
        self.hfd.set(fd);
        self.hflags.set(hflags);
        true
    }
    // A host operation by the saved name (relative to a dirfd, or setting times by fd). A guest can rename or replace the path after a successful reopen.
    fn named_handle(&self) -> i32 {
        let current = self.current();
        let handle = self.handle();
        if handle < 0 || !current || !self.reopened.get() || self.nameless_dir() {
            return handle;
        }
        let candidate = self.host.open(&self.path(), self.hflags.get(), 0);
        let failure = if candidate < 0 {
            Some(RESTORE_FILE_CHANGED)
        } else {
            let failure = self.identity_failure(candidate);
            self.host.close(candidate);
            failure
        };
        if let Some(reason) = failure {
            self.host.state().stale.set(Some(reason));
            return -ARMU_ERRNO_EIO;
        }
        handle
    }
    // The host moved the position of the file by n bytes (a negative n is a failed call and moves nothing).
    pub fn read_done(&self, n: i32) {
        if self.reopen && !self.dir && !self.chr && n > 0 {
            self.pos.set(self.pos.get().saturating_add(n as i64));
        }
    }
    // A write to a file opened to append goes to the end, so the host says where the position is.
    pub fn write_done(&self, n: i32) {
        if !self.reopen || self.dir || self.chr || n <= 0 {
            return;
        }
        if self.hflags.get() & ARMU_HOST_O_APPEND != 0 {
            let at = self.host.seek(self.hfd.get(), 0, ARMU_HOST_SEEK_CUR);
            if at >= 0 {
                self.pos.set(at);
            }
        } else {
            self.read_done(n);
        }
    }
    // The host seeked: to the position at, or for a directory to its start.
    pub fn seek_done(&self, at: i64) {
        if !self.reopen || at < 0 {
            return;
        }
        if self.dir {
            self.entries.set(0);
            self.skip.set(0);
            self.extra.set(0);
            self.held.borrow_mut().clear();
        } else {
            self.pos.set(at);
        }
    }
}
impl Drop for File {
    fn drop(&mut self) {
        self.host.state().release(self.charged.get());
        // The last descriptor is gone: the kind of the file and the locks held on open files learn of it (calls/hooks.rs).
        if let Some(kind) = self.special.as_ref().and_then(|s| s.kind()) {
            kind.close(self);
        }
        handles_state::file_closed(self);
        Proc::release_open_locks(self);
        match &self.pipe {
            Some(_) if self.status.get() as u64 & O_PATH != 0 => {}
            Some(pipe) => {
                let ends = self.ends(pipe);
                // PipeCounts of proofs/sched: the count of an end is the number of its open files, so the one that goes was counted.
                debug_assert!(ends.get() > 0);
                ends.set(ends.get().saturating_sub(1));
                pipe.note();
            }
            // A descriptor of a kind has no handle of the host: its kind was told above.
            None if self.special.is_some() => {}
            None => {
                // A handle of a host that is gone is not ours to close: the new host may have given the number to another file.
                if self.current() {
                    self.host.close(self.hfd.get());
                }
            }
        }
    }
}
#[derive(Default, Clone)]
pub(crate) struct Fd {
    pub file: Option<Rc<File>>,
    pub cloexec: bool,
}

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
    abi_diagnostic: Cell<Option<a32::Diagnostic>>,
    pub space: u64,
    pub prof_seen: Cell<(u64, u64)>,
    pub pid: i64,
    pub ppid: i64,
    pub maker: i64,        // the thread of the parent whose exit sends the signal of PR_SET_PDEATHSIG
    pub clone_child: bool, // made with no exit signal: its end tells the parent nothing, and only a wait with __WCLONE or __WALL takes it
    pub h: Host,
    pub core: Core,                  // the cpu of th: the system calls act on the current thread
    pub th: Box<Thread>,             // the thread whose turn it is
    pub rest: VecDeque<Box<Thread>>, // the others: first the ones still to run in this round, in order, then the ones that ran
    pub turn: usize,                 // how many threads of the process have had their turn in this round
    pub futex_seq: u64,              // counts futex waits, to wake them in the order they began
    pub(crate) machine: Machine,     // declared before mem: the engine goes before the memory it points at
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
    pub stopped: Option<(u32, String)>, // set by stop(): ARMU_STOP_* and the message of why the whole run cannot continue
    // What the groups of calls keep per process (calls/hooks.rs). Empty in a new process and in the child of a fork, until the group's fork hook fills
    // it.
    pub timers: timers_state::Process,
    pub sigevents: sigevents_state::Process,
    pub identity: identity_state::Process,
}

// An exited child its parent has not waited for yet.
pub(crate) struct Zombie {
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
    pub(crate) next_pid: i64,  // the next pid or tid: processes and threads share the numbers
    pub(crate) waiting: usize, // turns in a row that ended with the thread waiting
    pub(crate) ran_pid: i64,   // the process whose thread ran last
    pub(crate) calls: u32,     // system calls the current thread made in this turn
    pub(crate) stretch: u64, // instructions the current thread is given next: few after a system call, twice as many after each stretch it ran to the end
    pub(crate) turn_ran: u64, // instructions the current thread has run in this turn without a system call, to know when its slice is over
    pub(crate) charged: u64, // what the last armu_linux_step was charged (armu_linux_charged)
    pub(crate) stretch_left: u64,
    pub(crate) exact: bool, // armu_linux_config.exact_budget: the core runs every stretch with ARMU_RUN_EXACT
    pub(crate) wait_for_signal: bool,
    pub(crate) profile: bool,
    pub(crate) again: bool, // the last step ended asking for contents in the middle of the turn of the current thread (ARMU_LINUX_FETCH): the next step runs that thread first, before anything else is looked at
    pub(crate) paused: bool, // every thread waits for the host or for a deadline the host does not wait for: the step returns ARMU_LINUX_WAIT
    pub(crate) timeout_ns: i64, // after ARMU_LINUX_WAIT: the nanoseconds to the earliest deadline, or -1 when no wait has one
    pub(crate) detail: Option<String>, // the fault that is about to end a process, for the message of the run
    pub(crate) hostcall: Option<hostcall::ArmuLinuxHostcallEvent>, // the event of the last ARMU_LINUX_HOSTCALL
    pub(crate) result: u32, // 0 while the guest can run, else ARMU_LINUX_EXIT, ARMU_LINUX_SIGNAL or ARMU_LINUX_STOP
    pub(crate) status: i32, // after ARMU_LINUX_EXIT: the exit status
    pub(crate) signal: i32, // after ARMU_LINUX_SIGNAL: the signal
    pub(crate) core_dumped: bool, // after ARMU_LINUX_SIGNAL: the signal dumped core
    pub(crate) reason: u32, // after ARMU_LINUX_STOP: ARMU_STOP_*
    pub(crate) ended_pid: i64, // after ARMU_LINUX_SIGNAL or ARMU_LINUX_STOP: the process it concerns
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
    // Stops the run and records the reason, cut to fit msg with a NUL.
    pub(crate) fn stop(&mut self, reason: u32, why: &str) {
        self.set_message(why);
        self.reason = reason;
        self.ended_pid = self.procs.get(self.cur).map_or(0, |p| p.pid);
        self.result = ARMU_LINUX_STOP;
    }
    pub(crate) fn set_message(&mut self, why: &str) {
        let k = why.len().min(self.msg.len() - 1);
        self.msg[..k].copy_from_slice(&why.as_bytes()[..k]);
        self.msg[k] = 0;
    }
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
        self.core.invalidate(addr, data.len() as u64);
        Some(())
    }
}

// Auxiliary vector types (System V ABI and the Linux additions, include/uapi/linux/auxvec.h values).
const AT_NULL: u64 = 0;
const AT_PHDR: u64 = 3;
const AT_PHENT: u64 = 4;
const AT_PHNUM: u64 = 5;
const AT_PAGESZ: u64 = 6;
const AT_BASE: u64 = 7;
const AT_FLAGS: u64 = 8;
const AT_ENTRY: u64 = 9;
const AT_UID: u64 = 11;
const AT_EUID: u64 = 12;
const AT_GID: u64 = 13;
const AT_EGID: u64 = 14;
const AT_PLATFORM: u64 = 15;
const AT_HWCAP: u64 = 16;
const AT_CLKTCK: u64 = 17;
const AT_SECURE: u64 = 23;
const AT_RANDOM: u64 = 25;
const AT_HWCAP2: u64 = 26;
const AT_EXECFN: u64 = 31;

// The extent of the segments and the largest alignment of an ET_DYN file, which has to be placed; None for any other type. The alignment is a power of
// two no larger than the memory, or the file is refused.
fn dyn_extent(file: &dyn ElfSource, size: u64) -> Result<Option<(u64, u64, u64)>, (i32, &'static str)> {
    if program::head(file, 18).get(16..18) != Some(&[3, 0][..]) {
        return Ok(None);
    }
    let (lo, hi, align) = armuser_elf::extent_from(file)?;
    if !align.is_power_of_two() {
        return Err((ARMU_ERR_ARG, "the alignment of a segment is not a power of two"));
    }
    if align > size {
        return Err((ARMU_ERR_UNMAPPED, "the alignment of a segment is larger than guest memory"));
    }
    Ok(Some((lo, hi, align)))
}

// Where the interpreter goes: its segments end at the top of the free space below the stack, whose lowest address is stack_lo. Err is the ARMU_ERR_* code and
// the reason.
fn interpreter_base(file: &dyn ElfSource, size: u64, stack_lo: u64) -> Result<u64, (i32, &'static str)> {
    match dyn_extent(file, size)? {
        Some((lo, hi, align)) => stack_lo
            .checked_sub(hi)
            .map(|b| b & !(align - 1))
            .filter(|b| b.saturating_add(lo) >= GUEST_LO)
            .ok_or((ARMU_ERR_UNMAPPED, "the interpreter does not fit guest memory")),
        None => Ok(0),
    }
}
// Where a position-independent program goes: one sixteenth of the memory up, aligned to its largest segment alignment; 0 for any other.
fn program_base(elf: &dyn ElfSource, size: u64) -> Result<u64, (i32, &'static str)> {
    match dyn_extent(elf, size)? {
        Some((lo, _, align)) => (GUEST_LO + size / 16)
            .checked_add(align - 1)
            .map(|b| b & !(align - 1))
            .filter(|b| b.saturating_add(lo) >= GUEST_LO)
            .ok_or((ARMU_ERR_UNMAPPED, "the program does not fit guest memory")),
        None => Ok(0),
    }
}

fn default_stack_limit(size: u64) -> u64 {
    (size / 8).min(8 << 20)
}

impl Proc {
    // A process with empty guest memory, no program, and the host's standard streams as fds 0, 1 and 2. Err is the ARMU_ERR_* code.
    pub(crate) fn new(h: Host, size: u64, uid: u32, gid: u32, code_chunk_insns: u32) -> Result<Box<Proc>, i32> {
        let fds = (0..3).map(|fd| Fd { file: Some(Rc::new(File::new(h, fd, if fd == 0 { 0 } else { 1 }))), cloexec: false }).collect();
        let mut p = Proc::bare(h, size, uid, gid, code_chunk_insns)?;
        p.fds = fds;
        Ok(p)
    }

    // A process with nothing in it: zeroed memory and registers, no fd.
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
        jit::made_proc(Box::new(Proc {
            space,
            #[cfg(feature = "aarch32")]
            abi_diagnostic: Cell::new(None),
            prof_seen: Cell::new((0, 0)),
            pid: proc::FIRST_PID,
            ppid: proc::NO_PARENT,
            maker: proc::NO_PARENT,
            clone_child: false,
            h,
            core: machine.core(),
            th: Thread::new(proc::FIRST_PID, machine.core()),
            rest: VecDeque::new(),
            turn: 0,
            futex_seq: 0,
            machine,
            mem,
            size,
            code_chunk_insns,
            uid,
            gid,
            umask: 0o22,
            no_new_privs: false,
            thp_disable: false,
            program: None,
            itimer: None,
            cpu_ns: 0,
            cpu_itimer: [None; 2],
            children_cpu_ns: 0,
            children_peak: 0,
            pgid: proc::FIRST_PID,
            sid: proc::FIRST_PID,
            execed: false,
            execed_by: None,
            vforked: Vforked::No,
            lent: None,
            vfork_over: false,
            image: ArmuElfImage::default(),
            auxv: Vec::new(),
            psargs: Vec::new(),
            args: Rc::from(&b""[..]),
            env: Rc::from(&b""[..]),
            exe: Rc::from(&b""[..]),
            started_ns: 0,
            world: Default::default(),
            fault: None,
            brk_lo: 0,
            brk: 0,
            stack_lo: 0,
            maps: Vec::new(),
            vm: Default::default(),
            shared: Default::default(),
            shared_ro: Default::default(),
            filed: Default::default(),
            dontfork: Default::default(),
            wipefork: Default::default(),
            fds: Vec::new(),
            cwd: place::Place::new(h, b"/".to_vec(), true, false),
            sigactions: [[0; 32]; 65],
            after: After::Return,
            pending: 0,
            info: [[0; 3]; 65],
            tails: [None; 65],
            stopped: None,
            timers: Default::default(),
            sigevents: Default::default(),
            identity: Default::default(),
        }))
    }

    // The size of the stack of a program that starts now: the soft limit of the stack in whole pages, between one page and the default (an eighth of guest
    // memory, at most 8 MiB). The layer reserves the stack, which a kernel does not, so an unlimited or a larger limit must not take the address space of mmap and brk.
    pub(crate) fn stack_size(&self) -> u64 {
        (identity_state::stack(self) & !(PAGE - 1)).clamp(PAGE, default_stack_limit(self.size).max(PAGE))
    }

    // Load the program and interpreter, then build strings, auxv, envp, argv and argc down from the top. SP points at argc.
    // PIE starts at one sixteenth of memory, aligned to its largest segment. The interpreter goes below the stack.
    // A dynamic program starts in its interpreter, which uses AT_BASE, AT_PHDR and AT_ENTRY to link the program.
    pub(crate) fn exec(
        &mut self,
        elf: &dyn ElfSource,
        interp: Option<&dyn ElfSource>,
        argv: &[Vec<u8>],
        envp: &[Vec<u8>],
        execfn: Option<&[u8]>,
    ) -> Result<(), (i32, String)> {
        let top = GUEST_LO + self.size;
        let stack_size = self.stack_size();
        self.stack_lo = top - stack_size;
        let oops = |(code, why): (i32, &str)| (code, why.to_string());
        #[cfg(feature = "aarch32")]
        self.select_abi(elf, top)?;
        if !self.mem.reset(self.stack_lo, stack_size) {
            return Err((ARMU_ERR_NOMEM, "the page map of the core has no memory to take a shared page off it".to_string()));
        }
        // A failed reset leaves the old frames in place. Report that error before loading over them.
        if let Some((_, why)) = self.h.state().source.failure().filter(|_| self.mem.framed()) {
            return Err((ARMU_ERR_NOMEM, why));
        }
        let short = || (ARMU_ERR_UNMAPPED, "the program and its stack do not fit guest memory".to_string());
        self.maps.clear();
        self.vm.clear();
        self.shared.clear();
        self.shared_ro.clear();
        self.filed.clear();
        self.dontfork.clear();
        self.wipefork.clear();
        self.h.state().shared_maps.borrow_mut().release_process(self.pid);
        let mut loaded = [(0u64, 0u64); 2];
        let mut piece = vec![0; program::PIECE];
        let mut load = |this: &mut Proc, file: &dyn ElfSource, base: u64, slot: usize| {
            if this.mem.needs_load_mapping() {
                let image = armuser_elf::check_from(file, base).map_err(oops)?;
                if image.lo < this.lo() || image.hi > top {
                    return Err((ARMU_ERR_UNMAPPED, "PT_LOAD segment is outside guest memory".to_string()));
                }
                if !this.mem.prepare_load(image.lo, image.hi - image.lo) {
                    return Err((ARMU_ERR_NOMEM, "no memory for the frames of the program".to_string()));
                }
                loaded[slot] = (image.lo, image.hi);
            }
            armuser_elf::load_from(&this.core.elf_mem(), file, base, &mut piece).map_err(oops)
        };
        let mut interp_image = None;
        if let Some(file) = abi!(self, None, interp) {
            let base = interpreter_base(file, self.size, self.stack_lo).map_err(oops)?;
            let image = load(self, file, base, 0)?;
            // The area runs to the stack: the page or so between the end of the interpreter and the stack is no use to a mapping, and a kernel puts
            // the mappings that follow below the interpreter.
            self.maps.push((image.lo, self.stack_lo));
            self.filed.push((image.lo, page_up(image.hi)));
            let (lo, hi) = (image.lo & !(PAGE - 1), page_up(image.hi).min(self.stack_lo));
            if !self.mem.hold(lo, hi.saturating_sub(lo)) || !self.mem.take(hi, self.stack_lo - hi) {
                return Err(short());
            }
            interp_image = Some(image);
        }
        let low_end = self.maps.first().map_or(self.stack_lo, |m| m.0);
        let base = abi!(self, 0, program_base(elf, self.size).map_err(oops)?);
        self.image = crate::abi!(self, self.load_arm(elf, interp, &mut interp_image)?, load(self, elf, base, 1)?);
        abi!(self, (), self.filed.push((self.image.lo, page_up(self.image.hi))));
        let named: Rc<[u8]> = Rc::from(execfn.or_else(|| argv.first().map(|a| a.as_slice())).unwrap_or(b""));
        // The report reads the headers and the notes again: a source that fails now leaves a program without its mappings.
        let unread = || (ARMU_ERR_HOST, "the program could not be read".to_string());
        if let (Some(file), Some(i)) = (interp, interp_image) {
            let name = program::interpreter(elf).map_err(|()| unread())?.map(Rc::<[u8]>::from);
            self.map_image(file, i.base, name.as_ref()).map_err(|_| unread())?;
        }
        self.map_image(elf, self.image.base, Some(&named).filter(|n| !n.is_empty())).map_err(|_| unread())?;
        self.mem.hide_all();
        let name = execfn.or_else(|| argv.first().map(|a| a.as_slice())).unwrap_or(b"");
        let base_name = name.rsplit(|&c| c == b'/').next().unwrap_or(b"");
        self.th.comm = [0; 16];
        for (d, s) in self.th.comm.iter_mut().take(15).zip(base_name) {
            *d = *s;
        }
        self.brk_lo = self.image.hi;
        self.brk = self.image.hi;
        if self.brk_lo > low_end {
            return Err((ARMU_ERR_UNMAPPED, "the image leaves no room for the stack".to_string()));
        }
        let lo = self.image.lo & !(PAGE - 1);
        let stack = if self.mem.fresh() {
            self.mem.free_bytes() >= stack_size && self.mem.hold(self.stack_lo, stack_size)
        } else {
            self.mem.take(self.stack_lo, stack_size)
        };
        if !abi!(self, true, self.mem.hold(lo, page_up(self.image.hi).saturating_sub(lo))) || !stack {
            return Err(short());
        }
        for (lo, hi) in loaded {
            self.mem.load_done(lo, hi.saturating_sub(lo));
        }
        #[cfg(feature = "aarch32")]
        self.mem.protect(self.stack_lo, top, if self.image.exec_stack != 0 { 7 } else { 3 });
        self.mem.started();

        let mut sp = top;
        let mut ok = true;
        let stack_lo = self.stack_lo;
        // Puts data below what is on the stack, at a multiple of align.
        let mut push = |this: &mut Proc, data: &[u8], align: u64| -> u64 {
            let len = data.len() as u64;
            if sp - stack_lo < len.saturating_add(4096) {
                ok = false;
                return sp;
            }
            sp = (sp - len) & !(align - 1);
            if this.mem.write(sp, data).is_none() {
                ok = false;
            }
            sp
        };
        let mut random = [0u8; 16];
        if self.h.random(&mut random) < 0 {
            return Err((ARMU_ERR_ARG, "the host has no random bytes for AT_RANDOM".to_string()));
        }
        // The order of Linux, from the top: eight zero bytes, the name of the program, the strings of envp and of argv (ascending from argv[0], one
        // after the other), then below a multiple of 16 the platform and the random bytes.
        push(self, &[0; 8], 1);
        let string = |a: &[u8]| {
            let mut z = a.to_vec();
            z.push(0);
            z
        };
        let at_execfn = push(self, &string(name), 1);
        let mut envs: Vec<u64> = envp.iter().rev().map(|e| push(self, &string(e), 1)).collect();
        envs.reverse();
        let mut args: Vec<u64> = argv.iter().rev().map(|a| push(self, &string(a), 1)).collect();
        args.reverse();
        push(self, &[], 16);
        let at_platform = push(self, abi!(self, b"v8l\0", b"aarch64\0"), 1);
        let at_random = push(self, &random, 1);
        let mut words: Vec<u64> = [argv.len() as u64].into_iter().chain(args).chain([0]).chain(envs).chain([0]).collect();
        // The hwcaps are the core's answer for this engine (armu_engine_hwcaps), which comes from the feature table that also fills the ID registers, less the
        // bits absent from the reported release. The arm64 compat auxv also omits VFPD32 (bit 19), even with all 32 D registers available.
        let (all, all2) = self.core.hwcaps();
        let (hwcap, hwcap2) = abi!(self, (all & !(1 << 19), all2), table::visible_hwcaps(all, all2));
        let aux: [[u64; 2]; 19] = [
            [AT_PHDR, self.image.phdr],
            [AT_PHENT, self.image.phent as u64],
            [AT_PHNUM, self.image.phnum as u64],
            [AT_PAGESZ, PAGE],
            [AT_BASE, interp_image.map_or(0, |i| i.base)],
            [AT_FLAGS, 0],
            [AT_ENTRY, self.image.entry],
            [AT_UID, identity_state::creds(self)[0].real as u64],
            [AT_EUID, self.uid as u64],
            [AT_GID, identity_state::creds(self)[1].real as u64],
            [AT_EGID, self.gid as u64],
            [AT_PLATFORM, at_platform],
            [AT_HWCAP, hwcap],
            [AT_CLKTCK, 100],
            [AT_SECURE, u64::from(identity_state::secure(self))],
            [AT_RANDOM, at_random],
            [AT_HWCAP2, hwcap2],
            [AT_EXECFN, at_execfn],
            [AT_NULL, 0],
        ];
        for a in aux {
            words.push(a[0]);
            words.push(a[1]);
        }
        self.auxv = aux.iter().flatten().flat_map(|w| arm_only!(w.to_le_bytes().into_iter().take(abi!(self, 4, 8)), w.to_le_bytes())).collect();
        self.psargs = argv.iter().map(|a| a.as_slice()).collect::<Vec<_>>().join(&b' ');
        self.psargs.truncate(80);
        let terminated = |strings: &[Vec<u8>]| -> Rc<[u8]> { strings.iter().flat_map(|s| s.iter().copied().chain([0])).collect::<Vec<u8>>().into() };
        (self.args, self.env) = (terminated(argv), terminated(envp));
        self.exe = if execfn.is_none() { self.exe_of_name(elf.size()) } else { Rc::from(&b""[..]) };
        // AAPCS64: sp is a multiple of 16 at the entry point. The table is not bounded by the strings pushed above (each one takes a byte, its word 8), so
        // the subtraction can run out of stack.
        let no_room = || (ARMU_ERR_UNMAPPED, "the arguments and the environment do not fit on the stack".to_string());
        let table = (words.len() as u64).saturating_mul(abi!(self, 4, 8));
        let sp = sp.checked_sub(table).map(|s| s & !15).filter(|&s| ok && s >= self.stack_lo + 4096).ok_or_else(no_room)?;
        let mut bytes = Vec::with_capacity(words.len() * 8);
        for w in &words {
            abi!(self, bytes.extend_from_slice(&(*w as u32).to_le_bytes()), bytes.extend_from_slice(&w.to_le_bytes()));
        }
        self.mem.write(sp, &bytes).ok_or_else(no_room)?;
        crate::abi!(self, self.core.update_arm(|s| s.r[13] = sp as u32), self.core.set_sp(sp));
        crate::abi!(self, (), self.core.set_pc(interp_image.map_or(self.image.entry, |i| i.entry)));
        self.record_loader_touches();
        Ok(())
    }
}

// Instructions a thread runs without a system call, and system calls it makes, before the next thread gets its turn.
const SLICE: u64 = 1 << 20;
// The board of a run: its workers run the cpus of its threads (board.rs).
type RunBoard = board::Board<guest::Lent>;
// armu_linux_config.processors above this is refused: sched_getaffinity answers one word of mask.
const MAX_PROCESSORS: u32 = 64;
// Instructions a thread is given after a system call. The core does not say how many instructions it ran before an event, so a step charges what
// it gave: a thread that makes a call after a few instructions is charged this, one that computes gets twice as much each time and is charged at
// most twice what it ran.
const FIRST_STRETCH: u64 = 128;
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

impl ArmuLinux {
    // Gives the turn to the next thread: of the same process, or the first one of the next process.
    pub(crate) fn next(&mut self) {
        self.calls = 0;
        self.stretch = FIRST_STRETCH;
        self.turn_ran = 0;
        self.stretch_left = 0;
        if let Some(p) = self.procs.get_mut(self.cur) {
            p.th.slice_rest = 0;
        }
        if self.procs.get_mut(self.cur).is_some_and(|p| p.rotate()) {
            return;
        }
        self.cur = if self.cur + 1 < self.procs.len() { self.cur + 1 } else { 0 };
    }

    // The scheduler: the threads of all processes take turns on the one host thread. A thread runs until it waits (a futex, a sleep, an empty or a full
    // pipe, a child that has not exited, the host), until its slice ends, or until it exits. A thread in a call that runs again (Wait::Retry, Wait::Poll)
    // runs it at its next turn; a parked thread (a futex, a sleep) runs when its wait has ended.
    // A step with a budget returns within it whatever the guest does, because no iteration of this loop is free: it is charged the instructions it
    // gave a thread, and ARMU_LINUX_CALL_COST for a system call, a fault, a signal acted on and the turn of a parked or held thread; a host call
    // ends the step (StepBound of proofs/sched). With workers, the turn of a thread that a worker runs is not charged: it passes, and the stepping
    // thread blocks for a post when every thread runs or waits, and each slice out holds what it was given until it ends (workers.rs).
    fn run(&mut self, budget: u64) -> u32 {
        let mut used = 0u64;
        #[cfg(armuser_sched_trace)]
        self.trace_step(budget);
        let r = self.steps(budget, &mut used);
        #[cfg(armuser_sched_trace)]
        self.trace_close(used);
        // No guest code runs between two steps: what the workers hand back is handled in the next step. A step that ends at its budget holds
        // the slices it handed out, and lets them run out; any other end stops them. Either way it is then charged what they ran (workers.rs).
        let drained = r == ARMU_LINUX_YIELD && budget != 0 && used >= budget;
        if drained {
            self.drain();
        } else {
            self.quiesce();
        }
        self.take_refund(&mut used);
        #[cfg(armuser_sched_trace)]
        self.trace(trace::STEP_END, &[r]);
        self.charged = used;
        r
    }

    fn steps(&mut self, budget: u64, used: &mut u64) -> u32 {
        let mut floor = self.state.source.resident_pages();
        while self.result == 0 {
            #[cfg(armuser_sched_trace)]
            self.trace_close(*used);
            // The step that just ended could not begin: contents it needs are not at hand (linux.h, "Fetch"). Nothing of it was done, so
            // the run is where it was before the step, and the embedder is asked.
            if self.state.source.fetch.wanting() {
                self.state.source.fetch.publish();
                return ARMU_LINUX_FETCH;
            }
            // After such a return the thread that asked repeats its step before anything else happens: no timer is looked at, no signal
            // acted on and no other thread run in between, so the turns are those of a run whose contents were at hand.
            if std::mem::take(&mut self.again) {
                if let Some(r) = self.turn(budget, used) {
                    return r;
                }
                continue;
            }
            if std::mem::take(&mut self.paused) {
                return ARMU_LINUX_WAIT;
            }
            self.collect();
            self.take_refund(used);
            // Slices out hold what they were given until they end: the step lets them end, and is charged what they ran, before it decides.
            if budget != 0 && *used >= budget && self.lent != 0 {
                self.drain();
                self.take_refund(used);
            }
            if budget != 0 && *used >= budget {
                return ARMU_LINUX_YIELD;
            }
            self.check();
            // A write the layer made for a process after its call was dispatched, or outside a call (the status of wait4, a tid word of clone or of
            // a thread that exits, the frame of a signal), went to a page of a lazy area that had no memory when none was free: the process dies
            // here, before any of its threads runs again, as it does when the call itself wrote there (syscall).
            if let Some(at) = self.procs.iter().position(|p| p.mem.is_short()) {
                self.out_of_memory(at);
                *used = used.saturating_add(ARMU_LINUX_CALL_COST);
                continue;
            }
            // The page source did not give a page that a call or the layer needed: whatever the call answered, no thread runs on it.
            if self.stop_for_source() {
                break;
            }
            // Between two stretches, so that no thread inside a stretch or a call loses a page.
            if self.evict_in_step(&mut floor) {
                return ARMU_LINUX_YIELD;
            }
            // A timer is looked at between two stretches, which are never longer than a slice, so that a program that computes while it waits for
            // a signal gets it.
            if self.procs.iter().any(|p| p.itimer.is_some() || timers_state::armed(p)) {
                let now = self.procs.first().map_or(-1, |p| p.h.clock(host::ARMU_HOST_CLOCK_MONOTONIC));
                self.fire_timers(now);
            }
            if self.cur >= self.procs.len() {
                self.cur = 0;
            }
            let Some(wait) = self.procs.get(self.cur).map(|p| p.th.wait) else { continue };
            #[cfg(armuser_sched_trace)]
            self.trace_begin(*used);
            if self.worker_turn(used) {
                continue;
            }
            if matches!(wait, Wait::Futex { .. } | Wait::Sleep { .. } | Wait::Vfork { .. }) {
                self.unpark();
                *used = used.saturating_add(ARMU_LINUX_CALL_COST);
                continue;
            }
            let wait = match wait {
                // A thread the embedder holds in a host call: its turn passes, charged like that of any waiting thread.
                Wait::Hostcall { held: true } => {
                    self.held_turn();
                    *used = used.saturating_add(ARMU_LINUX_CALL_COST);
                    continue;
                }
                Wait::Hostcall { held: false } => {
                    if let Some(p) = self.procs.get_mut(self.cur) {
                        #[cfg(feature = "aarch32")]
                        p.th.finish_arm_hostcall(); // Commit the answer before delivering pending signals.
                        p.th.wait = Wait::None;
                    }
                    Wait::None
                }
                other => other,
            };
            // A signal is acted on when its thread is about to run. A thread inside a call that runs again tries the call first.
            if wait == Wait::None && self.deliver() {
                #[cfg(armuser_sched_trace)]
                self.trace(trace::DELIVER, &[]);
                *used = used.saturating_add(ARMU_LINUX_CALL_COST);
                continue;
            }
            if let Some(r) = self.turn(budget, used) {
                return r;
            }
        }
        self.result
    }

    // Before a thread of the current process runs: a store through another process's engine drops no decoded code of this one, so what may be
    // executed of its shared memory is decoded again when another process ran since it did.
    pub(crate) fn drop_stale_code(&mut self) {
        let Some(p) = self.procs.get(self.cur) else { return };
        if std::mem::replace(&mut self.ran_pid, p.pid) != p.pid {
            for (addr, n) in p.mem.shared_code() {
                p.core.invalidate(addr, n);
            }
        }
    }

    // One stretch of the current thread, and what its end asks of the layer: a system call, a fault, the end of its slice. Some when the
    // step returns.
    #[inline(always)]
    fn turn(&mut self, budget: u64, used: &mut u64) -> Option<u32> {
        if self.dispatches() {
            self.dispatch(budget, used);
            return None;
        }
        let core = self.procs.get(self.cur).map(|p| p.core)?;
        self.drop_stale_code();
        if let Some(p) = self.procs.get_mut(self.cur) {
            p.th.slice_rest = 0;
        }
        let stretch = if self.stretch_left != 0 { self.stretch_left } else { self.stretch.clamp(FIRST_STRETCH, SLICE) };
        let given = if budget != 0 { stretch.min(budget - *used) } else { stretch };
        let slice = if self.profile { given.min(self.procs.get(self.cur).map_or(u64::MAX, |p| p.profile_left())) } else { given };
        let cut_by_profile = slice < given;
        // Charge host monotonic time inside the core, excluding waits.
        let began = self.procs.get(self.cur).map_or(-1, |p| p.h.clock(host::ARMU_HOST_CLOCK_MONOTONIC));
        let ran = core.run(slice, self.exact);
        *used = used.saturating_add(slice);
        let mut spent = 0;
        if let Some(p) = self.procs.get_mut(self.cur) {
            spent = u64::try_from(p.h.clock(host::ARMU_HOST_CLOCK_MONOTONIC).saturating_sub(began)).unwrap_or(0);
            if began >= 0 {
                p.cpu_ns = p.cpu_ns.saturating_add(spent);
                p.h.state().ran_ns.set(p.h.state().ran_ns.get().saturating_add(spent));
                p.th.cpu_ns = p.th.cpu_ns.saturating_add(spent);
                p.fire_cpu_timers();
            }
        }
        #[cfg(armuser_sched_trace)]
        {
            let code = match &ran {
                Ok(ev) => trace::end_code(armuser_core::ffi::ARMU_OK, ev),
                Err(r) => trace::end_code(*r, &armuser_core::ffi::RawEvent::default()),
            };
            let words = trace::call_words(code, arm_only!(self.trace_call(code, &ran), core));
            self.trace(trace::TURN, &words[..3]);
        }
        let ev = match ran {
            Ok(ev) => ev,
            Err(r) => {
                let why = format!("core: {}", guest::strerror(r));
                self.stop(ARMU_STOP_INTERNAL, &why);
                return None;
            }
        };
        if self.profile {
            if let Some(p) = self.procs.get_mut(self.cur) {
                p.profile_ran(ev.ran, if began >= 0 { spent } else { 0 });
            }
        }
        match ev.kind {
            ARMU_EV_SYSCALL => {
                *used = used.saturating_add(ARMU_LINUX_CALL_COST);
                self.stretch = FIRST_STRETCH;
                self.turn_ran = 0;
                self.stretch_left = 0;
                // Private ARM helper traps never enter the syscall table.
                arm_only!(self.svc_entry(&ev), self.syscall())
            }
            ARMU_EV_YIELD => {
                self.waiting = 0;
                // A stretch that ran to its end is followed by one twice as long for the same thread, until the thread has had a slice.
                if ev.code == ARMU_YIELD_BUDGET {
                    if self.exact {
                        self.turn_ran = self.turn_ran.saturating_add(slice);
                        // A stretch the step's budget cut short is run to its end by the next step before anything else happens (the core
                        // ran exactly `slice` instructions), and the turn is judged at the end of a stretch, as it is when no budget cuts one.
                        if slice == stretch {
                            self.stretch = self.stretch.clamp(FIRST_STRETCH, SLICE).saturating_mul(2);
                            self.stretch_left = 0;
                        } else {
                            self.stretch_left = stretch - slice;
                        }
                        if self.stretch_left != 0 || self.turn_ran < SLICE {
                            return None;
                        }
                    } else if cut_by_profile && ev.ran < stretch {
                        self.turn_ran = self.turn_ran.saturating_add(ev.ran);
                        self.stretch_left = stretch - ev.ran;
                        return None;
                    } else {
                        // A stretch the step's budget cut short does not double, and counts only for what it ran: the turn is judged by
                        // turn_ran, so that a thread stepped in small budgets still loses it.
                        self.turn_ran = self.turn_ran.saturating_add(if cut_by_profile { stretch } else { slice });
                        if slice == stretch || cut_by_profile {
                            self.stretch = self.stretch.clamp(FIRST_STRETCH, SLICE).saturating_mul(2);
                        }
                        self.stretch_left = 0;
                        if self.turn_ran < SLICE {
                            return None;
                        }
                    }
                }
                // The end of a slice is the one way a thread loses its turn with its exclusive monitor still set (a system call and a fault
                // clear it in the core). The monitor compares values (cpu.h), so a store-exclusive would succeed after the other threads of
                // the process changed the word and stored the old value back. A kernel clears the monitor when it switches threads; a
                // thread alone keeps it, so that a host that steps it completes a load and store exclusive loop.
                if self.procs.get(self.cur).is_some_and(|p| p.threads() > 1) {
                    core.clear_exclusive();
                }
                self.next();
                if ev.code != ARMU_YIELD_BUDGET {
                    return Some(ARMU_LINUX_YIELD);
                }
            }
            // A kernel's trampoline lies in the vDSO, which can be executed. The layer's lies in the signal frame, on a stack that may not be,
            // so the layer makes its call.
            ARMU_EV_FAULT if arm_only!(core.native() && self.at_trampoline(&ev, core), self.at_trampoline(&ev, core)) => {
                *used = used.saturating_add(ARMU_LINUX_CALL_COST);
                self.stretch = FIRST_STRETCH;
                self.turn_ran = 0;
                self.stretch_left = 0;
                core.set_x(8, NR_RT_SIGRETURN);
                core.set_pc(core.pc().wrapping_add(8));
                self.syscall();
                // A call that is made again starts at the fetch of the trampoline: the fetch of its svc is denied too, and is not taken for one.
                if self.again {
                    core.set_pc(core.pc().wrapping_sub(4));
                }
            }
            // A page without a frame (a run that has a page source) is handled where the first touch of a lazy page is, and is no fault
            // of the guest unless no mapping holds the page.
            ARMU_EV_FAULT | ARMU_EV_NO_FRAME => {
                *used = used.saturating_add(ARMU_LINUX_CALL_COST);
                let before = (self.stretch, self.stretch_left);
                self.stretch = FIRST_STRETCH;
                self.stretch_left = 0;
                // A fault that the same thread goes on after (a read of the counter that is answered, the first touch of a page, a handler
                // that is entered) is part of its turn, and counts for what the step was charged: a thread that faults more often than its
                // slice is long would otherwise keep the turn for ever, and the thread that would end its loop would never run.
                if self.fault(&ev, core) {
                    // With exact_budget the stretch is charged whole, not the piece this step ran: the pieces of a cut stretch add up to the
                    // stretch (a cut piece adds its slice in the yield arm, the piece with the fault what was left), whatever the steps are.
                    let charged = if self.exact { stretch } else { slice };
                    self.turn_ran = self.turn_ran.saturating_add(charged).saturating_add(ARMU_LINUX_CALL_COST);
                    if self.turn_ran >= SLICE {
                        // A page that came in left the exclusive monitor set, as the end of a stretch does: a thread that loses its
                        // turn here loses the monitor, as below.
                        if ev.kind == ARMU_EV_NO_FRAME && self.procs.get(self.cur).is_some_and(|p| p.threads() > 1) {
                            core.clear_exclusive();
                        }
                        self.next();
                    }
                } else if self.state.source.fetch.wanting() {
                    // The instruction, or the frame of the handler of its fault, needs contents that are not at hand: the instruction has
                    // changed nothing (cpu.h, ARMU_EV_NO_FRAME) and runs again in the same stretch of the same turn.
                    (self.stretch, self.stretch_left) = before;
                    self.again = true;
                } else {
                    self.turn_ran = 0;
                }
            }
            // The step ends here, so this charge does not keep the step within its budget: it is what armu_linux_charged reports, the cost of a
            // system call. The stretch ended early, as at a system call: with exact_budget nothing of it is left for the next step.
            ARMU_EV_HOSTCALL => {
                *used = used.saturating_add(ARMU_LINUX_CALL_COST);
                self.stretch = FIRST_STRETCH;
                self.turn_ran = 0;
                self.stretch_left = 0;
                self.enter_hostcall(ev.addr);
                return Some(ARMU_LINUX_HOSTCALL);
            }
            k => {
                self.stop(ARMU_STOP_INTERNAL, &format!("core: unexpected event {}", k));
            }
        }
        None
    }

    // Whether the fault is a fetch that the protection denies of the trampoline of a signal frame.
    fn at_trampoline(&self, ev: &armuser_core::ffi::RawEvent, core: Core) -> bool {
        use armuser_core::ffi::{ARMU_FAULT_FETCH, ARMU_FAULT_PROT};
        ev.code & (0xff | ARMU_FAULT_PROT) == ARMU_FAULT_FETCH | ARMU_FAULT_PROT
            && self.procs.get(self.cur).is_some_and(|p| p.at_trampoline(core.pc()))
    }

    // The turn of a parked thread. A wait that ended (a wake, the deadline) returns its result and the thread runs at once; a signal interrupts the
    // wait; otherwise the turn passes.
    fn unpark(&mut self) {
        let Some(p) = self.procs.get_mut(self.cur) else { return };
        let mut done = p.th.done.take();
        if let (None, Some(deadline)) = (done, p.th.deadline) {
            let now = p.h.clock(host::ARMU_HOST_CLOCK_MONOTONIC);
            if now < 0 || now >= deadline {
                done = Some(p.th.timed_out());
            }
        }
        if let Some(r) = done {
            p.th.wait = Wait::None;
            p.th.deadline = None;
            crate::abi!(p, p.resume_svc(), p.core.set_pc(p.core.pc().wrapping_add(4)));
            crate::abi!(p, p.complete_call(r), p.core.set_x(0, r as u64));
            self.waiting = 0;
            return;
        }
        if self.vfork_wait_turn() {
            return;
        }
        self.pass(false);
    }

    // The signals of a thread that waits for the child of a vfork: one that ends the process ends it, as a kernel's wait for the child is killable, and
    // any other waits until the thread goes on, since a handler would run on the space the child has. Any other thread: its signals are delivered. True
    // when the turn is over.
    fn vfork_wait_turn(&mut self) -> bool {
        let Some(p) = self.procs.get(self.cur) else { return false };
        if matches!(p.th.wait, Wait::Vfork { .. }) {
            let Some(sig) = p.fatal_pending() else { return false };
            self.exit(self.cur, sig as i32);
            self.waiting = 0;
            return true;
        }
        if self.deliver() {
            self.waiting = 0;
            return true;
        }
        false
    }

    // The current thread still waits and gives its turn away. moved says that the call made progress before it waited again. When every thread of the
    // run has waited in a row, nothing inside the run can end a wait any more (idle).
    fn pass(&mut self, moved: bool) {
        // armu_linux_notify came since the last turn that was counted: the count starts again (FixNotify of proofs/sched). The count is read
        // nowhere but here, so taking the mark here is the reset at the moment of the call.
        if self.state.notified.take() {
            self.waiting = 0;
        }
        self.waiting = if moved { 1 } else { self.waiting.saturating_add(1) };
        // A thread on a worker can end any wait: the run is not idle while one is out (workers.rs).
        if self.waiting >= self.threads() && self.lent_out() {
            self.waiting = self.threads();
        } else if self.waiting >= self.threads() {
            self.idle();
            if self.result != 0 {
                return;
            }
        }
        self.next();
    }

    // The real-time timers whose time has come send SIGALRM to their processes. A timer with an interval is due again at the next multiple of the
    // interval after now, counted from the time it was due and not from the time the scheduler looked, so that the period does not drift; the
    // periods a late look swallowed are one signal. The timers of calls/timers_state.rs are told when theirs has come.
    fn fire_timers(&mut self, now: i64) {
        for p in self.procs.iter_mut() {
            if timers_state::next(p).is_some_and(|at| at <= now) {
                timers_state::fire(p, now);
                self.waiting = 0;
            }
            let Some((at, interval)) = p.itimer else { continue };
            if at > now {
                continue;
            }
            p.post_user(14, 0x80, 0, 0); // SIGALRM, SI_KERNEL: no sender, so no pid and no user
            self.waiting = 0;
            p.itimer = if interval > 0 {
                Some((at.saturating_add((now.saturating_sub(at) / interval).saturating_add(1).saturating_mul(interval)), interval))
            } else {
                None
            };
        }
    }

    // The step returns ARMU_LINUX_WAIT: every thread waits, for ns nanoseconds at least (-1: for the host alone). The count of waiting turns starts
    // again, so that the next step asks every thread again before it reports the same (FixWaitReset of proofs/sched).
    fn pause(&mut self, ns: i64) {
        self.timeout_ns = ns;
        self.paused = true;
        self.waiting = 0;
    }

    // Every thread waits. If a wait has a deadline, the host sleeps until the earliest one and that wait ends; the layer takes the time as passed
    // whatever the clock then reads, so a clock that stands still cannot hold the run. A host that does not sleep (ARMU_ERRNO_EAGAIN) gets the step back
    // and calls again when it chooses: the deadlines are then judged by its clock. Without a deadline the step returns when the host can end a
    // wait, and otherwise the run stops as a deadlock.
    fn idle(&mut self) {
        // A thread that waits for events with a deadline (ppoll) counts as parked here: the wait ends at the deadline whatever the clock reads.
        let parked = |t: &Thread| (t.parked() || (t.wait == Wait::Poll && t.deadline.is_some())) && t.done.is_none();
        let waits = self.procs.iter().flat_map(|p| p.each_thread()).filter(|t| parked(t)).filter_map(|t| t.deadline).min();
        let timers = self.procs.iter().filter_map(|p| timers_state::next(p)).min();
        let first = [waits, self.procs.iter().filter_map(|p| p.itimer.map(|t| t.0)).min(), timers].into_iter().flatten().min();
        let Some(first) = first else {
            // WaitSound of proofs/sched: a thread asked the host, which had nothing, and no notify has come since the count of waiting turns began.
            // A thread held in a host call waits for the embedder, which is the host as well.
            // With armu_linux_set_wait_for_signal the embedder is that host too: a signal of its own can end what nothing else does.
            if self.wait_for_signal
                || self.procs.iter().flat_map(|p| p.each_thread()).any(|t| (t.wait != Wait::None && t.done.is_none() && t.host) || t.in_hostcall())
            {
                return self.pause(-1);
            }
            // DeadlockSound of proofs/sched: the turns counted are those of every thread, and each one is inside a wait that nothing has ended.
            // A thread that waits for the child of a vfork acts on no signal but one that ends the process (vfork_wait_turn), which is not here.
            // The model has no vfork.
            debug_assert!(self.procs.iter().all(|p| p.each_thread().all(|t| t.wait != Wait::None
                && t.done.is_none()
                && (matches!(t.wait, Wait::Vfork { .. }) || (t.pending | p.pending) & !t.sigmask == 0))));
            // Name the calls that are actually waiting.
            let mut names: Vec<&str> = self
                .procs
                .iter()
                .flat_map(|p| p.each_thread())
                .filter_map(|t| arm_only!(entry::wait_name(t), syscall::syscall_name(t.core.x(8))))
                .collect();
            names.sort_unstable();
            names.dedup();
            return self.stop(
                ARMU_STOP_DEADLOCK,
                &format!("deadlock: every thread waits in a system call that nothing in the run can end: {}", names.join(", ")),
            );
        };
        // A deadline at the largest time is a wait that asked for longer than the clock can count (a sleep of 2^63 ns): no time ends it, and the
        // host is not asked to sleep through the end of its clock. The step returns as one that waits for the host alone.
        if first == i64::MAX {
            return self.pause(-1);
        }
        let Some(h) = self.procs.first().map(|p| p.h) else { return };
        let now = h.clock(host::ARMU_HOST_CLOCK_MONOTONIC);
        if now >= 0 && first > now {
            match h.sleep(first - now) {
                r if r == -ARMU_ERRNO_EAGAIN => return self.pause(first - now),
                r if r < 0 => return self.stop(ARMU_STOP_HOST, "the host could not sleep until the next deadline"),
                _ => {}
            }
        }
        for t in self.procs.iter_mut().flat_map(|p| p.each_thread_mut()) {
            if parked(t) && t.deadline.is_some_and(|d| d <= first) {
                t.done = Some(t.timed_out());
            }
        }
        self.fire_timers(first);
        self.waiting = 0;
    }

    // Resolve restartable memory faults and counter reads. Force synchronous signals even when blocked or ignored.
    fn fault(&mut self, ev: &armuser_core::ffi::RawEvent, core: Core) -> bool {
        use armuser_core::ffi::{
            ARMU_FAULT_ALIGN, ARMU_FAULT_BRK, ARMU_FAULT_FETCH, ARMU_FAULT_PROT, ARMU_FAULT_READ, ARMU_FAULT_SYSREG, ARMU_FAULT_UNDEFINED,
            ARMU_FAULT_WRITE,
        };
        let kind = ev.code & 0xff;
        // The core leaves its text alone for a page without a frame: if the access turns out to be a fault, it is named as the core names it.
        let no_frame = ev.kind == armuser_core::ffi::ARMU_EV_NO_FRAME;
        let (pc, text) = match (no_frame, kind) {
            (false, _) => (core.pc(), arm_only!(core.fault_text(ev), core.event_text())),
            (true, ARMU_FAULT_FETCH) => (core.pc(), "instruction fetch outside mapped memory".to_string()),
            (true, ARMU_FAULT_WRITE) => (core.pc(), "data write".to_string()),
            (true, _) => (core.pc(), "data read".to_string()),
        };
        // The counter of the processor: Linux lets a program read the frequency and the virtual counter, and the core has no clock to answer with. The
        // counter counts nanoseconds of the monotonic clock of the host, and the frequency says so.
        #[cfg(feature = "aarch32")]
        if kind == ARMU_FAULT_SYSREG && self.procs.get(self.cur).is_some_and(|p| p.mem.is_arm()) {
            let thumb = self.procs.get(self.cur).and_then(|p| p.core.arm()).is_some_and(|s| s.cpsr() & 32 != 0);
            let word = if thumb { ev.insn.rotate_left(16) } else { ev.insn };
            let (low, high, now) =
                (word >> 12 & 15, word >> 16 & 15, self.procs.get(self.cur).map_or(-1, |p| p.h.clock(host::ARMU_HOST_CLOCK_MONOTONIC)));
            let counter = match word & 0x0ff0_0fff {
                0x0e10_0f10 if word >> 16 & 15 == 14 => Some((1_000_000_000u64, false)),
                0x0c50_0f1e if now >= 0 => Some((now as u64, true)),
                _ => None,
            };
            if let (Some((value, wide)), Some(p)) = (counter, self.procs.get_mut(self.cur)) {
                p.core.update_arm(|s| {
                    s.r[low as usize] = value as u32;
                    if wide {
                        s.r[high as usize] = (value >> 32) as u32;
                    }
                    s.step_over(ev.reserved[1] as u32);
                });
                self.waiting = 0;
                return true;
            }
            // The counters are the only registers a 32-bit program's mrc or mrrc reaches this way.
            self.stop(ARMU_STOP_HOST, "the host has no monotonic clock for the counter");
            return false;
        }
        if kind == ARMU_FAULT_SYSREG {
            let (reg, rt) = (ev.insn & 0xffff_ffe0, (ev.insn & 31) as usize);
            let now = self.procs.get(self.cur).map_or(-1, |p| p.h.clock(host::ARMU_HOST_CLOCK_MONOTONIC));
            if reg == 0xd53b_e040 && now < 0 {
                self.stop(ARMU_STOP_HOST, "the host has no monotonic clock for the counter");
                return false;
            }
            let value = match reg {
                0xd53b_e000 => Some(1_000_000_000), // mrs Xt, CNTFRQ_EL0
                0xd53b_e040 => Some(now as u64),    // mrs Xt, CNTVCT_EL0
                _ => None,
            };
            if let (Some(v), Some(p)) = (value, self.procs.get_mut(self.cur)) {
                if rt != 31 {
                    p.core.set_x(rt, v);
                }
                p.core.set_pc(pc.wrapping_add(4));
                self.waiting = 0;
                return true;
            }
        }
        // An address with bit 55 clear ignores its top byte (cpu.h), and Linux reports it without the tag.
        let addr = if ev.addr >> 55 & 1 == 0 { ev.addr & 0x00ff_ffff_ffff_ffff } else { ev.addr };
        // The first store to a page of a shared mapping of a file: the page gets dirty and the instruction runs again.
        if kind == ARMU_FAULT_WRITE && ev.code & ARMU_FAULT_PROT != 0 {
            if let Some(true) = self.procs.get_mut(self.cur).map(|p| p.first_store(addr, (ev.size as u64).max(1))) {
                if self.procs.get(self.cur).is_some_and(|p| p.mem.is_short()) {
                    self.out_of_memory(self.cur);
                    return false;
                }
                self.waiting = 0;
                return true;
            }
        }
        // The first access to a page of a lazy area: the page gets memory and the instruction runs again. When the process already holds all
        // the memory it may, it is killed, as a kernel kills a process that touches more than its limit.
        // The page of a shared object that lies wholly beyond the object's size.
        let mut beyond = None;
        if matches!(kind, ARMU_FAULT_READ | ARMU_FAULT_WRITE | ARMU_FAULT_FETCH)
            && ev.code & ARMU_FAULT_PROT == 0
            && !(kind == ARMU_FAULT_FETCH && ev.size == 0)
        {
            let (at, n) = if kind == ARMU_FAULT_FETCH && arm_only!(core.native(), true) { (pc, 4) } else { (addr, (ev.size as u64).max(1)) };
            let touched = self.procs.get_mut(self.cur).map(|p| {
                if !p.mem.framed() {
                    return p.mem.touch(at, n);
                }
                // The instruction has changed nothing and runs again: a page the source does not have at hand is asked for (fetch.rs).
                let fetch = &p.h.state().source.fetch;
                fetch.naming(p.pid);
                // The instruction runs again: with a resident limit the page it is in is one of the pages the step keeps.
                if fetch.keeps.get() && kind != ARMU_FAULT_FETCH {
                    p.mem.name(pc, 4);
                }
                let did = p.mem.touch(at, n);
                fetch.over();
                did
            });
            match touched {
                Some(guest::Touch::Fetch) => {
                    // A page of a shared file that the host has to fetch is asked for as the file of a call is (fetch.rs).
                    if let Some(p) = self.procs.get(self.cur) {
                        let fetch = &p.h.state().source.fetch;
                        if let Some((want, path)) = fetch.take_file() {
                            fetch.want_file(want, path, p.pid);
                        }
                    }
                    return false;
                }
                Some(guest::Touch::Mapped) => {
                    self.waiting = 0;
                    if let Some(p) = self.procs.get_mut(self.cur).filter(|p| p.mem.recording()) {
                        p.record_touches(touch::KIND_INSN, None);
                    }
                    return true;
                }
                Some(guest::Touch::Short) => {
                    self.out_of_memory(self.cur);
                    return false;
                }
                Some(guest::Touch::Failed) => {
                    self.stop_for_source();
                    return false;
                }
                // As on a kernel, an access that the protection denies is SIGSEGV past the end of a file too.
                Some(guest::Touch::Beyond(page)) if self.procs.get(self.cur).is_some_and(|p| p.mem.shown_allows(page, kind)) => {
                    // A file that a restore could not open again has no page to give: that is no fault of the guest.
                    if let Some(why) = self.state.stale.take() {
                        self.stop(ARMU_STOP_UNIMPLEMENTED, why);
                        return false;
                    }
                    beyond = Some(page);
                }
                _ => {}
            }
            if self.procs.get_mut(self.cur).is_some_and(|p| p.grow_down(at)) {
                self.waiting = 0;
                return true;
            }
        }
        // What follows is a fault, which clears the exclusive monitor in the core; the event of a page without a frame kept it.
        if no_frame {
            core.clear_exclusive();
        }
        // A fault at an address that a mapping holds is one of permission, as from a kernel: a page of a reservation that mprotect has not opened,
        // which is on no page map while first touches are recorded.
        let (at, n) = if kind == ARMU_FAULT_FETCH && arm_only!(core.native(), true) { (pc, 4) } else { (addr, (ev.size as u64).max(1)) };
        let held = matches!(kind, ARMU_FAULT_READ | ARMU_FAULT_WRITE | ARMU_FAULT_FETCH)
            && self.procs.get(self.cur).is_some_and(|p| at.checked_add(n).is_some_and(|end| p.mapped(at & !(PAGE - 1), page_up(end))));
        // The emulation of SWP and SWPB in a kernel signals SEGV_ACCERR for every address, mapped or not.
        let swap = arm_only!(!core.native() && ev.insn >> 28 != 15 && ev.insn & 0x0fb0_0ff0 == 0x0100_0090, false);
        let access = if ev.code & ARMU_FAULT_PROT != 0 || held || swap { SEGV_ACCERR } else { SEGV_MAPERR };
        // The syndrome a handler finds in the esr record: the exception class, IL, and for a data abort the write bit and the fault status
        // (a translation or a permission fault of level 3, or an alignment fault).
        let status = if access == SEGV_ACCERR { 0x0f } else { 0x07 };
        let esr = |class: u64, bits: u64| class << 26 | 1 << 25 | bits;
        let (sig, code, at, esr, what) = match kind {
            ARMU_FAULT_READ | ARMU_FAULT_WRITE | ARMU_FAULT_FETCH if beyond.is_some() => {
                let (first, class, write) = match kind {
                    ARMU_FAULT_FETCH => (arm_only!(core.fetch_site(pc, addr), pc), 0x20, 0),
                    ARMU_FAULT_WRITE => (addr, 0x24, 0x40),
                    _ => (addr, 0x24, 0),
                };
                // The first byte of the access that lies there.
                let at = first.max(beyond.unwrap_or(0));
                (SIGBUS, BUS_ADRERR, at, esr(class, write | 0x07), format!("{} at 0x{:x}, pc 0x{:x}", text, at, pc))
            }
            // Reserved encodings and disabled features raise SIGILL. A known implementation gap stops by name.
            // A missing ID register follows the kernel behavior recorded in idreg.c.
            ARMU_FAULT_UNDEFINED
                if arm_only!(core.state_ptr().is_null() && ev.reserved[2] != 0, false)
                    || text.starts_with("internal error")
                    || text.contains("undecodable")
                    || text.contains("not implemented")
                    || text.contains("unclassified") =>
            {
                self.stop(ARMU_STOP_UNIMPLEMENTED, &format!("unimplemented instruction {} (0x{:08x}) at pc 0x{:x}", text, ev.insn, pc));
                return false;
            }
            ARMU_FAULT_UNDEFINED => (SIGILL, ILL_ILLOPC, pc, esr(0x00, 0), format!("{} (0x{:08x}) at pc 0x{:x}", text, ev.insn, pc)),
            // An mrs or msr the core refuses, a kernel refuses too.
            ARMU_FAULT_SYSREG => (SIGILL, ILL_ILLOPC, pc, esr(0x00, 0), format!("{} (0x{:08x}) at pc 0x{:x}", text, ev.insn, pc)),
            ARMU_FAULT_BRK => (SIGTRAP, TRAP_BRKPT, pc, 0, format!("{} at pc 0x{:x}", text, pc)),
            ARMU_FAULT_FETCH if text.starts_with("out of memory") => {
                self.stop(ARMU_STOP_MEMORY, &format!("core: {} at pc 0x{:x}", text, pc));
                return false;
            }
            ARMU_FAULT_FETCH if ev.size == 0 => (SIGBUS, BUS_ADRALN, pc, esr(0x22, 0), format!("{} 0x{:x}", text, pc)),
            ARMU_FAULT_FETCH => (SIGSEGV, access, arm_only!(core.fetch_site(pc, addr), pc), esr(0x20, status), format!("{} at pc 0x{:x}", text, pc)),
            ARMU_FAULT_READ => (SIGSEGV, access, addr, esr(0x24, status), format!("{} at 0x{:x}, pc 0x{:x}", text, ev.addr, pc)),
            ARMU_FAULT_WRITE => (SIGSEGV, access, addr, esr(0x24, 0x40 | status), format!("{} at 0x{:x}, pc 0x{:x}", text, ev.addr, pc)),
            ARMU_FAULT_ALIGN => (SIGBUS, BUS_ADRALN, addr, esr(0x24, 0x21), format!("{} at 0x{:x}, pc 0x{:x}", text, ev.addr, pc)),
            _ => {
                self.stop(ARMU_STOP_UNIMPLEMENTED, &format!("unimplemented instruction {} (0x{:08x}) at pc 0x{:x}", text, ev.insn, pc));
                return false;
            }
        };
        let Some(p) = self.procs.get_mut(self.cur) else { return false };
        let info = proc::SigInfo {
            code,
            pid: 0,
            status: 0,
            tail: None,
            fault: Some((at, if sig == SIGILL || (sig == SIGBUS && code == BUS_ADRALN && kind == ARMU_FAULT_FETCH) { 0 } else { at }, esr)),
        };
        let forced = p.th.sigmask & (1 << (sig - 1)) != 0 || !matches!(p.arrives(sig), proc::Arrival::Handler);
        // The frame of the handler, or the robust lists of a process that the fault ends, have to be at hand first: the instruction faults again when they are.
        if p.mem.framed() && !(if forced { p.lists_at_hand() } else { p.frame_at_hand(sig) }) {
            // With a resident limit the step keeps what the instruction runs from and reaches too, or it and the pages just named evict each other.
            let fetch = &p.h.state().source.fetch;
            if fetch.keeps.get() {
                fetch.listing(p.pid, || {
                    p.mem.name(pc, 4);
                    p.mem.name(addr, (ev.size as u64).max(1));
                });
            }
            return false;
        }
        let ends = if forced { Ok(Some(sig)) } else { p.enter_handler(sig, &info).map(|entered| if entered { None } else { Some(SIGSEGV) }) };
        match ends {
            Ok(None) => {
                self.waiting = 0;
                return true;
            }
            Ok(Some(by)) => {
                p.fault = Some((by as i32, if by == sig { code } else { 0 }, if by == sig { at } else { 0 }));
                self.detail = Some(what);
                self.exit(self.cur, by as i32);
            }
            Err(why) => self.stop(ARMU_STOP_UNIMPLEMENTED, &why),
        }
        false
    }

    // The process at index `at` touched a page of a lazy area when no page of its memory was free: it dies by SIGKILL (linux.h, "Memory").
    fn out_of_memory(&mut self, at: usize) {
        if let Some(p) = self.procs.get_mut(at) {
            p.mem.take_short();
        }
        self.detail = Some("out of memory: it touched more pages than the configured guest memory holds".to_string());
        self.exit(at, SIGKILL as i32);
    }

    // Runs a system call of the current process with the other processes of the run at hand, for the files of /proc (procfs).
    pub(crate) fn lending(&mut self, call: impl FnOnce(&mut Proc) -> i64) -> i64 {
        let mut me = self.procs.remove(self.cur);
        me.world = procfs::World { peers: std::mem::take(&mut self.procs), zombies: std::mem::take(&mut self.zombies), next_pid: self.next_pid };
        let r = call(&mut me);
        let world = std::mem::take(&mut me.world);
        (self.procs, self.zombies) = (world.peers, world.zombies);
        self.procs.insert(self.cur, me);
        r
    }

    // Keep the original ABI and normalized arguments across waits and host fetches.
    fn syscall(&mut self) {
        crate::arm_only!(self.call_with_abi_diagnostic::<false>(), self.call());
        if self.state.source.on() {
            self.state.source.fetch.over();
        }
    }
    fn call<#[cfg(feature = "aarch32")] const ARM: bool>(&mut self) {
        let Some(p) = self.procs.get_mut(self.cur) else { return };
        let a = crate::arm_only!(p.call_args::<ARM>(), [p.core.x(0), p.core.x(1), p.core.x(2), p.core.x(3), p.core.x(4), p.core.x(5)]);
        let nr = crate::arm_only!(if ARM { p.pending_call().original } else { p.core.x(8) }, p.core.x(8));
        // A run that has a page source names what the call may touch before the handler runs (fetch.rs). Where the source answers "fetch
        // first" the call has not begun: pc goes back to the svc, the thread is as it was, and the step ends asking.
        let framed = p.mem.framed();
        if (framed || p.mem.shows_files()) && !p.name_before(nr, &a) {
            crate::arm_only!(p.retry_call::<ARM>(), p.core.set_pc(p.core.pc().wrapping_sub(4)));
            self.again = true;
            return;
        }
        // Only a write that waits has moved bytes, so no other call continues after them: it runs again (Wait::Retry), or parks until the timeout
        // of its socket (Wait::Poll).
        debug_assert!(matches!(p.th.wait, Wait::Retry | Wait::Poll) || p.th.wrote == 0);
        let (waited, hosted) = (p.th.wait, p.th.host);
        p.th.resumed = matches!(p.th.wait, Wait::Retry | Wait::Poll);
        p.th.wait = Wait::None;
        let wrote = p.th.wrote;
        let mut r = self.lending(|p| crate::arm_only!(if ARM { p.dispatch_arm(nr, a) } else { p.dispatch::<false>(nr, a) }, p.dispatch(nr, a)));
        // A call that waits runs again at every turn, so what an exit left unreachable is found by the next one.
        syscall::calls::passing_state::sweep(&self.procs, &self.state);
        #[cfg(armuser_sched_trace)]
        if let Some([shared, lo, hi, woken]) = self.state.traced_key.take() {
            let tid = self.procs.get(self.cur).map_or(0, |p| p.th.tid);
            self.trace(trace::KEY, &[tid as u32, shared, lo, hi, woken]);
        }
        let Some(p) = self.procs.get_mut(self.cur) else { return };
        if matches!(p.after, After::Return) && p.th.wrote != 0 {
            r = std::mem::take(&mut p.th.wrote) as i64;
        }
        let moved = p.th.wrote != wrote; // a write that waits for room again after it filled the room there was
        let after = std::mem::take(&mut p.after);
        // The call asked the host for bytes, for room or for events and the host had none: if the thread waits, the host can end the wait.
        p.th.host = p.h.state().host_wait.replace(false) && matches!(after, After::Block);
        if p.th.wait == Wait::None {
            // A call that ends without a handler puts back the mask it replaced.
            if let Some(mask) = sigevents_state::frame_mask(p) {
                p.th.sigmask = mask;
            }
            (p.th.deadline, p.th.done) = (None, None);
        }
        let missed = framed && p.name_over();
        if let Some((reason, why)) = p.stopped.take() {
            return self.stop(reason, &why);
        }
        // A call that moves bytes in pieces met a piece whose pages are not at hand: it answers the pieces before it, which is what a
        // kernel may answer. Any other answer would tell the guest of a fault that is none.
        if missed && matches!(after, After::Return) && r <= 0 {
            let name = syscall::syscall_name(nr).unwrap_or("a system call");
            return self.stop(
                ARMU_STOP_HOST,
                &format!(
                    "{}: pages of its buffer were not at hand and the call answered {} in place of the bytes it moved (linux.h, \"Fetch\")",
                    name, r
                ),
            );
        }
        // A function of the host answered "fetch first" (host.h) during the call.
        if p.h.state().source.fetch.file_wanted() {
            match p.file_fetch(nr, r, matches!(after, After::Return)) {
                Ok(false) => {}
                Ok(true) => {
                    // The call moved nothing and is made again when the embedder has the bytes: the thread is as it was before the call.
                    crate::arm_only!(p.retry_call::<ARM>(), p.core.set_pc(p.core.pc().wrapping_sub(4)));
                    (p.th.wait, p.th.host) = (waited, hosted);
                    self.again = true;
                    return;
                }
                Err(why) => return self.stop(ARMU_STOP_HOST, &why),
            }
            // The call was not made again: an fd held for it is not wanted any more.
            p.close_held();
        }
        if p.h.state().lost_write.take() {
            return self.stop(ARMU_STOP_HOST, shared_file::LOST_WRITE);
        }
        // The call wrote to a page of a lazy area that had no memory, and none was free.
        if p.mem.take_short() {
            return self.out_of_memory(self.cur);
        }
        if let Some(by) = self.procs.get_mut(self.cur).and_then(|p| p.execed_by.take()) {
            self.parent_execed(self.cur, by);
        }
        // The child of a vfork has execed: its parent goes on.
        if let Some(p) = self.procs.get_mut(self.cur).filter(|p| p.vfork_over) {
            p.vfork_over = false;
            let (pid, lent) = (p.pid, p.lent.take());
            self.vfork_done(pid, lent);
        }
        let (r, after) = match after {
            After::Kernel(name) => self.kernel(name, a),
            other => (r, other),
        };
        if self.result != 0 {
            return;
        }
        #[cfg(feature = "aarch32")]
        if ARM && matches!(after, After::Resume) {
            self.procs[self.cur].th.call = None;
        }
        let many = self.threads() > 1;
        match after {
            After::Return | After::Kernel(_) | After::Resume | After::Yield => {
                if let Some(p) = arm_only!(self.procs.get_mut(self.cur), self.procs.get(self.cur)).filter(|_| !matches!(after, After::Resume)) {
                    crate::arm_only!(if ARM { p.complete_call(r) } else { p.core.set_x(0, r as u64) }, p.core.set_x(0, r as u64));
                }
                self.waiting = 0;
                self.calls = self.calls.saturating_add(1);
                if matches!(after, After::Yield) || (many && self.calls >= CALLS_PER_TURN) {
                    self.next();
                }
            }
            After::Block => {
                // pc goes back to the svc, whose arguments are still in the registers: a call that runs again starts there, and a parked one
                // returns from there.
                if let Some(p) = self.procs.get_mut(self.cur) {
                    crate::arm_only!(p.retry_call::<ARM>(), p.core.set_pc(p.core.pc().wrapping_sub(4)));
                    if p.th.wait == Wait::None {
                        p.th.wait = Wait::Retry;
                    }
                }
                // A signal ends the wait: the process ends, or the call fails with EINTR or runs again after the handler. The thread that waits for
                // the child of a vfork is killable only.
                if self.vfork_wait_turn() {
                    return;
                }
                self.pass(moved);
            }
            After::Exit(wstatus) => {
                self.exit(self.cur, wstatus);
            }
            After::ExitThread(wstatus) => {
                self.exit_thread(wstatus);
            }
        }
    }
}

/// `armu_linux_new`: a run for the configuration, with no program yet.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_new(cfg: *const ArmuLinuxConfig, out: *mut *mut ArmuLinux) -> i32 {
    if out.is_null() {
        return ARMU_ERR_ARG;
    }
    *out = core::ptr::null_mut();
    if cfg.is_null() {
        return ARMU_ERR_ARG;
    }
    let (cfg, table) = match read_config(cfg) {
        Ok(read) => read,
        Err(r) => return r,
    };
    let size = if cfg.memory_bytes != 0 { cfg.memory_bytes } else { ARMU_LINUX_MEMORY_BYTES_DEFAULT };
    if size % 65536 != 0 || !(ARMU_LINUX_MEMORY_BYTES_MIN..=ARMU_LINUX_MEMORY_BYTES_MAX).contains(&size) || usize::try_from(size).is_err() {
        return ARMU_ERR_ARG;
    }
    // The engine of every process is made with it: one that the core refuses is refused here, before anything is allocated.
    let code_chunk_insns = if cfg.code_chunk_insns != 0 { cfg.code_chunk_insns } else { ARMU_LINUX_CODE_CHUNK_INSNS_DEFAULT };
    if cfg.first_touch_frames > touch::MAX_FRAMES || cfg.exact_budget > 1 || armuser_core::__private::engine::Geo::new(code_chunk_insns).is_none() {
        return ARMU_ERR_ARG;
    }
    // The region ends where the addresses of 48 bits end.
    if cfg.hostcall_region_size > hostcall::REGION_MAX
        || cfg.direct_mmap > 1
        || cfg.processors > MAX_PROCESSORS
        || i64::try_from(cfg.profile_period).is_err()
        || usize::try_from(cfg.profile_limit).is_err()
        || (cfg.profile_period != 0 && (1..864).contains(&cfg.profile_limit))
        || cfg.groups_len > syscall::calls::identity_state::MAX_GROUPS as u32
    {
        return ARMU_ERR_ARG;
    }
    let cwd = (!cfg.cwd.is_null()).then(|| CStr::from_ptr(cfg.cwd).to_bytes().to_vec());
    if cwd.as_ref().is_some_and(|d| !d.starts_with(b"/") || d.len() as u64 >= syscall::PATH_MAX) {
        return ARMU_ERR_ARG;
    }
    let mut groups: Vec<u32> = (0..cfg.groups_len as usize).map(|i| cfg.groups.add(i).read_unaligned()).collect();
    groups.sort_unstable();
    if groups.last() == Some(&u32::MAX) {
        return ARMU_ERR_ARG;
    }
    let profiler = match cfg.profile_period {
        0 => None,
        period => match profile::new_profile(period, cfg.profile_limit) {
            Some(p) => Some(p),
            None => return ARMU_ERR_NOMEM,
        },
    };
    let state = Shared::new(HostState { table, ..HostState::default() });
    state.touch.borrow_mut().frames = cfg.first_touch_frames;
    *state.profile.borrow_mut() = profiler;
    state.profile_period.set(cfg.profile_period);
    state.hostcall_region_size.set(cfg.hostcall_region_size);
    state.direct_mmap.set(cfg.direct_mmap == 1);
    state.host_devices.set(cfg.host_devices == 1);
    state.processors.set(cfg.processors.max(1));
    state.inos.set(3); // 1 to 3 name the standard streams in the links of their descriptors
    state.start_ns.set(state.host().clock(host::ARMU_HOST_CLOCK_MONOTONIC).max(0));
    #[cfg(all(target_family = "wasm", target_os = "unknown"))]
    let blocks = guest::blocks::Run::new();
    let mut first = match Proc::new(state.host(), size, cfg.uid, cfg.gid, code_chunk_insns) {
        Ok(p) => p,
        Err(r) => return r,
    };
    if !syscall::calls::identity_state::set_groups(&mut first, groups) {
        return ARMU_ERR_NOMEM;
    }
    let (eng, cpu, st) = first.machine.handles();
    // A WebAssembly build without shared memory attaches no worker (linux.h), so its runs have no board.
    let board = if cfg!(all(target_family = "wasm", not(armuser_shared_memory))) {
        core::ptr::null()
    } else {
        Box::into_raw(Box::<RunBoard>::default()) as *const RunBoard
    };
    let run = ArmuLinux {
        host: core::ptr::addr_of!((*state.as_ptr()).table),
        eng,
        cpu,
        st,
        #[cfg(all(target_family = "wasm", target_os = "unknown"))]
        _blocks: blocks,
        procs: vec![first],
        cur: 0,
        zombies: Vec::new(),
        next_pid: proc::FIRST_PID + 1,
        waiting: 0,
        ran_pid: 0,
        calls: 0,
        stretch: FIRST_STRETCH,
        turn_ran: 0,
        stretch_left: 0,
        charged: 0,
        exact: cfg.exact_budget != 0,
        wait_for_signal: false,
        profile: cfg.profile_period != 0,
        again: false,
        paused: false,
        timeout_ns: -1,
        detail: None,
        hostcall: None,
        result: 0,
        status: 0,
        signal: 0,
        core_dumped: false,
        reason: 0,
        ended_pid: 0,
        msg: [0; 256],
        board,
        lent: 0,
        refund: 0,
        cwd,
        state,
    };
    let shared = run.state.as_ptr();
    *out = Box::into_raw(Box::new(Handle { run, shared, board })) as *mut ArmuLinux;
    ARMU_OK
}

/// Selects low placement for future eligible anonymous mappings (linux.h).
///
/// # Safety
/// The handle follows the contract of `armu_linux_set_direct_mmap` in linux.h.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_set_direct_mmap(p: *mut ArmuLinux, enabled: u32) -> i32 {
    if p.is_null() || enabled > 1 {
        return ARMU_ERR_ARG;
    }
    let state = shared_of(p);
    if state.running.get() {
        return ARMU_ERR_BUSY;
    }
    state.direct_mmap.set(enabled != 0);
    ARMU_OK
}

// The configuration and the host table of a caller, each read as far as its own size member says and no further (linux.h, armu_linux_config). A
// structure shorter than this library's is that of an older caller, and the members it lacks keep their defaults: zero in the configuration, null
// in the table. A longer one is that of a newer caller: its configuration is taken if what this library does not know is zero, and the functions of
// its table that this library does not know are never called. Err is the ARMU_ERR_* code.
#[allow(unsafe_code)]
unsafe fn read_config(cfg: *const ArmuLinuxConfig) -> Result<(ArmuLinuxConfig, ArmuHost), i32> {
    // No structure of any version is longer.
    const SIZE_LIMIT: usize = 65536;
    // Where each member of the configuration after size ends: a smaller structure ends at one of these, or inside a member.
    const CONFIG_MEMBER_ENDS: [usize; 19] = [
        core::mem::offset_of!(ArmuLinuxConfig, code_chunk_insns) + 4,
        core::mem::offset_of!(ArmuLinuxConfig, host) + core::mem::size_of::<usize>(),
        core::mem::offset_of!(ArmuLinuxConfig, memory_bytes) + 8,
        core::mem::offset_of!(ArmuLinuxConfig, uid) + 4,
        core::mem::offset_of!(ArmuLinuxConfig, gid) + 4,
        core::mem::offset_of!(ArmuLinuxConfig, first_touch_frames) + 4,
        core::mem::offset_of!(ArmuLinuxConfig, exact_budget) + 4,
        core::mem::offset_of!(ArmuLinuxConfig, hostcall_region_size) + 8,
        core::mem::offset_of!(ArmuLinuxConfig, processors) + 4,
        core::mem::offset_of!(ArmuLinuxConfig, reserved) + 4,
        core::mem::offset_of!(ArmuLinuxConfig, profile_period) + 8,
        core::mem::offset_of!(ArmuLinuxConfig, profile_limit) + 8,
        core::mem::offset_of!(ArmuLinuxConfig, direct_mmap) + 8,
        core::mem::offset_of!(ArmuLinuxConfig, host_devices) + 4,
        core::mem::offset_of!(ArmuLinuxConfig, reserved2) + 4,
        core::mem::offset_of!(ArmuLinuxConfig, cwd) + core::mem::size_of::<usize>(),
        core::mem::offset_of!(ArmuLinuxConfig, groups) + core::mem::size_of::<usize>(),
        core::mem::offset_of!(ArmuLinuxConfig, groups_len) + 4,
        core::mem::offset_of!(ArmuLinuxConfig, reserved3) + 4,
    ];
    let from = cfg as *const u8;
    let size = (from as *const u32).read_unaligned() as usize;
    let whole = core::mem::size_of::<ArmuLinuxConfig>();
    // A size inside a member would read half of it; below 4 there is no size.
    if !(4..=SIZE_LIMIT).contains(&size) || (size < whole && size != 4 && !CONFIG_MEMBER_ENDS.contains(&size)) {
        return Err(ARMU_ERR_SIZE);
    }
    let mut c = ArmuLinuxConfig::default();
    // A member is read when the caller's structure holds all of it.
    macro_rules! member {
        ($name:ident) => {{
            let at = core::mem::offset_of!(ArmuLinuxConfig, $name);
            if at + core::mem::size_of_val(&c.$name) <= size {
                c.$name = core::ptr::read_unaligned(from.add(at) as *const _);
            }
        }};
    }
    member!(code_chunk_insns);
    member!(host);
    member!(memory_bytes);
    member!(uid);
    member!(gid);
    member!(first_touch_frames);
    member!(exact_budget);
    member!(hostcall_region_size);
    member!(processors);
    member!(reserved);
    member!(profile_period);
    member!(profile_limit);
    member!(direct_mmap);
    member!(host_devices);
    member!(reserved2);
    member!(cwd);
    member!(groups);
    member!(groups_len);
    member!(reserved3);
    if c.host.is_null() || c.reserved != 0 || c.reserved2 != 0 || c.reserved3 != 0 || (c.groups_len != 0 && c.groups.is_null()) {
        return Err(ARMU_ERR_ARG);
    }
    for at in whole..size {
        if from.add(at).read() != 0 {
            return Err(ARMU_ERR_SIZE);
        }
    }
    let from = c.host as *const u8;
    let size = (from as *const u32).read_unaligned() as usize;
    // The table begins with size and reserved, and what follows is whole function pointers: a size is 4, 8 or 8 and some of them.
    let pointer = core::mem::size_of::<usize>();
    let head = core::mem::offset_of!(ArmuHost, user);
    if !(4..=SIZE_LIMIT).contains(&size) || (size != 4 && size != head && (size < head || !(size - head).is_multiple_of(pointer))) {
        return Err(ARMU_ERR_SIZE);
    }
    let mut table = ArmuHost::EMPTY;
    core::ptr::copy_nonoverlapping(from, core::ptr::addr_of_mut!(table) as *mut u8, size.min(core::mem::size_of::<ArmuHost>()));
    // A flag that forwards to a function the table lacks would answer every request of every device with a made-up errno.
    if table.reserved != 0 || !table.complete() || c.host_devices > 1 || (c.host_devices == 1 && table.ioctl.is_none()) {
        return Err(ARMU_ERR_ARG);
    }
    Ok((c, table))
}

/// `armu_linux_free`: frees a run and everything it holds.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_free(p: *mut ArmuLinux) {
    // A host function that frees the run it was called from would take it from under its own call: the call is ignored, and the caller frees the run
    // after armu_linux_step has returned.
    if p.is_null() || shared_of(p).running.get() {
        return;
    }
    // A worker still attached reaches the board, and may run a cpu of the run: the call is ignored until every worker has left (linux.h).
    if board_of(p).is_some_and(|b| b.workers() != 0) {
        return;
    }
    // The drop calls the host's close for each open file: marked as running, the run refuses a host function that would free or run it again
    // while it is half taken apart. The state goes last (ArmuLinux::state), so the mark outlives every file; nothing reads it afterwards.
    shared_of(p).running.set(true);
    // Each process closes its files and frees its engine before its guest memory. The board goes after them: no worker runs a cpu by then (linux.h).
    // The pointer the handle holds, not one made from a reference (board_of), which could not free the board.
    let board = core::ptr::addr_of!((*(p as *const Handle)).board).read();
    #[cfg(armuser_sched_trace)]
    trace::flush(p);
    let state = &(*p).state;
    syscall::calls::passing_state::abandon(state);
    state.ipc.borrow_mut().drop_segments();
    drop(Box::from_raw(p as *mut Handle));
    #[cfg(armuser_sched_trace)]
    share_log::flush();
    if !board.is_null() {
        drop(Box::from_raw(board as *mut RunBoard));
    }
}

#[allow(unsafe_code)]
unsafe fn strings(v: *const *const c_char) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    if v.is_null() {
        return out;
    }
    let mut i = 0;
    while !(*v.add(i)).is_null() {
        out.push(CStr::from_ptr(*v.add(i)).to_bytes().to_vec());
        i += 1;
    }
    out
}

/// `armu_linux_exec`: loads a program into the initial process, with its arguments and environment.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_exec(p: *mut ArmuLinux, elf: *const u8, n: usize, argv: *const *const c_char, envp: *const *const c_char) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    // Hold the run across loader callbacks so the host cannot free or reenter it.
    let shared = shared_of(p);
    if shared.running.replace(true) {
        return ARMU_ERR_BUSY;
    }
    let k = &mut *p;
    let r = refused_start(k, "armu_linux_exec", !elf.is_null()).unwrap_or_else(|| {
        let file = core::slice::from_raw_parts(elf, n);
        exec_started(k, &file, argv, envp)
    });
    shared.running.set(false);
    r
}

/// `armu_linux_exec_read`: [`armu_linux_exec`] of a program that is read through a function, piece by piece.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_exec_read(
    p: *mut ArmuLinux,
    size: u64,
    read: Option<ArmuProgramReadFn>,
    user: *mut c_void,
    argv: *const *const c_char,
    envp: *const *const c_char,
) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    let shared = shared_of(p);
    if shared.running.replace(true) {
        return ARMU_ERR_BUSY;
    }
    let k = &mut *p;
    let r = refused_start(k, "armu_linux_exec_read", read.is_some()).unwrap_or_else(|| {
        let Some(read) = read else { return ARMU_ERR_ARG };
        let file = program::CallerFile::new(read, user, size);
        let code = exec_started(k, &file, argv, envp);
        if code != ARMU_OK && file.unread() {
            k.set_message("armu_linux_exec_read: the program could not be read");
            return ARMU_ERR_HOST;
        }
        code
    });
    shared.running.set(false);
    r
}

fn refused_start(k: &mut ArmuLinux, call: &str, given: bool) -> Option<i32> {
    let (code, why) = if k.result != 0 {
        (ARMU_ERR_STATE, "the run has ended")
    } else if !given {
        (ARMU_ERR_ARG, "no file was given")
    } else if k.procs.first().is_none_or(|f| f.has_program()) {
        (ARMU_ERR_STATE, "the run has its program already")
    } else {
        return None;
    };
    k.set_message(&format!("{call}: {why}"));
    Some(code)
}

#[allow(unsafe_code)]
unsafe fn exec_started(k: &mut ArmuLinux, file: &dyn ElfSource, argv: *const *const c_char, envp: *const *const c_char) -> i32 {
    match enter_cwd(k) {
        ARMU_OK => exec_held(k, file, &strings(argv), &strings(envp), None, false),
        refused => refused,
    }
}

fn enter_cwd(k: &mut ArmuLinux) -> i32 {
    let (Some(dir), Some(first)) = (&k.cwd, k.procs.first_mut()) else { return ARMU_OK };
    match first.chdir_target(dir) {
        Ok(real) => {
            first.cwd = place::Place::new(first.h, real, true, false);
            ARMU_OK
        }
        Err(e) => {
            let why = format!("the working directory {} cannot be used: errno {}", String::from_utf8_lossy(dir), -e);
            k.set_message(&why);
            ARMU_ERR_HOST
        }
    }
}

/// `armu_linux_exec_path`: [`armu_linux_exec`] of the file at a path of the guest, found and run as `execve` does.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_exec_path(p: *mut ArmuLinux, path: *const c_char, argv: *const *const c_char, envp: *const *const c_char) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    let shared = shared_of(p);
    if shared.running.replace(true) {
        return ARMU_ERR_BUSY;
    }
    let k = &mut *p;
    let r = refused_start(k, "armu_linux_exec_path", !path.is_null()).unwrap_or_else(|| {
        // The list of an earlier call is gone (linux.h, "Fetch").
        shared.source.fetch.begin_run();
        let code = match enter_cwd(k) {
            ARMU_OK => exec_named(k, CStr::from_ptr(path).to_bytes(), strings(argv), &strings(envp)),
            refused => refused,
        };
        // A call that asks for contents keeps the file it opened for the next one; any other is over with it.
        if code != ARMU_LINUX_FETCH as i32 {
            if let Some(first) = k.procs.first() {
                first.close_held();
            }
        }
        code
    });
    shared.running.set(false);
    r
}

fn exec_named(k: &mut ArmuLinux, path: &[u8], args: Vec<Vec<u8>>, env: &[Vec<u8>]) -> i32 {
    let Some(first) = k.procs.first_mut() else { return ARMU_ERR_STATE };
    let found = first.exec_path(path).map_err(|e| (path.to_vec(), e)).and_then(|at| first.program_of(at, path, args));
    let (at, file, args) = match found {
        Ok(found) => found,
        Err((name, e)) if e == fetch::AGAIN as i64 => return ask(k, &name),
        Err((name, e)) => {
            let code = if e == -(proc::ENOEXEC as i64) { ARMU_ERR_FORMAT } else { ARMU_ERR_HOST };
            let why = format!("{} cannot be run: errno {}", String::from_utf8_lossy(&name), -e);
            k.set_message(&why);
            return code;
        }
    };
    if first.gives_ids(&at) {
        k.set_message(&table::limit("execve", proc::LIMIT_SETID, ""));
        return ARMU_ERR_UNIMPL;
    }
    let code = exec_held(k, &file, &args, env, Some(path), true);
    if code == ARMU_OK {
        if let Some(first) = k.procs.first_mut() {
            first.started_from(&at);
        }
    }
    code
}

// ARMU_LINUX_FETCH: the file the host answered ARMU_HOST_FETCH_FIRST for goes on the list.
fn ask(k: &mut ArmuLinux, name: &[u8]) -> i32 {
    let Some(first) = k.procs.first() else { return ARMU_ERR_STATE };
    let fetch = &first.h.state().source.fetch;
    let Some((want, path)) = fetch.take_file() else {
        k.set_message(&format!("{} cannot be run: the host answered ARMU_HOST_FETCH_FIRST without a read", String::from_utf8_lossy(name)));
        return ARMU_ERR_HOST;
    };
    fetch.want_file(want, path, first.pid);
    fetch.publish();
    ARMU_LINUX_FETCH as i32
}

// Refuse unsupported ELF types here. The loader diagnoses malformed headers.
fn not_run(file: &dyn ElfSource) -> Option<&'static str> {
    let arm = arm_only!(a32::is_arm(file), false);
    let file = program::head(file, 64);
    if file.len() < 64 || !file.starts_with(b"\x7fELF") {
        return None;
    }
    if !arm && (file[4] != 2 || file[5] != 1 || file[18..20] != [183, 0]) {
        return Some("not a little-endian AArch64 ELF64 file");
    }
    if file[16..18] != [2, 0] && file[16..18] != [3, 0] {
        return Some("ELF type is neither ET_EXEC nor ET_DYN");
    }
    None
}

// The layer chooses dyn_base, so ARMU_ERR_ARG here means invalid alignment in the file.
fn refusal(code: i32) -> i32 {
    match code {
        ARMU_ERR_UNMAPPED => ARMU_ERR_NOMEM,
        ARMU_ERR_ARG => ARMU_ERR_FORMAT,
        other => other,
    }
}

#[allow(unsafe_code)]
// Loads file, and the interpreter it names, as the program of the initial process. execfn is the path of a start by path, and fetches says that the
// call may ask for contents.
fn exec_held(k: &mut ArmuLinux, file: &dyn ElfSource, args: &[Vec<u8>], env: &[Vec<u8>], execfn: Option<&[u8]>, fetches: bool) -> i32 {
    let Some(first) = k.procs.first_mut() else {
        return ARMU_ERR_STATE;
    };
    if let Some(why) = not_run(file) {
        k.set_message(why);
        return ARMU_ERR_UNIMPL;
    }
    #[cfg(feature = "aarch32")]
    if let Err((code, why)) = first.check_arm_image(file, GUEST_LO + first.size) {
        k.set_message(&why);
        return code;
    }
    let name = program::interpreter(file).ok().flatten().map(|path| String::from_utf8_lossy(&path).into_owned());
    let interp = match first.interpreter_of(file) {
        Ok(i) => i,
        // armu_linux_exec is no step and does not fetch (linux.h, "Fetch"): the message names the file the host did not have at hand.
        Err(proc::Refused::Errno(e)) if e == fetch::AGAIN as i64 && fetches => {
            return ask(k, name.as_deref().unwrap_or_default().as_bytes());
        }
        Err(proc::Refused::Errno(e)) if e == fetch::AGAIN as i64 => {
            let path = first.h.state().source.fetch.take_file().map(|(_, path)| path).unwrap_or_default();
            first.close_held();
            k.set_message(&format!("the interpreter {} is not at hand: the host answered ARMU_HOST_FETCH_FIRST, which armu_linux_exec does not fetch (linux.h, \"Fetch\")", String::from_utf8_lossy(&path)));
            return ARMU_ERR_HOST;
        }
        Err(proc::Refused::Errno(e)) if name.is_none() => {
            k.set_message(&format!("the interpreter cannot be used: errno {}", -e));
            return ARMU_ERR_FORMAT;
        }
        Err(proc::Refused::Errno(e)) => {
            k.set_message(&format!("the interpreter {} cannot be used: errno {}", name.unwrap_or_default(), -e));
            return ARMU_ERR_HOST;
        }
        Err(proc::Refused::Limit(text)) => {
            k.set_message(&table::limit("execve", text, ""));
            return ARMU_ERR_UNIMPL;
        }
    };
    let interp = interp.as_ref().map(|i| i as &dyn ElfSource);
    if let Some(why) = interp.and_then(not_run) {
        k.set_message(why);
        return ARMU_ERR_UNIMPL;
    }
    match arm_only!(initial!(k, file, interp, args, env, execfn), first.exec(file, interp, args, env, execfn)) {
        Ok(()) => ARMU_OK,
        Err((code, why)) => {
            // A host that did not give what it had given of the interpreter may have left a request, which no step has.
            if let Some(first) = k.procs.first() {
                let _ = first.h.state().source.fetch.take_file();
            }
            // A refusal after the image was loaded leaves no program: the run can take another one, and a run of it stops by name.
            if let Some(first) = k.procs.first_mut() {
                first.image = ArmuElfImage::default();
                // What the refused file wrote stays in the block, and a block is no longer fresh once a program was written to it: the next program's
                // stack is taken, which zeroes it, and not held as the zeros of a fresh block.
                first.mem.started();
            }
            k.set_message(&why);
            refusal(code)
        }
    }
}

/// `armu_linux_charged`: what the last `armu_linux_step` was charged, with `ARMU_LINUX_CALL_COST` for the host call that ended it; 0 for null.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_charged(p: *const ArmuLinux) -> u64 {
    // While the run is in progress (a host function asks) it is held by armu_linux_step, and the step has no charge yet.
    if p.is_null() || shared_of(p).running.get() {
        return 0;
    }
    (*p).charged
}

/// `armu_linux_step`: runs the guest for about `budget` instructions and fills `out` with what ended the step.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_step(p: *mut ArmuLinux, budget: u64, out: *mut ArmuLinuxOutcome) -> i32 {
    if p.is_null() || out.is_null() {
        return ARMU_ERR_ARG;
    }
    // A host function that calls this on the run it was called from finds the run taken.
    let shared = shared_of(p);
    if shared.running.replace(true) {
        return ARMU_ERR_BUSY;
    }
    // A run that has no program is not stepped (linux.h): there is no outcome of what did not begin.
    if (*p).result == 0 && (*p).procs.first().is_some_and(|q| !q.has_program()) {
        shared.running.set(false);
        return ARMU_ERR_STATE;
    }
    // The list of the last return is gone (linux.h, "Fetch").
    shared.source.fetch.begin_run();
    shared.source.begin_run();
    let kind = (*p).run(budget);
    // With a resident limit the pages that can go are evicted here, between two steps (linux.h, "Eviction"). A step that ended asking for
    // contents keeps what it needs: what a round brought stays until the step has run.
    if shared.source.limit.get() != 0 && !shared.source.just_evicted.replace(false) {
        (*p).evict(kind == ARMU_LINUX_FETCH);
    }
    shared.running.set(false);
    let k = &*p;
    let mut o = ArmuLinuxOutcome { kind, ..ArmuLinuxOutcome::default() };
    match kind {
        ARMU_LINUX_EXIT => o.code = k.status,
        ARMU_LINUX_SIGNAL => {
            o.signal = k.signal;
            o.pid = k.ended_pid;
            o.flags = if k.core_dumped { ARMU_LINUX_CORE_DUMPED } else { 0 };
        }
        ARMU_LINUX_STOP => {
            o.reason = k.reason;
            o.pid = k.ended_pid;
        }
        ARMU_LINUX_WAIT => o.timeout_ns = k.timeout_ns,
        ARMU_LINUX_HOSTCALL => o.pid = k.hostcall.map_or(0, |e| e.pid),
        ARMU_LINUX_FETCH => {
            o.fetches = u32::try_from(shared.source.fetch.listed_count()).unwrap_or(u32::MAX);
            o.pid = k.procs.get(k.cur).map_or(0, |p| p.pid);
        }
        _ => {}
    }
    if matches!(kind, ARMU_LINUX_EXIT | ARMU_LINUX_SIGNAL | ARMU_LINUX_STOP) {
        o.flags |= ARMU_LINUX_ENDED;
    }
    out.write(o);
    ARMU_OK
}

// The first call after the memory of a snapshot was written back into an instance of the same build (linux.h, "Snapshot and restore").
/// `armu_linux_after_restore`: tells a run restored from a snapshot that its host is a new one.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_after_restore(p: *mut ArmuLinux) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    // The clocks and stat of the host are called below: the run is held as armu_linux_step holds it.
    let shared = shared_of(p);
    if shared.running.replace(true) {
        return ARMU_ERR_BUSY;
    }
    let r = jit::restoring(p, after_restore_held);
    shared.running.set(false);
    if r == ARMU_OK {
        // The host is another one: what the threads that wait for it were told is not what it would tell them.
        armu_linux_notify(p);
    }
    r
}

#[allow(unsafe_code)]
unsafe fn after_restore_held(p: *mut ArmuLinux) -> i32 {
    let state = &*(*p).state;
    let Some(h) = (*p).procs.first().map(|f| f.h) else { return ARMU_ERR_ARG };
    let raw = h.clock_raw(ARMU_HOST_CLOCK_MONOTONIC);
    if raw < 0 {
        return ARMU_ERR_ARG;
    }
    state.mono_offset.set(state.mono_last.get().saturating_sub(raw));
    state.epoch.set(state.epoch.get().wrapping_add(1));
    // To the guest a restore sets the clock of real time: what waits for an absolute time of that clock waits for it on the new host's.
    let (wall, mono) = (h.clock_raw(host::ARMU_HOST_CLOCK_REALTIME), h.clock(ARMU_HOST_CLOCK_MONOTONIC));
    if wall >= 0 && mono >= 0 {
        for q in (*p).procs.iter_mut() {
            timers_state::after_restore(q, wall, mono);
            for t in q.each_thread_mut() {
                if let (Some(w), Some(_)) = (t.wall, t.deadline) {
                    t.deadline = Some(mono.saturating_add(w.saturating_sub(wall)));
                }
            }
        }
    }
    // A path name of a socket is its file's inode number: a file that holds another number now is not the name any more, and one that holds the
    // number by chance would be taken for it. The run stops at the end of the next call, as for a file that cannot be opened again.
    let standing = state.sockets.try_borrow().is_ok_and(|g| {
        g.all_named_files_stand(|path| {
            let mut s = ArmuHostStat::default();
            (h.stat(path, host::ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut s) >= 0).then_some(s.ino)
        })
    });
    if !standing {
        state.stale.set(Some(RESTORE_FILE_CHANGED));
    }
    // The clients of the connections from outside are not restored with the run.
    sockets_state::inbound_state::after_restore(state);
    jit::after_restore(p)
}

// Drops the decoded code of every process (linux.h, "Snapshot and restore"): armu_code_invalidate over the guest memory of each, the host's call that
// mem.h defines, so the cpus are waited for as it waits. Nothing runs between two calls of armu_linux_step, so the code is freed at once.
/// `armu_linux_drop_code_cache`: drops the decoded code of every process, before a snapshot.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_drop_code_cache(p: *mut ArmuLinux) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    for q in (*p).procs.iter() {
        q.core.invalidate(q.mem.lo(), q.mem.size());
        // The decoded code of a lazy area is named by its own addresses, which the direct region does not cover.
        for (first, second) in q.mem.lazy_areas() {
            q.core.invalidate(first, second - first);
        }
    }
    ARMU_OK
}

// The host has something new for a thread that waits for it (linux.h). The count of waiting turns starts again: every thread is asked again before
// the step reports that all wait (FixNotify of proofs/sched). The call leaves a mark, which ArmuLinux::pass takes before it counts a turn.
/// `armu_linux_notify`: tells the run that the host has news for a waiting thread.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_notify(p: *mut ArmuLinux) {
    if !p.is_null() {
        shared_of(p).notified.set(true);
    }
}

/// Requests the same stop as a failed page source, before the next guest turn.
///
/// # Safety
/// Called by a Wasm host import on the stepping thread with the live handle of its step.
#[cfg(target_family = "wasm")]
#[doc(hidden)]
#[allow(unsafe_code)]
pub unsafe fn host_failed(p: *mut ArmuLinux) {
    shared_of(p).source.fail("a host function threw during the step");
}

// The state a run shares with its host, from the handle alone: nothing of the run is read or written, so armu_linux_step may be running it (Handle).
// p is a handle of armu_linux_new that has not been freed.
#[allow(unsafe_code)]
pub(crate) unsafe fn shared_of<'a>(p: *const ArmuLinux) -> &'a HostState {
    &*core::ptr::addr_of!((*(p as *const Handle)).shared).read()
}

// The board of the run, from the handle alone, as shared_of reaches the state: a worker reads nothing of the run. None in a build without workers.
#[allow(unsafe_code)]
unsafe fn board_of<'a>(p: *const ArmuLinux) -> Option<&'a RunBoard> {
    core::ptr::addr_of!((*(p as *const Handle)).board).read().as_ref()
}

impl ArmuLinux {
    // The board of the run, for the stepping thread (workers.rs). None in a build without workers.
    #[allow(unsafe_code)]
    pub(crate) fn board(&self) -> Option<&RunBoard> {
        // SAFETY: armu_linux_new made the board, or left it null, with the run, and armu_linux_free frees it after the run.
        unsafe { self.board.as_ref() }
    }
}

/// `armu_linux_test_board`: for the unit tests of this repository only, declared in `tests/include/linux/process.h` and in no public header;
/// no API, and any release may change it. The workers attached to the run, the slices it handed out to workers, the most slices that ran at once
/// the system calls it handled while a worker ran a slice and the faults of workers after which a thread ran its instruction again.
///
/// # Safety
/// `p` is a run of `armu_linux_new`, and the out pointers are writable.
#[doc(hidden)]
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_test_board(
    p: *const ArmuLinux,
    attached: *mut u32,
    slices: *mut u64,
    most: *mut u32,
    beside: *mut u64,
    again: *mut u64,
) {
    if p.is_null() || attached.is_null() || slices.is_null() || most.is_null() || beside.is_null() || again.is_null() {
        return;
    }
    (*attached, *slices, *most, *beside, *again) = board_of(p).map_or((0, 0, 0, 0, 0), |b| b.counts());
}

/// `armu_linux_worker_run`: lends the calling host thread to the run as a worker until `armu_linux_workers_stop`.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_worker_run(p: *mut ArmuLinux) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    board_of(p).map_or(ARMU_ERR_UNIMPL, |b| b.work())
}

/// `armu_linux_workers_attached`: the workers attached to the run.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_workers_attached(p: *const ArmuLinux) -> u32 {
    if p.is_null() {
        return 0;
    }
    board_of(p).map_or(0, |b| b.workers())
}

/// `armu_linux_workers_stop`: makes the workers of the run return.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_workers_stop(p: *mut ArmuLinux) {
    if let Some(b) = (!p.is_null()).then(|| board_of(p)).flatten() {
        b.stop();
    }
}

/// `armu_linux_message`: the text of the last `ARMU_LINUX_STOP` or `ARMU_LINUX_SIGNAL` outcome or failed `armu_linux_exec`.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_message(p: *const ArmuLinux) -> *const c_char {
    // While the run is in progress (a host function asks) it is held by armu_linux_step, and the reason it would give is not final.
    if p.is_null() || shared_of(p).running.get() {
        return c"".as_ptr();
    }
    (*p).msg.as_ptr() as *const c_char
}

// Compiled code (include/armuser/jit.h) in a build with the feature aot or jit. Declared last and hooked in on existing lines, so that the panic
// locations of a build without the features stay where they were.
mod jit;

#[cfg(feature = "aarch32")]
mod a32;

// Keep ABI-specific expressions out of the default build, including their types.
#[cfg(feature = "aarch32")]
macro_rules! arm_only {
    ($enabled:expr, $default:expr) => {
        $enabled
    };
}
#[cfg(not(feature = "aarch32"))]
macro_rules! arm_only {
    ($enabled:expr, $default:expr) => {
        $default
    };
}
pub(crate) use arm_only;

macro_rules! abi {
    ($p:expr, $arm:expr, $native:expr) => {
        crate::arm_only!(if $p.mem.is_arm() { $arm } else { $native }, $native)
    };
}
pub(crate) use abi;

#[cfg(feature = "aarch32")]
mod entry;
macro_rules! wire {
    ($p:expr, $layout:ident, $arm:expr, $native:expr) => {
        crate::arm_only!(if $p.layout() == Some(crate::a32::calls::Layout::$layout) { $arm } else { $native }, $native)
    };
}
pub(crate) use wire;

#[cfg(feature = "aarch32")]
macro_rules! initial {
    ($k:expr,$file:expr,$interp:expr,$argv:expr,$envp:expr,$execfn:expr) => {
        $k.load_initial($file, $interp, $argv, $envp, $execfn)
    };
}
#[cfg(feature = "aarch32")]
use initial;
