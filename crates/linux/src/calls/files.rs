#![forbid(unsafe_code)]

mod control;
mod data;
mod ioctl;
mod paths;
#[cfg(test)]
mod tests;

use crate::fetch::Named::{Bytes, Capped, Io, Iov, Sized, Str};
use crate::fetch::TIMESPEC;
use crate::syscall::vector::Direction;
use crate::syscall::*;
use armuser_linux_logic::args::uint;
use armuser_linux_logic::descriptors::control::Layout;

const STAT: u64 = 128;

pub(crate) const ROWS: &[Call] = &[
    typed("getcwd", "", &[], &[], &[Capped(0, 1, PATH_MAX)], Proc::current_directory),
    typed("dup", "", &[], &[], &[], Proc::duplicate_file),
    typed("dup3", "", &[], &[], &[], Proc::duplicate_to),
    // F_SETOWN and F_SETSIG are kept for the guest to read back: no SIGIO is sent, so turning on O_ASYNC stops the run. A pipe holds 65536 bytes
    // whatever is asked, so F_SETPIPE_SZ answers that and is EPERM past it.
    typed(
        "fcntl",
        "statfs",
        &[],
        &[APPEND_KIND, APPEND_MAPPED, APPEND_NAMELESS, ASYNC_SET],
        &[Named::By(|p, &[fd, cmd, arg, ..]| p.name_fcntl(&[fd, u64::from(uint(cmd)), arg, 0, 0, 0]))],
        Proc::file_control,
    ),
    // A request that changes a network interface is EPERM. FIOASYNC that turns on O_ASYNC of a pipe, a socket, a device or a stream stops the run.
    typed("ioctl", "ioctl stat", &[], &[ASYNC_REQUEST, super::terminals_state::UNSUPPORTED], &[Named::By(Proc::name_ioctl)], Proc::ioctl),
    typed("chdir", "stat", &[], &[], &[Str(0)], Proc::change_directory),
    typed("fchdir", "", &[], &[], &[], Proc::change_directory_fd),
    typed(
        "openat",
        "stat open fstat fchown",
        // O_NONBLOCK passes: the host opens only files and directories, and a read or a write of those never waits. O_SYNC and O_DSYNC pass too: the layer
        // keeps no cache of its own that a write could stay in. A bit that is no flag is ignored, as a kernel ignores it.
        &[],
        &["O_TRUNC of a file that a shared mapping holds"],
        &[Str(1)],
        Proc::openat,
    ),
    typed("close", "close", &[], &[], &[], Proc::close_descriptor),
    typed("getdents64", "readdir stat open close", &[], &[], &[Capped(1, 2, 65536)], Proc::directory_entries),
    typed(
        "lseek",
        "seek fstat",
        &[value("whence", 10, &[("SEEK_SET", 0), ("SEEK_CUR", 1), ("SEEK_END", 2), ("SEEK_DATA", 3), ("SEEK_HOLE", 4)], &[])],
        &["SEEK_DATA or SEEK_HOLE of a file that is not a regular file", "SEEK_DATA or SEEK_HOLE of a memory file"],
        &[],
        Proc::seek_file,
    ),
    typed("read", "read", &[], &[], &[Io(1, 2)], Proc::read_file),
    typed("write", "write", &[], &["a write to a file that a shared mapping holds"], &[Io(1, 2)], Proc::write_file),
    typed("pread64", "seek read", &[], &[], &[Io(1, 2)], |p, a| p.positioned(a, Direction::Read, Layout::Bytes)),
    typed("pwrite64", "seek write", &[], &[], &[Io(1, 2)], |p, a| p.positioned(a, Direction::Write, Layout::Bytes)),
    // The offset of the vectored calls is one register on a 64-bit kernel (the second is for the 32-bit ABI). preadv2 and pwritev2 take -1 for the
    // position of the file, and flags that ask for more than a plain read or write stop the run.
    typed("preadv", "seek read", &[], &["of a memfd"], &[Iov(1, 2)], |p, a| p.positioned(a, Direction::Read, Layout::Vectors)),
    typed("pwritev", "seek write", &[], &["of a memfd"], &[Iov(1, 2)], |p, a| p.positioned(a, Direction::Write, Layout::Vectors)),
    typed("preadv2", "seek read", &[RWF], &["RWF_NOAPPEND on a file opened with O_APPEND", "of a memfd"], &[Iov(1, 2)], |p, a| {
        p.vectors_at(a, Direction::Read)
    }),
    typed("pwritev2", "seek write", &[RWF], &["RWF_NOAPPEND on a file opened with O_APPEND", "of a memfd"], &[Iov(1, 2)], |p, a| {
        p.vectors_at(a, Direction::Write)
    }),
    typed("readv", "read", &[], &[], &[Iov(1, 2)], Proc::read_vector),
    typed("writev", "write", &[], &[], &[Iov(1, 2)], Proc::write_vector),
    typed(
        "copy_file_range",
        "seek read write",
        &[],
        &["a write to a file that a shared mapping holds", "of a memfd"],
        &[Bytes(1, 8), Bytes(3, 8)],
        Proc::copy_range,
    ),
    typed(
        "sendfile",
        "read write",
        &[],
        &[
            "a write to a file that a shared mapping holds",
            "of a memfd",
            "to a connection outside the run",
            "to a datagram or sequenced-packet socket",
        ],
        &[Bytes(2, 8)],
        Proc::send_file,
    ),
    typed(
        "newfstatat",
        "stat fstat",
        &[bits(
            "flags",
            16,
            &[("AT_SYMLINK_NOFOLLOW", AT_SYMLINK_NOFOLLOW), ("AT_NO_AUTOMOUNT", AT_NO_AUTOMOUNT), ("AT_EMPTY_PATH", AT_EMPTY_PATH)],
            &[],
        )],
        &[],
        &[Str(1), Bytes(2, STAT)],
        Proc::stat_at_path,
    ),
    typed("fstat", "fstat", &[], &[], &[Bytes(1, STAT)], Proc::stat_descriptor),
    typed(
        "statx",
        "stat fstat",
        &[bits(
            "flags",
            16,
            &[
                ("AT_SYMLINK_NOFOLLOW", AT_SYMLINK_NOFOLLOW),
                ("AT_NO_AUTOMOUNT", AT_NO_AUTOMOUNT),
                ("AT_EMPTY_PATH", AT_EMPTY_PATH),
                ("AT_STATX_FORCE_SYNC", 0x2000),
                ("AT_STATX_DONT_SYNC", 0x4000),
            ],
            &[],
        )],
        &[],
        &[Str(1), Bytes(4, 256)],
        Proc::extended_stat,
    ),
    typed(
        "pipe2",
        "clock",
        &[bits("flags", 8, &[("O_NONBLOCK", O_NONBLOCK), ("O_CLOEXEC", O_CLOEXEC)], &[("O_NOTIFICATION_PIPE", O_EXCL), ("O_DIRECT", 0o200000)])],
        &[],
        &[Bytes(0, 8)],
        Proc::create_pipe,
    ),
    typed("sync", "", &[], &[], &[], Proc::sync_all),
    typed("syncfs", "", &[], &[], &[], Proc::sync_filesystem),
    // The descriptors of the range that are open, closed or marked close-on-exec. The table is the process's own, so CLOSE_RANGE_UNSHARE (a table of its own
    // for a thread) stops the run.
    typed("close_range", "", &[bits("flags", 16, &[("CLOSE_RANGE_CLOEXEC", 4)], &[("CLOSE_RANGE_UNSHARE", 2)])], &[], &[], Proc::close_descriptors),
    // The advice is a hint a kernel may ignore, and the layer does.
    typed("fadvise64", "", &[], &[], &[], Proc::file_advice),
    // The host table has no flush, and every write has gone to the host when its call returns: the call checks that the descriptor is a file and says done.
    typed("fsync", "", &[], &[], &[], Proc::sync_descriptor),
    typed("fdatasync", "", &[], &[], &[], Proc::sync_descriptor),
    typed("statfs", "stat statfs", &[], &[], &[Str(0), Bytes(1, 120)], Proc::filesystem_stat),
    typed("fstatfs", "fstat statfs", &[], &[], &[Bytes(1, 120)], Proc::filesystem_stat_fd),
    typed("listxattr", "stat", &[], &[], &[Str(0)], Proc::list_attributes),
    typed("llistxattr", "stat", &[], &[], &[Str(0)], Proc::list_attributes),
    typed("flistxattr", "", &[], &[], &[], Proc::list_attributes_fd),
    typed("getxattr", "stat", &[], &[], &[Str(0), Str(1)], Proc::get_attribute),
    typed("lgetxattr", "stat", &[], &[], &[Str(0), Str(1)], Proc::get_attribute),
    typed("fgetxattr", "", &[], &[], &[Str(1)], Proc::get_attribute_fd),
    typed("mkdirat", "stat mkdir chown chmod", &[], &[], &[Str(1)], Proc::make_directory),
    typed("unlinkat", "stat unlink", &[bits("flags", 16, &[("AT_REMOVEDIR", AT_REMOVEDIR)], &[])], &[], &[Str(1)], Proc::unlink_entry),
    typed("renameat", "stat rename", &[], &[], &[Str(1), Str(3)], Proc::rename_entry),
    typed(
        "renameat2",
        "rename stat",
        &[bits("flags", 16, &[("RENAME_NOREPLACE", RENAME_NOREPLACE)], &[("RENAME_EXCHANGE", RENAME_EXCHANGE), ("RENAME_WHITEOUT", 4)])],
        &[],
        &[Str(1), Str(3)],
        Proc::rename_with_flags,
    ),
    typed(
        "utimensat",
        "stat utimens clock",
        &[bits("flags", 16, &[("AT_SYMLINK_NOFOLLOW", AT_SYMLINK_NOFOLLOW), ("AT_EMPTY_PATH", AT_EMPTY_PATH)], &[])],
        &["of a descriptor that is a standard stream", "of a descriptor whose path names another file", "of a time outside the years 1678 to 2262"],
        &[Str(1), Bytes(2, 2 * TIMESPEC)],
        Proc::change_times,
    ),
    typed("readlinkat", "readlink", &[], &[], &[Str(1), Capped(2, 3, PATH_MAX)], Proc::read_link),
    typed("fchmod", "fstat fchmod", &[], &[], &[], Proc::change_mode_fd),
    typed("fchmodat", "stat chmod", &[], &[], &[Str(1)], Proc::change_mode),
    typed("fchown", "fstat fchown fchmod", &[], &["that gives a memfd another owner"], &[], Proc::change_owner_fd),
    typed(
        "fchownat",
        "stat fstat chown fchown chmod fchmod",
        &[bits("flags", 16, &[("AT_SYMLINK_NOFOLLOW", AT_SYMLINK_NOFOLLOW), ("AT_EMPTY_PATH", AT_EMPTY_PATH)], &[])],
        &[],
        &[Str(1)],
        Proc::change_owner,
    ),
    typed("symlinkat", "stat symlink chown", &[], &[], &[Str(0), Str(2)], Proc::symbolic_link),
    typed(
        "linkat",
        "link stat readlink",
        &[bits("flags", 16, &[("AT_SYMLINK_FOLLOW", AT_SYMLINK_FOLLOW)], &[("AT_EMPTY_PATH", AT_EMPTY_PATH)])],
        &[],
        &[Str(1), Str(3)],
        Proc::hard_link,
    ),
    typed("truncate", "stat open ftruncate close", &[], &[], &[Str(0)], Proc::truncate_path),
    typed("ftruncate", "ftruncate", &[], &[], &[], Proc::truncate_descriptor),
    typed("faccessat", "stat", &[], &[], &[Str(1)], Proc::check_access),
    typed(
        "faccessat2",
        "stat",
        &[bits("flags", 16, &[("AT_SYMLINK_NOFOLLOW", AT_SYMLINK_NOFOLLOW), ("AT_EACCESS", 0x200)], &[("AT_EMPTY_PATH", AT_EMPTY_PATH)])],
        &[],
        &[Str(1)],
        Proc::access_with_flags,
    ),
    typed("umask", "", &[], &[], &[], Proc::set_umask),
    // Calls added to Linux after the baseline (BASELINE in table.rs). A kernel of the baseline answers ENOSYS, and so does the layer.
    absent("mount_setattr", 5, 12),
    absent("quotactl_fd", 5, 14),
    absent("fchmodat2", 6, 6),
    absent("statmount", 6, 8),
    absent("listmount", 6, 8),
    absent("setxattrat", 6, 13),
    absent("getxattrat", 6, 13),
    absent("listxattrat", 6, 13),
    absent("removexattrat", 6, 13),
    absent("open_tree_attr", 6, 15),
    absent("file_getattr", 6, 17),
    absent("file_setattr", 6, 17),
    absent("fchroot", 7, 0),
    // Administration and privilege: out of scope, each answers the errno given.
    out_of_scope("lookup_dcookie", ARMU_ERRNO_ENOSYS),
    out_of_scope("umount2", ARMU_ERRNO_EPERM),
    out_of_scope("mount", ARMU_ERRNO_EPERM),
    out_of_scope("pivot_root", ARMU_ERRNO_EPERM),
    out_of_scope("nfsservctl", ARMU_ERRNO_ENOSYS),
    out_of_scope("chroot", ARMU_ERRNO_EPERM),
    out_of_scope("quotactl", ARMU_ERRNO_EPERM),
    out_of_scope("swapon", ARMU_ERRNO_EPERM),
    out_of_scope("swapoff", ARMU_ERRNO_EPERM),
    out_of_scope("name_to_handle_at", ARMU_ERRNO_EOPNOTSUPP),
    out_of_scope("open_by_handle_at", ARMU_ERRNO_EPERM),
    out_of_scope("open_tree", ARMU_ERRNO_EPERM),
    out_of_scope("move_mount", ARMU_ERRNO_EPERM),
    out_of_scope("fsopen", ARMU_ERRNO_EPERM),
    out_of_scope("fsconfig", ARMU_ERRNO_EPERM),
    out_of_scope("fsmount", ARMU_ERRNO_EPERM),
    out_of_scope("fspick", ARMU_ERRNO_EPERM),
    // The call that reserve, flush or move bytes of files (files_io.rs). A host with no cache between a write and the file has nothing to flush or read ahead.
    typed(
        "fallocate",
        "seek fstat write ftruncate",
        &[],
        &[
            "a mode other than 0, KEEP_SIZE and PUNCH_HOLE with KEEP_SIZE",
            "PUNCH_HOLE on a file opened with O_APPEND",
            "PUNCH_HOLE of more than 1 MiB inside a file",
            "a write to a file that a shared mapping holds",
        ],
        &[],
        Proc::fallocate,
    ),
    typed("sync_file_range", "", &[], &[], &[], Proc::sync_file_range),
    typed("readahead", "", &[], &[], &[], Proc::readahead),
    typed("openat2", "stat open fstat fchown", &[], &[], &[Str(1), Sized(2, 3, 1)], Proc::openat2),
    typed("mknodat", "stat open fchown close", &[], &[], &[Str(1)], Proc::mknodat),
    typed(
        "splice",
        "read write seek",
        &[],
        &["a write to a file that a shared mapping holds", "of a memfd", "of a socket"],
        &[Bytes(1, 8), Bytes(3, 8)],
        Proc::splice,
    ),
    typed("tee", "", &[], &[], &[], Proc::tee),
    typed("vmsplice", "", &[], &[], &[Iov(1, 2)], Proc::vmsplice),
];
