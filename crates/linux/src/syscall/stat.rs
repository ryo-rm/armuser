#![forbid(unsafe_code)]

use super::*;
use crate::answer::{Answer, Halt};
use armuser_linux_logic::{
    args::{int, uint},
    descriptors::paths::{At, Statx},
    errno::Errno,
};

const S_IFIFO: u32 = 0o010000;
const S_IFSOCK: u32 = 0o140000;
const PIPEFS_MAGIC: u64 = 0x5049_5045;
impl Proc {
    fn put_stat(&mut self, addr: u64, s: &ArmuHostStat) -> Answer {
        let mut k = [0u8; 128]; // struct stat
        put_u64(&mut k, 0, 1); // dev
        put_u64(&mut k, 8, s.ino);
        put_u32(&mut k, 16, s.mode);
        put_u32(&mut k, 20, s.nlink);
        put_u32(&mut k, 24, s.uid);
        put_u32(&mut k, 28, s.gid);
        put_u64(&mut k, 32, s.rdev);
        put_u64(&mut k, 48, s.size);
        put_u32(&mut k, 56, 4096); // blksize
        put_u64(&mut k, 64, s.size.div_ceil(512));
        for (at, ns) in [(72, s.atime_ns), (88, s.mtime_ns), (104, s.ctime_ns)] {
            // A time before 1970 has seconds below zero and nanoseconds in [0, 1e9).
            put_u64(&mut k, at, ns.div_euclid(1_000_000_000).cast_unsigned());
            put_u64(&mut k, at.saturating_add(8), ns.rem_euclid(1_000_000_000).cast_unsigned());
        }
        crate::wire!(self, Stat64, return self.put_arm_stat(addr, &k), self.put(addr, &k)).ok_or(Errno::EFAULT)?;
        Ok(0)
    }

    // What the host knows of the file a path names (relative to dirfd), or of the descriptor dirfd itself when the path is empty and flags has AT_EMPTY_PATH.
    fn stat_at(&mut self, At { dir: dirfd, path: path_addr }: At, flags: u64) -> Result<ArmuHostStat, Halt> {
        let Some(first) = self.mem.read_u8(path_addr) else { return Err(Errno::EFAULT.into()) };
        if first == 0 && flags & AT_EMPTY_PATH != 0 {
            // No descriptor but the working directory, which AT_FDCWD names.
            if int(dirfd.cast_unsigned()) == AT_FDCWD {
                let mut s = ArmuHostStat::default();
                let Some(cwd) = self.cwd.named() else { return Err(Errno::ENOENT.into()) };
                let r = self.stat_path(&cwd, 0, &mut s);
                return if r < 0 { Err(Halt::from_error(i64::from(r))) } else { Ok(s) };
            }
            return self.fd_stat(dirfd.cast_unsigned());
        }
        let follow = flags & AT_SYMLINK_NOFOLLOW == 0;
        let rel = self.string(path_addr).map_err(Halt::from_error)?;
        let tail = tail_of(&rel);
        let path = self.resolve_name(dirfd, &rel).map_err(Halt::from_error)?;
        self.follows(&path, follow).map_err(Halt::from_error)?;
        let mut s = ArmuHostStat::default();
        let r = self.stat_path(&path, if follow { 0 } else { ARMU_HOST_AT_SYMLINK_NOFOLLOW }, &mut s);
        if r < 0 {
            Err(Halt::from_error(i64::from(r)))
        } else if tail != Tail::Name && s.mode & 0o170000 != 0o040000 && self.node_at(&path).is_some() {
            // A name that asks for a directory: the host says ENOTDIR for its own files, and has none of these.
            Err(Errno::ENOTDIR.into())
        } else {
            // The file a bind made is a socket to the guest (calls/sockets_state.rs).
            if self.names_socket(&s) {
                s.mode = S_IFSOCK | (s.mode & 0o7777);
            }
            Ok(s)
        }
    }

    fn fd_stat(&mut self, fd: u64) -> Result<ArmuHostStat, Halt> {
        let Some(f) = self.file(fd).cloned() else { return Err(Errno::EBADF.into()) };
        self.file_stat(&f).map_err(Halt::from_error)
    }

    // What fstat says of an open file, of this process or of another of the run.
    pub(crate) fn file_stat(&self, f: &File) -> Result<ArmuHostStat, i64> {
        let s = ArmuHostStat::default();
        if let Some(special) = &f.special {
            if matches!(special, Special::Proc(file) if file.stale(f)) {
                return Err(Errno::ENOENT.negated());
            }
            if let Some(own) = special.kind().and_then(|k| k.stat(self, f)) {
                // A socket is told apart by its number, as the link of its descriptor names it.
                return Ok(ArmuHostStat { ino: if own.ino == 0 { f.ino } else { own.ino }, ..own });
            }
            // An eventfd and an epoll descriptor are anonymous files: no type bits, the mode 0600.
            let now = self.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0);
            return Ok(ArmuHostStat { mode: 0o600, nlink: 1, atime_ns: now, mtime_ns: now, ctime_ns: now, ..s });
        }
        if f.pipe.is_some() {
            // A pipe has no time of its own to report: the layer says now, where a kernel says when the pipe was made.
            let now = self.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0);
            return Ok(ArmuHostStat {
                ino: f.pipe.as_ref().map_or(0, |p| p.ino),
                mode: S_IFIFO | 0o600,
                nlink: 1,
                uid: self.uid,
                gid: self.gid,
                atime_ns: now,
                mtime_ns: now,
                ctime_ns: now,
                ..s
            });
        }
        self.host_stat(f, s)
    }
    fn host_stat(&self, f: &File, mut s: ArmuHostStat) -> Result<ArmuHostStat, i64> {
        if f.link {
            let r = self.h.stat(&f.path(), ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut s);
            return if r < 0 { Err(i64::from(r)) } else { Ok(s) };
        }
        let hfd = f.handle();
        if hfd < 0 {
            return Err(i64::from(hfd));
        }
        let r = self.h.fstat(hfd, &mut s);
        if r < 0 {
            Err(i64::from(r))
        } else {
            Ok(s)
        }
    }

    pub(super) fn stat_by_name(&mut self, at: At, addr: u64, flags: u64) -> Answer {
        Self::check_arg("newfstatat", "flags", flags)?;
        let s = self.stat_at(at, flags)?;
        self.put_stat(addr, &s)
    }

    pub(super) fn fstat(&mut self, fd: u64, addr: u64) -> Answer {
        let stat = self.fd_stat(fd)?;
        self.put_stat(addr, &stat)
    }

    // Convert the host stat to the fixed statx layout.
    pub(super) fn stat_extended(&mut self, q: Statx) -> Answer {
        Self::check_arg("statx", "flags", q.flags)?;
        let s = self.stat_at(q.at, q.flags)?;
        let mut k = [0u8; 256];
        put_u32(&mut k, 0, 0x7ff); // stx_mask: STATX_BASIC_STATS
        put_u32(&mut k, 4, 4096); // stx_blksize
        put_u32(&mut k, 16, s.nlink);
        put_u32(&mut k, 20, s.uid);
        put_u32(&mut k, 24, s.gid);
        put_u32(&mut k, 28, s.mode & 0xffff);
        put_u64(&mut k, 32, s.ino);
        put_u64(&mut k, 40, s.size);
        put_u64(&mut k, 48, s.size.div_ceil(512));
        for (at, ns) in [(64, s.atime_ns), (96, s.ctime_ns), (112, s.mtime_ns)] {
            put_u64(&mut k, at, ns.div_euclid(1_000_000_000).cast_unsigned());
            put_u32(&mut k, at.saturating_add(8), uint(ns.rem_euclid(1_000_000_000).cast_unsigned()));
        }
        // stx_rdev_major and stx_rdev_minor: the number of struct stat taken apart (host.h)
        put_u32(&mut k, 128, uint(s.rdev >> 8) & 0xfff);
        put_u32(&mut k, 132, uint((s.rdev & 0xff) | ((s.rdev >> 12) & !0xff)));
        put_u32(&mut k, 140, 1); // stx_dev_minor, as the dev of struct stat
        self.put(q.buf, &k).ok_or(Errno::EFAULT)?;
        Ok(0)
    }

    // statfs and fstatfs: the facts of a file system are the host's (host.h). What comes before them is the layer's: the path or the descriptor must name a
    // file, and the answer for one that does not is the kernel's.
    fn put_statfs(&mut self, addr: u64, (kind, flags): (u64, u64), s: &ArmuHostStatfs) -> Answer {
        let mut k = [0u8; 120]; // struct statfs
        for (at, v) in [
            (0, kind),
            (8, s.bsize),
            (16, s.blocks),
            (24, s.bfree),
            (32, s.bavail),
            (40, s.files),
            (48, s.ffree),
            (64, u64::from(s.namelen)),
            (72, u64::from(s.frsize)),
            (80, flags),
        ] {
            put_u64(&mut k, at, v);
        }
        crate::wire!(self, Statfs64, return self.put_arm_statfs(addr, &k), self.put(addr, &k)).ok_or(Errno::EFAULT)?;
        Ok(0)
    }

    pub(super) fn filesystem_by_path(&mut self, path_addr: u64, buf: u64) -> Answer {
        let path = self.resolve_following(i64::from(AT_FDCWD), path_addr, true).map_err(Halt::from_error)?;
        let mut s = ArmuHostStat::default();
        let r = self.stat_path(&path, 0, &mut s);
        if r < 0 {
            return Err(Halt::from_error(i64::from(r)));
        }
        if let Some(node) = self.node_at(&path) {
            let magic = node.magic();
            let s = ArmuHostStatfs { bsize: PAGE, namelen: 255, frsize: uint(PAGE), ..ArmuHostStatfs::default() };
            return self.put_statfs(buf, (magic, crate::procfs::mount_flags(node)), &s);
        }
        let mut out = ArmuHostStatfs::default();
        let r = self.h.statfs(&path, &mut out);
        if r < 0 {
            return Err(Halt::from_error(i64::from(r)));
        }
        self.put_statfs(buf, (out.kind, s.mount_flags()), &out)
    }

    // A file system has its facts whatever name a file has now, and the layer has one file system: the name of an open file that was unlinked, or moved,
    // is replaced by the nearest directory above it that exists.
    pub(super) fn filesystem_by_fd(&mut self, fd: u64, buf: u64) -> Answer {
        let f = self.file(fd).cloned().ok_or(Errno::EBADF)?;
        if f.pipe.is_some() {
            // pipefs: a file system of no files and no blocks (simple_statfs of the kernel).
            let s = ArmuHostStatfs { bsize: PAGE, namelen: 255, frsize: uint(PAGE), ..ArmuHostStatfs::default() };
            return self.put_statfs(buf, (PIPEFS_MAGIC, 0), &s);
        }
        if let Some(special) = &f.special {
            // The anonymous inodes of an eventfd and an epoll descriptor share a file system of no files and no blocks; a group's kind names its own.
            let s = ArmuHostStatfs { bsize: PAGE, namelen: 255, frsize: uint(PAGE), ..ArmuHostStatfs::default() };
            let flags = if let Special::Proc(file) = special { crate::procfs::mount_flags(file.node) } else { 0 };
            return self.put_statfs(buf, (special.kind().map_or(ANON_INODE_FS_MAGIC, |k| k.fs_magic()), flags), &s);
        }
        let out = self.statfs_of(&f).map_err(Halt::from_error)?;
        self.put_statfs(buf, (out.kind, self.file_stat(&f).map_or(0, |s| s.mount_flags())), &out)
    }

    // What the host says of the file system of a file of its own, or the negated errno.
    pub(crate) fn statfs_of(&mut self, f: &File) -> Result<ArmuHostStatfs, i64> {
        if f.reopen {
            let handle = f.named_handle();
            if handle < 0 {
                return Err(i64::from(handle));
            }
        }
        let mut path = Some(f.path()).filter(|p| f.reopen && !p.is_empty()).unwrap_or_else(|| vec![b'/']);
        let mut out = ArmuHostStatfs::default();
        loop {
            let r = self.h.statfs(&path, &mut out);
            if r >= 0 {
                break;
            }
            if path.len() <= 1 {
                return Err(i64::from(r));
            }
            let cut = path.iter().rposition(|&c| c == b'/').unwrap_or(0);
            path.truncate(cut.max(1));
        }
        Ok(out)
    }

    // Extended attributes: a file of the host has none, so a list is empty and a read finds nothing. What a kernel checks first it checks here: the path
    // or the descriptor, then the name, which must lie in a namespace the kernel has.
    fn xattr_target(&mut self, path_addr: u64, fd: Option<u64>) -> Result<(), Halt> {
        match fd {
            Some(fd) => self.data_file(fd).map(|_| ()).ok_or(Errno::EBADF.into()),
            None => {
                let path = self.resolve_following(i64::from(AT_FDCWD), path_addr, true).map_err(Halt::from_error)?;
                let mut s = ArmuHostStat::default();
                let r = self.h.stat(&path, 0, &mut s);
                if r < 0 {
                    Err(Halt::from_error(i64::from(r)))
                } else {
                    Ok(())
                }
            }
        }
    }

    pub(super) fn listxattr(&mut self, path_addr: u64, fd: Option<u64>) -> Answer {
        self.xattr_target(path_addr, fd)?;
        Ok(0)
    }

    pub(super) fn attribute(&mut self, path_addr: u64, fd: Option<u64>, name_addr: u64) -> Answer {
        self.xattr_target(path_addr, fd)?;
        let name = self.string(name_addr).map_err(Halt::from_error)?;
        if name.is_empty() || name.len() > 255 {
            return Err(Errno::ERANGE.into());
        }
        if [b"user.".as_slice(), b"trusted.", b"security.", b"system."].iter().any(|ns| name.starts_with(ns)) {
            Err(Errno::ENODATA.into())
        } else {
            Err(Errno::EOPNOTSUPP.into())
        }
    }
}
