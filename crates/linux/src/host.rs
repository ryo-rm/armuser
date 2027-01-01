//! The host table of `include/armuser/host.h`: the functions through which the Linux layer reaches files, clocks, random numbers and the network,
//! with the constants they take and return. The header holds the contract of every function.
use armuser_linux_logic::errno::Errno;
use core::ffi::c_void;

mod call;
mod hooks;
mod state;
pub(crate) use call::Ask;
pub(crate) use hooks::{Clock, FileKind};
pub(crate) use state::{Host, HostState, Shared};

// The ARMU_ERRNO_E* numbers are the Linux errno numbers, so the layer passes them to the guest unchanged.
/// The Linux errno `EPERM`, as a host function returns it negated.
pub const ARMU_ERRNO_EPERM: i32 = Errno::EPERM.get();
/// The Linux errno `ENOENT`, as a host function returns it negated.
pub const ARMU_ERRNO_ENOENT: i32 = Errno::ENOENT.get();
/// The Linux errno `ESRCH`, as a host function returns it negated.
pub const ARMU_ERRNO_ESRCH: i32 = Errno::ESRCH.get();
/// The Linux errno `EIO`, as a host function returns it negated.
pub const ARMU_ERRNO_EIO: i32 = Errno::EIO.get();
/// The Linux errno `ENXIO`, as a host function returns it negated.
pub const ARMU_ERRNO_ENXIO: i32 = Errno::ENXIO.get();
/// The Linux errno `EBADF`, as a host function returns it negated.
pub const ARMU_ERRNO_EBADF: i32 = Errno::EBADF.get();
/// The Linux errno `EAGAIN`, as a host function returns it negated.
pub const ARMU_ERRNO_EAGAIN: i32 = Errno::EAGAIN.get();
/// The Linux errno `ENOMEM`, as a host function returns it negated.
pub const ARMU_ERRNO_ENOMEM: i32 = Errno::ENOMEM.get();
/// The Linux errno `EACCES`, as a host function returns it negated.
pub const ARMU_ERRNO_EACCES: i32 = Errno::EACCES.get();
/// The Linux errno `EFAULT`, as a host function returns it negated.
pub const ARMU_ERRNO_EFAULT: i32 = Errno::EFAULT.get();
/// The Linux errno `EEXIST`, as a host function returns it negated.
pub const ARMU_ERRNO_EEXIST: i32 = Errno::EEXIST.get();
/// The Linux errno `ENODEV`, as a host function returns it negated.
pub const ARMU_ERRNO_ENODEV: i32 = Errno::ENODEV.get();
/// The Linux errno `ENOTDIR`, as a host function returns it negated.
pub const ARMU_ERRNO_ENOTDIR: i32 = Errno::ENOTDIR.get();
/// The Linux errno `EISDIR`, as a host function returns it negated.
pub const ARMU_ERRNO_EISDIR: i32 = Errno::EISDIR.get();
/// The Linux errno `EINVAL`, as a host function returns it negated.
pub const ARMU_ERRNO_EINVAL: i32 = Errno::EINVAL.get();
/// The Linux errno `EMFILE`, as a host function returns it negated.
pub const ARMU_ERRNO_EMFILE: i32 = Errno::EMFILE.get();
/// The Linux errno `ENOTTY`, as a host function returns it negated.
pub const ARMU_ERRNO_ENOTTY: i32 = Errno::ENOTTY.get();
/// The Linux errno `EFBIG`, as a host function returns it negated.
pub const ARMU_ERRNO_EFBIG: i32 = Errno::EFBIG.get();
/// The Linux errno `ENOSPC`, as a host function returns it negated.
pub const ARMU_ERRNO_ENOSPC: i32 = Errno::ENOSPC.get();
/// The Linux errno `ESPIPE`, as a host function returns it negated.
pub const ARMU_ERRNO_ESPIPE: i32 = Errno::ESPIPE.get();
/// The Linux errno `EROFS`, as a host function returns it negated.
pub const ARMU_ERRNO_EROFS: i32 = Errno::EROFS.get();
/// The Linux errno `EPIPE`, as a host function returns it negated.
pub const ARMU_ERRNO_EPIPE: i32 = Errno::EPIPE.get();
/// The Linux errno `ERANGE`, as a host function returns it negated.
pub const ARMU_ERRNO_ERANGE: i32 = Errno::ERANGE.get();
/// The Linux errno `ENAMETOOLONG`, as a host function returns it negated.
pub const ARMU_ERRNO_ENAMETOOLONG: i32 = Errno::ENAMETOOLONG.get();
/// The Linux errno `ENOSYS`, as a host function returns it negated.
pub const ARMU_ERRNO_ENOSYS: i32 = Errno::ENOSYS.get();
/// The Linux errno `ENOTEMPTY`, as a host function returns it negated.
pub const ARMU_ERRNO_ENOTEMPTY: i32 = Errno::ENOTEMPTY.get();
/// The Linux errno `ELOOP`, as a host function returns it negated.
pub const ARMU_ERRNO_ELOOP: i32 = Errno::ELOOP.get();
/// The Linux errno `EOVERFLOW`, as a host function returns it negated.
pub const ARMU_ERRNO_EOVERFLOW: i32 = Errno::EOVERFLOW.get();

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
pub const ARMU_ERRNO_EMSGSIZE: i32 = Errno::EMSGSIZE.get();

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

/// A signal or probe for a process outside the run (`armu_host_kill_call`).
#[repr(C)]
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct ArmuHostKillCall {
    /// Size in bytes, including any fields appended in later versions.
    pub size: u32,
    /// The target process.
    pub pid: i32,
    /// The signal number, or zero for a probe.
    pub sig: u32,
    /// The sending process.
    pub sender_pid: i32,
    /// The sender's real user ID.
    pub sender_uid: u32,
    /// The sender's effective user ID.
    pub sender_euid: u32,
    /// One if the sender has effective CAP_KILL, zero otherwise.
    pub sender_cap_kill: u32,
}

/// A process exit (`armu_host_process_exit`).
#[repr(C)]
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct ArmuHostProcessExit {
    /// Size in bytes, including any fields appended in later versions.
    pub size: u32,
    /// The process that ended.
    pub pid: i32,
    /// Thread that took the fatal signal, even when sent to the process, or zero if none.
    pub tid: i32,
    /// Complete wait4 status.
    pub wstatus: u32,
    /// The fatal signal's si_code, zero on normal exit.
    pub signal_code: i32,
    /// The fault's si_addr, zero otherwise.
    pub fault_address: u64,
    /// The sender's si_pid for SI_USER, SI_TKILL and SI_QUEUE, zero otherwise.
    pub sender_pid: i32,
    /// The sender's si_uid for SI_USER, SI_TKILL and SI_QUEUE, zero otherwise.
    pub sender_uid: u32,
    /// NUL-terminated name of the leader.
    pub comm: [u8; 16],
    /// NUL-terminated name of the receiving thread, empty for tid zero.
    pub thread_comm: [u8; 16],
}

/// One host-only socket (`armu_host_sock_diag`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ArmuHostSockDiag {
    /// Size in bytes, including any fields appended in later versions.
    pub size: u32,
    /// Requested Linux address family.
    pub family: u8,
    /// Linux socket type.
    pub kind: u8,
    /// Linux sock_diag state.
    pub state: u8,
    /// Socket inode.
    pub inode: u32,
    /// Bytes in name, including an abstract address's leading NUL.
    pub name_len: u32,
    /// UNIX_DIAG_NAME payload for AF_UNIX.
    pub name: [u8; 108],
}

/// Opaque destination of a host's rows, borrowed only during `sock_diag`.
pub struct ArmuHostSockRows {
    pub(crate) family: u8,
    pub(crate) bytes: Vec<u8>,
    pub(crate) dump: Option<armuser_linux_logic::sockets::netlink::UnixDump>,
    pub(crate) limit: u64,
    pub(crate) error: Option<Errno>,
}

/// Appends one socket to the current snapshot, returning zero or a negated errno.
pub type ArmuHostSockEmit = extern "C" fn(&mut ArmuHostSockRows, Option<&ArmuHostSockDiag>) -> i32;

/// Linux ST_RDONLY in `ArmuHostStat::reserved[0]`, for a file on a read-only mount.
pub const ARMU_HOST_ST_RDONLY: u64 = 1;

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
    /// Mount flags (zero or [`ARMU_HOST_ST_RDONLY`]) and optional mount id. Leave the last word zero.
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
    /// Signals a process outside the run, or probes it with signal zero.
    pub kill: Option<unsafe extern "C" fn(user: *mut c_void, call: *const ArmuHostKillCall) -> i32>,
    /// Observes a process stop or continuation on the stepping thread, with the wait4 status.
    pub job_change: Option<unsafe extern "C" fn(user: *mut c_void, pid: i32, pgid: i32, wstatus: u32)>,
    /// Observes a process exit on the stepping thread. The event is valid only during the call.
    pub process_exit: Option<unsafe extern "C" fn(user: *mut c_void, event: *const ArmuHostProcessExit)>,
    /// Supplies host-only sockets of the requested family once per read snapshot.
    pub sock_diag: Option<extern "C" fn(user: *mut c_void, family: u8, rows: &mut ArmuHostSockRows, emit: ArmuHostSockEmit) -> i32>,
}

impl ArmuHost {
    /// A table of this version with no function: a host fills in what it has.
    pub const EMPTY: ArmuHost = ArmuHost {
        size: {
            let [a, b, c, d, ..] = core::mem::size_of::<ArmuHost>().to_le_bytes();
            u32::from_le_bytes([a, b, c, d])
        },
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
        kill: None,
        job_change: None,
        process_exit: None,
        sock_diag: None,
    };
}
