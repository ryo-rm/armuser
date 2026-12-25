// Files, descriptors and the file system: open, read and write, directories, metadata, links, reading extended attributes, file systems and mounts.
// The rows of the call table (table.rs) that belong to this group, one each.
use super::netlink_state::{
    SIOCGIFADDR, SIOCGIFBRDADDR, SIOCGIFCONF, SIOCGIFDSTADDR, SIOCGIFFLAGS, SIOCGIFHWADDR, SIOCGIFINDEX, SIOCGIFMAP, SIOCGIFMETRIC, SIOCGIFMTU,
    SIOCGIFNAME, SIOCGIFNETMASK, SIOCGIFTXQLEN,
};
use crate::syscall::*;

#[path = "files_io.rs"]
mod files_io;

const FIOASYNC: u64 = 0x5452;
// The requests that change a network interface or a route: SIOCADDRT, SIOCDELRT, SIOCSIFNAME, SIOCSIFFLAGS, SIOCSIFADDR, SIOCSIFDSTADDR,
// SIOCSIFBRDADDR, SIOCSIFNETMASK, SIOCSIFMETRIC, SIOCSIFMTU, SIOCSIFHWADDR and SIOCSIFTXQLEN.
const SIOCSIF: [u64; 12] = [0x890b, 0x890c, 0x8923, 0x8914, 0x8916, 0x8918, 0x891a, 0x891c, 0x891e, 0x8922, 0x8924, 0x8943];

pub(crate) const ROWS: &[Call] = &[
    call("getcwd", "", &[], &[], |p, a| p.getcwd(a[0], a[1])),
    call("dup", "", &[], &[], |p, a| match p.file(a[0]).cloned() {
        Some(f) => p.install(f, false, 0),
        None => err(ARMU_ERRNO_EBADF),
    }),
    call("dup3", "", &[], &[], |p, a| p.dup3(a[0], a[1], a[2])),
    // F_SETOWN and F_SETSIG are kept for the guest to read back: no SIGIO is sent, so turning on O_ASYNC stops the run. A pipe holds 65536 bytes whatever is asked, so F_SETPIPE_SZ
    // answers that and is EPERM past it. Every other command, the locks of an open file and the seals among them, is EINVAL.
    call("fcntl", "statfs", &[], &["F_SETFL that changes O_APPEND of a host file", ASYNC_SET], |p, a| p.fcntl(a[0], a[1], a[2])),
    // No fd is a terminal in this layer, unless the host serves it (host_devices): the terminal requests fail with ENOTTY, as every request the layer does
    // not have does. A request that changes a network interface is EPERM. FIOASYNC that turns on O_ASYNC of a pipe, a socket, a device or a stream stops the run.
    call("ioctl", "", &[], &[ASYNC_REQUEST], |p, a| {
        let Some(f) = p.data_file(a[0]) else { return err(ARMU_ERRNO_EBADF) };
        if let Some(answer) = p.host_ioctl(&f, &a) {
            return answer;
        }
        let random = f.chr && (f.rdev == RDEV_RANDOM || f.rdev == RDEV_URANDOM);
        match a[1] & 0xffff_ffff {
            // The files of the layer live where the host puts them, and a reflink is the file system's: none of them has it, as a tmpfs has not.
            FICLONE if !random => {
                if p.data_file(a[2]).is_none() {
                    err(ARMU_ERRNO_EBADF)
                } else {
                    err(ARMU_ERRNO_EOPNOTSUPP)
                }
            }
            FIOCLEX | FIONCLEX => {
                if let Some(e) = usize::try_from(a[0]).ok().and_then(|i| p.fds.get_mut(i)) {
                    e.cloexec = a[1] & 0xffff_ffff == FIOCLEX;
                }
                0
            }
            request @ (FIONBIO | FIONREAD) if !random || request == FIONBIO => p.ioctl_int(a[0], request, a[2]),
            FIOASYNC => p.ioctl_async(&f, a[2]),
            request @ (SIOCGIFNAME | SIOCGIFCONF | SIOCGIFFLAGS | SIOCGIFADDR | SIOCGIFDSTADDR | SIOCGIFBRDADDR | SIOCGIFNETMASK | SIOCGIFMETRIC
            | SIOCGIFMTU | SIOCGIFHWADDR | SIOCGIFINDEX | SIOCGIFTXQLEN | SIOCGIFMAP)
                if !random =>
            {
                p.interface_ioctl(f.socket().cloned(), request, a[2])
            }
            request if SIOCSIF.contains(&request) && f.socket().is_some() => err(ARMU_ERRNO_EPERM),
            // The random devices answer a request they do not know with EINVAL, where the other files say they are no terminal.
            _ => err(if random { ARMU_ERRNO_EINVAL } else { ARMU_ERRNO_ENOTTY }),
        }
    }),
    call("chdir", "stat", &[], &[], |p, a| p.chdir(a[0])),
    call("fchdir", "", &[], &[], |p, a| p.fchdir(a[0])),
    call(
        "openat",
        "stat open fstat fchown",
        // O_NONBLOCK passes: the host opens only files and directories, and a read or a write of those never waits. O_SYNC and O_DSYNC pass too: the layer
        // keeps no cache of its own that a write could stay in. A bit that is no flag is ignored, as a kernel ignores it.
        &[],
        &["with the access mode 3", "O_TRUNC of a file that a shared mapping holds"],
        |p, a| p.openat(sign(a[0]), a[1], a[2], a[3]),
    ),
    call("close", "close", &[], &[], |p, a| {
        if p.file(a[0]).is_none() {
            return err(ARMU_ERRNO_EBADF);
        }
        if let Some(f) = p.file(a[0]).cloned() {
            p.release_locks(&f);
        }
        if let Some(slot) = usize::try_from(a[0]).ok().and_then(|i| p.fds.get_mut(i)) {
            *slot = Fd::default();
        }
        p.h.state().flight.loosen();
        0
    }),
    call("getdents64", "readdir stat", &[], &[], |p, a| p.getdents64(a[0], a[1], a[2])),
    call(
        "lseek",
        "seek fstat",
        &[value("whence", 10, &[("SEEK_SET", 0), ("SEEK_CUR", 1), ("SEEK_END", 2), ("SEEK_DATA", 3), ("SEEK_HOLE", 4)], &[])],
        &["SEEK_DATA or SEEK_HOLE of a file that is not a regular file", "SEEK_DATA or SEEK_HOLE of a memory file"],
        |p, a| p.lseek(a[0], sign(a[1]), a[2]),
    ),
    call("read", "read", &[], &[], |p, a| p.read(a[0], a[1], a[2])),
    call("write", "write", &[], &["a write to a file that a shared mapping holds"], |p, a| p.write(a[0], a[1], a[2])),
    call("pread64", "seek read", &[], &[], |p, a| p.at_offset(false, false, a[0], a[1], a[2], sign(a[3]))),
    call("pwrite64", "seek write", &[], &[], |p, a| p.at_offset(true, false, a[0], a[1], a[2], sign(a[3]))),
    // The offset of the vectored calls is one register on a 64-bit kernel (the second is for the 32-bit ABI). preadv2 and pwritev2 take -1 for the
    // position of the file, and flags that ask for more than a plain read or write stop the run.
    call("preadv", "seek read", &[], &["of a memfd"], |p, a| p.at_offset(false, true, a[0], a[1], a[2], sign(a[3]))),
    call("pwritev", "seek write", &[], &["of a memfd"], |p, a| p.at_offset(true, true, a[0], a[1], a[2], sign(a[3]))),
    call("preadv2", "seek read", &[RWF], &["RWF_NOAPPEND on a file opened with O_APPEND", "of a memfd"], |p, a| p.vector_at(false, a)),
    call("pwritev2", "seek write", &[RWF], &["RWF_NOAPPEND on a file opened with O_APPEND", "of a memfd"], |p, a| p.vector_at(true, a)),
    call("readv", "read", &[], &[], |p, a| p.vector(false, a[0], a[1], a[2])),
    call("writev", "write", &[], &[], |p, a| p.vector(true, a[0], a[1], a[2])),
    call("copy_file_range", "seek read write", &[], &["a write to a file that a shared mapping holds", "of a memfd"], |p, a| {
        p.copy_file_range(a[0], a[1], a[2], a[3], a[4], a[5])
    }),
    call(
        "sendfile",
        "read write",
        &[],
        &[
            "a write to a file that a shared mapping holds",
            "of a memfd",
            "to a connection outside the run",
            "to a datagram or sequenced-packet socket",
        ],
        |p, a| p.sendfile(a[0], a[1], a[2], a[3]),
    ),
    call(
        "newfstatat",
        "stat fstat",
        &[bits(
            "flags",
            16,
            &[("AT_SYMLINK_NOFOLLOW", AT_SYMLINK_NOFOLLOW), ("AT_NO_AUTOMOUNT", AT_NO_AUTOMOUNT), ("AT_EMPTY_PATH", AT_EMPTY_PATH)],
            &[],
        )],
        &[],
        |p, a| p.newfstatat(sign(a[0]), a[1], a[2], a[3]),
    ),
    call("fstat", "fstat", &[], &[], |p, a| p.fstat(a[0], a[1])),
    call(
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
        |p, a| p.statx(sign(a[0]), a[1], a[2], a[3], a[4]),
    ),
    call(
        "pipe2",
        "",
        &[bits("flags", 8, &[("O_NONBLOCK", O_NONBLOCK), ("O_CLOEXEC", O_CLOEXEC)], &[("O_NOTIFICATION_PIPE", O_EXCL), ("O_DIRECT", 0o200000)])],
        &[],
        |p, a| p.pipe2(a[0], a[1]),
    ),
    call("sync", "", &[], &[], |p, _| {
        p.files_settle();
        0
    }),
    call("syncfs", "", &[], &[], |p, a| if p.file(a[0]).is_some() { p.files_settle() } else { err(ARMU_ERRNO_EBADF) }),
    // The descriptors of the range that are open, closed or marked close-on-exec. The table is the process's own, so CLOSE_RANGE_UNSHARE (a table of its own
    // for a thread) stops the run.
    call("close_range", "", &[bits("flags", 16, &[("CLOSE_RANGE_CLOEXEC", 4)], &[("CLOSE_RANGE_UNSHARE", 2)])], &[], |p, a| {
        p.close_range(a[0], a[1], a[2])
    }),
    // The advice is a hint a kernel may ignore, and the layer does.
    call("fadvise64", "", &[], &[], |p, a| match p.data_file(a[0]) {
        None => err(ARMU_ERRNO_EBADF),
        Some(f) if f.pipe.is_some() || (f.special.is_some() && f.memfd().is_none()) => err(ARMU_ERRNO_ESPIPE),
        Some(_) if a[3] > 5 => err(ARMU_ERRNO_EINVAL),
        Some(_) => 0,
    }),
    // The host table has no flush, and every write has gone to the host when its call returns: the call checks that the descriptor is a file and says done.
    call("fsync", "", &[], &[], |p, a| p.sync(a[0])),
    call("fdatasync", "", &[], &[], |p, a| p.sync(a[0])),
    call("statfs", "stat statfs", &[], &[], |p, a| p.statfs(a[0], a[1])),
    call("fstatfs", "statfs", &[], &[], |p, a| p.fstatfs(a[0], a[1])),
    call("listxattr", "stat", &[], &[], |p, a| p.listxattr(a[0], None)),
    call("llistxattr", "stat", &[], &[], |p, a| p.listxattr(a[0], None)),
    call("flistxattr", "", &[], &[], |p, a| p.listxattr(0, Some(a[0]))),
    call("getxattr", "stat", &[], &[], |p, a| p.getxattr(a[0], None, a[1])),
    call("lgetxattr", "stat", &[], &[], |p, a| p.getxattr(a[0], None, a[1])),
    call("fgetxattr", "", &[], &[], |p, a| p.getxattr(0, Some(a[0]), a[1])),
    call("mkdirat", "stat mkdir chown chmod", &[], &[], |p, a| p.mkdirat(sign(a[0]), a[1], a[2])),
    call("unlinkat", "unlink", &[bits("flags", 16, &[("AT_REMOVEDIR", AT_REMOVEDIR)], &[])], &[], |p, a| p.unlinkat(sign(a[0]), a[1], a[2])),
    call("renameat", "rename", &[], &[], |p, a| p.renameat(sign(a[0]), a[1], sign(a[2]), a[3], 0)),
    call(
        "renameat2",
        "rename stat",
        &[bits("flags", 16, &[("RENAME_NOREPLACE", RENAME_NOREPLACE)], &[("RENAME_EXCHANGE", 2), ("RENAME_WHITEOUT", 4)])],
        &[],
        |p, a| p.renameat(sign(a[0]), a[1], sign(a[2]), a[3], a[4]),
    ),
    call(
        "utimensat",
        "stat utimens clock",
        &[bits("flags", 16, AT_NOFOLLOW, &[("AT_EMPTY_PATH", AT_EMPTY_PATH)])],
        &["of a descriptor that is a standard stream", "of a descriptor whose path names another file", "of a time outside the years 1678 to 2262"],
        |p, a| p.utimensat(sign(a[0]), a[1], a[2], a[3]),
    ),
    call("readlinkat", "readlink", &[], &[], |p, a| p.readlinkat(sign(a[0]), a[1], a[2], a[3])),
    call("fchmod", "fchmod", &[], &[], |p, a| p.fchmod(a[0], a[1])),
    call("fchmodat", "chmod", &[], &[], |p, a| p.chmodat(sign(a[0]), a[1], a[2])),
    call("fchown", "fchown", &[], &["that gives a memfd another owner"], |p, a| p.fchown(a[0], a[1], a[2])),
    call(
        "fchownat",
        "chown fchown",
        &[bits("flags", 16, &[("AT_SYMLINK_NOFOLLOW", AT_SYMLINK_NOFOLLOW), ("AT_EMPTY_PATH", AT_EMPTY_PATH)], &[])],
        &[],
        |p, a| p.chownat(sign(a[0]), a[1], a[2], a[3], a[4]),
    ),
    call("symlinkat", "stat symlink chown", &[], &[], |p, a| p.symlinkat(a[0], sign(a[1]), a[2])),
    call(
        "linkat",
        "link stat readlink",
        &[bits("flags", 16, &[("AT_SYMLINK_FOLLOW", AT_SYMLINK_FOLLOW)], &[("AT_EMPTY_PATH", AT_EMPTY_PATH)])],
        &[],
        |p, a| p.linkat(sign(a[0]), a[1], sign(a[2]), a[3], a[4]),
    ),
    call("truncate", "open ftruncate close", &[], &[], |p, a| p.truncate(a[0], sign(a[1]))),
    call("ftruncate", "ftruncate", &[], &[], |p, a| p.ftruncate(a[0], sign(a[1]))),
    call("faccessat", "stat", &[], &[], |p, a| p.faccessat(sign(a[0]), a[1], a[2], 0)),
    call(
        "faccessat2",
        "stat",
        &[bits("flags", 16, &[("AT_SYMLINK_NOFOLLOW", AT_SYMLINK_NOFOLLOW), ("AT_EACCESS", 0x200)], &[("AT_EMPTY_PATH", AT_EMPTY_PATH)])],
        &[],
        |p, a| p.faccessat(sign(a[0]), a[1], a[2], a[3]),
    ),
    call("umask", "", &[], &[], |p, a| {
        let old = p.umask;
        p.umask = (a[0] as u32) & 0o777;
        old as i64
    }),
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
    call(
        "fallocate",
        "seek fstat write ftruncate",
        &[],
        &[
            "a mode other than 0, KEEP_SIZE and PUNCH_HOLE with KEEP_SIZE",
            "PUNCH_HOLE on a file opened with O_APPEND",
            "PUNCH_HOLE of more than 1 MiB inside a file",
            "a write to a file that a shared mapping holds",
        ],
        |p, a| p.fallocate(a[0], a[1], sign(a[2]), sign(a[3])),
    ),
    call("sync_file_range", "", &[], &[], |p, a| p.sync_file_range(a[0], sign(a[1]), sign(a[2]), a[3])),
    call("readahead", "", &[], &[], |p, a| p.readahead(a[0])),
    call("openat2", "stat open fstat fchown", &[], &[], |p, a| p.openat2(sign(a[0]), a[1], a[2], a[3])),
    call("mknodat", "stat open fchown close", &[], &[], |p, a| p.mknodat(sign(a[0]), a[1], a[2])),
    call("splice", "read write seek", &[], &["a write to a file that a shared mapping holds", "of a memfd", "of a socket"], |p, a| p.splice(a)),
    call("tee", "", &[], &[], |p, a| p.tee(a[0], a[1], a[2], a[3])),
    call("vmsplice", "", &[], &[], |p, a| p.vmsplice(a[0], a[1], a[2], a[3])),
];
