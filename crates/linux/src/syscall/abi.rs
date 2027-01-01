#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::errno::Errno;

// open flags of AArch64 Linux.
pub(crate) const O_ACCMODE: u64 = 3;
pub(crate) const O_EXCL: u64 = 0o200;
pub(crate) const O_APPEND: u64 = 0o2000;
pub(crate) const CAP_LAST_CAP: u64 = 40; // CAP_CHECKPOINT_RESTORE, the last capability of the pinned kernel
pub(crate) const O_NONBLOCK: u64 = 0o4000;
pub(crate) const O_DIRECTORY: u64 = 0o40000;
pub(crate) const O_LARGEFILE: u64 = 0o400000;
pub(super) const RENAME_NOREPLACE: u64 = 1;
pub(super) const O_CLOEXEC: u64 = 0o2000000;
pub(super) const RENAME_EXCHANGE: u64 = 2;
pub(crate) const O_PATH: u64 = 0o10000000;
pub(super) const AT_SYMLINK_NOFOLLOW: u64 = 0x100;
pub(super) const AT_REMOVEDIR: u64 = 0x200;
pub(super) const AT_NO_AUTOMOUNT: u64 = 0x800;
pub(super) const AT_EMPTY_PATH: u64 = 0x1000;
pub(super) const AT_SYMLINK_FOLLOW: u64 = 0x400;
pub(super) const TIMER_ABSTIME: u64 = 1;
pub(super) const F_SETOWN: u64 = 8;
pub(super) const F_GETOWN: u64 = 9;
pub(crate) const ASYNC_SET: &str = "F_SETFL that turns on O_ASYNC, which sends no SIGIO";
pub(crate) const UNAME_VERSION: &[u8] = b"#1";
pub(super) const PER_MASK: u32 = 0xff;
pub(super) const PER_LINUX32: u32 = 8;
pub(crate) const APPEND_KIND: &str = "F_SETFL that changes O_APPEND of a directory or a device";
pub(crate) const APPEND_MAPPED: &str = "F_SETFL that changes O_APPEND of a file mapped through the descriptor";
pub(crate) const APPEND_NAMELESS: &str = "F_SETFL that changes O_APPEND of a file without a name that leads to it";
pub(crate) const ASYNC_REQUEST: &str = "FIOASYNC that turns on O_ASYNC, which sends no SIGIO";

pub(crate) const E2BIG: i32 = Errno::E2BIG.get();

pub(super) const MSG_DONTWAIT: u64 = 0x40;
pub(super) const SO_TYPE: u64 = 3;
pub(super) const SO_ERROR: u64 = 4;
pub(super) const SO_SNDBUF: u64 = 7;
pub(super) const SO_RCVBUF: u64 = 8;
pub(super) const SO_PROTOCOL: u64 = 38;
pub(super) const SO_DOMAIN: u64 = 39;
pub(super) const FIONREAD: u64 = 0x541b;
pub(crate) const TIOCOUTQ: u64 = 0x5411;
pub(crate) const FIONBIO: u64 = 0x5421;
pub(crate) const FIONCLEX: u64 = 0x5450;
pub(crate) const FIOCLEX: u64 = 0x5451;
pub(super) const FICLONE: u64 = 0x4004_9409;
pub(crate) const ARMU_ERRNO_EOPNOTSUPP: i32 = Errno::EOPNOTSUPP.get();
// What an open host file takes of the budget of host memory besides its path (the record of the file), and what a directory keeps of the host's records.
pub(crate) const FILE_BYTES: u64 = 256;
pub(crate) const DIR_BYTES: u64 = 4096;
// A transfer must fit the host's int32_t.
pub(crate) const IO_MAX: u64 = 1 << 30;
// Upper bound for user buffers with 48-bit addresses.
pub(crate) const USER_END: u64 = 1 << 48;
pub(crate) const MAX_FDS: usize = 1024;
pub(crate) const S_IFCHR: u32 = 0o020000;
// The device numbers of the character devices the hosts serve (host.h), in the encoding of struct stat.
pub(crate) const RDEV_NULL: u64 = 0x103;
pub(crate) const RDEV_ZERO: u64 = 0x105;
pub(super) const ANON_INODE_FS_MAGIC: u64 = 0x0904_1934;
pub(crate) const RDEV_RANDOM: u64 = 0x108;
pub(super) const RDEV_URANDOM: u64 = 0x109;

pub(crate) fn err(e: i32) -> i64 {
    i64::from(e).saturating_neg()
}

// What the clock id of a call names. clockid_t is an int: the upper half of the register is not looked at.
pub(crate) enum ClockId {
    // A clock of the kernel's table of 16, by its number: the row of the call says whether the layer has it.
    Table(u64),
    // No clock (EINVAL): a number beyond the table, one of the table that names nothing (10 and 12 to 15), or a negative number that names
    // a clock behind a descriptor, which no descriptor of the layer is.
    None,
    // The CPU time of a process or of a thread by its number, as clock_getcpuclockid and pthread_getcpuclockid make the id: per_thread says which,
    // and id is 0 for the caller.
    Cpu { per_thread: bool, id: i64 },
}
pub(crate) fn clock_id(raw: u64) -> ClockId {
    let id = armuser_linux_logic::args::int(raw);
    match id {
        10 | 12.. => ClockId::None,
        0.. => ClockId::Table(u64::from(id.cast_unsigned())),
        // A negative id: bits 0 and 1 say which CPU time (3 is a clock behind a descriptor), bit 2 says a thread, and the rest is the number, inverted.
        _ if id & 3 == 3 => ClockId::None,
        _ => ClockId::Cpu { per_thread: id & 4 != 0, id: i64::from(!(id >> 3)) },
    }
}

pub(super) fn put_u32(b: &mut [u8], at: usize, v: u32) {
    if let Some(d) = b.get_mut(at..at.saturating_add(4)) {
        d.copy_from_slice(&v.to_le_bytes());
    }
}
pub(super) fn put_u64(b: &mut [u8], at: usize, v: u64) {
    if let Some(d) = b.get_mut(at..at.saturating_add(8)) {
        d.copy_from_slice(&v.to_le_bytes());
    }
}

// The clocks clock_nanosleep tells apart (include/uapi/linux/time.h values).
pub(super) const CLOCKS: &[(&str, u64)] = &[("CLOCK_REALTIME", 0), ("CLOCK_MONOTONIC", 1), ("CLOCK_BOOTTIME", 7)];
// The clocks clock_gettime tells apart: those above and the two that count the time a process or a thread ran.
pub(super) const READ_CLOCKS: &[(&str, u64)] = &[
    ("CLOCK_REALTIME", 0),
    ("CLOCK_MONOTONIC", 1),
    ("CLOCK_PROCESS_CPUTIME_ID", 2),
    ("CLOCK_THREAD_CPUTIME_ID", 3),
    ("CLOCK_MONOTONIC_RAW", 4),
    ("CLOCK_REALTIME_COARSE", 5),
    ("CLOCK_MONOTONIC_COARSE", 6),
    ("CLOCK_BOOTTIME", 7),
];
pub(super) const OTHER_CLOCKS: &[(&str, u64)] =
    &[("CLOCK_PROCESS_CPUTIME_ID", 2), ("CLOCK_REALTIME_ALARM", 8), ("CLOCK_BOOTTIME_ALARM", 9), ("CLOCK_TAI", 11)];
// The flags of preadv2 and pwritev2 (the pwritev2 row is the same shape). RWF_HIPRI asks for nothing here, and RWF_DSYNC and RWF_SYNC for no more
// than fsync does.
pub(super) const RWF: Arg =
    bits("flags", 16, &[("RWF_HIPRI", 1), ("RWF_DSYNC", 2), ("RWF_SYNC", 4), ("RWF_NOAPPEND", 0x20)], &[("RWF_NOWAIT", 8), ("RWF_APPEND", 0x10)]);

// The highest or lowest priority of a policy: the real-time policies 1 and 2 have 1 to 99 and the others 0 (SCHED_OTHER 0, BATCH 3, IDLE 5, DEADLINE 6,
// EXT 7). A policy that does not exist is EINVAL.
pub(super) fn sched_priority(policy: i32, real_time: u64) -> crate::answer::Answer {
    match policy {
        1 | 2 => Ok(real_time),
        0 | 3 | 5..=7 => Ok(0),
        _ => Err(Errno::EINVAL.into()),
    }
}
