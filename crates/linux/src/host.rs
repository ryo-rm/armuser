//! The host table of `include/armuser/host.h`: the functions through which the Linux layer reaches files, clocks, random numbers and the network,
//! with the constants they take and return. The header holds the contract of every function.
use core::cell::{Cell, RefCell};
use core::ffi::c_void;

use crate::guest::{GuestSpan, GuestSpanMut};

// The ARMU_ERRNO_E* numbers are the Linux errno numbers, so the layer passes them to the guest unchanged.
/// The Linux errno `EPERM`, as a host function returns it negated.
pub const ARMU_ERRNO_EPERM: i32 = 1;
/// The Linux errno `ENOENT`, as a host function returns it negated.
pub const ARMU_ERRNO_ENOENT: i32 = 2;
/// The Linux errno `EIO`, as a host function returns it negated.
pub const ARMU_ERRNO_EIO: i32 = 5;
/// The Linux errno `ENXIO`, as a host function returns it negated.
pub const ARMU_ERRNO_ENXIO: i32 = 6;
/// The Linux errno `EBADF`, as a host function returns it negated.
pub const ARMU_ERRNO_EBADF: i32 = 9;
/// The Linux errno `EAGAIN`, as a host function returns it negated.
pub const ARMU_ERRNO_EAGAIN: i32 = 11;
/// The Linux errno `ENOMEM`, as a host function returns it negated.
pub const ARMU_ERRNO_ENOMEM: i32 = 12;
/// The Linux errno `EACCES`, as a host function returns it negated.
pub const ARMU_ERRNO_EACCES: i32 = 13;
/// The Linux errno `EFAULT`, as a host function returns it negated.
pub const ARMU_ERRNO_EFAULT: i32 = 14;
/// The Linux errno `EEXIST`, as a host function returns it negated.
pub const ARMU_ERRNO_EEXIST: i32 = 17;
/// The Linux errno `ENODEV`, as a host function returns it negated.
pub const ARMU_ERRNO_ENODEV: i32 = 19;
/// The Linux errno `ENOTDIR`, as a host function returns it negated.
pub const ARMU_ERRNO_ENOTDIR: i32 = 20;
/// The Linux errno `EISDIR`, as a host function returns it negated.
pub const ARMU_ERRNO_EISDIR: i32 = 21;
/// The Linux errno `EINVAL`, as a host function returns it negated.
pub const ARMU_ERRNO_EINVAL: i32 = 22;
/// The Linux errno `EMFILE`, as a host function returns it negated.
pub const ARMU_ERRNO_EMFILE: i32 = 24;
/// The Linux errno `ENOTTY`, as a host function returns it negated.
pub const ARMU_ERRNO_ENOTTY: i32 = 25;
/// The Linux errno `EFBIG`, as a host function returns it negated.
pub const ARMU_ERRNO_EFBIG: i32 = 27;
/// The Linux errno `ENOSPC`, as a host function returns it negated.
pub const ARMU_ERRNO_ENOSPC: i32 = 28;
/// The Linux errno `ESPIPE`, as a host function returns it negated.
pub const ARMU_ERRNO_ESPIPE: i32 = 29;
/// The Linux errno `EROFS`, as a host function returns it negated.
pub const ARMU_ERRNO_EROFS: i32 = 30;
/// The Linux errno `EPIPE`, as a host function returns it negated.
pub const ARMU_ERRNO_EPIPE: i32 = 32;
/// The Linux errno `ERANGE`, as a host function returns it negated.
pub const ARMU_ERRNO_ERANGE: i32 = 34;
/// The Linux errno `ENAMETOOLONG`, as a host function returns it negated.
pub const ARMU_ERRNO_ENAMETOOLONG: i32 = 36;
/// The Linux errno `ENOSYS`, as a host function returns it negated.
pub const ARMU_ERRNO_ENOSYS: i32 = 38;
/// The Linux errno `ENOTEMPTY`, as a host function returns it negated.
pub const ARMU_ERRNO_ENOTEMPTY: i32 = 39;
/// The Linux errno `ELOOP`, as a host function returns it negated.
pub const ARMU_ERRNO_ELOOP: i32 = 40;
/// The Linux errno `EOVERFLOW`, as a host function returns it negated.
pub const ARMU_ERRNO_EOVERFLOW: i32 = 75;

/// `open` access mode: for reading (the values of Linux for arm64).
pub const ARMU_HOST_O_RDONLY: u32 = 0;
/// `open` access mode: for writing.
pub const ARMU_HOST_O_WRONLY: u32 = 1;
/// `open` access mode: for reading and writing.
pub const ARMU_HOST_O_RDWR: u32 = 2;
/// `open` flags: the bits of the access mode, a value and not bits.
pub const ARMU_HOST_O_ACCMODE: u32 = 3;
/// `open` flag: create the file if it does not exist.
pub const ARMU_HOST_O_CREAT: u32 = 0o100;
/// `open` flag: with `ARMU_HOST_O_CREAT`, fail if the file exists.
pub const ARMU_HOST_O_EXCL: u32 = 0o200;
/// `open` flag: empty the file.
pub const ARMU_HOST_O_TRUNC: u32 = 0o1000;
/// `open` flag: every write goes to the end.
pub const ARMU_HOST_O_APPEND: u32 = 0o2000;
/// `open` flag: fail unless the path is a directory.
pub const ARMU_HOST_O_DIRECTORY: u32 = 0o40000;
/// `open` flag: fail if the last component is a symbolic link.
pub const ARMU_HOST_O_NOFOLLOW: u32 = 0o100000;
/// `seek` whence: from the start.
pub const ARMU_HOST_SEEK_SET: i32 = 0;
/// `seek` whence: from the position.
pub const ARMU_HOST_SEEK_CUR: i32 = 1;
/// `seek` whence: from the end.
pub const ARMU_HOST_SEEK_END: i32 = 2;
/// `stat`, `utimens`, `chmod` and `chown` flag (`AT_SYMLINK_NOFOLLOW` of Linux): the symbolic link itself, not its target.
pub const ARMU_HOST_AT_SYMLINK_NOFOLLOW: u32 = 0x100;
/// `clock` id: nanoseconds since 1970-01-01 UTC.
pub const ARMU_HOST_CLOCK_REALTIME: i32 = 0;
/// `clock` id: nanoseconds of a clock that is never set back.
pub const ARMU_HOST_CLOCK_MONOTONIC: i32 = 1;
/// `unlink` flag (`AT_REMOVEDIR` of Linux): remove an empty directory.
pub const ARMU_HOST_AT_REMOVEDIR: u32 = 0x200;
/// `utimens`: leave this time as it is.
pub const ARMU_HOST_TIME_OMIT: i64 = i64::MIN;
/// `chown`: leave the user or the group as it is.
pub const ARMU_HOST_ID_KEEP: u32 = u32::MAX;
/// `connect` kind: a TCP connection to an IPv6 address and a port.
pub const ARMU_HOST_STREAM_TCP: u32 = 1;
/// `connect` kind: a local stream socket named by a path, which the embedder answers.
pub const ARMU_HOST_STREAM_UNIX: u32 = 2;
/// `shutdown` value (`SHUT_RD` of Linux): no more reads.
pub const ARMU_HOST_SHUT_RD: u32 = 0;
/// `shutdown` value (`SHUT_WR`): no more writes.
pub const ARMU_HOST_SHUT_WR: u32 = 1;
/// `shutdown` value (`SHUT_RDWR`): neither.
pub const ARMU_HOST_SHUT_RDWR: u32 = 2;
/// `shutdown` value of the table's own: reset the connection.
pub const ARMU_HOST_SHUT_RESET: u32 = 3;
/// `open_datagram` kind: a UDP endpoint.
pub const ARMU_HOST_DATAGRAM_UDP: u32 = 1;
/// The Linux errno `EMSGSIZE`, as a host function returns it negated.
pub const ARMU_ERRNO_EMSGSIZE: i32 = 90;

/// `ioctl` only: the answer is not ready (`ARMU_HOST_NOT_NOW`).
pub const ARMU_HOST_NOT_NOW: i32 = -65537;

/// What a guest's `ioctl` asks of a host (`armu_host_ioctl_call`, 48 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ArmuHostIoctlCall {
    /// The calling process.
    pub pid: i64,
    /// The calling thread.
    pub tid: i64,
    /// The request as the guest passed it, its low 32 bits.
    pub request: u64,
    /// The argument as passed: a value, or a guest address.
    pub arg: u64,
    /// The ELF class of the caller: 32 or 64.
    pub bits: u32,
    /// The `O_*` status flags of the open file.
    pub status: u32,
    /// Zero.
    pub reserved: u64,
}
const _: () = assert!(core::mem::size_of::<ArmuHostIoctlCall>() == 48);

/// What a host says about a file (`armu_host_stat`, 96 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ArmuHostStat {
    /// The inode number.
    pub ino: u64,
    /// The size in bytes; of a symbolic link, the length of its target.
    pub size: u64,
    /// The time of the last access, in nanoseconds since 1970-01-01 UTC.
    pub atime_ns: i64,
    /// The time of the last change of the content.
    pub mtime_ns: i64,
    /// The time of the last change of the inode.
    pub ctime_ns: i64,
    /// The Linux `st_mode` bits: file type and permissions.
    pub mode: u32,
    /// The number of names the file has.
    pub nlink: u32,
    /// The owning user.
    pub uid: u32,
    /// The owning group.
    pub gid: u32,
    /// The device number of a character device in the encoding of AArch64 Linux, else 0.
    pub rdev: u64,
    /// Persistent identity of an open regular file or directory: zero if unknown, u64::MAX when its inode is never reused, or a generation supplied by the host.
    pub file_identity: u64,
    /// Zero; the place of later members.
    pub reserved: [u64; 3],
}
const _: () = assert!(core::mem::size_of::<ArmuHostStat>() == 96);

/// What a host says about the file system a path is on (`armu_host_statfs`, 96 bytes), in the fields of the Linux `statfs` structure.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ArmuHostStatfs {
    /// The file-system magic number of Linux (`type` in C).
    pub kind: u64,
    /// The preferred size of a transfer in bytes.
    pub bsize: u64,
    /// The size of the file system in units of `frsize`.
    pub blocks: u64,
    /// The free units.
    pub bfree: u64,
    /// The free units an unprivileged user may take.
    pub bavail: u64,
    /// The number of inodes.
    pub files: u64,
    /// The free inodes.
    pub ffree: u64,
    /// The longest file name in bytes.
    pub namelen: u32,
    /// The unit of `blocks`, `bfree` and `bavail` in bytes.
    pub frsize: u32,
    /// Zero; the place of later members.
    pub reserved: [u64; 4],
}
const _: () = assert!(core::mem::size_of::<ArmuHostStatfs>() == 96);

/// The host table (`armu_host`): what an embedder gives the Linux layer to reach the outside. Every function gets `user` first and returns a count
/// or 0, or a negated `ARMU_ERRNO_*` value. `armu_linux_new` copies the table and refuses one that lacks a required function; `None` is the null
/// pointer of C. [`ArmuHost::EMPTY`] has `size` filled and no function.
// The field order is the order of the C struct.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ArmuHost {
    /// The bytes of the table as the caller has it: `sizeof(armu_host)`.
    pub size: u32,
    /// 0.
    pub reserved: u32,
    /// Passed to every function as its first argument.
    pub user: *mut c_void,
    /// Reads from a handle at its position.
    pub read: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32, buf: *mut c_void, n: usize) -> i32>,
    /// Writes to a handle at its position.
    pub write: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32, buf: *const c_void, n: usize) -> i32>,
    /// Moves the position of a handle and returns it.
    pub seek: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32, offset: i64, whence: i32) -> i64>,
    /// Closes a handle.
    pub close: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32) -> i32>,
    /// Opens a path with `ARMU_HOST_O_*` flags and returns a handle.
    pub open: Option<unsafe extern "C" fn(user: *mut c_void, path: *const u8, path_len: usize, flags: u32, mode: u32) -> i32>,
    /// Describes the file at a path.
    pub stat: Option<unsafe extern "C" fn(user: *mut c_void, path: *const u8, path_len: usize, flags: u32, out: *mut ArmuHostStat) -> i32>,
    /// Describes the file of a handle.
    pub fstat: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32, out: *mut ArmuHostStat) -> i32>,
    /// Reads entries of an open directory.
    pub readdir: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32, buf: *mut c_void, n: usize) -> i32>,
    /// The time of an `ARMU_HOST_CLOCK_*` clock in nanoseconds.
    pub clock: Option<unsafe extern "C" fn(user: *mut c_void, id: i32) -> i64>,
    /// Fills a buffer with random bytes.
    pub random: Option<unsafe extern "C" fn(user: *mut c_void, buf: *mut c_void, n: usize) -> i32>,
    /// Makes a directory.
    pub mkdir: Option<unsafe extern "C" fn(user: *mut c_void, path: *const u8, path_len: usize, mode: u32) -> i32>,
    /// Removes a name, or with `ARMU_HOST_AT_REMOVEDIR` an empty directory.
    pub unlink: Option<unsafe extern "C" fn(user: *mut c_void, path: *const u8, path_len: usize, flags: u32) -> i32>,
    /// Renames a file, replacing the target.
    pub rename: Option<unsafe extern "C" fn(user: *mut c_void, from: *const u8, from_len: usize, to: *const u8, to_len: usize) -> i32>,
    /// Sets the access and modification times of a path.
    pub utimens: Option<unsafe extern "C" fn(user: *mut c_void, path: *const u8, path_len: usize, flags: u32, atime_ns: i64, mtime_ns: i64) -> i32>,
    /// Reads the target of a symbolic link.
    pub readlink: Option<unsafe extern "C" fn(user: *mut c_void, path: *const u8, path_len: usize, buf: *mut c_void, n: usize) -> i32>,
    /// Waits for a time in nanoseconds, or until the embedder has news.
    pub sleep: Option<unsafe extern "C" fn(user: *mut c_void, ns: i64) -> i32>,
    /// Sets the permissions of a path.
    pub chmod: Option<unsafe extern "C" fn(user: *mut c_void, path: *const u8, path_len: usize, flags: u32, mode: u32) -> i32>,
    /// Sets the permissions of the file of a handle.
    pub fchmod: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32, mode: u32) -> i32>,
    /// Sets the owner of a path.
    pub chown: Option<unsafe extern "C" fn(user: *mut c_void, path: *const u8, path_len: usize, flags: u32, uid: u32, gid: u32) -> i32>,
    /// Sets the owner of the file of a handle.
    pub fchown: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32, uid: u32, gid: u32) -> i32>,
    /// Makes a symbolic link.
    pub symlink: Option<unsafe extern "C" fn(user: *mut c_void, target: *const u8, target_len: usize, path: *const u8, path_len: usize) -> i32>,
    /// Makes a second name of a file.
    pub link: Option<unsafe extern "C" fn(user: *mut c_void, from: *const u8, from_len: usize, to: *const u8, to_len: usize) -> i32>,
    /// Sets the size of the file of a handle.
    pub ftruncate: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32, size: i64) -> i32>,
    /// Describes the file system a path is on.
    pub statfs: Option<unsafe extern "C" fn(user: *mut c_void, path: *const u8, path_len: usize, out: *mut ArmuHostStatfs) -> i32>,
    /// What a handle is ready for, in the values of Linux poll events.
    pub poll: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32, events: u32) -> i32>,
    // The streams: null in the table of a host that has none.
    /// Starts a connection outside the run and returns its handle; null in a host without streams.
    pub connect: Option<unsafe extern "C" fn(user: *mut c_void, kind: u32, name: *const u8, name_len: usize) -> i32>,
    /// Whether a connection is made, pending or failed.
    pub connect_status: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32) -> i32>,
    /// Ends directions of a connection (`ARMU_HOST_SHUT_*`).
    pub shutdown: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32, how: u32) -> i32>,
    // The datagrams: null in the table of a host that has none.
    /// Opens a datagram endpoint; null in a host without datagrams.
    pub open_datagram: Option<unsafe extern "C" fn(user: *mut c_void, kind: u32) -> i32>,
    /// Sends one datagram to an address.
    pub sendto: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32, name: *const u8, name_len: usize, buf: *const c_void, n: usize) -> i32>,
    /// Receives one datagram and its source.
    pub recvfrom: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32, name: *mut u8, name_len: usize, buf: *mut c_void, n: usize) -> i32>,
    // The devices of the host: null in the table of a host that has none.
    /// The `ioctl` of a guest on a device of the host (with `ArmuLinuxConfig::host_devices`).
    pub ioctl: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32, call: *const ArmuHostIoctlCall) -> i32>,
    /// Whether a device may be mapped shared.
    pub mappable: Option<unsafe extern "C" fn(user: *mut c_void, fd: i32, offset: u64, len: u64, prot: u32) -> i32>,
}

impl ArmuHost {
    /// A table of this version with no function: a host fills in what it has.
    pub const EMPTY: ArmuHost = ArmuHost {
        size: core::mem::size_of::<ArmuHost>() as u32,
        reserved: 0,
        user: core::ptr::null_mut(),
        read: None,
        write: None,
        seek: None,
        close: None,
        open: None,
        stat: None,
        fstat: None,
        readdir: None,
        clock: None,
        random: None,
        mkdir: None,
        unlink: None,
        rename: None,
        utimens: None,
        readlink: None,
        sleep: None,
        chmod: None,
        fchmod: None,
        chown: None,
        fchown: None,
        symlink: None,
        link: None,
        ftruncate: None,
        statfs: None,
        poll: None,
        connect: None,
        connect_status: None,
        shutdown: None,
        open_datagram: None,
        sendto: None,
        recvfrom: None,
        ioctl: None,
        mappable: None,
    };
    // Whether the table has every function a host must have (host.h says which may be null, and what the layer answers for each).
    pub(crate) fn complete(&self) -> bool {
        self.read.is_some()
            && self.write.is_some()
            && self.seek.is_some()
            && self.close.is_some()
            && self.open.is_some()
            && self.stat.is_some()
            && self.fstat.is_some()
            && self.readdir.is_some()
            && self.clock.is_some()
            && self.random.is_some()
            && self.mkdir.is_some()
            && self.unlink.is_some()
            && self.rename.is_some()
            && self.utimens.is_some()
            && self.readlink.is_some()
            && self.chmod.is_some()
            && self.fchmod.is_some()
            && self.chown.is_some()
            && self.fchown.is_some()
            && self.symlink.is_some()
            && self.ftruncate.is_some()
            && self.statfs.is_some()
    }
}
impl Default for ArmuHost {
    fn default() -> ArmuHost {
        ArmuHost::EMPTY
    }
}

// What the layer keeps about the host outside the table, so that a restored run can go on with a host of its own (linux.h, "Snapshot and restore").
#[derive(Default)]
pub(crate) struct HostState {
    // The copy of the caller's table that armu_linux_new took, with what a shorter table lacks left null. Written before the first Host is made.
    pub table: ArmuHost,
    // armu_linux_notify came and the run has not counted it yet (ArmuLinux::pass). The mark is here and not in ArmuLinux because the call comes
    // from a host function, inside armu_linux_step, which holds the one exclusive reference to the run: this state is only ever shared.
    pub notified: Cell<bool>,
    // armu_linux_step is in progress. A host function that calls the layer on the run it was called from is refused by this mark, which the entry
    // points read before they take the run (Handle in lib.rs).
    pub running: Cell<bool>,
    pub epoch: Cell<u32>,       // counts restores: a file whose epoch is not this one holds a handle of a host that is gone
    pub mono_offset: Cell<i64>, // added to the host's monotonic clock to give the guest a clock that a restore does not set back
    pub mono_last: Cell<i64>,   // the last value the guest's monotonic clock gave (Host::clock)
    pub objects: Cell<u64>,     // the shared objects made since the run began (shared.rs)
    pub ran_ns: Cell<u64>,      // the host time every thread of every process has run since the run began (the user time of /proc/stat)
    pub(crate) locks: std::cell::RefCell<crate::lock::Locks>, // the record locks of every process
    pub(crate) ofd_holders: Cell<i64>,
    pub(crate) shared_maps: std::cell::RefCell<crate::lock::SharedMaps>, // the files that processes map MAP_SHARED as copies (mm.rs)
    // The shared objects of files (shared_file.rs), one for each file that a mapping shares, and whether one could not be written back.
    pub(crate) files: std::cell::RefCell<std::collections::BTreeMap<crate::shared_file::FileKey, std::rc::Weak<crate::shared::Object>>>,
    pub(crate) lost_write: Cell<bool>,
    pub(crate) places: std::cell::RefCell<crate::place::Places>, // the names of the working directories and open files, which renames rewrite
    pub(crate) busy: std::cell::RefCell<crate::lock::Busy>,      // the files that are written or executed
    pub(crate) ipc: std::cell::RefCell<crate::syscall::calls::ipc::Ipc>, // the System V objects of every process
    // What the processes share of the handles and of the queues (calls/handles_state.rs, calls/queues_state.rs).
    pub(crate) handles: std::cell::RefCell<crate::syscall::calls::handles_state::Global>,
    pub(crate) queues: std::cell::RefCell<crate::syscall::calls::queues_state::Global>,
    // The descriptors in flight (calls/passing_state.rs).
    pub(crate) flight: crate::syscall::calls::passing_state::Flight,
    // The names of the sockets (calls/sockets_state.rs).
    pub(crate) sockets: std::cell::RefCell<crate::syscall::calls::sockets_state::Global>,
    pub(crate) charged: Cell<u64>,         // the bytes charged to the budget of host memory (calls/hooks.rs)
    pub(crate) timerfds: Cell<u64>,        // the timerfds that are open, in all processes (calls/timers_state.rs, armed)
    pub stale: Cell<Option<&'static str>>, // a file opened again after a restore is not the file it was: the run stops at the end of the system call (syscall.rs, dispatch)
    pub host_wait: Cell<bool>, // the system call in progress asked the host for bytes, room or events and got none: a wait it starts is one the host can end
    // The ends of the connections from outside the run that the embedder holds (calls/inbound_state.rs).
    pub(crate) inbound: std::cell::RefCell<crate::syscall::calls::sockets_state::inbound_state::Inbound>,
    // The ports of the datagram sockets (calls/datagrams_state.rs).
    pub(crate) datagrams: std::cell::RefCell<crate::syscall::calls::datagrams_state::Global>,
    // The netlink sockets, for the ports they hold (calls/netlink_state.rs).
    pub(crate) netlink: std::cell::RefCell<crate::syscall::calls::netlink_state::Global>,
    // The first touches recorded, when the run asks for them (touch.rs).
    pub(crate) touch: std::cell::RefCell<crate::touch::TouchLog>,
    pub(crate) profile_period: Cell<u64>,
    pub(crate) profile: std::cell::RefCell<Option<armuser_elf::Profile>>,
    pub(crate) spaces: Cell<u64>,
    #[cfg(armuser_sched_trace)]
    pub(crate) traced_key: Cell<Option<[u32; 4]>>,
    // The page source of the run and its counts, when the run has one (source.rs).
    pub(crate) source: crate::source::State,
    pub(crate) hostcall_region_size: Cell<u64>, // armu_linux_config.hostcall_region_size: every engine is made with the region (hostcall.rs)
    pub(crate) direct_mmap: Cell<bool>,
    pub(crate) processors: Cell<u32>,
    pub(crate) start_ns: Cell<i64>,     // the monotonic clock of the guest when the run began
    pub(crate) boot_id: Cell<[u8; 16]>, // /proc/sys/kernel/random/boot_id, zeros until it is first read
    pub(crate) inos: Cell<u64>,         // the inode numbers given to files without a handle of the host
    pub(crate) node_inos: RefCell<(std::collections::BTreeMap<crate::procfs::Node, u32>, u32)>, // those of the files of /proc, and the last one given
    pub(crate) jit: crate::jit::Session,
    pub(crate) host_devices: Cell<bool>, // armu_linux_config.host_devices: the layer forwards the calls of the devices of the host (device.rs)
    // The process whose ioctl is inside armu_host.ioctl, for armu_linux_ioctl_read and _write, which the host calls on the run while the step holds it (device.rs).
    pub(crate) device_call: Cell<Option<core::ptr::NonNull<crate::Proc>>>,
}

impl HostState {
    pub(crate) fn new_ino(&self) -> u64 {
        self.inos.set(self.inos.get() + 1);
        self.inos.get()
    }
}

// The one owner of the HostState of a run. It is a raw pointer and not a Box, because the state is shared for as long as it lives: every Host of the
// run and armu_linux_notify reach it while a run is in progress, and each reaches it through a shared reference made from this one pointer. A Box
// would claim to be the only way to it.
pub(crate) struct Shared(core::ptr::NonNull<HostState>);

#[allow(unsafe_code)]
impl Shared {
    pub fn new(state: HostState) -> Shared {
        Shared(core::ptr::NonNull::from(Box::leak(Box::new(state))))
    }
    pub fn as_ptr(&self) -> *const HostState {
        self.0.as_ptr()
    }
    // The table and the state behind the methods of Host. Every Host must be gone before this owner is dropped: ArmuLinux declares it last.
    pub fn host(&self) -> Host {
        Host(unsafe { core::ptr::addr_of!((*self.0.as_ptr()).table) }, self.0.as_ptr())
    }
}
#[allow(unsafe_code)]
impl core::ops::Deref for Shared {
    type Target = HostState;
    fn deref(&self) -> &HostState {
        unsafe { self.0.as_ref() }
    }
}
#[allow(unsafe_code)]
impl Drop for Shared {
    fn drop(&mut self) {
        drop(unsafe { Box::from_raw(self.0.as_ptr()) });
    }
}

// The host table behind safe methods. Buffers are slices, so the host is never handed a length that its slice does not hold, and a count the host
// returns is clamped to the buffer it was given. A function the table does not have answers what host.h gives for it: ARMU_ERRNO_ENOSYS, or
// ARMU_ERRNO_EAGAIN from sleep and every event asked from poll; armu_linux_new has refused a table that lacks a required one.
#[derive(Clone, Copy)]
pub(crate) struct Host(*const ArmuHost, *const HostState);

#[allow(unsafe_code)]
impl Host {
    fn t(&self) -> &ArmuHost {
        unsafe { &*self.0 }
    }
    pub fn state(&self) -> &HostState {
        unsafe { &*self.1 }
    }
    // A negative answer below -4095 is no errno (host.h): the guest gets EIO, as for every other answer of the host that is no errno, and not a value
    // that libc would take for a count. ARMU_HOST_FETCH_FIRST is the table's own and stays.
    fn bounded(r: i32) -> i32 {
        if r < -4095 && r != crate::fetch::ARMU_HOST_FETCH_FIRST {
            -ARMU_ERRNO_EIO
        } else {
            r
        }
    }
    fn clamp(r: i32, len: usize) -> i32 {
        let r = Self::bounded(r);
        if r > 0 && (r as usize) > len {
            i32::try_from(len).unwrap_or(i32::MAX)
        } else {
            r
        }
    }
    // "Fetch first" (host.h) from read, write or ftruncate, for n bytes of the file of fd (at the offset `at`, or at its position). The
    // handler gets an error that is no errno (fetch.rs, AGAIN) and answers it as it answers any error of the host; what was wanted is
    // kept for the end of the system call, where the call is made again (ArmuLinux::syscall). A host that never answers it pays the test.
    fn fetched(&self, fd: i32, n: u64, at: Option<u64>, r: i32) -> i32 {
        if r != crate::fetch::ARMU_HOST_FETCH_FIRST {
            return r;
        }
        // The position is read only for a descriptor that turns out to be a file (fetch.rs, file_fetch): a standard stream has none.
        self.state().source.fetch.file(fd, at.unwrap_or(crate::fetch::AT_POSITION), n);
        crate::fetch::AGAIN
    }
    pub fn read(&self, fd: i32, buf: &mut [u8]) -> i32 {
        let t = self.t();
        Self::clamp(
            match t.read {
                Some(f) => self.fetched(fd, buf.len() as u64, None, unsafe { f(t.user, fd, buf.as_mut_ptr() as *mut c_void, buf.len()) }),
                None => -ARMU_ERRNO_ENOSYS,
            },
            buf.len(),
        )
    }
    // read into and write from a span of guest memory, without a copy.
    pub fn read_span(&self, fd: i32, span: &GuestSpanMut) -> i32 {
        let (p, n) = span.raw();
        let t = self.t();
        Self::clamp(
            match t.read {
                Some(f) => self.fetched(fd, n as u64, None, unsafe { f(t.user, fd, p as *mut c_void, n) }),
                None => -ARMU_ERRNO_ENOSYS,
            },
            n,
        )
    }
    pub fn write_span(&self, fd: i32, span: &GuestSpan) -> i32 {
        let (p, n) = span.raw();
        let t = self.t();
        Self::clamp(
            match t.write {
                Some(f) => self.fetched(fd, n as u64, None, unsafe { f(t.user, fd, p as *const c_void, n) }),
                None => -ARMU_ERRNO_ENOSYS,
            },
            n,
        )
    }
    pub fn write(&self, fd: i32, buf: &[u8]) -> i32 {
        let t = self.t();
        Self::clamp(
            match t.write {
                Some(f) => self.fetched(fd, buf.len() as u64, None, unsafe { f(t.user, fd, buf.as_ptr() as *const c_void, buf.len()) }),
                None => -ARMU_ERRNO_ENOSYS,
            },
            buf.len(),
        )
    }
    pub fn seek(&self, fd: i32, offset: i64, whence: i32) -> i64 {
        let t = self.t();
        match t.seek {
            Some(f) => {
                let r = unsafe { f(t.user, fd, offset, whence) };
                if r < -4095 {
                    -(ARMU_ERRNO_EIO as i64)
                } else {
                    r
                }
            }
            None => -(ARMU_ERRNO_ENOSYS as i64),
        }
    }
    pub fn close(&self, fd: i32) -> i32 {
        let t = self.t();
        match t.close {
            Some(f) => Self::bounded(unsafe { f(t.user, fd) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn open(&self, path: &[u8], flags: u32, mode: u32) -> i32 {
        let t = self.t();
        match t.open {
            Some(f) => Self::bounded(unsafe { f(t.user, path.as_ptr(), path.len(), flags, mode) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn stat(&self, path: &[u8], flags: u32, out: &mut ArmuHostStat) -> i32 {
        out.file_identity = 0;
        out.reserved = [0; 3];
        let t = self.t();
        match t.stat {
            Some(f) => Self::bounded(unsafe { f(t.user, path.as_ptr(), path.len(), flags, out) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn fstat(&self, fd: i32, out: &mut ArmuHostStat) -> i32 {
        out.file_identity = 0;
        out.reserved = [0; 3];
        let t = self.t();
        match t.fstat {
            Some(f) => Self::bounded(unsafe { f(t.user, fd, out) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn readdir(&self, fd: i32, buf: &mut [u8]) -> i32 {
        let t = self.t();
        Self::clamp(
            match t.readdir {
                Some(f) => unsafe { f(t.user, fd, buf.as_mut_ptr() as *mut c_void, buf.len()) },
                None => -ARMU_ERRNO_ENOSYS,
            },
            buf.len(),
        )
    }
    // The monotonic clock is the host's plus the offset a restore set, so a guest never sees it go back. An error of the host stays an error.
    pub fn clock(&self, id: i32) -> i64 {
        let ns = self.clock_raw(id);
        if id == ARMU_HOST_CLOCK_MONOTONIC && ns >= 0 {
            // The last value the guest's clock gave is where a restore goes on from, so the layer need not read the host's clock once more to know it.
            let now = ns.saturating_add(self.state().mono_offset.get());
            self.state().mono_last.set(now);
            return now;
        }
        ns
    }
    pub fn clock_raw(&self, id: i32) -> i64 {
        let t = self.t();
        match t.clock {
            Some(f) => unsafe { f(t.user, id) },
            None => -(ARMU_ERRNO_ENOSYS as i64),
        }
    }
    pub fn random(&self, buf: &mut [u8]) -> i32 {
        let t = self.t();
        match t.random {
            Some(f) => unsafe { f(t.user, buf.as_mut_ptr() as *mut c_void, buf.len()) },
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn mkdir(&self, path: &[u8], mode: u32) -> i32 {
        let t = self.t();
        match t.mkdir {
            Some(f) => Self::bounded(unsafe { f(t.user, path.as_ptr(), path.len(), mode) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn unlink(&self, path: &[u8], flags: u32) -> i32 {
        let t = self.t();
        match t.unlink {
            Some(f) => Self::bounded(unsafe { f(t.user, path.as_ptr(), path.len(), flags) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn rename(&self, from: &[u8], to: &[u8]) -> i32 {
        let t = self.t();
        match t.rename {
            Some(f) => Self::bounded(unsafe { f(t.user, from.as_ptr(), from.len(), to.as_ptr(), to.len()) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn utimens(&self, path: &[u8], flags: u32, atime_ns: i64, mtime_ns: i64) -> i32 {
        let t = self.t();
        match t.utimens {
            Some(f) => Self::bounded(unsafe { f(t.user, path.as_ptr(), path.len(), flags, atime_ns, mtime_ns) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn readlink(&self, path: &[u8], buf: &mut [u8]) -> i32 {
        let t = self.t();
        Self::clamp(
            match t.readlink {
                Some(f) => unsafe { f(t.user, path.as_ptr(), path.len(), buf.as_mut_ptr() as *mut c_void, buf.len()) },
                None => -ARMU_ERRNO_ENOSYS,
            },
            buf.len(),
        )
    }
    pub fn sleep(&self, ns: i64) -> i32 {
        let t = self.t();
        match t.sleep {
            Some(f) => unsafe { f(t.user, ns) },
            None => -ARMU_ERRNO_EAGAIN,
        }
    }
    pub fn chmod(&self, path: &[u8], flags: u32, mode: u32) -> i32 {
        let t = self.t();
        match t.chmod {
            Some(f) => Self::bounded(unsafe { f(t.user, path.as_ptr(), path.len(), flags, mode) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn fchmod(&self, fd: i32, mode: u32) -> i32 {
        let t = self.t();
        match t.fchmod {
            Some(f) => Self::bounded(unsafe { f(t.user, fd, mode) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn chown(&self, path: &[u8], flags: u32, uid: u32, gid: u32) -> i32 {
        let t = self.t();
        match t.chown {
            Some(f) => Self::bounded(unsafe { f(t.user, path.as_ptr(), path.len(), flags, uid, gid) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn fchown(&self, fd: i32, uid: u32, gid: u32) -> i32 {
        let t = self.t();
        match t.fchown {
            Some(f) => Self::bounded(unsafe { f(t.user, fd, uid, gid) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn symlink(&self, target: &[u8], path: &[u8]) -> i32 {
        let t = self.t();
        match t.symlink {
            Some(f) => Self::bounded(unsafe { f(t.user, target.as_ptr(), target.len(), path.as_ptr(), path.len()) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn link(&self, from: &[u8], to: &[u8]) -> i32 {
        let t = self.t();
        match t.link {
            Some(f) => Self::bounded(unsafe { f(t.user, from.as_ptr(), from.len(), to.as_ptr(), to.len()) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn ftruncate(&self, fd: i32, size: i64) -> i32 {
        let t = self.t();
        match t.ftruncate {
            Some(f) => self.fetched(fd, u64::try_from(size).unwrap_or(0), Some(0), Self::bounded(unsafe { f(t.user, fd, size) })),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn statfs(&self, path: &[u8], out: &mut ArmuHostStatfs) -> i32 {
        out.reserved = [0; 4];
        let t = self.t();
        match t.statfs {
            Some(f) => Self::bounded(unsafe { f(t.user, path.as_ptr(), path.len(), out) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    // The poll events, of those asked, that the stream fd of the host is ready for, with POLLERR and POLLHUP when the host reports them. A host
    // that fails the call is taken as ready, so that the read or the write that follows gets the error.
    pub fn poll(&self, fd: i32, events: u16) -> u16 {
        const ALWAYS: u16 = 8 | 16 | 0x2000; // POLLERR, POLLHUP, POLLRDHUP
        let asked = events & (1 | 4); // POLLIN, POLLOUT: all a host answers for
        let t = self.t();
        // A table without poll is a host whose streams never say "not now": every event asked is ready (host.h).
        let r = match t.poll {
            Some(f) => unsafe { f(t.user, fd, asked as u32) },
            None => asked as i32,
        };
        if r < 0 {
            return asked;
        }
        let ready = r as u16 & (asked | ALWAYS);
        if ready & asked != asked {
            self.state().host_wait.set(true);
        }
        ready
    }
    // The ioctl of the host (host.h): a result, or a negated errno, ARMU_HOST_NOT_NOW or ARMU_HOST_FETCH_FIRST as the host answered. A value that is none of
    // those is Err with the number, and the caller stops the run. A table without the function answers ENOTTY, as a file that has no such request does.
    pub fn ioctl(&self, fd: i32, call: &ArmuHostIoctlCall) -> Result<i32, i32> {
        let t = self.t();
        let Some(f) = t.ioctl else { return Ok(-ARMU_ERRNO_ENOTTY) };
        let r = unsafe { f(t.user, fd, call) };
        if r >= -4095 || r == crate::fetch::ARMU_HOST_FETCH_FIRST || r == ARMU_HOST_NOT_NOW {
            Ok(r)
        } else {
            Err(r)
        }
    }
    // Whether the host lets the device fd be mapped (host.h): Ok(0) grants, Ok(negated errno) refuses, and Err is an answer that is none of them. A table without the
    // function refuses with ENODEV.
    pub fn mappable(&self, fd: i32, offset: u64, len: u64, prot: u32) -> Result<i32, i32> {
        let t = self.t();
        let Some(f) = t.mappable else { return Ok(-ARMU_ERRNO_ENODEV) };
        let r = unsafe { f(t.user, fd, offset, len, prot) };
        if (-4095..=0).contains(&r) {
            Ok(r)
        } else {
            Err(r)
        }
    }
    // Whether the table has all three stream functions, which come together (host.h, "Streams").
    pub fn has_streams(&self) -> bool {
        let t = self.t();
        t.connect.is_some() && t.connect_status.is_some() && t.shutdown.is_some()
    }
    // The stream calls. A table without them answers ARMU_ERRNO_ENOSYS, which is also what a host that has the entry and no streams answers.
    pub fn connect(&self, kind: u32, name: &[u8]) -> i32 {
        let t = self.t();
        match t.connect {
            Some(connect) => Self::bounded(unsafe { connect(t.user, kind, name.as_ptr(), name.len()) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    // A host that answers "not now" can end the wait of the call that asked.
    pub fn connect_status(&self, fd: i32) -> i32 {
        let t = self.t();
        let r = match t.connect_status {
            Some(connect_status) => Self::bounded(unsafe { connect_status(t.user, fd) }),
            None => -ARMU_ERRNO_ENOSYS,
        };
        if r == -ARMU_ERRNO_EAGAIN {
            self.state().host_wait.set(true);
        }
        r
    }
    pub fn shutdown(&self, fd: i32, how: u32) -> i32 {
        let t = self.t();
        match t.shutdown {
            Some(shutdown) => Self::bounded(unsafe { shutdown(t.user, fd, how) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    // Whether the table has all three datagram functions, which come together (host.h, "Datagrams").
    pub fn has_datagrams(&self) -> bool {
        let t = self.t();
        t.open_datagram.is_some() && t.sendto.is_some() && t.recvfrom.is_some()
    }
    // The datagram calls. A table without them answers ARMU_ERRNO_ENOSYS, which is also what a host that has the entry and no datagrams answers.
    pub fn open_datagram(&self, kind: u32) -> i32 {
        let t = self.t();
        match t.open_datagram {
            Some(open_datagram) => Self::bounded(unsafe { open_datagram(t.user, kind) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    pub fn sendto(&self, fd: i32, name: &[u8], buf: &[u8]) -> i32 {
        let t = self.t();
        match t.sendto {
            Some(sendto) => Self::bounded(unsafe { sendto(t.user, fd, name.as_ptr(), name.len(), buf.as_ptr() as *const c_void, buf.len()) }),
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
    // The result is the whole length of the datagram, of which the host wrote at most buf.len() bytes: a length no datagram has is cut to the
    // longest one.
    pub fn recvfrom(&self, fd: i32, name: &mut [u8; 18], buf: &mut [u8]) -> i32 {
        let t = self.t();
        match t.recvfrom {
            Some(recvfrom) => unsafe {
                Self::bounded(recvfrom(t.user, fd, name.as_mut_ptr(), name.len(), buf.as_mut_ptr() as *mut c_void, buf.len())).min(65535)
            },
            None => -ARMU_ERRNO_ENOSYS,
        }
    }
}
