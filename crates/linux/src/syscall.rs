// System-call dispatch. Structure layouts and constants are the AArch64 Linux ABI (the asm-generic values).
// Every guest-controlled number is range-checked before use. Failures are negated errno values returned to the guest, or a named stop for what the
// layer does not implement.
use crate::generated::syscalls::SYSCALLS;
use crate::guest::CStrError;
use crate::host::*;
use crate::lock::{self, Key};
use crate::place::{Place, State};
use crate::procfs::Opened;
use crate::shared_file::mapped_through;
use crate::table::{self, Arg, Call, Class};
use crate::thread::Wait;
use crate::{After, Fd, File, Pipe, Proc, Special, PAGE};
use crate::{ARMU_STOP_HOST, ARMU_STOP_UNIMPLEMENTED};
use calls::identity_state::{
    self, as_real, capable, caps, creds, Caps, CAP_CHOWN, CAP_DAC_OVERRIDE, CAP_DAC_READ_SEARCH, CAP_FOWNER, CAP_SETPCAP, SECBIT_KEEP_CAPS,
};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

// open flags of AArch64 Linux.
pub(crate) const O_ACCMODE: u64 = 3;
const EXDEV: i32 = 18;
const O_WRONLY: u64 = 1;
const O_RDWR: u64 = 2;
pub(crate) const O_CREAT: u64 = 0o100;
pub(crate) const O_EXCL: u64 = 0o200;
pub(crate) const O_TRUNC: u64 = 0o1000;
pub(crate) const O_APPEND: u64 = 0o2000;
const CAP_V1: u32 = 0x1998_0330;
const CAP_V2: u32 = 0x2007_1026;
const CAP_V3: u32 = 0x2008_0522;
pub(crate) const CAP_LAST_CAP: u64 = 40; // CAP_CHECKPOINT_RESTORE, the last capability of the pinned kernel
pub(crate) const O_NONBLOCK: u64 = 0o4000;
pub(crate) const O_DIRECTORY: u64 = 0o40000;
pub(crate) const O_NOFOLLOW: u64 = 0o100000;
pub(crate) const O_LARGEFILE: u64 = 0o400000;
pub(crate) const O_NOATIME: u64 = 0o1000000;
const RENAME_NOREPLACE: u64 = 1;
const O_CLOEXEC: u64 = 0o2000000;
pub(crate) const O_PATH: u64 = 0o10000000;
pub(crate) const AT_FDCWD: i32 = -100;
const AT_SYMLINK_NOFOLLOW: u64 = 0x100;
const AT_STATX_SYNC_TYPE: u64 = 0x6000;
const AT_REMOVEDIR: u64 = 0x200;
const AT_NO_AUTOMOUNT: u64 = 0x800;
const AT_EMPTY_PATH: u64 = 0x1000;
const AT_SYMLINK_FOLLOW: u64 = 0x400;
const UTIME_NOW: i64 = 0x3fff_ffff;
const UTIME_OMIT: i64 = 0x3fff_fffe;
const TIMER_ABSTIME: u64 = 1;
const F_DUPFD: u64 = 0;
const F_GETFD: u64 = 1;
const F_SETFD: u64 = 2;
const F_GETFL: u64 = 3;
const F_SETFL: u64 = 4;
const F_DUPFD_CLOEXEC: u64 = 1030;
const F_GETLK: u64 = 5;
const F_SETLK: u64 = 6;
const F_SETLKW: u64 = 7;
const F_OFD_GETLK: u64 = 36;
const F_OFD_SETLK: u64 = 37;
const F_OFD_SETLKW: u64 = 38;
const F_SETLEASE: u64 = 1024;
const F_GETLEASE: u64 = 1025;
const F_UNLCK: i16 = 2;
const F_ADD_SEALS: u64 = 1033;
const F_GET_SEALS: u64 = 1034;
const F_SETOWN: u64 = 8;
const F_GETOWN: u64 = 9;
const F_SETSIG: u64 = 10;
const F_GETSIG: u64 = 11;
const F_SETOWN_EX: u64 = 15;
const F_GETOWN_EX: u64 = 16;
// The kinds of struct f_owner_ex: a thread (0), a process and a process group.
const F_OWNER_PID: u32 = 1;
const F_OWNER_PGRP: u32 = 2;
pub(crate) const ASYNC_SET: &str = "F_SETFL that turns on O_ASYNC, which sends no SIGIO";
pub(crate) const UNAME_VERSION: &[u8] = b"#1";
pub(crate) const APPEND_KIND: &str = "F_SETFL that changes O_APPEND of a directory or a device";
pub(crate) const APPEND_MAPPED: &str = "F_SETFL that changes O_APPEND of a file mapped through the descriptor";
pub(crate) const APPEND_NAMELESS: &str = "F_SETFL that changes O_APPEND of a file without a name that leads to it";
pub(crate) const ASYNC_REQUEST: &str = "FIOASYNC that turns on O_ASYNC, which sends no SIGIO";

// Whether a kernel would send SIGIO for the file: a pipe, a socket, a character device and a stream of the host.
fn signals(f: &File) -> bool {
    f.pipe.is_some() || f.socket().is_some() || f.chr || (!f.reopen && f.special.is_none())
}
const F_SETPIPE_SZ: u64 = 1031;
const F_GETPIPE_SZ: u64 = 1032;
const O_DSYNC: u64 = 0o10000;
const O_ASYNC: u64 = 0o20000;
const O_DIRECT: u64 = 0o200000;
const O_SYNC: u64 = 0o4000000 | O_DSYNC;
const O_TMPFILE: u64 = 0o20000000;
const ENOTDIR: i32 = 20;
const EDEADLK: i32 = 35;
const ENOLCK: i32 = 37;
const EBUSY: i32 = 16;
pub(crate) const ESRCH: i32 = 3;
pub(crate) const EINTR: i32 = 4;
pub(crate) const E2BIG: i32 = 7;
pub(crate) const ETXTBSY: i32 = 26;

const MSG_DONTWAIT: u64 = 0x40;
const MSG_NOSIGNAL: u64 = 0x4000;
const SOL_SOCKET: u64 = 1;
const SO_TYPE: u64 = 3;
const SO_ERROR: u64 = 4;
const SO_SNDBUF: u64 = 7;
const SO_RCVBUF: u64 = 8;
const SO_PROTOCOL: u64 = 38;
const SO_DOMAIN: u64 = 39;
const ARMU_ERRNO_ENOPROTOOPT: i32 = 92;
const FIONREAD: u64 = 0x541b;
pub(crate) const TIOCOUTQ: u64 = 0x5411;
pub(crate) const FIONBIO: u64 = 0x5421;
pub(crate) const FIONCLEX: u64 = 0x5450;
pub(crate) const FIOCLEX: u64 = 0x5451;
const FICLONE: u64 = 0x4004_9409;
pub(crate) const ARMU_ERRNO_EOPNOTSUPP: i32 = 95;
const ARMU_ERRNO_ENOTSOCK: i32 = 88;
const ARMU_ERRNO_EFBIG: i32 = 27;
const ARMU_ERRNO_ENODATA: i32 = 61;
const ARMU_ERRNO_EAFNOSUPPORT: i32 = 97;
const ARMU_ERRNO_EPROTONOSUPPORT: i32 = 93;
pub(crate) const PATH_MAX: u64 = 4096;
const ENFILE: i32 = 23;
// What an open host file takes of the budget of host memory besides its path (the record of the file), and what a directory keeps of the host's records.
pub(crate) const FILE_BYTES: u64 = 256;
pub(crate) const DIR_BYTES: u64 = 4096;
// The most host calls (a stat or a readlink) that the walk of one path makes: a path of PATH_MAX bytes has half as many names, and the working directory or a
// descriptor's directory, which a walk may go through first, as many. A link costs two calls and a ".." in a path of a process without the privilege one
// more, to ask the host what the directory it leaves allows.
const WALK_MAX: u32 = 2 * PATH_MAX as u32;
pub(crate) const IO_MAX: u64 = 1 << 30; // one read or write moves at most this many bytes, so the count fits the host's int32_t
                                        // sendfile and copy_file_range move at most this many bytes a call and return the short count (as a kernel may), so that no call holds the step of a run
                                        // for as long as the host takes to copy a count the guest chose: /dev/zero to /dev/null with a count of 2^63 would not end.
const COPY_MAX: u64 = 1 << 20;
// The end of the address space of a process, which no range of a call may pass (access_ok of a kernel with 48-bit addresses).
pub(crate) const USER_END: u64 = 1 << 48;
pub(crate) const MAX_FDS: usize = 1024;
// A pipe holds at most PIPE_CAP bytes, and a write of at most PIPE_BUF bytes goes in whole or not at all (the values of Linux).
use crate::events::PIPE_CAP;
const PIPE_BUF: u64 = crate::events::PIPE_BUF as u64;
const SIGPIPE: u64 = 13;
const S_IFIFO: u32 = 0o010000;
const S_IFSOCK: u32 = 0o140000;
pub(crate) const S_IFCHR: u32 = 0o020000;
// The device numbers of the character devices the hosts serve (host.h), in the encoding of struct stat.
pub(crate) const RDEV_ZERO: u64 = 0x105;
const PIPEFS_MAGIC: u64 = 0x5049_5045;
const ANON_INODE_FS_MAGIC: u64 = 0x0904_1934;
const RDEV_RANDOM: u64 = 0x108;
const RDEV_URANDOM: u64 = 0x109;
// poll events (include/uapi/asm-generic/poll.h values).
const POLLNVAL: u16 = 32;

pub(crate) fn err(e: i32) -> i64 {
    -(e as i64)
}

pub(crate) fn syscall_name(nr: u64) -> Option<&'static str> {
    let nr = u32::try_from(nr).ok()?;
    SYSCALLS.binary_search_by_key(&nr, |e| e.0).ok().and_then(|i| SYSCALLS.get(i)).map(|e| e.1)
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
    let id = raw as i32;
    match id {
        10 | 12.. => ClockId::None,
        0.. => ClockId::Table(id as u64),
        // A negative id: bits 0 and 1 say which CPU time (3 is a clock behind a descriptor), bit 2 says a thread, and the rest is the number, inverted.
        _ if id & 3 == 3 => ClockId::None,
        _ => ClockId::Cpu { per_thread: id & 4 != 0, id: i64::from(!(id >> 3)) },
    }
}
// A time of the host's clock that is no errno and no time: the clock passed the largest time it can report.
const CLOCK_WRAPPED: &str = "the clock of the host reads a negative time that is no error (it passed 2^63 ns)";

fn put_u32(b: &mut [u8], at: usize, v: u32) {
    if let Some(d) = b.get_mut(at..at + 4) {
        d.copy_from_slice(&v.to_le_bytes());
    }
}
fn put_u64(b: &mut [u8], at: usize, v: u64) {
    if let Some(d) = b.get_mut(at..at + 8) {
        d.copy_from_slice(&v.to_le_bytes());
    }
}

impl Proc {
    pub(crate) fn file(&self, fd: u64) -> Option<&Rc<File>> {
        self.fds.get(usize::try_from(fd).ok()?)?.file.as_ref()
    }

    // The file of a descriptor that data goes through. An O_PATH descriptor names a file and is no more: it reads, writes and seeks nothing, as EBADF.
    fn data_file(&self, fd: u64) -> Option<Rc<File>> {
        self.file(fd).filter(|f| f.status.get() as u64 & O_PATH == 0).cloned()
    }

    // The number of descriptors a process can have: the soft limit of open files, and never more than the layer's table.
    pub(crate) fn max_fds(&self) -> usize {
        calls::identity_state::nofile(self).min(MAX_FDS)
    }

    pub(crate) fn has_free_fd(&self) -> bool {
        (0..self.max_fds()).any(|fd| self.fds.get(fd).is_none_or(|e| e.file.is_none()))
    }

    pub(crate) fn install(&mut self, f: Rc<File>, cloexec: bool, from: usize) -> i64 {
        let mut fd = from;
        while self.fds.get(fd).is_some_and(|e| e.file.is_some()) {
            fd += 1;
        }
        if fd >= self.max_fds() {
            return err(ARMU_ERRNO_EMFILE);
        }
        if fd >= self.fds.len() {
            self.fds.resize(fd + 1, Fd::default());
        }
        if let Some(slot) = self.fds.get_mut(fd) {
            *slot = Fd { file: Some(f), cloexec };
        }
        fd as i64
    }

    // Reads the NUL-terminated guest path at addr.
    pub(crate) fn string(&self, addr: u64) -> Result<Vec<u8>, i64> {
        self.string_max(addr, PATH_MAX, ARMU_ERRNO_ENAMETOOLONG)
    }

    // Reads the NUL-terminated guest string at addr. One of max bytes or more fails with too_long.
    pub(crate) fn string_max(&self, addr: u64, max: u64, too_long: i32) -> Result<Vec<u8>, i64> {
        self.mem.read_cstr(addr, max).map_err(|e| match e {
            CStrError::Fault => err(ARMU_ERRNO_EFAULT),
            CStrError::TooLong => err(too_long),
        })
    }

    // The absolute normalized path of the guest path at addr, relative to dirfd, with the search permission of every directory it goes through checked and ".." taken in the directory the links lead to (walk). A path that
    // ends in "/", "." or ".." names a directory: a symbolic link at its end is followed and a file there is ENOTDIR (resolve_entry is for the calls that name an
    // entry instead).
    pub(crate) fn resolve(&self, dirfd: i64, addr: u64) -> Result<Vec<u8>, i64> {
        let rel = self.string(addr)?;
        self.resolve_name(dirfd, &rel)
    }
    // The same for a call that follows a symbolic link at the end of the path (or not, as follow says): the search permission of the directories the link leads
    // through is checked too (follows).
    pub(crate) fn resolve_following(&self, dirfd: i64, addr: u64, follow: bool) -> Result<Vec<u8>, i64> {
        let path = self.resolve(dirfd, addr)?;
        self.follows(&path, follow)?;
        if follow {
            self.follow_virtual(path)
        } else {
            Ok(path)
        }
    }
    // The same for a path the caller has read already.
    pub(crate) fn resolve_name(&self, dirfd: i64, rel: &[u8]) -> Result<Vec<u8>, i64> {
        let path = self.walk(dirfd, rel, false)?;
        match tail_of(rel) {
            Tail::Name => Ok(path),
            _ => self.must_be_dir(path, false),
        }
    }
    // The path and how it ends, for a call that names an entry (unlink, rmdir, rename, mkdir, symlink, link and the creation of a file): the final component is
    // the entry itself, and what the end of the path means is the call's to say (entry_refusal and create_refusal).
    pub(crate) fn resolve_entry(&self, dirfd: i64, addr: u64) -> Result<(Vec<u8>, Tail), i64> {
        let rel = self.string(addr)?;
        let path = self.walk(dirfd, &rel, false)?;
        Ok((path, tail_of(&rel)))
    }
    // The same for a call that renames or removes entries, with the path as given kept: real_name may have to walk it again.
    fn resolve_named_entry(&self, dirfd: i64, addr: u64) -> Result<(Vec<u8>, Tail, Vec<u8>), i64> {
        let rel = self.string(addr)?;
        let path = self.walk(dirfd, &rel, false)?;
        let tail = tail_of(&rel);
        Ok((path, tail, rel))
    }
    // Whether a rename or a removal of the entry at path can be one of a name the layer keeps: its last component, which no walk resolves, is in
    // one of them (or is the root of a tree of the layer's). Any other needs no walk of its directories.
    fn may_be_tracked(&self, path: &[u8]) -> bool {
        let name = path.rsplit(|&c| c == b'/').next().unwrap_or_default();
        let has = |kept: &[u8]| kept.split(|&c| c == b'/').any(|part| part == name);
        name == b"proc"
            || name == b"sys"
            || self.settled_places().iter().any(|p| has(&p.path()))
            || self.h.state().sockets.try_borrow().is_ok_and(|g| g.any_path(has))
    }
    // path, which a walk made of rel, without the links of its directories, as tracked names are; path itself when they do not all resolve, or
    // the walk was physical.
    fn real_name(&self, dirfd: i64, rel: &[u8], path: Vec<u8>) -> Vec<u8> {
        if !self.searches_all() {
            return path;
        }
        self.walk(dirfd, rel, true).unwrap_or(path)
    }
    // Makes the name of a tracked file the one without links, while the path still leads to it. Err is the error of the walk of the path.
    pub(crate) fn settle_name(&self, place: &Place) -> Result<(), i64> {
        let Some(path) = place.named().filter(|_| !place.settled()) else { return Ok(()) };
        let mut real = match (place.entry, path.iter().rposition(|&c| c == b'/')) {
            (true, Some(cut)) => {
                let mut dir = self.canonical(path.get(..cut).unwrap_or_default())?;
                dir.extend_from_slice(path.get(cut..).unwrap_or_default());
                dir
            }
            _ => self.canonical_file(&path)?,
        };
        if real.is_empty() {
            real.push(b'/');
        }
        place.settle(real);
        Ok(())
    }
    // Every tracked name, settled: before a rename or a removal, which finds them by these names.
    fn settled_places(&self) -> Vec<Rc<Place>> {
        let places = self.h.state().places.borrow().live();
        for place in &places {
            // A name that leads nowhere (the file was changed from outside the run) stays as it was given.
            let _ = self.settle_name(place);
        }
        places
    }
    // A path that ends in a slash, "." or ".." must name a directory, and follows a symbolic link there. A name that is not there is the call's to answer,
    // unless strict says that the directory has to exist.
    fn must_be_dir(&self, path: Vec<u8>, strict: bool) -> Result<Vec<u8>, i64> {
        let mut s = ArmuHostStat::default();
        let r = self.lstat_path(&path, &mut s);
        if r < 0 {
            return if strict { Err(r as i64) } else { Ok(path) };
        }
        match s.mode & 0o170000 {
            0o040000 => Ok(path),
            0o120000 => self.canonical_checked(&path),
            _ => Err(err(ARMU_ERRNO_ENOTDIR)),
        }
    }
    // What a call that removes an entry (unlink, or with rmdir true rmdir, and the move of rename) says to the end of the path: the root, "." and ".." are no
    // entries (EISDIR, EINVAL, ENOTEMPTY, EBUSY as the call has it), and a slash after a name asks for a directory.
    pub(crate) fn entry_refusal(&self, path: &[u8], tail: Tail, call: Entry) -> Option<i64> {
        if tail == Tail::Name {
            return None;
        }
        if tail == Tail::Slash {
            let mut s = ArmuHostStat::default();
            if self.lstat_path(path, &mut s) < 0 {
                return None;
            }
            return match (s.mode & 0o170000 == 0o040000, call) {
                (false, _) => Some(err(ARMU_ERRNO_ENOTDIR)),
                (true, Entry::Unlink) => Some(err(ARMU_ERRNO_EISDIR)),
                (true, _) => None,
            };
        }
        if let Err(e) = self.must_be_dir(path.to_vec(), true) {
            return Some(e);
        }
        Some(err(match (tail, call) {
            (_, Entry::Move) => EBUSY,
            (Tail::Root, Entry::Remove) => EBUSY,
            (Tail::Dot, Entry::Remove) => ARMU_ERRNO_EINVAL,
            (Tail::DotDot, Entry::Remove) => ARMU_ERRNO_ENOTEMPTY,
            _ => ARMU_ERRNO_EISDIR,
        }))
    }
    // What a call that makes a name (symlink, link, mknod) says to a path that ends in a slash, "." or "..": the name has no entry to make there. A name that
    // is taken is EEXIST; one that is not, ENOENT.
    pub(crate) fn create_refusal(&self, path: &[u8], tail: Tail) -> Option<i64> {
        if tail == Tail::Name {
            return None;
        }
        let mut s = ArmuHostStat::default();
        if self.lstat_path(path, &mut s) < 0 {
            return Some(err(ARMU_ERRNO_ENOENT));
        }
        // A slash after a name that is taken is EEXIST whatever the name is.
        if tail == Tail::Slash {
            return Some(err(ARMU_ERRNO_EEXIST));
        }
        // The name is taken, unless "." or ".." asks for a directory and it is none (or a link to nothing).
        Some(match self.must_be_dir(path.to_vec(), true) {
            Ok(_) => err(ARMU_ERRNO_EEXIST),
            Err(e) => e,
        })
    }

    // The permission checks of a kernel (the owner, group and other classes of the mode, the supplementary groups, the override of the privilege), for the
    // file-system ids of the process: the host keeps the owners and modes, the layer keeps the ids. The hosts' own checks do not apply (a host runs as one user).
    fn searches_all(&self) -> bool {
        capable(self, CAP_DAC_OVERRIDE) || capable(self, CAP_DAC_READ_SEARCH)
    }
    // Whether the ids uid and gid with the capabilities effective may do want (4 read, 2 write, 1 search or execute) to the file s describes.
    // CAP_DAC_OVERRIDE gives everything but the execution of a file that no one may execute, CAP_DAC_READ_SEARCH reading and the search of a directory.
    pub(crate) fn permits(&self, s: &ArmuHostStat, want: u32, uid: u32, gid: u32, effective: u64) -> bool {
        let directory = s.mode & 0o170000 == 0o040000;
        if effective >> CAP_DAC_OVERRIDE & 1 != 0 && (want & 1 == 0 || directory || s.mode & 0o111 != 0) {
            return true;
        }
        if effective >> CAP_DAC_READ_SEARCH & 1 != 0 && (want == 4 || (directory && want & 2 == 0)) {
            return true;
        }
        let class = if s.uid == uid {
            s.mode >> 6
        } else if s.gid == gid || identity_state::groups(self).contains(&s.gid) {
            s.mode >> 3
        } else {
            s.mode
        };
        class & want == want
    }
    pub(crate) fn permits_fs(&self, s: &ArmuHostStat, want: u32) -> bool {
        self.permits(s, want, creds(self)[0].fs, creds(self)[1].fs, caps(self).effective)
    }
    // Whether the process could open the file at the normalized absolute path for want (4 read, 2 write): a path shorter than PATH_MAX, the search
    // permission of every directory on the way, as the walk of an open asks it, and the permission of the file, which must be there. A run started
    // from a core asks it of the files the core names. Err is the negative errno.
    pub(crate) fn may_reopen(&self, path: &[u8], want: u32) -> Result<(), i64> {
        if path.len() as u64 >= PATH_MAX {
            return Err(err(ARMU_ERRNO_ENAMETOOLONG));
        }
        let parts: Vec<&[u8]> = path.split(|&c| c == b'/').collect();
        let last = parts.iter().rposition(|p| !p.is_empty());
        let todo = parts
            .iter()
            .enumerate()
            .map(|(i, p)| Step { part: p.to_vec(), kind: if Some(i) == last { Kind::Last } else { Kind::Middle }, check: true })
            .collect();
        let mut walked = self.walk_from(Vec::new(), todo, false)?;
        if walked.is_empty() {
            walked.push(b'/');
        }
        match self.stat_of(&walked, true) {
            None => Err(err(ARMU_ERRNO_ENOENT)),
            Some(s) if !self.permits_fs(&s, want) => Err(err(ARMU_ERRNO_EACCES)),
            Some(_) => Ok(()),
        }
    }
    fn stat_of(&self, path: &[u8], follow: bool) -> Option<ArmuHostStat> {
        let mut s = ArmuHostStat::default();
        (self.stat_path(path, if follow { 0 } else { ARMU_HOST_AT_SYMLINK_NOFOLLOW }, &mut s) >= 0).then_some(s)
    }
    // Whether a process of the run executes the file at path. The host is asked only while one executes a file.
    fn runs(&self, path: &[u8], follow: bool) -> bool {
        let busy = &self.h.state().busy;
        busy.borrow().executes_any() && self.stat_of(path, follow).is_some_and(|s| busy.borrow().executed(s.ino, s.mtime_ns))
    }
    fn parent_of(path: &[u8]) -> Vec<u8> {
        match path.iter().rposition(|&c| c == b'/') {
            Some(0) | None => vec![b'/'],
            Some(cut) => path.get(..cut).unwrap_or_default().to_vec(),
        }
    }
    // A name that a call makes (mkdir, symlink, link, mknod, open with O_CREAT) takes write and search permission on its directory, unless the name is taken
    // (the host says EEXIST) or the directory is not there. A call that follows a symbolic link at the end of the name (follow: open without O_EXCL) makes the
    // name the link leads to, even a dangling one, and the directory of that name is the one checked.
    pub(crate) fn may_create(&self, path: &[u8], follow: bool) -> Result<(), i64> {
        if capable(self, CAP_DAC_OVERRIDE) {
            return Ok(());
        }
        let end = if follow { self.follow_end(path)? } else { path.to_vec() };
        if self.stat_of(&end, false).is_some() {
            return Ok(());
        }
        match self.stat_of(&Self::parent_of(&end), true) {
            Some(d) if !self.permits_fs(&d, 3) => Err(err(ARMU_ERRNO_EACCES)),
            _ => Ok(()),
        }
    }
    // For a call that follows a symbolic link at the end of a path it walked (open without O_NOFOLLOW, stat without AT_SYMLINK_NOFOLLOW, chmod, execve and the
    // rest): the search permission of the directories the link goes through, which the host does not check (its own checks do not apply, as for the others). A
    // process with the privilege has nothing to be refused.
    pub(crate) fn follows(&self, path: &[u8], follow: bool) -> Result<(), i64> {
        if follow && !self.searches_all() {
            self.follow_end(path)?;
        }
        Ok(())
    }
    // The path that a path leads to when its last name is a symbolic link (a chain of at most 40), looked up as a walk does, with the search permission of
    // every directory checked; the path itself when the last name is none. A name that is not there ends the chain: it is what a call that creates makes.
    pub(crate) fn follow_end(&self, path: &[u8]) -> Result<Vec<u8>, i64> {
        let Some(cut) = path.iter().rposition(|&c| c == b'/') else { return Ok(path.to_vec()) };
        let (dir, name) = (path.get(..cut).unwrap_or_default(), path.get(cut + 1..).unwrap_or_default());
        let mut todo = VecDeque::new();
        todo.push_back(Step { part: name.to_vec(), kind: Kind::Followed, check: true });
        self.walk_from(dir.to_vec(), todo, false)
    }

    // An entry that goes (unlink, rmdir, the name rename takes away or replaces) needs write and search permission on its directory, and in a sticky directory
    // the entry or the directory has to be the caller's.
    pub(crate) fn may_remove(&self, path: &[u8]) -> Result<(), i64> {
        let any_owner = capable(self, CAP_FOWNER);
        if any_owner && capable(self, CAP_DAC_OVERRIDE) {
            return Ok(());
        }
        let Some(entry) = self.stat_of(path, false) else { return Ok(()) };
        let Some(dir) = self.stat_of(&Self::parent_of(path), true) else { return Ok(()) };
        if !self.permits_fs(&dir, 3) {
            return Err(err(ARMU_ERRNO_EACCES));
        }
        let me = creds(self)[0].fs;
        if dir.mode & 0o1000 != 0 && entry.uid != me && dir.uid != me && !any_owner {
            return Err(err(ARMU_ERRNO_EPERM));
        }
        Ok(())
    }
    // chmod, chown and the setting of times to a given time are for the owner of the file.
    fn owns(&self, s: &ArmuHostStat) -> bool {
        capable(self, CAP_FOWNER) || s.uid == creds(self)[0].fs
    }
    // chown by a process without the privilege: the owner may give the file to its own group (or one it is a member of), nothing else changes hands. An id of
    // ARMU_HOST_ID_KEEP asks for no change.
    fn may_chown(&self, s: &ArmuHostStat, uid: u32, gid: u32) -> Result<(), i64> {
        if capable(self, CAP_CHOWN) || (uid == ARMU_HOST_ID_KEEP && gid == ARMU_HOST_ID_KEEP) {
            return Ok(());
        }
        let me = creds(self);
        let user_ok = uid == ARMU_HOST_ID_KEEP || uid == s.uid;
        let group_ok = gid == ARMU_HOST_ID_KEEP || gid == s.gid || gid == me[1].fs || identity_state::groups(self).contains(&gid);
        if s.uid == me[0].fs && user_ok && group_ok {
            Ok(())
        } else {
            Err(err(ARMU_ERRNO_EPERM))
        }
    }

    // The path that a path of the guest names, relative to dirfd, as an absolute normalized path whose last name is not followed (the call asks the host to
    // follow it or not). With real the walk is physical. A walk of a process with the privilege that has no ".." is lexical and asks the host nothing. Any other is physical, as a kernel's
    // is: each name but the last is looked up (one host stat), a symbolic link in the middle is followed (one more host call to read it), the search
    // permission of each directory is checked, and ".." leaves the directory the links lead to, not the name before it. It makes at most WALK_MAX host
    // calls, whatever the path, and a path that needs more is ENAMETOOLONG.
    fn walk(&self, dirfd: i64, rel: &[u8], real: bool) -> Result<Vec<u8>, i64> {
        if rel.is_empty() {
            return Err(err(ARMU_ERRNO_ENOENT));
        }
        let absolute = rel.first() == Some(&b'/');
        let mut base: Vec<u8> = Vec::new();
        let mut at_fd = None;
        if !absolute {
            let place = if dirfd as i32 == AT_FDCWD {
                self.cwd.clone()
            } else {
                let f = self.file(dirfd as u64).ok_or(err(ARMU_ERRNO_EBADF))?;
                if !f.dir {
                    return Err(err(ARMU_ERRNO_ENOTDIR));
                }
                let place = f.name.clone().ok_or(err(ARMU_ERRNO_ENOTDIR))?;
                if !matches!(f.special, Some(Special::Proc(_))) && place.state() == State::Named {
                    let handle = f.named_handle();
                    if handle < 0 {
                        return Err(i64::from(handle));
                    }
                }
                at_fd = Some(place.clone());
                place
            };
            // Of a directory whose name is gone only the parent is reached.
            let up = rel.split(|&c| c == b'/').find(|p| !p.is_empty() && *p != b".") == Some(b"..");
            match place.state() {
                State::Named => {}
                State::Removed if up => {}
                _ => return Err(err(ARMU_ERRNO_ENOENT)),
            }
            base = place.path();
        }
        if base == b"/" {
            base.clear();
        }
        let parts: Vec<&[u8]> = rel.split(|&c| c == b'/').collect();
        let own = |p: &[u8]| [&b"/proc"[..], b"/dev/fd", b"/dev/std", b"/dev/shm/"].iter().any(|o| p.starts_with(o));
        let mut plain: Vec<u8> = Vec::new();
        for p in base.split(|&c| c == b'/').chain(parts.iter().copied()).filter(|p| !p.is_empty() && *p != b".") {
            plain.push(b'/');
            plain.extend_from_slice(p);
        }
        if rel.ends_with(b"/") {
            plain.push(b'/');
        }
        let physical = real || !self.searches_all() || parts.contains(&&b".."[..]) || own(&plain);
        let mut out = if physical {
            // The working directory is a path that chdir made physical. That of a descriptor is made so first, and no permission is asked of
            // the directories on the way to it, which were checked when it was opened.
            if let Some(place) = &at_fd {
                if place.state() == State::Named {
                    self.settle_name(place)?;
                    base = place.path();
                    if base == b"/" {
                        base.clear();
                    }
                }
            }
            let last = parts.iter().rposition(|p| !p.is_empty() && *p != b".");
            let todo = parts
                .iter()
                .enumerate()
                .map(|(i, p)| Step { part: p.to_vec(), kind: if Some(i) == last { Kind::Last } else { Kind::Middle }, check: true })
                .collect();
            self.walk_from(base, todo, false)?
        } else {
            for p in parts.iter().filter(|p| !p.is_empty() && **p != b".") {
                base.push(b'/');
                base.extend_from_slice(p);
            }
            base
        };
        if out.is_empty() {
            out.push(b'/');
        }
        if out.len() as u64 >= PATH_MAX {
            return Err(err(ARMU_ERRNO_ENAMETOOLONG));
        }
        Ok(out)
    }

    // Walks the names of todo, one step each, from start: a path that names a directory with no link in it, "" for the root. Returns the path it ends at:
    // without a slash at its end, "" for the root. A name that is not there ends the lookups unless strict: the rest of the path is then the call's to
    // answer, and only a ".." after it is the error of the lookup that failed.
    fn walk_from(&self, start: Vec<u8>, mut todo: VecDeque<Step>, strict: bool) -> Result<Vec<u8>, i64> {
        let mut out = start;
        let mut known: Option<ArmuHostStat> = None; // what the host says of out, when it was asked
        let mut missing: Option<i64> = None;
        let (mut lookups, mut links) = (0u32, 0);
        while let Some(step) = todo.pop_front() {
            let part = step.part;
            if part.is_empty() || part == b"." {
                continue;
            }
            if part == b".." {
                if let Some(e) = missing {
                    return Err(e);
                }
                if step.check {
                    self.may_search(&out, &mut known, &mut lookups)?;
                }
                let keep = out.iter().rposition(|&c| c == b'/').unwrap_or(0);
                out.truncate(keep);
                known = None;
                continue;
            }
            let mut next = out.clone();
            next.push(b'/');
            next.extend_from_slice(&part);
            if missing.is_some() {
                out = next;
                continue;
            }
            if step.check {
                self.may_search(&out, &mut known, &mut lookups)?;
            }
            if step.kind == Kind::Last {
                out = next;
                continue;
            }
            lookups += 1;
            if lookups > WALK_MAX {
                return Err(err(ARMU_ERRNO_ENAMETOOLONG));
            }
            let mut s = ArmuHostStat::default();
            let r = self.lstat_path(&next, &mut s);
            if r < 0 {
                if strict {
                    return Err(r as i64);
                }
                missing = Some(r as i64);
                out = next;
                continue;
            }
            match s.mode & 0o170000 {
                0o040000 => {
                    out = next;
                    known = Some(s);
                }
                // A link to an open file without a path: the walk ends at it, and cannot go through it.
                0o120000 if self.object_link(&next) => {
                    if step.kind != Kind::Followed {
                        return Err(err(ARMU_ERRNO_ENOTDIR));
                    }
                    out = next;
                }
                0o120000 => {
                    links += 1;
                    lookups += 1;
                    if links > 40 {
                        return Err(err(ARMU_ERRNO_ELOOP));
                    }
                    let mut target = vec![0u8; PATH_MAX as usize];
                    let n = self.readlink_path(&next, &mut target);
                    if n < 0 {
                        return Err(n as i64);
                    }
                    target.truncate(n as usize);
                    if target.first() == Some(&b'/') {
                        out.clear();
                        known = None;
                    }
                    // The last name of a link at the end of the path is the last name of the path, and is the one that Last and Followed ask no more of.
                    let parts: Vec<&[u8]> = target.split(|&c| c == b'/').collect();
                    let end = parts.iter().rposition(|p| !p.is_empty() && *p != b".");
                    for (i, p) in parts.iter().enumerate().rev() {
                        let kind = if Some(i) == end && step.kind == Kind::Followed { Kind::Followed } else { Kind::Middle };
                        todo.push_front(Step { part: p.to_vec(), kind, check: step.check });
                    }
                }
                _ if step.kind == Kind::Followed => out = next,
                _ => return Err(err(ARMU_ERRNO_ENOTDIR)),
            }
        }
        Ok(out)
    }

    // Search permission on the directory out ("" is the root), which a kernel checks at each lookup in it; known is what the host said of it, or nothing
    // yet. A directory the host cannot tell of is the call's to answer. A process with the privilege asks the host nothing.
    fn may_search(&self, out: &[u8], known: &mut Option<ArmuHostStat>, lookups: &mut u32) -> Result<(), i64> {
        if self.searches_all() {
            return Ok(());
        }
        if known.is_none() {
            *lookups += 1;
            if *lookups > WALK_MAX {
                return Err(err(ARMU_ERRNO_ENAMETOOLONG));
            }
            *known = self.stat_of(if out.is_empty() { b"/" } else { out }, true);
        }
        match known {
            Some(s) if !self.permits_fs(s, 1) => Err(err(ARMU_ERRNO_EACCES)),
            _ => Ok(()),
        }
    }

    // The path of the directory a normalized absolute path names, with every symbolic link in it followed, as the host reports them. The errors are
    // those of a path walk: ENOENT, ENOTDIR, and ELOOP after 40 links. No permission is asked.
    pub(crate) fn canonical(&self, path: &[u8]) -> Result<Vec<u8>, i64> {
        self.canonical_as(path, false)
    }
    // The same for a call that follows a link at the end of a path it walked: the search permission of the directories of the link's target is checked.
    fn canonical_checked(&self, path: &[u8]) -> Result<Vec<u8>, i64> {
        self.canonical_as(path, true)
    }
    fn canonical_as(&self, path: &[u8], check: bool) -> Result<Vec<u8>, i64> {
        let todo = path.split(|&c| c == b'/').map(|p| Step { part: p.to_vec(), kind: Kind::Middle, check }).collect();
        self.walk_from(Vec::new(), todo, true)
    }

    // The same for a path whose last name may be any file.
    fn canonical_file(&self, path: &[u8]) -> Result<Vec<u8>, i64> {
        let parts: Vec<&[u8]> = path.split(|&c| c == b'/').collect();
        let last = parts.iter().rposition(|p| !p.is_empty());
        let todo = parts
            .iter()
            .enumerate()
            .map(|(i, p)| Step { part: p.to_vec(), kind: if Some(i) == last { Kind::Followed } else { Kind::Middle }, check: false })
            .collect();
        self.walk_from(Vec::new(), todo, true)
    }

    fn put_stat(&mut self, addr: u64, s: &ArmuHostStat) -> i64 {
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
            put_u64(&mut k, at, ns.div_euclid(1_000_000_000) as u64);
            put_u64(&mut k, at + 8, ns.rem_euclid(1_000_000_000) as u64);
        }
        if crate::wire!(self, Stat64, return self.put_arm_stat(addr, &k), self.put(addr, &k)).is_some() {
            0
        } else {
            err(ARMU_ERRNO_EFAULT)
        }
    }

    fn openat(&mut self, dirfd: i64, path_addr: u64, flags: u64, mode: u64) -> i64 {
        // O_PATH keeps only what names the file: the other flags, the access mode among them, are ignored, and nothing is created.
        let flags = if flags & O_PATH != 0 { flags & (O_PATH | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC) } else { flags };
        if flags & O_ACCMODE == 3 {
            return self.limit("openat", "with the access mode 3", "");
        }
        // A file system without them: no unnamed files (O_TMPFILE, which needs write access) and no direct I/O.
        if flags & O_TMPFILE != 0 {
            return err(if flags & O_DIRECTORY != 0 && flags & O_ACCMODE != 0 { ARMU_ERRNO_EOPNOTSUPP } else { ARMU_ERRNO_EINVAL });
        }
        if flags & O_DIRECT != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let (path, tail) = match self.resolve_entry(dirfd, path_addr) {
            Ok(p) => p,
            Err(e) => return e,
        };
        // The files of /proc, /sys and /dev the layer answers itself (procfs).
        let path = match self.open_virtual(path, tail, flags) {
            Opened::Done(answer) => return answer,
            Opened::Host(path) => path,
        };
        // A path that ends in a slash, "." or ".." names a directory, which no call makes with a file: O_CREAT is EISDIR for a name that can be made, and ENOENT
        // for one whose directory is not there.
        let path = if tail == Tail::Name {
            path
        } else if flags & O_CREAT != 0 && flags & O_PATH == 0 {
            let mut s = ArmuHostStat::default();
            let parent = match path.iter().rposition(|&c| c == b'/') {
                Some(0) | None => vec![b'/'],
                Some(cut) => path.get(..cut).unwrap_or_default().to_vec(),
            };
            let (found, ours) = (self.h.stat(&path, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut s), self.h.stat(&parent, 0, &mut s));
            return match (tail, found >= 0, ours >= 0) {
                (_, true, _) => err(ARMU_ERRNO_EISDIR),
                (Tail::Slash, false, true) => err(ARMU_ERRNO_EISDIR),
                _ => err(ARMU_ERRNO_ENOENT),
            };
        } else {
            match self.must_be_dir(path, false) {
                Ok(p) => p,
                Err(e) => return e,
            }
        };
        if flags & O_PATH != 0 && flags & O_NOFOLLOW != 0 {
            let mut s = ArmuHostStat::default();
            if self.h.stat(&path, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut s) >= 0 && s.mode & 0o170000 == 0o120000 {
                return if flags & O_DIRECTORY != 0 { err(ENOTDIR) } else { self.open_link(path, flags) };
            }
        }
        // The directories a symbolic link at the end of the name leads through are searched, unless the call does not follow it (a name that O_EXCL makes is
        // not followed).
        if let Err(e) = self.follows(&path, flags & O_NOFOLLOW == 0 && flags & (O_CREAT | O_EXCL) != O_CREAT | O_EXCL) {
            return e;
        }
        let acc = flags & O_ACCMODE;
        let mut hf = if acc == O_WRONLY {
            ARMU_HOST_O_WRONLY
        } else if acc == O_RDWR {
            ARMU_HOST_O_RDWR
        } else {
            ARMU_HOST_O_RDONLY
        };
        for (g, h) in [
            (O_CREAT, ARMU_HOST_O_CREAT),
            (O_EXCL, ARMU_HOST_O_EXCL),
            (O_TRUNC, ARMU_HOST_O_TRUNC),
            (O_APPEND, ARMU_HOST_O_APPEND),
            (O_DIRECTORY, ARMU_HOST_O_DIRECTORY),
            (O_NOFOLLOW, ARMU_HOST_O_NOFOLLOW),
        ] {
            if flags & g != 0 {
                hf |= h;
            }
        }
        if flags & O_TRUNC != 0 && self.shares(&path) {
            return self.limit("openat", "O_TRUNC of a file that a shared mapping holds", "");
        }
        // The name of a socket cannot be opened, though the host holds it as a file (calls/sockets_state.rs). The host is asked only while such a name exists.
        if flags & O_PATH == 0 && self.h.state().sockets.try_borrow().is_ok_and(|g| g.has_paths()) {
            let mut named = ArmuHostStat::default();
            if self.h.stat(&path, if flags & O_NOFOLLOW != 0 { ARMU_HOST_AT_SYMLINK_NOFOLLOW } else { 0 }, &mut named) >= 0
                && self.names_socket(&named)
            {
                return err(ARMU_ERRNO_ENXIO);
            }
        }
        // A file this call creates belongs to the creator (calls/identity.rs). Without O_EXCL the call does not say whether it created the file: ask first.
        let born = if flags & O_CREAT != 0 && flags & O_PATH == 0 { Some(self.birth(&path)) } else { None }.filter(|b| !b.plain());
        let existed = born.is_some() && flags & O_EXCL == 0 && self.h.stat(&path, 0, &mut ArmuHostStat::default()) >= 0;
        // Check read and write access (including truncation) and directory permissions for creation.
        if flags & O_PATH == 0 && !capable(self, CAP_DAC_OVERRIDE) {
            let follow = flags & O_NOFOLLOW == 0;
            match self.stat_of(&path, follow) {
                Some(found) if flags & (O_CREAT | O_EXCL) != O_CREAT | O_EXCL => {
                    let want = match flags & O_ACCMODE {
                        O_WRONLY => 2,
                        O_RDWR => 6,
                        _ => 4,
                    } | if flags & O_TRUNC != 0 { 2 } else { 0 };
                    let a_directory = found.mode & 0o170000 == 0o040000;
                    if !(a_directory && want & 2 != 0) && !self.permits_fs(&found, want) {
                        return err(ARMU_ERRNO_EACCES);
                    }
                }
                Some(_) => {}
                None if flags & O_CREAT != 0 => {
                    if let Err(e) = self.may_create(&path, flags & (O_EXCL | O_NOFOLLOW) == 0) {
                        return e;
                    }
                }
                None => {}
            }
        }
        // O_NOATIME requires ownership or privilege. The permission to open and O_EXCL are answered first, and so is what the type of the file refuses.
        if flags & O_NOATIME != 0 && flags & O_PATH == 0 && flags & (O_CREAT | O_EXCL) != O_CREAT | O_EXCL && !capable(self, CAP_FOWNER) {
            let mut before = ArmuHostStat::default();
            if self.h.stat(&path, if flags & O_NOFOLLOW != 0 { ARMU_HOST_AT_SYMLINK_NOFOLLOW } else { 0 }, &mut before) >= 0
                && before.uid != creds(self)[0].fs
            {
                match before.mode & 0o170000 {
                    0o120000 => {} // seen only under O_NOFOLLOW: the host answers ELOOP
                    // Not left to the host: not every host refuses to open a directory with O_CREAT.
                    0o040000 if flags & O_CREAT != 0 => return err(ARMU_ERRNO_EISDIR),
                    0o040000 if flags & (O_ACCMODE | O_TRUNC) != 0 => {} // EISDIR from the host
                    k if k != 0o040000 && flags & O_DIRECTORY != 0 => {} // ENOTDIR from the host
                    _ => return err(ARMU_ERRNO_EPERM),
                }
            }
        }
        // A program that runs cannot be written. O_CREAT with O_EXCL is EEXIST for it, which the host answers.
        let writes = flags & O_PATH == 0 && flags & (O_ACCMODE | O_TRUNC) != 0 && flags & (O_CREAT | O_EXCL) != O_CREAT | O_EXCL;
        if writes && self.runs(&path, flags & O_NOFOLLOW == 0) {
            return err(ETXTBSY);
        }
        // Reserve before the host can create or truncate a file. Return the directory charge for ordinary files.
        let worst = FILE_BYTES + path.len() as u64 + DIR_BYTES;
        if !self.charge(worst) {
            return err(ENFILE);
        }
        #[cfg(feature = "aarch32")]
        if let Some(e) = self.arm_truncation(flags, &path, worst) {
            return e;
        }
        let hfd = self.h.open(&path, hf, (mode as u32) & 0o7777 & !self.umask);
        if hfd < 0 {
            self.h.state().release(worst);
            // A link of the host's that leads to a file of the layer's is one the host cannot follow.
            if hfd == -ARMU_ERRNO_ENOENT && flags & O_NOFOLLOW == 0 {
                if let Some(into) = self.host_link_into(&path) {
                    if let Opened::Done(answer) = self.open_virtual(into, tail, flags) {
                        return answer;
                    }
                }
            }
            return hfd as i64;
        }
        let status = if flags & O_PATH != 0 { O_PATH } else { (flags & (O_ACCMODE | O_APPEND | O_NONBLOCK | O_SYNC)) | largefile!(self, flags) };
        let mut f = File::opened(self.h, hfd, status as u32, path, hf);
        f.charged.set(worst); // given back as f goes, on every return below
        if let Some(b) = born.as_ref().filter(|_| !existed) {
            if !self.own_new_fd(hfd, b) {
                return 0; // f closes the host fd as it goes
            }
        }
        let mut s = ArmuHostStat::default();
        let r = self.h.fstat(hfd, &mut s);
        if r < 0 {
            return r as i64; // f closes the host fd as it goes
        }
        #[cfg(feature = "aarch32")]
        if self.large_open(flags, &s) {
            return err(ARMU_ERRNO_EOVERFLOW);
        }
        f.dir = s.mode & 0o170000 == 0o040000;
        f.chr = s.mode & 0o170000 == S_IFCHR;
        f.rdev = s.rdev;
        f.ino = s.ino;
        f.file_identity = (f.dir || s.mode & 0o170000 == 0o100000).then_some(s.file_identity);
        if s.mode & 0o170000 == 0o100000 && flags & O_PATH == 0 && flags & O_ACCMODE != 0 {
            f.writing = Some(self.h.state().busy.borrow_mut().write(s.ino));
        }
        if flags & O_TRUNC != 0 {
            self.file_changed(crate::shared_file::key(&f), 0, 0);
        }
        // Retained paths and directory records count against the run budget.
        if !f.dir {
            self.h.state().release(DIR_BYTES);
            f.charged.set(worst - DIR_BYTES);
        }
        self.install(Rc::new(f), flags & O_CLOEXEC != 0, 0)
    }

    // Whether a shared mapping holds the file at the path, which may go through links.
    fn shares(&self, path: &[u8]) -> bool {
        let maps = &self.h.state().shared_maps;
        maps.borrow().holds(path) || !maps.borrow().is_empty() && self.canonical_file(path).is_ok_and(|real| maps.borrow().holds(&real))
    }

    // A descriptor of a symbolic link itself (O_PATH with O_NOFOLLOW): it names the link for fstat and readlinkat, and nothing is open on the host.
    fn open_link(&mut self, path: Vec<u8>, flags: u64) -> i64 {
        let charged = FILE_BYTES + path.len() as u64;
        if !self.charge(charged) {
            return err(ENFILE);
        }
        let mut f = File::new(self.h, -1, O_PATH as u32);
        (f.link, f.name) = (true, Some(Place::new(self.h, path, false, true)));
        f.charged.set(charged);
        self.install(Rc::new(f), flags & O_CLOEXEC != 0, 0)
    }

    // What the host knows of the file a path names (relative to dirfd), or of the descriptor dirfd itself when the path is empty and flags has AT_EMPTY_PATH.
    fn stat_at(&mut self, dirfd: i64, path_addr: u64, flags: u64) -> Result<ArmuHostStat, i64> {
        let Some(first) = self.mem.read_u8(path_addr) else { return Err(err(ARMU_ERRNO_EFAULT)) };
        if first == 0 && flags & AT_EMPTY_PATH != 0 {
            // No descriptor but the working directory, which AT_FDCWD names.
            if dirfd as i32 == AT_FDCWD {
                let mut s = ArmuHostStat::default();
                let Some(cwd) = self.cwd.named() else { return Err(err(ARMU_ERRNO_ENOENT)) };
                let r = self.stat_path(&cwd, 0, &mut s);
                return if r < 0 { Err(r as i64) } else { Ok(s) };
            }
            return self.fd_stat(dirfd as u64);
        }
        let follow = flags & AT_SYMLINK_NOFOLLOW == 0;
        let rel = self.string(path_addr)?;
        let tail = tail_of(&rel);
        let path = self.resolve_name(dirfd, &rel)?;
        self.follows(&path, follow)?;
        let mut s = ArmuHostStat::default();
        let r = self.stat_path(&path, if follow { 0 } else { ARMU_HOST_AT_SYMLINK_NOFOLLOW }, &mut s);
        if r < 0 {
            Err(r as i64)
        } else if tail != Tail::Name && s.mode & 0o170000 != 0o040000 && self.node_at(&path).is_some() {
            // A name that asks for a directory: the host says ENOTDIR for its own files, and has none of these.
            Err(err(ARMU_ERRNO_ENOTDIR))
        } else {
            // The file a bind made is a socket to the guest (calls/sockets_state.rs).
            if self.names_socket(&s) {
                s.mode = S_IFSOCK | (s.mode & 0o7777);
            }
            Ok(s)
        }
    }

    fn fd_stat(&mut self, fd: u64) -> Result<ArmuHostStat, i64> {
        let Some(f) = self.file(fd).cloned() else { return Err(err(ARMU_ERRNO_EBADF)) };
        self.file_stat(&f)
    }

    // What fstat says of an open file, of this process or of another of the run.
    pub(crate) fn file_stat(&self, f: &File) -> Result<ArmuHostStat, i64> {
        let mut s = ArmuHostStat::default();
        if let Some(special) = &f.special {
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
        if f.link {
            let r = self.h.stat(&f.path(), ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut s);
            return if r < 0 { Err(r as i64) } else { Ok(s) };
        }
        let hfd = f.handle();
        if hfd < 0 {
            return Err(hfd as i64);
        }
        let r = self.h.fstat(hfd, &mut s);
        if r < 0 {
            Err(r as i64)
        } else {
            Ok(s)
        }
    }

    fn newfstatat(&mut self, dirfd: i64, path_addr: u64, stat_addr: u64, flags: u64) -> i64 {
        if !self.takes("newfstatat", "flags", flags) {
            return 0;
        }
        match self.stat_at(dirfd, path_addr, flags) {
            Ok(s) => self.put_stat(stat_addr, &s),
            Err(e) => e,
        }
    }

    fn fstat(&mut self, fd: u64, stat_addr: u64) -> i64 {
        match self.fd_stat(fd) {
            Ok(s) => self.put_stat(stat_addr, &s),
            Err(e) => e,
        }
    }

    // Convert the host stat to the fixed statx layout.
    fn statx(&mut self, dirfd: i64, path_addr: u64, flags: u64, mask: u64, buf: u64) -> i64 {
        // What no kernel takes: a flag it does not know, both sync-type flags, the reserved mask bit.
        if flags & !(AT_SYMLINK_NOFOLLOW | AT_NO_AUTOMOUNT | AT_EMPTY_PATH | AT_STATX_SYNC_TYPE) != 0
            || flags & AT_STATX_SYNC_TYPE == AT_STATX_SYNC_TYPE
            || mask & 0x8000_0000 != 0
        {
            return err(ARMU_ERRNO_EINVAL);
        }
        if !self.takes("statx", "flags", flags) {
            return 0;
        }
        let s = match self.stat_at(dirfd, path_addr, flags) {
            Ok(s) => s,
            Err(e) => return e,
        };
        let mut k = [0u8; 256];
        put_u32(&mut k, 0, 0x7ff); // stx_mask: STATX_BASIC_STATS
        put_u32(&mut k, 4, 4096); // stx_blksize
        put_u32(&mut k, 16, s.nlink);
        put_u32(&mut k, 20, s.uid);
        put_u32(&mut k, 24, s.gid);
        k[28..30].copy_from_slice(&(s.mode as u16).to_le_bytes());
        put_u64(&mut k, 32, s.ino);
        put_u64(&mut k, 40, s.size);
        put_u64(&mut k, 48, s.size.div_ceil(512));
        for (at, ns) in [(64, s.atime_ns), (96, s.ctime_ns), (112, s.mtime_ns)] {
            put_u64(&mut k, at, ns.div_euclid(1_000_000_000) as u64);
            put_u32(&mut k, at + 8, ns.rem_euclid(1_000_000_000) as u32);
        }
        // stx_rdev_major and stx_rdev_minor: the number of struct stat taken apart (host.h)
        put_u32(&mut k, 128, ((s.rdev >> 8) & 0xfff) as u32);
        put_u32(&mut k, 132, ((s.rdev & 0xff) | ((s.rdev >> 12) & !0xff)) as u32);
        put_u32(&mut k, 140, 1); // stx_dev_minor, as the dev of struct stat
        if self.put(buf, &k).is_some() {
            0
        } else {
            err(ARMU_ERRNO_EFAULT)
        }
    }

    // Reject a buffer beyond the ABI address limit before moving any bytes.
    fn user_buffer(addr: u64, n: u64) -> bool {
        n == 0 || addr.checked_add(n).is_some_and(|end| end <= USER_END)
    }

    fn read(&mut self, fd: u64, addr: u64, n: u64) -> i64 {
        let Some(f) = self.data_file(fd) else { return err(ARMU_ERRNO_EBADF) };
        if f.pipe.is_some() && f.writes() {
            return err(ARMU_ERRNO_EBADF);
        }
        // A kernel checks the mode of the file and whether it can be read at all before the buffer.
        if f.pipe.is_none() && f.special.is_none() && f.status.get() & 3 == 1 {
            return err(ARMU_ERRNO_EBADF);
        }
        if matches!(f.special, Some(Special::Epoll(_))) {
            return err(ARMU_ERRNO_EINVAL);
        }
        if !crate::abi!(self, crate::a32::user_buffer(addr, n), Self::user_buffer(addr, n)) {
            return err(ARMU_ERRNO_EFAULT);
        }
        if f.dir {
            return err(ARMU_ERRNO_EISDIR);
        }
        // A descriptor of a group's kind takes the call as it is (calls/hooks.rs).
        if let Some(kind) = f.special.as_ref().and_then(|s| s.kind()) {
            return kind.read(self, &f, addr, n);
        }
        if n == 0 {
            return 0;
        }
        // A buffer that reaches past the end of guest memory still takes the bytes that fit, as in Linux.
        let asked = n;
        self.grow_down(addr);
        let n = self.mem.room(addr, n.min(IO_MAX));
        if n == 0 {
            // A buffer that takes no byte is no fault when there is none to give.
            if let Some(pipe) = &f.pipe {
                if pipe.buf.try_borrow().is_ok_and(|b| b.is_empty()) {
                    return self.pipe_read(pipe, f.status.get() as u64 & O_NONBLOCK != 0, addr, 0);
                }
            }
            return if f.special.is_none() && self.at_end(f.handle()) { 0 } else { err(ARMU_ERRNO_EFAULT) };
        }
        if let Some(pipe) = &f.pipe {
            return self.pipe_read(pipe, f.status.get() as u64 & O_NONBLOCK != 0, addr, n);
        }
        match &f.special {
            Some(Special::Event(e)) => return self.event_read(&f, e, addr, n),
            Some(Special::Epoll(_)) => return err(ARMU_ERRNO_EINVAL),
            _ => {}
        }
        let hfd = f.handle();
        if hfd < 0 {
            return hfd as i64;
        }
        let settled = self.file_settle(&f);
        if settled < 0 {
            return settled;
        }
        let h = self.h;
        // A short transfer ends the call, including when the next piece has no room.
        let want = self.mem.reach_to_write(addr, asked.min(IO_MAX));
        if want == 0 {
            return if self.at_end(hfd) { 0 } else { err(ARMU_ERRNO_EFAULT) };
        }
        let mut total = 0u64;
        while total < want {
            let at = addr + total;
            let piece = self.mem.room(at, want - total);
            if piece == 0 {
                break;
            }
            let Some(r) = self.mem.with_span_mut(at, piece, |span| {
                let r = h.read_span(hfd, &span);
                (r, u64::try_from(r).unwrap_or(0))
            }) else {
                return if total == 0 { err(ARMU_ERRNO_EFAULT) } else { total as i64 };
            };
            if r < 0 && total != 0 {
                break;
            }
            if total == 0 {
                if let Some(waits) = self.host_waits(&f, r) {
                    return waits;
                }
            }
            f.read_done(r);
            if r < 0 {
                return r as i64;
            }
            if r > 0 {
                // The bytes went in beside armu_mem_write, which would have dropped the decoded code.
                self.core.invalidate(at, r as u64);
            }
            total += r as u64;
            if (r as u64) < piece {
                break;
            }
        }
        total as i64
    }

    // Whether hfd is a regular file whose position is at its end or past it.
    fn at_end(&self, hfd: i32) -> bool {
        let mut s = ArmuHostStat::default();
        hfd >= 0 && self.h.fstat(hfd, &mut s) >= 0 && s.mode & 0o170000 == 0o100000 && {
            let at = self.h.seek(hfd, 0, ARMU_HOST_SEEK_CUR);
            u64::try_from(at).is_ok_and(|at| at >= s.size)
        }
    }

    // Takes up to n bytes out of the pipe. An empty pipe is the end of the data once no write end is open, and a wait until then.
    fn pipe_read(&mut self, pipe: &Pipe, nonblock: bool, addr: u64, n: u64) -> i64 {
        let Ok(mut buf) = pipe.buf.try_borrow_mut() else { return err(ARMU_ERRNO_EIO) };
        if buf.is_empty() {
            if pipe.writers.get() == 0 {
                return 0;
            }
            if nonblock {
                return err(ARMU_ERRNO_EAGAIN);
            }
            return self.wait_for(Wait::Retry, None);
        }
        let k = (buf.len() as u64).min(n);
        // The queue holds the bytes in at most two pieces.
        let copied = self.mem.with_span_mut(addr, k, |span| {
            let (head, tail) = buf.as_slices();
            let first = head.len().min(span.len());
            let put = head.get(..first).zip(tail.get(..span.len() - first));
            let copied = put.and_then(|(h, t)| span.copy_from(0, h).and_then(|()| span.copy_from(first, t)));
            (copied, if copied.is_some() { k } else { 0 })
        });
        if copied.flatten().is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        buf.drain(..k as usize);
        drop(buf);
        pipe.note();
        self.core.invalidate(addr, k);
        k as i64
    }

    // A write to a pipe with no read end: the writing thread gets SIGPIPE (not the process: another thread that does not block it is not interrupted), which
    // ends the process unless the action was changed, and the write fails with EPIPE whether the signal is blocked, ignored or handled.
    pub(crate) fn broken_pipe(&mut self) -> i64 {
        self.th.wrote = 0;
        let tid = self.th.tid;
        calls::sigevents_state::post(self, tid, SIGPIPE, calls::sigevents_state::Instance { info: [0, self.pid as u32, 0], tail: None });
        err(ARMU_ERRNO_EPIPE)
    }

    // Writes the guest ranges parts (address, length) to the pipe as one write. A write of at most PIPE_BUF bytes goes in whole. A longer one fills the
    // room there is and waits for more: self.th.wrote counts the bytes that went in, so the call continues after them when it runs again.
    fn pipe_write(&mut self, pipe: &Pipe, nonblock: bool, parts: &[(u64, u64)]) -> i64 {
        if pipe.readers.get() == 0 {
            // The bytes that already went in count: the write returns them, and SIGPIPE is posted all the same.
            let done = self.th.wrote;
            let e = self.broken_pipe();
            return if done != 0 { done as i64 } else { e };
        }
        let total = parts.iter().fold(0u64, |t, p| t.saturating_add(p.1)).min(IO_MAX);
        let Ok(mut buf) = pipe.buf.try_borrow_mut() else { return err(ARMU_ERRNO_EIO) };
        let mut done = self.th.wrote.min(total);
        let mut room = PIPE_CAP.saturating_sub(buf.len()) as u64;
        if total <= PIPE_BUF && room < total {
            room = 0;
        }
        let mut skip = done;
        for &(base, len) in parts {
            if skip >= len {
                skip -= len;
                continue;
            }
            let want = (len - skip).min(room).min(total - done);
            if want == 0 {
                break;
            }
            // A range that reaches past the end of guest memory gives the bytes that exist, and the write ends there.
            let from = base.checked_add(skip).unwrap_or(0);
            let k = self.mem.room(from, want);
            // The bytes come over in pieces of a stack buffer, through a span that is checked once for the whole range.
            let copied = self.mem.with_span(from, k, |span| {
                let mut piece = [0u8; 4096];
                let mut at = 0usize;
                while at < span.len() {
                    let part = piece.get_mut(..(span.len() - at).min(4096))?;
                    span.copy_to(at, part)?;
                    buf.extend(part.iter());
                    at += part.len();
                }
                Some(())
            });
            if k == 0 || copied.flatten().is_none() {
                self.th.wrote = 0;
                return if done != 0 { done as i64 } else { err(ARMU_ERRNO_EFAULT) };
            }
            done += k;
            room -= k;
            skip = 0;
            if k < want {
                self.th.wrote = 0;
                return done as i64;
            }
        }
        if done == total || nonblock {
            self.th.wrote = 0;
            return if done != 0 || total == 0 { done as i64 } else { err(ARMU_ERRNO_EAGAIN) };
        }
        self.th.wrote = done;
        self.wait_for(Wait::Retry, None)
    }

    pub(crate) fn host_write_error(&mut self, f: &File, r: i32, done: u64, nonblock: bool) -> i64 {
        if r == -ARMU_ERRNO_EPIPE {
            self.broken_pipe();
        } else if !nonblock {
            if let Some(wait) = self.host_waits(f, r) {
                self.th.wrote = done;
                return wait;
            }
        }
        if done == 0 {
            r as i64
        } else {
            done as i64
        }
    }

    // write to a file, then the pages of its shared mappings take the new bytes.
    fn write(&mut self, fd: u64, addr: u64, n: u64) -> i64 {
        let r = self.write_bytes(fd, addr, n);
        if let Some(f) = self.data_file(fd).filter(|_| r > 0) {
            self.file_written(&f, r);
        }
        r
    }

    fn write_bytes(&mut self, fd: u64, addr: u64, n: u64) -> i64 {
        let Some(f) = self.data_file(fd) else { return err(ARMU_ERRNO_EBADF) };
        if f.pipe.is_some() && !f.writes() {
            return err(ARMU_ERRNO_EBADF);
        }
        // A kernel checks the mode of the file and whether it can be written at all before the buffer.
        if f.pipe.is_none() && f.special.is_none() && f.status.get() & 3 == 0 {
            return err(ARMU_ERRNO_EBADF);
        }
        if matches!(f.special, Some(Special::Epoll(_))) {
            return err(ARMU_ERRNO_EINVAL);
        }
        if !crate::abi!(self, crate::a32::user_buffer(addr, n), Self::user_buffer(addr, n)) {
            return err(ARMU_ERRNO_EFAULT);
        }
        if n != 0 {
            self.grow_down(addr);
        }
        match &f.special {
            Some(Special::Event(e)) => return self.event_write(&f, e, addr, n),
            Some(Special::Epoll(_)) => return err(ARMU_ERRNO_EINVAL),
            Some(other) => {
                if let Some(kind) = other.kind() {
                    return kind.write(self, &f, addr, n);
                }
            }
            None => {}
        }
        if n == 0 {
            // A device gets even an empty write, as /dev/full fails it: the host answers.
            if f.chr {
                let hfd = f.handle();
                return if hfd < 0 { hfd as i64 } else { self.h.write(hfd, &[]) as i64 };
            }
            return 0;
        }
        if let Some(pipe) = f.out_pipe() {
            if self.mem.room(addr, 1) == 0 {
                return err(ARMU_ERRNO_EFAULT);
            }
            return self.pipe_write(pipe, f.status.get() as u64 & O_NONBLOCK != 0, &[(addr, n)]);
        }
        if self.mem.reach(addr, n.min(IO_MAX)) == 0 {
            return err(ARMU_ERRNO_EFAULT);
        }
        if self.write_stales("write", &f) {
            return 0;
        }
        let hfd = f.handle();
        if hfd < 0 {
            return hfd as i64;
        }
        let h = self.h;
        let want = self.mem.reach(addr, n.min(IO_MAX));
        let mut total = std::mem::take(&mut self.th.wrote).min(want);
        while total < want {
            let at = addr + total;
            let piece = self.mem.room(at, want - total);
            if piece == 0 {
                break;
            }
            let Some(r) = self.mem.with_span(at, piece, |span| h.write_span(hfd, &span)) else {
                return if total == 0 { err(ARMU_ERRNO_EFAULT) } else { total as i64 };
            };
            if r < 0 {
                return self.host_write_error(&f, r, total, false);
            }
            f.write_done(r);
            if r == 0 {
                break;
            }
            total += r as u64;
            if (r as u64) < piece {
                break;
            }
        }
        total as i64
    }

    pub(crate) fn release_open_locks(f: &File) {
        if f.ofd.get() == 0 {
            return;
        }
        let state = f.host.state();
        let Ok(mut locks) = state.locks.try_borrow_mut() else { return };
        let freed = locks.release_file(&lock_key(f), f.ofd.get());
        state.release(freed);
    }

    // preadv2 and pwritev2: the position -1 is the position of the file, as readv and writev use.
    fn vector_at(&mut self, is_write: bool, a: [u64; 6]) -> i64 {
        let name = if is_write { "pwritev2" } else { "preadv2" };
        let offset = sign(a[3]);
        if offset < -1 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let flags = u64::from(a[5] as u32);
        if flags & !0x3f != 0 {
            return err(if self.data_file(a[0]).is_some() { ARMU_ERRNO_EOPNOTSUPP } else { ARMU_ERRNO_EBADF });
        }
        if !self.takes(name, "flags", flags) {
            return 0;
        }
        // A write at an offset goes there even to a file opened to append, which the host would append to.
        if a[5] & 0x20 != 0 && self.data_file(a[0]).is_some_and(|f| f.status.get() as u64 & O_APPEND != 0) {
            return self.limit(name, "RWF_NOAPPEND on a file opened with O_APPEND", "");
        }
        if offset == -1 {
            return self.vector(is_write, a[0], a[1], a[2]);
        }
        if self.data_file(a[0]).is_some_and(|f| matches!(f.special, Some(Special::Mem(_)))) {
            return self.limit(name, "of a memfd", "");
        }
        self.at_offset(is_write, true, a[0], a[1], a[2], offset)
    }

    // pread64 and pwrite64. The host keeps one position per open file, so the call moves it to the offset and back; no other process runs in between.
    fn at_offset(&mut self, is_write: bool, vectored: bool, fd: u64, addr: u64, n: u64, offset: i64) -> i64 {
        if offset < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(f) = self.data_file(fd) else { return err(ARMU_ERRNO_EBADF) };
        if let Some(kind) = f.special.as_ref().and_then(|s| s.kind()).filter(|_| !vectored) {
            if !crate::abi!(self, crate::a32::user_buffer(addr, n), Self::user_buffer(addr, n)) {
                return err(ARMU_ERRNO_EFAULT);
            }
            return kind.at(self, &f, is_write, addr, n, offset);
        }
        // A memfd is a regular file to a kernel: a vectored call at an offset on it works there, and the layer has no such path for it: the call stops by name.
        if vectored && matches!(f.special, Some(Special::Mem(_))) {
            return self.limit(if is_write { "pwritev" } else { "preadv" }, "of a memfd", "");
        }
        if f.pipe.is_some() || f.special.is_some() {
            return err(ARMU_ERRNO_ESPIPE);
        }
        if !vectored && !crate::abi!(self, crate::a32::user_buffer(addr, n), Self::user_buffer(addr, n)) {
            return err(ARMU_ERRNO_EFAULT);
        }
        if f.dir {
            return err(if is_write { ARMU_ERRNO_EBADF } else { ARMU_ERRNO_EISDIR });
        }
        let hfd = f.handle();
        if hfd < 0 {
            return hfd as i64;
        }
        let was = self.h.seek(hfd, 0, ARMU_HOST_SEEK_CUR);
        if was < 0 {
            return was;
        }
        let resume = offset.saturating_add(self.th.wrote as i64);
        let at = self.h.seek(hfd, resume, ARMU_HOST_SEEK_SET);
        if at < 0 {
            return at;
        }
        let r = match (vectored, is_write) {
            (true, _) => self.vector(is_write, fd, addr, n),
            (false, true) => self.write(fd, addr, n),
            (false, false) => self.read(fd, addr, n),
        };
        self.fetch_at_position(hfd);
        if self.h.seek(hfd, was, ARMU_HOST_SEEK_SET) < 0 {
            return self.stop(ARMU_STOP_HOST, "pread64 or pwrite64: the host did not move the file back to its position");
        }
        f.seek_done(was); // the call moved the position and put it back
        r
    }

    // Positional I/O checks the offset before touching the buffer.
    pub(crate) fn fetch_at_position(&self, hfd: i32) {
        self.h.state().source.fetch.position(hfd, || self.h.seek(hfd, 0, ARMU_HOST_SEEK_CUR));
    }

    // Check every iovec before moving data. Cap the total at MAX_RW_COUNT.
    pub(crate) fn read_iovec(&self, iov: u64, cnt: u64) -> Result<Vec<(u64, u64)>, i64> {
        if cnt > 1024 {
            return Err(err(ARMU_ERRNO_EINVAL));
        }
        let mut parts: Vec<(u64, u64)> = Vec::new();
        let mut left = IO_MAX;
        for i in 0..cnt {
            let entry = crate::abi!(
                self,
                self.arm_iovec(iov, i)?,
                iov.checked_add(16 * i).and_then(|a| Some((self.mem.read_u64(a)?, self.mem.read_u64(a.checked_add(8)?)?)))
            );
            let Some((base, len)) = entry else { return Err(err(ARMU_ERRNO_EFAULT)) };
            if (len as i64) < 0 {
                return Err(err(ARMU_ERRNO_EINVAL));
            }
            if base.checked_add(len).is_none_or(|end| end > crate::abi!(self, 1 << 32, USER_END)) {
                return Err(err(ARMU_ERRNO_EFAULT));
            }
            let len = len.min(left);
            left -= len;
            parts.push((base, len));
        }
        Ok(parts)
    }

    // Validate the descriptor and full vector, then stop at the first short transfer.
    fn vector(&mut self, is_write: bool, fd: u64, iov: u64, cnt: u64) -> i64 {
        let Some(f) = self.data_file(fd) else { return err(ARMU_ERRNO_EBADF) };
        let parts = match self.read_iovec(iov, cnt) {
            Ok(p) => p,
            Err(e) => return e,
        };
        // A vector that holds no byte sends nothing to a socket, not even an empty message.
        if is_write && f.socket().is_some() && parts.iter().all(|p| p.1 == 0) {
            return 0;
        }
        // One message fills the whole vector: a receive for each range would take a message each.
        if !is_write {
            if let Some(socket) = f.socket().filter(|s| s.packets()) {
                let nonblock = f.status.get() as u64 & O_NONBLOCK != 0;
                return match parts.iter().all(|p| p.1 == 0) {
                    true => 0,
                    false => self.socket_receive(socket, &parts, nonblock, 0),
                };
            }
        }
        // A pipe and a socket take the whole vector as one write, so that a short vector goes in whole and a long one waits for room once.
        if is_write && (f.out_pipe().is_some() || f.socket().is_some()) {
            let nonblock = f.status.get() as u64 & O_NONBLOCK != 0;
            return match (f.socket(), f.out_pipe()) {
                (Some(socket), _) => self.socket_send(socket, &parts, nonblock, false),
                (None, Some(pipe)) => self.pipe_write(pipe, nonblock, &parts),
                (None, None) => err(ARMU_ERRNO_EBADF),
            };
        }
        let mut total = 0i64;
        for (base, len) in parts {
            if len == 0 {
                continue;
            }
            let r = if is_write { self.write(fd, base, len) } else { self.read(fd, base, len) };
            // An element that would wait or end the process does so only when nothing was moved before it: otherwise the call returns the count.
            if total != 0 && !matches!(self.after, After::Return) {
                // Undo the wait the element set up, with its deadline, or the thread would run on with a stale Retry.
                self.th.wait = Wait::None;
                self.th.deadline = None;
                self.after = After::Return;
                return total.saturating_add(std::mem::take(&mut self.th.wrote) as i64);
            }
            if r < 0 {
                return if total != 0 { total } else { r };
            }
            total = total.saturating_add(r);
            if (r as u64) < len {
                break;
            }
        }
        total
    }

    // sendfile with an offset copies from there, writes back where it ended and leaves the position of in_fd alone.
    fn sendfile(&mut self, out_fd: u64, in_fd: u64, offset_addr: u64, n: u64) -> i64 {
        if offset_addr == 0 {
            return self.copy_file(out_fd, in_fd, n);
        }
        let Some(from) = self.mem.read_u64(offset_addr) else { return err(ARMU_ERRNO_EFAULT) };
        if (from as i64) < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(input) = self.data_file(in_fd) else { return err(ARMU_ERRNO_EBADF) };
        if input.pipe.is_some() || input.special.is_some() || input.dir {
            return err(ARMU_ERRNO_EINVAL);
        }
        let hfd = input.handle();
        if hfd < 0 {
            return hfd as i64;
        }
        let was = self.h.seek(hfd, 0, ARMU_HOST_SEEK_CUR);
        if was < 0 {
            return was;
        }
        let at = self.h.seek(hfd, from as i64, ARMU_HOST_SEEK_SET);
        if at < 0 {
            return at;
        }
        input.seek_done(at);
        let r = self.copy_file(out_fd, in_fd, n);
        let end = input.pos.get();
        if self.h.seek(hfd, was, ARMU_HOST_SEEK_SET) < 0 {
            return self.stop(ARMU_STOP_HOST, "sendfile: the host did not move the file back to its position");
        }
        input.seek_done(was);
        if self.put(offset_addr, &end.to_le_bytes()).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        r
    }

    // sendfile from the position of in_fd: copy to out_fd, as a read and a write would.
    fn copy_file(&mut self, out_fd: u64, in_fd: u64, n: u64) -> i64 {
        let (Some(input), Some(output)) = (self.data_file(in_fd), self.data_file(out_fd)) else { return err(ARMU_ERRNO_EBADF) };
        if input.status.get() as u64 & O_ACCMODE == O_WRONLY || output.status.get() as u64 & O_ACCMODE == 0 {
            return err(ARMU_ERRNO_EBADF);
        }
        // The output of a kernel's direct copy is no file to append to, as splice has it.
        if output.status.get() as u64 & O_APPEND != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if matches!(input.special, Some(Special::Proc(_))) {
            return err(ARMU_ERRNO_EINVAL); // a file of the layer's own cannot be mapped
        }
        if matches!(input.special, Some(Special::Mem(_))) || matches!(output.special, Some(Special::Mem(_))) {
            return self.limit("sendfile", "of a memfd", ""); // a regular file to a kernel
        }
        if input.pipe.is_some() || input.special.is_some() || input.dir || (output.special.is_some() && output.socket().is_none()) {
            return err(ARMU_ERRNO_EINVAL); // Linux: the input must be a file that can be mapped
        }
        let inf = input.handle();
        if inf < 0 {
            return inf as i64;
        }
        if let Some(socket) = output.socket() {
            return self.socket_sendfile(&output, socket, &input, inf, n);
        }
        let outf = if output.pipe.is_some() { -1 } else { output.handle() };
        if outf < -1 {
            return outf as i64;
        }
        if outf >= 0 && self.write_stales("sendfile", &output) {
            return 0;
        }
        if output.pipe.is_some() {
            let mut buf = vec![0u8; 65536];
            // To a pipe: one read of what the pipe has room for. The caller sees a short count and calls again.
            let Some(pipe) = output.out_pipe() else { return err(ARMU_ERRNO_EBADF) };
            if pipe.readers.get() == 0 {
                return self.broken_pipe();
            }
            let Ok(mut queue) = pipe.buf.try_borrow_mut() else { return err(ARMU_ERRNO_EIO) };
            let room = PIPE_CAP.saturating_sub(queue.len()).min(buf.len()) as u64;
            if room == 0 && n != 0 {
                if output.status.get() as u64 & O_NONBLOCK != 0 {
                    return err(ARMU_ERRNO_EAGAIN);
                }
                return self.wait_for(Wait::Retry, None);
            }
            let Some(window) = buf.get_mut(..room.min(n) as usize) else { return 0 };
            let got = self.h.read(inf, window);
            input.read_done(got);
            if got > 0 {
                queue.extend(window.iter().take(got as usize));
            }
            return got as i64;
        }
        let r = self.file_settle(&input);
        if r < 0 {
            return r;
        }
        self.copy_files(&input, inf, &output, outf, n)
    }

    // Copies up to n bytes (at most COPY_MAX) from the host file inf to the host file outf, from where each one is, and returns the count. A failure after some bytes moved
    // returns the count.
    fn copy_files(&mut self, input: &File, inf: i32, output: &File, outf: i32, n: u64) -> i64 {
        let n = n.min(COPY_MAX);
        let mut buf = vec![0u8; 65536];
        let mut total = std::mem::take(&mut self.th.wrote).min(n) as i64;
        while (total as u64) < n {
            let want = (n - total as u64).min(buf.len() as u64) as usize;
            let Some(window) = buf.get_mut(..want) else { break };
            let got = self.h.read(inf, window);
            input.read_done(got);
            if got < 0 {
                return if total != 0 { total } else { got as i64 };
            }
            if got == 0 {
                break;
            }
            let mut done = 0usize;
            while done < got as usize {
                let Some(rest) = buf.get(done..got as usize) else { break };
                let w = self.h.write(outf, rest);
                output.write_done(w);
                if w <= 0 {
                    // What was read and not written is read again by the next call (and by the call made again after ARMU_HOST_FETCH_FIRST).
                    let unwritten = (got as usize).saturating_sub(done) as i64;
                    let at = self.h.seek(inf, -unwritten, ARMU_HOST_SEEK_CUR);
                    if at < 0 {
                        return self.stop(ARMU_STOP_HOST, "copy of a file: the host did not move the input back past what it could not write");
                    }
                    input.seek_done(at);
                    if w == 0 {
                        return self.stop(ARMU_STOP_HOST, "copy of a file: the host wrote 0 bytes");
                    }
                    return self.host_write_error(output, w, total as u64, false);
                }
                done += w as usize;
                total = total.saturating_add(w as i64);
            }
        }
        self.file_written(output, total);
        total
    }

    // copy_file_range between two host files. An offset pointer names where the copy reads or writes instead of the position of the file, which then stays,
    // and receives the offset after the copy. The host keeps one position per file, so the call moves it to the offset and back.
    fn copy_file_range(&mut self, in_fd: u64, off_in: u64, out_fd: u64, off_out: u64, n: u64, flags: u64) -> i64 {
        if flags != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let (Some(input), Some(output)) = (self.data_file(in_fd), self.data_file(out_fd)) else { return err(ARMU_ERRNO_EBADF) };
        if input.dir || output.dir {
            return err(ARMU_ERRNO_EISDIR);
        }
        let (in_mode, out_mode) = (input.status.get() as u64, output.status.get() as u64);
        if in_mode & O_ACCMODE == O_WRONLY || out_mode & O_ACCMODE == 0 || out_mode & O_APPEND != 0 {
            return err(ARMU_ERRNO_EBADF);
        }
        if matches!(input.special, Some(Special::Proc(_))) {
            return err(EXDEV); // a kernel's file of another filesystem
        }
        if matches!(input.special, Some(Special::Mem(_))) || matches!(output.special, Some(Special::Mem(_))) {
            return self.limit("copy_file_range", "of a memfd", ""); // a regular file to a kernel
        }
        if input.pipe.is_some() || output.pipe.is_some() || input.special.is_some() || output.special.is_some() {
            return err(ARMU_ERRNO_EINVAL);
        }
        let mut n = n.min(COPY_MAX);
        let mut offsets = [None, None];
        for (slot, at) in offsets.iter_mut().zip([off_in, off_out]) {
            if at != 0 {
                let Some(v) = self.mem.read_u64(at) else { return err(ARMU_ERRNO_EFAULT) };
                if (v as i64) < 0 {
                    return err(ARMU_ERRNO_EOVERFLOW);
                }
                *slot = Some(v as i64);
            }
        }
        // A range ends at the largest offset of a file at most, as a kernel clamps it: the sums below cannot overflow, and a write that starts at the
        // end of that range has no room at all.
        for (i, off) in offsets.iter().enumerate() {
            if let Some(off) = off {
                let room = (i64::MAX - off) as u64;
                if room == 0 && n != 0 && i == 1 {
                    return err(ARMU_ERRNO_EFBIG);
                }
                n = n.min(room);
            }
        }
        let (inf, outf) = (input.handle(), output.handle());
        if inf < 0 || outf < 0 {
            return if inf < 0 { inf } else { outf } as i64;
        }
        if self.write_stales("copy_file_range", &output) {
            return 0;
        }
        let r = self.file_settle(&input);
        if r < 0 {
            return r;
        }
        // The same file, and ranges that overlap: a kernel refuses to copy a file over itself.
        if same_file(&input, &output) {
            let (a, b) = (offsets[0].unwrap_or(input.pos.get()), offsets[1].unwrap_or(output.pos.get()));
            // The count ends where the file does, as a kernel clamps it before it looks for an overlap.
            let mut st = ArmuHostStat::default();
            let r = self.h.fstat(inf, &mut st);
            if r < 0 {
                return r as i64;
            }
            n = n.min(st.size.saturating_sub(a as u64));
            if (a as u64) < (b as u64).saturating_add(n) && (b as u64) < (a as u64).saturating_add(n) {
                return err(ARMU_ERRNO_EINVAL);
            }
        }
        // One descriptor for both ends has one position in the host, so each chunk moves it to where it reads and to where it writes.
        if inf == outf {
            let was = self.h.seek(inf, 0, ARMU_HOST_SEEK_CUR);
            if was < 0 {
                return was;
            }
            let mut total = std::mem::take(&mut self.th.wrote).min(n) as i64;
            let mut a = offsets[0].unwrap_or(was).saturating_add(total);
            let mut b = offsets[1].unwrap_or(was).saturating_add(total);
            let mut buf = vec![0u8; 65536];
            while (total as u64) < n {
                let want = (n - total as u64).min(buf.len() as u64) as usize;
                let Some(window) = buf.get_mut(..want) else { break };
                if self.h.seek(inf, a, ARMU_HOST_SEEK_SET) < 0 {
                    break;
                }
                let got = self.h.read(inf, window);
                if got <= 0 {
                    if total == 0 && got < 0 {
                        total = got as i64;
                    }
                    break;
                }
                let Some(chunk) = buf.get(..got as usize) else { break };
                if self.h.seek(inf, b, ARMU_HOST_SEEK_SET) < 0 {
                    break;
                }
                let w = self.h.write(inf, chunk);
                if w <= 0 {
                    if w < 0 {
                        total = self.host_write_error(&output, w, total as u64, false);
                    }
                    break;
                }
                (a, b, total) = (a + w as i64, b + w as i64, total + w as i64);
            }
            // The position of the file is where it was, except that a copy without an offset moves it past what it copied.
            let end = if offsets.contains(&None) && total > 0 { was.saturating_add(total) } else { was };
            self.fetch_at_position(inf);
            if self.h.seek(inf, end, ARMU_HOST_SEEK_SET) < 0 {
                return self.stop(ARMU_STOP_HOST, "copy_file_range: the host did not move the file back to its position");
            }
            input.seek_done(end);
            if total > 0 {
                self.file_changed(crate::shared_file::key(&output), b.saturating_sub(total) as u64, b as u64);
                for (at, off) in [(off_in, offsets[0]), (off_out, offsets[1])] {
                    if let (true, Some(off)) = (at != 0, off) {
                        if self.put(at, &((off + total) as u64).to_le_bytes()).is_none() {
                            return err(ARMU_ERRNO_EFAULT);
                        }
                    }
                }
            }
            return total;
        }
        // Where each host file stands now, and the offsets moved to.
        let mut was = [0i64; 2];
        for (i, (hfd, at)) in [(inf, offsets[0]), (outf, offsets[1])].into_iter().enumerate() {
            if let Some(at) = at {
                was[i] = self.h.seek(hfd, 0, ARMU_HOST_SEEK_CUR);
                let resume = at.saturating_add(self.th.wrote.min(n) as i64);
                if was[i] < 0 || self.h.seek(hfd, resume, ARMU_HOST_SEEK_SET) < 0 {
                    return if was[i] < 0 { was[i] } else { err(ARMU_ERRNO_EIO) };
                }
            }
        }
        let r = self.copy_files(&input, inf, &output, outf, n);
        for (i, (f, hfd, at)) in [(&input, inf, offsets[0]), (&output, outf, offsets[1])].into_iter().enumerate() {
            if at.is_some() {
                self.fetch_at_position(hfd);
                if self.h.seek(hfd, was[i], ARMU_HOST_SEEK_SET) < 0 {
                    return self.stop(ARMU_STOP_HOST, "copy_file_range: the host did not move the file back to its position");
                }
                f.seek_done(was[i]);
            }
        }
        if r > 0 {
            for (at, off) in [(off_in, offsets[0]), (off_out, offsets[1])] {
                if let (true, Some(off)) = (at != 0, off) {
                    if self.put(at, &((off + r) as u64).to_le_bytes()).is_none() {
                        return err(ARMU_ERRNO_EFAULT);
                    }
                }
            }
        }
        r
    }

    fn getdents64(&mut self, fd: u64, addr: u64, n: u64) -> i64 {
        let Some(f) = self.data_file(fd) else { return err(ARMU_ERRNO_EBADF) };
        if !f.dir {
            return err(ARMU_ERRNO_ENOTDIR);
        }
        let n = n.min(65536);
        // A kernel checks only that the buffer is user addresses, and writes records until one faults: the records that lie in guest memory are
        // the answer, and a first record that does not is EFAULT. The records past the memory stay for the next call, as for a shorter buffer.
        let room = self.mem.reach_to_write(addr, n.max(1));
        // The call of the ARM EABI that predates linux_dirent64 (getdents) has the records of 32-bit words, with the type in their last byte.
        let old = crate::arm_only!(self.arm_number() == Some(141), false);
        // A kernel finds a record that does not fit the count before it writes: below the smallest record the answer is not EFAULT.
        let faults = n >= if old { 16 } else { 24 };
        // With no room, the records are made all the same: a directory at its end is no fault.
        if !crate::abi!(self, crate::a32::user_buffer(addr, n), Self::user_buffer(addr, n)) {
            return err(ARMU_ERRNO_EFAULT);
        }
        let proc_dir = matches!(f.special, Some(Special::Proc(_)));
        // A directory whose name is gone lists nothing. The links of its path are taken out first, for the parent that ".." names.
        if let Some(place) = f.name.as_ref().filter(|_| !proc_dir) {
            if place.state() != State::Named {
                return err(ARMU_ERRNO_ENOENT);
            }
            if let Err(e) = self.settle_name(place) {
                return e;
            }
        }
        // The records are built in host memory and go over in one copy.
        let mut out = vec![0u8; room.min(n) as usize];
        let mut pos = 0usize;
        let len = room.min(n) as usize;
        let r = match &f.special {
            Some(Special::Proc(dir)) => Ok(dir.dirents(self, &f, &mut out[..len], &mut pos, old)),
            _ => {
                let extras = self.added_entries(&f.path());
                Self::dirents(&f, self.h, &mut out[..len], &mut pos, old, &extras)
            }
        };
        if pos == 0 && room < n && faults && r == Ok(err(ARMU_ERRNO_EINVAL)) {
            return err(ARMU_ERRNO_EFAULT);
        }
        if pos > 0 && out.get(..pos).and_then(|made| self.put(addr, made)).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        match r {
            Err(stop) => {
                self.stop(ARMU_STOP_HOST, stop);
                0
            }
            Ok(v) => v,
        }
    }

    // The files of the layer's that a directory of the host lists after its own: those of the tree that the host has nothing of the name of.
    fn added_entries(&self, dir: &[u8]) -> Vec<(Vec<u8>, u64, u8)> {
        if dir != b"/dev" {
            return Vec::new();
        }
        [&b"fd"[..], b"shm", b"stderr", b"stdin", b"stdout"]
            .iter()
            .filter_map(|name| {
                let node = self.node_at(&[b"/dev/", *name].concat())?;
                Some((name.to_vec(), self.ino_of(node), (node.kind() >> 12) as u8))
            })
            .collect()
    }

    // Fills out with the records of a directory of the host, then those of added. Err is the reason of a stop.
    fn dirents(f: &File, h: Host, out: &mut [u8], pos: &mut usize, old: bool, added: &[(Vec<u8>, u64, u8)]) -> Result<i64, &'static str> {
        let mut emit = |pos: &mut usize, ino: u64, kind: u8, name: &[u8]| record(f, out, pos, old, ino, kind, name);
        let ret = |pos: usize, e: i64| Ok(if pos > 0 { pos as i64 } else { e });
        let hfd = f.named_handle();
        if hfd < 0 {
            return ret(*pos, i64::from(hfd));
        }
        // The host does not list "." and "..": the layer adds them, with the inode number of the directory and the one the host reports for its
        // parent.
        while f.dots.get() < 2 {
            let mut s = ArmuHostStat { ino: f.ino, ..ArmuHostStat::default() };
            if f.dots.get() == 1 {
                let mut dir = f.path();
                let cut = dir.iter().rposition(|&c| c == b'/').filter(|&i| i != 0).unwrap_or(1);
                dir.truncate(cut);
                let r = h.stat(&dir, 0, &mut s);
                if r < 0 {
                    return ret(*pos, r as i64);
                }
            }
            // Type 4 is a directory. The name is "." or "..".
            let name: &[u8] = if f.dots.get() == 0 { b"." } else { b".." };
            if !emit(pos, s.ino, 4, name) {
                return ret(*pos, err(ARMU_ERRNO_EINVAL));
            }
            f.dots.set(f.dots.get() + 1);
        }
        // The host's records come in a buffer of their own, and the ones that do not fit what the guest gave stay in `held` for the next call, so that a buffer of
        // one record is enough, as for a kernel. A directory opened again passes over the records it had returned: a chunk may hold nothing else, so it reads on.
        let mut ended = false;
        loop {
            if f.held.borrow().is_empty() {
                let mut rec = vec![0u8; 4096];
                let got = h.readdir(hfd, &mut rec);
                if got < 0 {
                    return ret(*pos, got as i64);
                }
                if got == 0 {
                    ended = true;
                    break;
                }
                rec.truncate(got as usize);
                *f.held.borrow_mut() = rec;
            }
            let mut held = f.held.borrow_mut();
            let mut i = 0usize;
            let mut full = false;
            while i + 11 <= held.len() {
                let (Some(ino), Some(len)) = (held.get(i..i + 8), held.get(i + 8..i + 10)) else { break };
                let ino = u64::from_le_bytes(ino.try_into().unwrap_or([0; 8]));
                let len = u16::from_le_bytes(len.try_into().unwrap_or([0; 2])) as usize;
                if len > 255 || i + 11 + len > held.len() {
                    return Err("getdents64: the host returned a bad directory record");
                }
                if f.skip.get() > 0 {
                    f.skip.set(f.skip.get() - 1);
                    i += 11 + len;
                    continue;
                }
                let kind = held.get(i + 10).copied().unwrap_or(0);
                let name = held.get(i + 11..i + 11 + len).unwrap_or(&[]).to_vec();
                if !emit(pos, ino, kind, &name) {
                    full = true;
                    break;
                }
                f.entries.set(f.entries.get().saturating_add(1));
                i += 11 + len;
            }
            held.drain(..i);
            if full {
                // Not even one record fits: the buffer is too small, as a kernel says.
                return ret(*pos, err(ARMU_ERRNO_EINVAL));
            }
            if *pos > 0 {
                break;
            }
        }
        for (name, ino, kind) in added.iter().skip(f.extra.get() as usize).take_while(|_| ended) {
            if f.skip.get() > 0 {
                f.skip.set(f.skip.get() - 1);
            } else if emit(pos, *ino, *kind, name) {
                f.entries.set(f.entries.get().saturating_add(1));
            } else {
                return ret(*pos, err(ARMU_ERRNO_EINVAL));
            }
            f.extra.set(f.extra.get() + 1);
        }
        Ok(*pos as i64)
    }

    fn lseek(&mut self, fd: u64, offset: i64, whence: u64) -> i64 {
        let Some(f) = self.data_file(fd) else { return err(ARMU_ERRNO_EBADF) };
        if whence > 4 {
            return err(ARMU_ERRNO_EINVAL); // beyond SEEK_MAX of the kernel
        }
        if !self.takes("lseek", "whence", whence) {
            return 0;
        }
        // An eventfd has no position and says 0, as a file that cannot seek does when it is not a stream; an epoll descriptor refuses.
        match &f.special {
            Some(Special::Event(_)) => return 0,
            Some(Special::Epoll(_)) => return err(ARMU_ERRNO_ESPIPE),
            Some(other) => {
                if let Some(kind) = other.kind() {
                    return kind.seek(self, &f, offset, whence);
                }
            }
            None => {}
        }
        if f.pipe.is_some() {
            return err(ARMU_ERRNO_ESPIPE);
        }
        let hfd = f.handle();
        if hfd < 0 {
            return hfd as i64;
        }
        if whence > 2 {
            return self.seek_hole_data(&f, hfd, offset, whence);
        }
        if f.dir {
            return self.seek_dir(&f, hfd, offset, whence);
        }
        let r = self.h.seek(hfd, offset, whence as i32);
        f.seek_done(r);
        r
    }

    // Directory positions track the next entry, including after a rewind.
    fn seek_dir(&mut self, f: &File, hfd: i32, offset: i64, whence: u64) -> i64 {
        let target = match whence {
            0 => Some(offset),
            1 => i64::try_from(f.cookie.get()).ok().and_then(|at| at.checked_add(offset)),
            _ => None,
        };
        let Some(k) = target.filter(|&k| k >= 0) else { return err(ARMU_ERRNO_EINVAL) };
        let r = self.h.seek(hfd, 0, ARMU_HOST_SEEK_SET);
        if r < 0 {
            return r;
        }
        f.seek_done(0);
        let past = (k as u64).saturating_sub(2);
        f.dots.set(k.min(2) as u32);
        f.cookie.set(k as u64);
        f.entries.set(past);
        f.skip.set(past);
        f.extra.set(0);
        k
    }

    // Treat the whole file as data followed by a hole at EOF.
    fn seek_hole_data(&mut self, f: &File, hfd: i32, offset: i64, whence: u64) -> i64 {
        if f.dir {
            return err(ARMU_ERRNO_EINVAL);
        }
        let mut s = ArmuHostStat::default();
        let r = self.h.fstat(hfd, &mut s);
        if r < 0 {
            return r as i64;
        }
        if s.mode & 0o170000 != 0o100000 {
            return self.limit("lseek", "SEEK_DATA or SEEK_HOLE of a file that is not a regular file", "");
        }
        let size = i64::try_from(s.size).unwrap_or(i64::MAX);
        if offset < 0 || offset >= size {
            return err(ARMU_ERRNO_ENXIO);
        }
        let r = self.h.seek(hfd, if whence == 3 { offset } else { size }, ARMU_HOST_SEEK_SET);
        f.seek_done(r);
        r
    }

    fn fcntl(&mut self, fd: u64, cmd: u64, arg: u64) -> i64 {
        let Some(f) = self.file(fd).cloned() else { return err(ARMU_ERRNO_EBADF) };
        let slot = usize::try_from(fd).unwrap_or(usize::MAX);
        match cmd {
            F_DUPFD | F_DUPFD_CLOEXEC => {
                if arg >= self.max_fds() as u64 {
                    err(ARMU_ERRNO_EINVAL)
                } else {
                    self.install(f, cmd == F_DUPFD_CLOEXEC, arg as usize)
                }
            }
            F_GETFD => self.fds.get(slot).map_or(0, |e| e.cloexec as i64),
            F_SETFD => {
                if let Some(e) = self.fds.get_mut(slot) {
                    e.cloexec = arg & 1 != 0;
                }
                0
            }
            F_GETFL => f.status.get() as i64,
            F_SETFL if f.status.get() as u64 & O_PATH != 0 => err(ARMU_ERRNO_EBADF),
            F_SETFL => {
                // The flags a file can change here: O_NONBLOCK, which only a pipe acts on, and O_APPEND, which a pipe and a standard stream (no position,
                // no end to go to) record and do nothing with.
                // O_LARGEFILE is always set on a 64-bit kernel.
                let now = f.status.get() as u64;
                if arg & O_DIRECT != 0 {
                    return err(ARMU_ERRNO_EINVAL);
                }
                let append = (arg ^ now) & O_APPEND != 0 && f.reopen;
                if append && (f.dir || f.chr) {
                    return self.limit("fcntl", APPEND_KIND, "");
                }
                if append && mapped_through(self.h, &f) {
                    return self.limit("fcntl", APPEND_MAPPED, "");
                }
                // A file has nothing to signal: its O_ASYNC stays as the open left it.
                if arg & !now & O_ASYNC != 0 && signals(&f) {
                    return self.limit("fcntl", ASYNC_SET, "");
                }
                if append && !f.reopen_append(arg & O_APPEND != 0) {
                    return self.limit("fcntl", APPEND_NAMELESS, "");
                }
                let changes = O_NONBLOCK | O_APPEND;
                f.status.set(((now & !changes) | (arg & changes)) as u32);
                0
            }
            F_GETLK | F_SETLK | F_SETLKW => self.record_lock(&f, cmd, arg, false),
            F_OFD_GETLK | F_OFD_SETLK | F_OFD_SETLKW => self.record_lock(&f, cmd - F_OFD_GETLK + F_GETLK, arg, true),
            _ if f.status.get() as u64 & O_PATH != 0 => err(ARMU_ERRNO_EBADF),
            // No lease is granted, as where fs.leases-enable is 0.
            F_GETLEASE => i64::from(F_UNLCK),
            F_SETLEASE if arg as u32 == F_UNLCK as u32 && f.reopen => err(ARMU_ERRNO_EAGAIN),
            F_SETOWN => {
                let who = arg as i32;
                f.owner.set((if who < 0 { F_OWNER_PGRP } else { F_OWNER_PID }, who.wrapping_abs()));
                0
            }
            F_GETOWN => {
                let (kind, id) = f.owner.get();
                i64::from(if kind == F_OWNER_PGRP { -id } else { id })
            }
            F_SETOWN_EX => {
                let Some(raw) = self.mem.read_array::<8>(arg) else { return err(ARMU_ERRNO_EFAULT) };
                let [a, b, c, d, e, g, h, i] = raw;
                let kind = u32::from_le_bytes([a, b, c, d]);
                if kind > F_OWNER_PGRP {
                    return err(ARMU_ERRNO_EINVAL);
                }
                f.owner.set((kind, i32::from_le_bytes([e, g, h, i])));
                0
            }
            F_GETOWN_EX => {
                let (kind, id) = f.owner.get();
                let mut raw = [0u8; 8];
                raw[..4].copy_from_slice(&kind.to_le_bytes());
                raw[4..].copy_from_slice(&id.to_le_bytes());
                if self.put(arg, &raw).is_some() {
                    0
                } else {
                    err(ARMU_ERRNO_EFAULT)
                }
            }
            F_SETSIG if arg as u32 <= 64 => {
                f.signum.set(arg as i32);
                0
            }
            F_GETSIG => f.signum.get() as i64,
            F_ADD_SEALS | F_GET_SEALS => calls::handles_state::seals(self, &f, cmd, arg),
            F_GETPIPE_SZ | F_SETPIPE_SZ if f.pipe.is_none() => err(ARMU_ERRNO_EBADF),
            F_GETPIPE_SZ => PIPE_CAP as i64,
            F_SETPIPE_SZ if arg as u32 as usize <= PIPE_CAP => PIPE_CAP as i64,
            F_SETPIPE_SZ => err(ARMU_ERRNO_EPERM),
            _ => err(ARMU_ERRNO_EINVAL),
        }
    }

    // The locks of a file go when the process closes any descriptor of it (see lock.rs).
    pub(crate) fn release_locks(&self, f: &File) {
        if f.reopen && !f.path().is_empty() {
            let freed = self.h.state().locks.borrow_mut().release_file(&lock_key(f), self.pid);
            self.h.state().release(freed);
        }
    }

    // F_GETLK, F_SETLK and F_SETLKW on the struct flock at addr: type, whence, start and length, which name the bytes (a length of 0 runs to the end of
    // the file, a negative one counts back from the start). F_SETLKW waits for a lock another process holds.
    fn record_lock(&mut self, f: &Rc<File>, cmd: u64, addr: u64, ofd: bool) -> i64 {
        const F_RDLCK: i16 = 0;
        const F_WRLCK: i16 = 1;
        // A descriptor that only names a file (O_PATH) takes no lock and tells of none.
        if f.status.get() as u64 & O_PATH != 0 {
            return err(ARMU_ERRNO_EBADF);
        }
        let Some(raw) = crate::abi!(self, self.read_flock(addr), self.mem.read_array::<32>(addr)) else { return err(ARMU_ERRNO_EFAULT) };
        let word = |at: usize| i64::from_le_bytes(raw.get(at..at + 8).and_then(|b| b.try_into().ok()).unwrap_or([0; 8]));
        let half = |at: usize| i16::from_le_bytes(raw.get(at..at + 2).and_then(|b| b.try_into().ok()).unwrap_or([0; 2]));
        let (kind, whence, start, len) = (half(0), half(2), word(8), word(16));
        let pid_field = raw.get(24..28).is_some_and(|b| b != [0; 4]);
        if !matches!(kind, F_RDLCK | F_WRLCK | F_UNLCK) || (cmd == F_GETLK && kind == F_UNLCK && !ofd) || (ofd && pid_field) {
            return err(ARMU_ERRNO_EINVAL);
        }
        let base = match whence {
            0 => 0,
            1 => f.pos.get(),
            2 if f.reopen && !f.dir => {
                let hfd = f.handle();
                let mut st = ArmuHostStat::default();
                if hfd < 0 || self.h.fstat(hfd, &mut st) < 0 {
                    return err(ARMU_ERRNO_EIO);
                }
                i64::try_from(st.size).unwrap_or(i64::MAX)
            }
            2 => 0,
            _ => return err(ARMU_ERRNO_EINVAL),
        };
        let Some(first) = base.checked_add(start) else { return err(ARMU_ERRNO_EINVAL) };
        let (first, last) = match len {
            0 => (first, u64::MAX),
            1.. => match first.checked_add(len - 1) {
                Some(last) if first >= 0 => (first, last as u64),
                _ if first < 0 => return err(ARMU_ERRNO_EINVAL),
                _ => return err(ARMU_ERRNO_EOVERFLOW),
            },
            _ => match first.checked_add(len) {
                Some(from) if from >= 0 => (from, (first - 1) as u64),
                _ => return err(ARMU_ERRNO_EINVAL),
            },
        };
        if first < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let first = first as u64;
        let acc = f.status.get() as u64 & O_ACCMODE;
        if cmd != F_GETLK && ((kind == F_RDLCK && acc == O_WRONLY) || (kind == F_WRLCK && acc == 0)) {
            return err(ARMU_ERRNO_EBADF);
        }
        // A file that is not a host file has no name to lock: every lock on it is the holder's alone.
        let named = f.reopen && !f.path().is_empty();
        let key = lock_key(f);
        let state = self.h.state();
        let write = kind == F_WRLCK;
        // Below 0, where no process id is.
        if ofd && cmd != F_GETLK && f.ofd.get() == 0 {
            let next = state.ofd_holders.get() - 1;
            state.ofd_holders.set(next);
            f.ofd.set(next);
        }
        let pid = if ofd { f.ofd.get() } else { self.pid };
        if cmd == F_GETLK {
            // F_OFD_GETLK with F_UNLCK asks for the open file's own locks.
            let locks = state.locks.borrow();
            let found = match kind {
                _ if !named => None,
                F_UNLCK => locks.own(&key, pid, first, last),
                _ => locks.conflict(&key, pid, write, first, last),
            };
            drop(locks);
            let mut out = raw;
            match found {
                None => out[0..2].copy_from_slice(&F_UNLCK.to_le_bytes()),
                Some(r) => {
                    out[0..2].copy_from_slice(&(if r.write { F_WRLCK } else { F_RDLCK }).to_le_bytes());
                    out[2..4].copy_from_slice(&0i16.to_le_bytes());
                    out[8..16].copy_from_slice(&(r.start as i64).to_le_bytes());
                    out[16..24].copy_from_slice(&(if r.end == u64::MAX { 0 } else { (r.end - r.start + 1) as i64 }).to_le_bytes());
                    out[24..28].copy_from_slice(&(if r.pid < 0 { -1 } else { r.pid as i32 }).to_le_bytes());
                }
            }
            return if crate::abi!(self, return self.put_flock(addr, &out), self.put(addr, &out)).is_some() { 0 } else { err(ARMU_ERRNO_EFAULT) };
        }
        if !named {
            return 0;
        }
        // A call that waited and runs again, or a new one of the thread, starts as a thread that does not wait.
        let tid = self.th.tid;
        state.locks.borrow_mut().wait_ends(tid);
        let holder = if kind == F_UNLCK { None } else { state.locks.borrow().conflict(&key, pid, write, first, last).map(|r| r.pid) };
        if let Some(holder) = holder {
            if cmd == F_SETLK {
                return err(ARMU_ERRNO_EAGAIN);
            }
            // A wait that would close a circle of processes waiting for each other's locks fails instead (lock.rs).
            // A kernel looks for a circle among processes alone: the wait of an open file is not in the table.
            if pid > 0 {
                if state.locks.borrow().deadlock(pid, holder) {
                    return err(EDEADLK);
                }
                state.locks.borrow_mut().wait_begins(tid, crate::lock::Record { key, pid, write, start: first, end: last });
            }
            return self.wait_for(Wait::Retry, None);
        }
        // The records are charged to the budget of host memory: the most this set can add first, and what it did not use goes back.
        let worst = lock::worst_growth(&key, kind == F_UNLCK);
        if !self.charge(worst) {
            return err(ENOLCK);
        }
        let grown = state.locks.borrow_mut().set(&key, pid, if kind == F_UNLCK { None } else { Some(write) }, first, last);
        state.release((worst as i64 - grown).max(0) as u64);
        0
    }

    // The requests of ioctl that carry an int by address. FIONBIO sets or clears O_NONBLOCK, which a pipe acts on and a file only records. FIONREAD
    // gives the bytes a read would find: those in a pipe, or the size of a file less its position (as an int, so that a position past the end gives a
    // negative count, as it does on Linux). A directory has no such request.
    fn ioctl_int(&mut self, fd: u64, request: u64, addr: u64) -> i64 {
        let Some(f) = self.data_file(fd) else { return err(ARMU_ERRNO_EBADF) };
        if request == FIONBIO {
            let Some(on) = self.mem.read_u32(addr) else { return err(ARMU_ERRNO_EFAULT) };
            let now = f.status.get() as u64;
            f.status.set(((now & !O_NONBLOCK) | if on != 0 { O_NONBLOCK } else { 0 }) as u32);
            return 0;
        }
        let count = if request == TIOCOUTQ {
            let Some(socket) = f.socket() else { return err(ARMU_ERRNO_ENOTTY) };
            if socket.listening() && !socket.local() {
                return err(ARMU_ERRNO_EINVAL);
            }
            if socket.leaves_the_run(self.h.state()) {
                return err(ARMU_ERRNO_ENOTTY);
            }
            socket.unsent() as i64
        } else if let Some(pipe) = &f.pipe {
            pipe.buf.borrow().len() as i64
        } else if let Some(socket) = f.socket().filter(|s| s.datagram.is_some()).cloned() {
            match self.datagram_pending(&socket) {
                Ok(length) => length,
                Err(answer) => return answer,
            }
        } else if let Some(socket) = f.socket() {
            // A listener has no bytes to count, and those of a connection outside the run wait in the host, which the table does not ask for their count.
            if socket.listening() {
                return err(ARMU_ERRNO_EINVAL);
            }
            if socket.carried(self.h.state()) {
                return err(ARMU_ERRNO_ENOTTY);
            }
            socket.held() as i64
        } else if matches!(f.special, Some(Special::Epoll(_))) {
            return err(ARMU_ERRNO_EINVAL);
        } else if f.dir {
            return err(ARMU_ERRNO_ENOTTY);
        } else if let Some(memfd) = f.memfd() {
            (memfd.size() as i64).saturating_sub(f.pos.get())
        } else if f.reopen {
            let hfd = f.handle();
            if hfd < 0 {
                return hfd as i64;
            }
            let mut st = ArmuHostStat::default();
            let r = self.h.fstat(hfd, &mut st);
            if r < 0 {
                return r as i64;
            }
            // A size the host reports beyond the largest file (2^63 or more) counts as the largest.
            i64::try_from(st.size).unwrap_or(i64::MAX).saturating_sub(f.pos.get())
        } else {
            // A standard stream or a file of the layer's own: the layer does not know how many bytes it has.
            return err(ARMU_ERRNO_ENOTTY);
        };
        if self.put(addr, &(count as i32).to_le_bytes()).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        0
    }

    // FIOASYNC: a file has no way to signal, so only the state it is in succeeds, and what a kernel would signal for stops the run.
    fn ioctl_async(&mut self, f: &File, addr: u64) -> i64 {
        let Some(on) = self.mem.read_u32(addr) else { return err(ARMU_ERRNO_EFAULT) };
        let now = f.status.get() as u64;
        let want = if on != 0 { O_ASYNC } else { 0 };
        if want & !now != 0 && signals(f) {
            return self.limit("ioctl", ASYNC_REQUEST, "");
        }
        if now & O_ASYNC != want && !signals(f) {
            return err(ARMU_ERRNO_ENOTTY);
        }
        f.status.set(((now & !O_ASYNC) | want) as u32);
        0
    }

    // ITIMER_REAL uses the host clock. ITIMER_VIRTUAL and ITIMER_PROF both count cpu_ns because
    // the emulator cannot separate user and kernel time. A pending expiration reads as one
    // microsecond. Passing a null new value clears the timer.
    fn timer_value(&self, which: u64) -> [u8; 32] {
        let left = match which {
            0 => self.itimer.map(|(at, interval)| (at.saturating_sub(self.h.clock(ARMU_HOST_CLOCK_MONOTONIC)).max(1000), interval)),
            _ => self
                .cpu_itimer
                .get(which as usize - 1)
                .copied()
                .flatten()
                .map(|(at, interval)| (at.saturating_sub(self.cpu_ns).max(1000) as i64, interval as i64)),
        };
        let mut out = [0u8; 32];
        if let Some((left, interval)) = left {
            for (i, ns) in [interval, left].into_iter().enumerate() {
                put_u64(&mut out, 16 * i, (ns / 1_000_000_000) as u64);
                put_u64(&mut out, 16 * i + 8, (ns % 1_000_000_000 / 1000) as u64);
            }
        }
        out
    }
    fn getitimer(&mut self, which: u64, addr: u64) -> i64 {
        if which > 2 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if !self.takes("getitimer", "which", which) {
            return 0;
        }
        let value = self.timer_value(which);
        if crate::abi!(self, self.put_arm_timer_pair(addr, &value), self.put(addr, &value)).is_some() {
            0
        } else {
            err(ARMU_ERRNO_EFAULT)
        }
    }
    fn setitimer(&mut self, which: u64, new: u64, old: u64) -> i64 {
        if which > 2 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if !self.takes("setitimer", "which", which) {
            return 0;
        }
        let mut fresh = [0u8; 32];
        if new != 0 {
            let Some(raw) = crate::abi!(self, self.arm_itimer(new), self.mem.read_array::<32>(new)) else {
                return err(ARMU_ERRNO_EFAULT);
            };
            fresh = raw;
        }
        let word = |at: usize| i64::from_le_bytes(fresh.get(at..at + 8).and_then(|b| b.try_into().ok()).unwrap_or([0; 8]));
        let [interval_s, interval_us, value_s, value_us] = [word(0), word(8), word(16), word(24)];
        if [interval_s, value_s].iter().any(|&s| s < 0) || [interval_us, value_us].iter().any(|u| !(0..1_000_000).contains(u)) {
            return err(ARMU_ERRNO_EINVAL);
        }
        let ns = |s: i64, us: i64| s.saturating_mul(1_000_000_000).saturating_add(us * 1000);
        let (interval, value) = (ns(interval_s, interval_us), ns(value_s, value_us));
        let before = self.timer_value(which);
        if which == 0 {
            let now = self.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
            self.itimer = if value == 0 { None } else { Some((now.saturating_add(value), interval)) };
        } else if let Some(slot) = self.cpu_itimer.get_mut(which as usize - 1) {
            *slot = if value == 0 { None } else { Some((self.cpu_ns.saturating_add(value as u64), interval as u64)) };
        }
        if old != 0 && crate::abi!(self, self.put_arm_timer_pair(old, &before), self.put(old, &before)).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        0
    }

    // The timers of ITIMER_VIRTUAL and ITIMER_PROF whose time has come send SIGVTALRM and SIGPROF, as the kernel's SI_KERNEL signals; the scheduler calls
    // this after each stretch the process ran. A timer with an interval is due again at the next multiple of it after now: the periods a long stretch
    // swallowed are one signal, as the signals of a kernel that is busy are.
    pub(crate) fn fire_cpu_timers(&mut self) {
        for (i, sig) in [(0usize, 26u64), (1, 27)] {
            let Some((at, interval)) = self.cpu_itimer.get(i).copied().flatten() else { continue };
            if self.cpu_ns < at {
                continue;
            }
            self.post_user(sig, 0x80, 0, 0); // SI_KERNEL: no sender, so no pid and no user
            let next = (self.cpu_ns - at).checked_div(interval).map(|n| (at.saturating_add(n * interval).saturating_add(interval), interval));
            if let Some(slot) = self.cpu_itimer.get_mut(i) {
                *slot = next;
            }
        }
    }

    fn dup3(&mut self, from: u64, to: u64, flags: u64) -> i64 {
        if flags & !O_CLOEXEC != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        // The kernel's order: the same descriptor twice (EINVAL), the limit of the table, then the open file.
        if from == to {
            return err(ARMU_ERRNO_EINVAL);
        }
        if to >= self.max_fds() as u64 {
            return err(ARMU_ERRNO_EBADF);
        }
        let Some(f) = self.file(from).cloned() else { return err(ARMU_ERRNO_EBADF) };
        let to = to as usize;
        if to >= self.fds.len() {
            self.fds.resize(to + 1, Fd::default());
        }
        if let Some(old) = self.fds.get(to).and_then(|e| e.file.clone()) {
            self.release_locks(&old);
        }
        if let Some(slot) = self.fds.get_mut(to) {
            *slot = Fd { file: Some(f), cloexec: flags & O_CLOEXEC != 0 };
        }
        self.h.state().flight.loosen();
        to as i64
    }

    // pipe2: the read end and the write end as two new fds, written to the int[2] at addr.
    fn pipe2(&mut self, addr: u64, flags: u64) -> i64 {
        if !self.takes("pipe2", "flags", flags) {
            return 0;
        }
        if !self.mem.contains(addr, 8) {
            return err(ARMU_ERRNO_EFAULT);
        }
        // The pipe holds up to PIPE_CAP bytes of host memory, which the budget takes whole so that a guest cannot make the layer allocate without bound.
        if !self.charge(PIPE_CAP as u64) {
            return err(ARMU_ERRNO_ENOMEM);
        }
        let pipe = Rc::new(Pipe {
            ino: self.h.state().new_ino(),
            buf: RefCell::new(VecDeque::new()),
            readers: Cell::new(0),
            writers: Cell::new(0),
            host: self.h,
            charged: PIPE_CAP as u64,
            wakes: Cell::new((0, 0)),
            level: Cell::new((0, true, true)),
        });
        let status = (flags & O_NONBLOCK) as u32;
        let cloexec = flags & O_CLOEXEC != 0;
        let rd = self.install(Rc::new(File::pipe_end(self.h, &pipe, status)), cloexec, 0);
        if rd < 0 {
            return rd;
        }
        let wr = self.install(Rc::new(File::pipe_end(self.h, &pipe, status | O_WRONLY as u32)), cloexec, 0);
        if wr < 0 {
            if let Some(slot) = self.fds.get_mut(rd as usize) {
                *slot = Fd::default();
            }
            return wr;
        }
        let mut out = [0u8; 8];
        put_u32(&mut out, 0, rd as u32);
        put_u32(&mut out, 4, wr as u32);
        if self.put(addr, &out).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        0
    }

    // ppoll: which of the n struct pollfd at fds can be read or written without waiting. A file of the host opened by its path always can; a
    // standard stream is as ready as the host says (events::readiness). Without a ready fd the call waits when the timeout is null and returns 0 when it is zero.
    // A timeout makes the call wait, and run again at every turn of the thread until a descriptor is ready or the deadline passes (events.rs).
    fn ppoll(&mut self, fds: u64, n: u64, timeout: u64, sigmask: u64, sigsetsize: u64) -> i64 {
        let limit = if crate::wire!(self, Poll, (timeout as i32) < 0, timeout == 0) {
            None
        } else {
            Some(match crate::wire!(self, Poll, Ok(timeout as i64 * 1_000_000), self.timespec(timeout)) {
                Ok(ns) => ns,
                Err(e) => return e,
            })
        };
        if let Err(e) = self.wait_sigmask(sigmask, sigsetsize) {
            return e;
        }
        if n > self.max_fds() as u64 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(table) = self.mem.read_vec(fds, n * 8) else { return err(ARMU_ERRNO_EFAULT) };
        let deadline = limit.map(|span| self.deadline(span));
        let who = self.asker();
        let mut ready = 0i64;
        // One look at each epoll set for the whole call, however many of the descriptors lead to it.
        let mut looked = crate::events::Looked::new();
        let mut answers = Vec::with_capacity(table.len() / 8);
        for entry in table.as_chunks::<8>().0 {
            // struct pollfd: fd (int), events (short), revents (short). A negative fd is skipped.
            let fd = i32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]);
            let events = u16::from_le_bytes([entry[4], entry[5]]);
            let revents = match (fd < 0, self.file(fd as u64)) {
                (true, _) => 0,
                (false, None) => POLLNVAL,
                (false, Some(f)) => crate::events::readiness_in(f, events, who, &mut looked),
            };
            answers.push(revents);
            ready += (revents != 0) as i64;
        }
        if ready == 0 {
            // No timeout waits for ever, which is no deadline.
            let waits = if crate::wire!(self, Poll, false, timeout == 0) { self.park(None) } else { self.park_for_signal(deadline) };
            if let crate::events::Parked::Waiting = waits {
                return 0;
            }
        }
        // Only revents, as a kernel writes: guest code on another cpu may store to the rest of the table meanwhile (armu_linux_worker_run).
        for (i, revents) in (0u64..).zip(answers) {
            if self.put(fds + i * 8 + 6, &revents.to_le_bytes()).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
        }
        if let (Some(d), true) = (deadline, timeout != 0) {
            self.leave_time(timeout, d);
        }
        ready
    }

    fn chdir(&mut self, path_addr: u64) -> i64 {
        match self.string(path_addr).and_then(|rel| self.chdir_target(&rel)) {
            Ok(real) => {
                self.cwd = Place::new(self.h, real, true, false);
                0
            }
            Err(e) => e,
        }
    }
    // The working directory that chdir of the path rel makes: a directory the process may reach and search, named without the links the path went
    // through, as getcwd reports it. A run started from a core asks it of the working directory the core names. Err is the negative errno.
    pub(crate) fn chdir_target(&self, rel: &[u8]) -> Result<Vec<u8>, i64> {
        if rel.len() as u64 >= PATH_MAX {
            return Err(err(ARMU_ERRNO_ENAMETOOLONG));
        }
        let path = self.resolve_name(AT_FDCWD as i64, rel)?;
        self.follows(&path, true)?;
        let mut s = ArmuHostStat::default();
        let r = self.stat_path(&path, 0, &mut s);
        if r < 0 {
            return Err(r as i64);
        }
        if s.mode & 0o170000 != 0o040000 {
            return Err(err(ARMU_ERRNO_ENOTDIR));
        }
        if !self.permits_fs(&s, 1) {
            return Err(err(ARMU_ERRNO_EACCES));
        }
        let real = self.canonical(&path)?;
        Ok(if real.is_empty() { b"/".to_vec() } else { real })
    }

    // fchdir: the directory of an open descriptor, an O_PATH one included. getcwd names the directory, whatever links the open went through.
    fn fchdir(&mut self, fd: u64) -> i64 {
        let Some(f) = self.file(fd).cloned() else { return err(ARMU_ERRNO_EBADF) };
        if !f.dir {
            return err(ARMU_ERRNO_ENOTDIR);
        }
        let Some(place) = f.name.clone() else { return err(ARMU_ERRNO_ENOTDIR) };
        if place.state() == State::Named {
            if !matches!(f.special, Some(Special::Proc(_))) {
                let handle = f.named_handle();
                if handle < 0 {
                    return i64::from(handle);
                }
            }
            // A descriptor of a directory that was opened without search permission (O_PATH) does not make it the working directory.
            if self.stat_of(&place.path(), true).is_some_and(|s| !self.permits_fs(&s, 1)) {
                return err(ARMU_ERRNO_EACCES);
            }
            if let Err(e) = self.settle_name(&place) {
                return e;
            }
        }
        self.cwd = place;
        0
    }

    fn getcwd(&mut self, addr: u64, n: u64) -> i64 {
        let Some(mut z) = self.cwd.named() else { return err(ARMU_ERRNO_ENOENT) };
        let len = z.len() as u64 + 1;
        if len > n {
            return err(ARMU_ERRNO_ERANGE);
        }
        z.push(0);
        if self.put(addr, &z).is_some() {
            len as i64
        } else {
            err(ARMU_ERRNO_EFAULT)
        }
    }

    fn close_range(&mut self, first: u64, last: u64, flags: u64) -> i64 {
        // Both bounds are unsigned ints in the kernel: the registers hold 32 bits of them.
        let (first, last, flags) = (first as u32 as u64, last as u32 as u64, flags as u32 as u64);
        if flags & !6 != 0 || first > last {
            return err(ARMU_ERRNO_EINVAL);
        }
        if !self.takes("close_range", "flags", flags) {
            return 0;
        }
        let Some(end) = (self.fds.len() as u64).checked_sub(1).map(|top| last.min(top)) else { return 0 };
        for fd in first..=end {
            if flags & 4 != 0 {
                if let Some(e) = self.fds.get_mut(fd as usize) {
                    e.cloexec |= e.file.is_some();
                }
            } else if let Some(f) = self.file(fd).cloned() {
                self.release_locks(&f);
                if let Some(slot) = self.fds.get_mut(fd as usize) {
                    *slot = Fd::default();
                }
                self.h.state().flight.loosen();
            }
        }
        0
    }

    // The time a process ran and the most memory it held, in the fields of struct rusage that the layer knows. The rest of the structure is zero: the
    // layer counts no faults, switches or blocks. The layer has one user, so the time is user time. ru_maxrss is in KiB: the most pages of its guest
    // memory the process held at a time (the direct region's that were taken, and the touched pages of the lazy areas), and for the children the
    // largest such number of a child that was waited for.
    fn getrusage(&mut self, who: u64, addr: u64) -> i64 {
        let (ns, peak) = match who as i32 {
            0 => (self.cpu_ns, self.mem.peak_bytes()),
            -1 => (self.children_cpu_ns, self.children_peak),
            1 => (self.th.cpu_ns, self.mem.peak_bytes()),
            _ => return err(ARMU_ERRNO_EINVAL),
        };
        if self.put_rusage(addr, ns, peak) {
            0
        } else {
            err(ARMU_ERRNO_EFAULT)
        }
    }

    // struct rusage with the times and the peak the layer has: the other counters are zero.
    pub(crate) fn put_rusage(&mut self, addr: u64, ns: u64, peak: u64) -> bool {
        let mut k = [0u8; 144];
        put_u64(&mut k, 32, peak / 1024);
        put_u64(&mut k, 0, ns / 1_000_000_000);
        put_u64(&mut k, 8, ns % 1_000_000_000 / 1000);
        crate::abi!(self, self.put_arm_longs::<72>(addr, &k), self.put(addr, &k)).is_some()
    }

    // times: the ticks (AT_CLKTCK, 100 a second) of the monotonic clock, and the time of the process and of its waited-for children in ticks too.
    fn times(&mut self, addr: u64) -> i64 {
        const TICK_NS: u64 = 10_000_000;
        if addr != 0 {
            let mut k = [0u8; 32];
            put_u64(&mut k, 0, self.cpu_ns / TICK_NS);
            put_u64(&mut k, 16, self.children_cpu_ns / TICK_NS);
            if crate::abi!(self, self.put_arm_longs::<16>(addr, &k), self.put(addr, &k)).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
        }
        (self.h.clock(ARMU_HOST_CLOCK_MONOTONIC) as u64 / TICK_NS) as i64
    }

    fn uname(&mut self, addr: u64) -> i64 {
        // struct utsname: sysname, nodename, release, version, machine, domainname
        // A 32-bit program is named the machine a kernel names under the personality of a 32-bit system (PER_LINUX32), as AT_PLATFORM is "v8l".
        let machine: &[u8] = crate::abi!(self, b"armv8l", b"aarch64");
        let fields: [&[u8]; 6] = [b"Linux", b"armuser", table::BASELINE_RELEASE, UNAME_VERSION, machine, b"(none)"];
        let mut u = [0u8; 6 * 65];
        for (i, f) in fields.iter().enumerate() {
            if let Some(d) = u.get_mut(i * 65..i * 65 + f.len()) {
                d.copy_from_slice(f);
            }
        }
        if self.put(addr, &u).is_some() {
            0
        } else {
            err(ARMU_ERRNO_EFAULT)
        }
    }

    fn clock_gettime(&mut self, id: u64, addr: u64) -> i64 {
        // The clocks of the cpu time that a process or a thread has used count the time it ran (lib.rs), not the time that passed.
        let ns = match clock_id(id) {
            ClockId::None => return err(ARMU_ERRNO_EINVAL),
            ClockId::Cpu { per_thread: false, id } if id == 0 || id == self.pid => self.cpu_ns as i64,
            ClockId::Cpu { per_thread: true, id } => match self.each_thread().find(|t| id == 0 || t.tid == id) {
                Some(t) if id != 0 => t.cpu_ns as i64,
                Some(_) => self.th.cpu_ns as i64,
                // A thread clock names a thread of the calling process, or nothing.
                None => return err(ARMU_ERRNO_EINVAL),
            },
            ClockId::Cpu { .. } => return self.limit("clock_gettime", "of the CPU time of another process", ""),
            ClockId::Table(id) => {
                if !self.takes("clock_gettime", "clock", id) {
                    return 0;
                }
                match id {
                    2 => self.cpu_ns as i64,
                    3 => self.th.cpu_ns as i64,
                    _ => self.h.clock(if id == 0 || id == 5 { ARMU_HOST_CLOCK_REALTIME } else { ARMU_HOST_CLOCK_MONOTONIC }),
                }
            }
        };
        if ns < -4095 {
            return self.stop(ARMU_STOP_HOST, CLOCK_WRAPPED);
        }
        if ns < 0 {
            return ns;
        }
        let mut ts = [0u8; 16];
        put_u64(&mut ts, 0, (ns / 1_000_000_000) as u64);
        put_u64(&mut ts, 8, (ns % 1_000_000_000) as u64);
        if crate::abi!(self, return self.put_arm_time(addr, &ts), self.put(addr, &ts)).is_some() {
            0
        } else {
            err(ARMU_ERRNO_EFAULT)
        }
    }

    // sched_getparam: every process runs with the ordinary policy and priority 0.
    fn sched_getparam(&mut self, pid: u64, addr: u64) -> i64 {
        if addr == 0 || (pid as i32) < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if pid != 0 && pid as i64 != self.pid && pid as i64 != self.th.tid {
            return self.limit("sched_getparam", "of another process", "");
        }
        if self.put(addr, &0u32.to_le_bytes()).is_some() {
            0
        } else {
            err(ARMU_ERRNO_EFAULT)
        }
    }

    // sched_getscheduler: the ordinary policy.
    fn sched_getscheduler(&mut self, pid: u64) -> i64 {
        if (pid as i32) < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if pid != 0 && pid as i64 != self.pid && pid as i64 != self.th.tid {
            return self.limit("sched_getscheduler", "of another process", "");
        }
        0
    }

    fn sync(&mut self, fd: u64) -> i64 {
        match self.data_file(fd) {
            None => err(ARMU_ERRNO_EBADF),
            Some(f) if f.memfd().is_some() => 0,
            Some(f) if f.pipe.is_some() || f.special.is_some() => err(ARMU_ERRNO_EINVAL),
            Some(f) => self.file_settle(&f),
        }
    }

    // clock_getres: a nanosecond for the clocks that count it, one tick for the coarse ones (4 ms: HZ 250, as the pinned kernel says).
    fn clock_getres(&mut self, id: u64, addr: u64) -> i64 {
        let id = match clock_id(id) {
            ClockId::None => return err(ARMU_ERRNO_EINVAL),
            // The clocks of CPU time count nanoseconds, whose ever they are.
            ClockId::Cpu { .. } => 2,
            ClockId::Table(id) => id,
        };
        if !self.takes("clock_getres", "clock", id) {
            return 0;
        }
        if addr == 0 {
            return 0;
        }
        let mut ts = [0u8; 16];
        put_u64(&mut ts, 8, if matches!(id, 5 | 6) { 4_000_000 } else { 1 });
        if crate::abi!(self, return self.put_arm_time(addr, &ts), self.put(addr, &ts)).is_some() {
            0
        } else {
            err(ARMU_ERRNO_EFAULT)
        }
    }

    // gettimeofday: the real-time clock in microseconds, and a time zone that is always zero (the kernel keeps none).
    fn gettimeofday(&mut self, tv: u64, tz: u64) -> i64 {
        if tv != 0 {
            let ns = self.h.clock(ARMU_HOST_CLOCK_REALTIME);
            if ns < -4095 {
                return self.stop(ARMU_STOP_HOST, CLOCK_WRAPPED);
            }
            if ns < 0 {
                return ns;
            }
            let mut t = [0u8; 16];
            put_u64(&mut t, 0, (ns / 1_000_000_000) as u64);
            put_u64(&mut t, 8, (ns % 1_000_000_000 / 1000) as u64);
            if crate::abi!(self, timeval!(self, tv, &t), self.put(tv, &t).is_none()) {
                return err(ARMU_ERRNO_EFAULT);
            }
        }
        if tz != 0 && self.put(tz, &[0u8; 8]).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        0
    }

    fn getrandom(&mut self, addr: u64, n: u64, flags: u64) -> i64 {
        // GRND_NONBLOCK, GRND_RANDOM and GRND_INSECURE change nothing here: the host never blocks and its bytes are always secure.
        if !self.takes("getrandom", "flags", flags) {
            return 0;
        }
        if flags & 6 == 6 {
            return err(ARMU_ERRNO_EINVAL); // GRND_RANDOM with GRND_INSECURE
        }
        // The bytes go out in pieces. Where the memory that takes them ends, the call ends with the count so far, as a short copy does in Linux.
        let n = n.min(i32::MAX as u64);
        let mut buf = [0u8; 256];
        let mut done = 0u64;
        while done < n {
            let Some(window) = buf.get_mut(..(n - done).min(256) as usize) else { break };
            let r = self.h.random(window);
            if r < 0 {
                return r as i64;
            }
            let efault = if done != 0 { done as i64 } else { err(ARMU_ERRNO_EFAULT) };
            let Some(at) = addr.checked_add(done) else { return efault };
            self.grow_down(at);
            let fit = self.mem.reach_to_write(at, window.len() as u64);
            let Some(bytes) = window.get(..fit as usize).filter(|b| !b.is_empty()) else { return efault };
            if self.put(at, bytes).is_none() {
                return efault;
            }
            done += fit;
            if fit < window.len() as u64 {
                break;
            }
        }
        done as i64
    }

    // rt_sigaction and rt_sigprocmask record their argument. proc.rs holds what a signal does when it arrives.
    fn rt_sigaction(&mut self, sig: u64, act: u64, old: u64, setsize: u64) -> i64 {
        if setsize != 8 || !(1..=64).contains(&sig) {
            return err(ARMU_ERRNO_EINVAL);
        }
        let mut next = [0u8; 32]; // the kernel sigaction: handler, flags, restorer, mask
        if act != 0 {
            match crate::wire!(self, SignalAction, self.mem.read_array(act).map(crate::a32::layout::widen_action), self.mem.read_array::<32>(act)) {
                Some(b) => next = b,
                None => return err(ARMU_ERRNO_EFAULT),
            }
            // A kernel keeps the flags it knows and clears the others, which are read back so. glibc sign-extends its int sa_flags.
            let known = crate::table::arg("rt_sigaction", "sa_flags").map_or(0, |a| a.mask());
            if let Some(flags) = next.get_mut(8..16) {
                let asked = <[u8; 8]>::try_from(&*flags).map_or(0, u64::from_le_bytes);
                flags.copy_from_slice(&(asked & known).to_le_bytes());
            }
            if sig == 9 || sig == 19 {
                return err(ARMU_ERRNO_EINVAL); // SIGKILL and SIGSTOP
            }
        }
        let slot = sig as usize;
        if old != 0 {
            let cur = self.sigactions.get(slot).copied().unwrap_or([0; 32]);
            if crate::wire!(self, SignalAction, self.put(old, &crate::a32::layout::sigaction(&cur)), self.put(old, &cur)).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
        }
        if act != 0 {
            if let Some(s) = self.sigactions.get_mut(slot) {
                *s = next;
            }
            // An action that ignores the signal discards the instances that wait, blocked or not: a handler set later does not run for them.
            if matches!(self.arrives(sig), crate::proc::Arrival::Ignored) {
                calls::sigevents_state::discard(self, sig);
            }
        }
        0
    }

    fn rt_sigprocmask(&mut self, how: u64, set: u64, old: u64, setsize: u64) -> i64 {
        if setsize != 8 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let mut next = 0u64;
        if set != 0 {
            match self.mem.read_u64(set) {
                Some(v) => next = v,
                None => return err(ARMU_ERRNO_EFAULT),
            }
            if how > 2 {
                return err(ARMU_ERRNO_EINVAL);
            }
        }
        if old != 0 && self.put(old, &self.th.sigmask.to_le_bytes()).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        if set != 0 {
            // SIG_BLOCK, SIG_UNBLOCK, SIG_SETMASK. SIGKILL and SIGSTOP are never blocked.
            let m = match how {
                0 => self.th.sigmask | next,
                1 => self.th.sigmask & !next,
                _ => next,
            };
            self.th.sigmask = m & !((1 << 8) | (1 << 18));
        }
        0
    }

    // statfs and fstatfs: the facts of a file system are the host's (host.h). What comes before them is the layer's: the path or the descriptor must name a
    // file, and the answer for one that does not is the kernel's.
    fn put_statfs(&mut self, addr: u64, kind: u64, s: &ArmuHostStatfs) -> i64 {
        let mut k = [0u8; 120]; // struct statfs
        for (at, v) in [
            (0, kind),
            (8, s.bsize),
            (16, s.blocks),
            (24, s.bfree),
            (32, s.bavail),
            (40, s.files),
            (48, s.ffree),
            (64, s.namelen as u64),
            (72, s.frsize as u64),
        ] {
            put_u64(&mut k, at, v);
        }
        if crate::wire!(self, Statfs64, return self.put_arm_statfs(addr, &k), self.put(addr, &k)).is_some() {
            0
        } else {
            err(ARMU_ERRNO_EFAULT)
        }
    }

    fn statfs(&mut self, path_addr: u64, buf: u64) -> i64 {
        let path = match self.resolve_following(AT_FDCWD as i64, path_addr, true) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let mut s = ArmuHostStat::default();
        let r = self.stat_path(&path, 0, &mut s);
        if r < 0 {
            return r as i64;
        }
        if let Some(node) = self.node_at(&path) {
            let magic = if node.sysfs() { crate::procfs::SYSFS_MAGIC } else { crate::procfs::PROC_SUPER_MAGIC };
            let s = ArmuHostStatfs { bsize: PAGE, namelen: 255, frsize: PAGE as u32, ..ArmuHostStatfs::default() };
            return self.put_statfs(buf, magic, &s);
        }
        let mut out = ArmuHostStatfs::default();
        let r = self.h.statfs(&path, &mut out);
        if r < 0 {
            return r as i64;
        }
        self.put_statfs(buf, out.kind, &out)
    }

    // A file system has its facts whatever name a file has now, and the layer has one file system: the name of an open file that was unlinked, or moved,
    // is replaced by the nearest directory above it that exists.
    fn fstatfs(&mut self, fd: u64, buf: u64) -> i64 {
        let Some(f) = self.file(fd).cloned() else { return err(ARMU_ERRNO_EBADF) };
        if f.pipe.is_some() {
            // pipefs: a file system of no files and no blocks (simple_statfs of the kernel).
            let s = ArmuHostStatfs { bsize: PAGE, namelen: 255, frsize: PAGE as u32, ..ArmuHostStatfs::default() };
            return self.put_statfs(buf, PIPEFS_MAGIC, &s);
        }
        if let Some(special) = &f.special {
            // The anonymous inodes of an eventfd and an epoll descriptor share a file system of no files and no blocks; a group's kind names its own.
            let s = ArmuHostStatfs { bsize: PAGE, namelen: 255, frsize: PAGE as u32, ..ArmuHostStatfs::default() };
            return self.put_statfs(buf, special.kind().map_or(ANON_INODE_FS_MAGIC, |k| k.fs_magic()), &s);
        }
        match self.statfs_of(&f) {
            Ok(out) => self.put_statfs(buf, out.kind, &out),
            Err(e) => e,
        }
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
                return Err(r as i64);
            }
            let cut = path.iter().rposition(|&c| c == b'/').unwrap_or(0);
            path.truncate(cut.max(1));
        }
        Ok(out)
    }

    // mincore: which pages are in memory. A page of a lazy area is once it was touched, as a kernel reports it; a page of the direct region that
    // a mapping holds reports 1, where a kernel reports 0 for a page of a new anonymous mapping that nothing has touched, and a page of a
    // reservation that mprotect has not opened reports 0, as a kernel does and as the memory report counts it. The range must be mapped, and the
    // vector writable.
    fn mincore(&mut self, addr: u64, len: u64, vec: u64) -> i64 {
        if !addr.is_multiple_of(PAGE) {
            return err(ARMU_ERRNO_EINVAL);
        }
        if len == 0 {
            return 0;
        }
        let Some(end) = addr.checked_add(len).and_then(|e| e.checked_add(PAGE - 1)).map(|e| e & !(PAGE - 1)) else { return err(ARMU_ERRNO_ENOMEM) };
        if !self.mapped(addr, end) {
            return err(ARMU_ERRNO_ENOMEM);
        }
        // A lazy area can be larger than any buffer: the vector is written in pieces.
        let (pages, mut done) = ((end - addr) / PAGE, 0u64);
        let mut piece = vec![0u8; pages.min(65536) as usize];
        while done < pages {
            let n = (pages - done).min(65536) as usize;
            let Some(part) = piece.get_mut(..n) else { return err(ARMU_ERRNO_EFAULT) };
            self.mem.resident_into(addr + done * PAGE, part);
            let Some(at) = vec.checked_add(done) else { return err(ARMU_ERRNO_EFAULT) };
            if self.put(at, piece.get(..n).unwrap_or_default()).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
            done += n as u64;
        }
        0
    }

    // Extended attributes: a file of the host has none, so a list is empty and a read finds nothing. What a kernel checks first it checks here: the path
    // or the descriptor, then the name, which must lie in a namespace the kernel has.
    fn xattr_target(&mut self, path_addr: u64, fd: Option<u64>) -> Result<(), i64> {
        match fd {
            Some(fd) => self.data_file(fd).map(|_| ()).ok_or(err(ARMU_ERRNO_EBADF)),
            None => {
                let path = self.resolve_following(AT_FDCWD as i64, path_addr, true)?;
                let mut s = ArmuHostStat::default();
                let r = self.h.stat(&path, 0, &mut s);
                if r < 0 {
                    Err(r as i64)
                } else {
                    Ok(())
                }
            }
        }
    }

    fn setxattr(&mut self, path_addr: u64, fd: Option<u64>) -> i64 {
        match self.xattr_target(path_addr, fd) {
            Ok(()) => err(ARMU_ERRNO_EOPNOTSUPP),
            Err(e) => e,
        }
    }

    fn listxattr(&mut self, path_addr: u64, fd: Option<u64>) -> i64 {
        match self.xattr_target(path_addr, fd) {
            Ok(()) => 0,
            Err(e) => e,
        }
    }

    fn getxattr(&mut self, path_addr: u64, fd: Option<u64>, name_addr: u64) -> i64 {
        if let Err(e) = self.xattr_target(path_addr, fd) {
            return e;
        }
        let name = match self.string(name_addr) {
            Ok(n) => n,
            Err(e) => return e,
        };
        if name.is_empty() || name.len() > 255 {
            return err(ARMU_ERRNO_ERANGE);
        }
        if [&b"user."[..], b"trusted.", b"security.", b"system."].iter().any(|ns| name.starts_with(ns)) {
            err(ARMU_ERRNO_ENODATA)
        } else {
            err(ARMU_ERRNO_EOPNOTSUPP)
        }
    }

    // rt_sigpending: the signals that are blocked in this thread and wait for it, sent to it or to its process. A shorter set is cut, a longer one is refused.
    fn rt_sigpending(&mut self, set: u64, setsize: u64) -> i64 {
        if setsize > 8 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let waiting = (self.th.pending | self.pending) & self.th.sigmask;
        if self.put(set, &waiting.to_le_bytes()[..setsize as usize]).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        0
    }

    // mkdirat: the permission bits of the new directory are mode without the bits of the umask, and the sticky bit. A slash, "." or ".." at the end of the path
    // changes nothing: the name is taken, or it is made.
    fn mkdirat(&mut self, dirfd: i64, path_addr: u64, mode: u64) -> i64 {
        match self.resolve_entry(dirfd, path_addr) {
            Ok((path, tail)) => {
                // A name that ends in "." or ".." is looked up in a directory that has to be there, and is no name to make (a slash after a new name is).
                if tail != Tail::Slash {
                    if let Some(e) = self.create_refusal(&path, tail) {
                        return e;
                    }
                }
                if let Err(e) = self.may_create(&path, false) {
                    return e;
                }
                let born = self.birth(&path);
                // The sticky bit stays; the set-user-id and set-group-id bits are not the caller's to give a new directory.
                let perm = (mode as u32) & 0o1777 & !self.umask;
                let r = self.h.mkdir(&path, perm);
                if r >= 0 && !born.plain() && !self.own_new_path(&path, &born, Some(perm)) {
                    return 0;
                }
                r as i64
            }
            Err(e) => e,
        }
    }

    fn unlinkat(&mut self, dirfd: i64, path_addr: u64, flags: u64) -> i64 {
        if !self.takes("unlinkat", "flags", flags) {
            return 0;
        }
        let (mut path, tail, rel) = match self.resolve_named_entry(dirfd, path_addr) {
            Ok(p) => p,
            Err(e) => return e,
        };
        if self.may_be_tracked(&path) {
            path = self.real_name(dirfd, &rel, path);
        }
        if let Some(e) = self.entry_refusal(&path, tail, if flags & AT_REMOVEDIR != 0 { Entry::Remove } else { Entry::Unlink }) {
            return e;
        }
        if let Err(e) = self.may_remove(&path) {
            return e;
        }
        // The last name of the file a bind made goes, and its inode number with it: the socket has no name any more (calls/sockets_state.rs).
        // A name of several (link) goes alone.
        let mut named = ArmuHostStat::default();
        let socket = flags & AT_REMOVEDIR == 0
            && self.h.state().sockets.try_borrow().is_ok_and(|g| g.has_paths())
            && self.h.stat(&path, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut named) >= 0
            && self.names_socket(&named);
        if flags & AT_REMOVEDIR != 0 && tree_root(&path) {
            return err(EBUSY);
        }
        let places = self.settled_places();
        let r = self.h.unlink(&path, if flags & AT_REMOVEDIR != 0 { ARMU_HOST_AT_REMOVEDIR } else { 0 }) as i64;
        if r == 0 {
            for place in &places {
                place.removed(&path);
            }
        }
        if r == 0 && socket {
            if named.nlink <= 1 {
                self.forget_socket(&named);
            } else if let Ok(mut global) = self.h.state().sockets.try_borrow_mut() {
                global.forget_path(named.ino, &path, self.h.state());
            }
        }
        r
    }
    // Whether the file the host describes is the name of a socket of the run.
    fn names_socket(&self, s: &ArmuHostStat) -> bool {
        s.mode & 0o170000 == 0o100000 && self.h.state().sockets.try_borrow().is_ok_and(|g| g.names(s.ino))
    }
    fn forget_socket(&self, s: &ArmuHostStat) {
        if let Ok(mut global) = self.h.state().sockets.try_borrow_mut() {
            global.forget_inode(s.ino, self.h.state());
        }
    }

    fn renameat(&mut self, from_fd: i64, from_addr: u64, to_fd: i64, to_addr: u64, flags: u64) -> i64 {
        // What no kernel takes: a flag it does not know, or RENAME_EXCHANGE with another one.
        if flags & !7 != 0 || (flags & 2 != 0 && flags & 5 != 0) {
            return err(ARMU_ERRNO_EINVAL);
        }
        if !self.takes("renameat2", "flags", flags) {
            return 0;
        }
        let (mut from, from_tail, from_rel) = match self.resolve_named_entry(from_fd, from_addr) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let (mut to, to_tail, to_rel) = match self.resolve_named_entry(to_fd, to_addr) {
            Ok(p) => p,
            Err(e) => return e,
        };
        // Both or neither: a tracked name that moves takes the new path.
        if self.may_be_tracked(&from) || self.may_be_tracked(&to) {
            (from, to) = (self.real_name(from_fd, &from_rel, from), self.real_name(to_fd, &to_rel, to));
        }
        if let Some(e) = self.entry_refusal(&from, from_tail, Entry::Move) {
            return e;
        }
        if let Some(e) = self.entry_refusal(&to, to_tail, Entry::Move).filter(|_| to_tail != Tail::Slash) {
            return e;
        }
        for (path, replaces) in [(&from, false), (&to, true)] {
            // The directory of the target is written whether or not the name is taken.
            if let Err(e) = if replaces { self.may_create(path, false).and_then(|_| self.may_remove(path)) } else { self.may_remove(path) } {
                return e;
            }
        }
        // A name that ends in a slash takes a directory only.
        let mut moved = ArmuHostStat::default();
        if to_tail == Tail::Slash && self.h.stat(&from, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut moved) >= 0 && moved.mode & 0o170000 != 0o040000 {
            return err(ARMU_ERRNO_ENOTDIR);
        }
        if flags & RENAME_NOREPLACE != 0 {
            // A missing source is ENOENT before the target is looked at.
            let source = self.h.stat(&from, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut moved);
            if source < 0 {
                return source as i64;
            }
            // The target must not exist, a link that dangles included. The layer runs one call at a time, so nothing creates it between the test and the move.
            let mut s = ArmuHostStat::default();
            if self.h.stat(&to, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut s) >= 0 {
                return err(ARMU_ERRNO_EEXIST);
            }
        }
        // A file that the move replaces is removed: if it was the name of a socket it is one no more (calls/sockets_state.rs).
        let mut replaced = ArmuHostStat::default();
        let socket = flags & 2 == 0
            && from != to
            && self.h.state().sockets.try_borrow().is_ok_and(|g| g.has_paths())
            && self.h.stat(&to, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut replaced) >= 0
            && replaced.nlink <= 1
            && self.names_socket(&replaced);
        // The names of sockets that move with the file or the directory are the new path: a restore looks them up there. A longer path costs more.
        let mut places = self.settled_places();
        // Two names of one file: the kernel answers 0 and changes nothing.
        if from == to || places.iter().any(|p| p.named().is_some_and(|n| n == from || n == to)) && self.one_file(&from, &to) {
            places.clear();
        }
        // RENAME_EXCHANGE: no host table has it.
        if flags & 2 != 0 {
            places.clear();
        }
        // EBUSY, as for a mount point: the trees are the layer's own.
        if tree_root(&from) || tree_root(&to) {
            let source = self.lstat_path(&from, &mut moved);
            if source < 0 {
                return source as i64;
            }
            return err(EBUSY);
        }
        let growth: u64 = places.iter().map(|p| p.growth(&from, &to)).sum();
        let extra = growth + self.h.state().sockets.try_borrow().map_or(0, |g| g.moved_cost(&from, &to, flags & 2 != 0));
        if extra != 0 && !self.charge(extra) {
            return err(ARMU_ERRNO_ENOMEM);
        }
        let r = self.h.rename(&from, &to) as i64;
        if r == 0 {
            for place in &places {
                place.renamed(&from, &to);
            }
            if socket {
                self.forget_socket(&replaced);
            }
            if let Ok(mut global) = self.h.state().sockets.try_borrow_mut() {
                global.moved(&from, &to, flags & 2 != 0, self.h.state());
            }
        }
        if r != 0 {
            self.h.state().release(extra);
        } else if self.h.state().sockets.try_borrow().is_err() {
            self.h.state().release(extra - growth);
        }
        r
    }
    // Whether two paths name one file, no link followed.
    fn one_file(&self, a: &[u8], b: &[u8]) -> bool {
        let number = |path: &[u8]| self.stat_of(path, false).map(|s| s.ino).filter(|&ino| ino != 0);
        number(a).is_some_and(|ino| number(b) == Some(ino))
    }

    // utimensat: times is two struct timespec (access, modification), or null for both set to the current time. A path of null (futimens) names the file
    // of the descriptor dirfd, which may be open read-only; a pipe has no times to set and takes the call as done.
    fn utimensat(&mut self, dirfd: i64, path_addr: u64, times: u64, flags: u64) -> i64 {
        if !self.takes("utimensat", "flags", flags) {
            return 0;
        }
        if path_addr == 0 && flags & AT_SYMLINK_NOFOLLOW != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if path_addr == 0 && dirfd as i32 == AT_FDCWD {
            return err(ARMU_ERRNO_EFAULT);
        }
        // sec, nsec of the access time, sec, nsec of the modification time
        let mut t = [0i64, UTIME_NOW, 0, UTIME_NOW];
        if times != 0 {
            let read = |this: &Self| {
                let b = this.mem.read_array::<32>(times)?;
                Some(std::array::from_fn(|i| i64::from_le_bytes(b[8 * i..8 * i + 8].try_into().unwrap_or_default())))
            };
            let Some(words) = crate::abi!(self, self.arm_timer_pair(times).ok(), read(self)) else { return err(ARMU_ERRNO_EFAULT) };
            t = words;
        }
        let mut ns = [0i64; 2];
        let mut far = false;
        for i in 0..2 {
            let (sec, nsec) = (t[2 * i], t[2 * i + 1]);
            ns[i] = if nsec == UTIME_NOW {
                let now = self.h.clock(ARMU_HOST_CLOCK_REALTIME);
                if now < 0 {
                    return now;
                }
                now
            } else if nsec == UTIME_OMIT {
                ARMU_HOST_TIME_OMIT
            } else if !(0..1_000_000_000).contains(&nsec) {
                return err(ARMU_ERRNO_EINVAL);
            } else {
                // The host's times are nanoseconds in an int64_t (the years 1678 to 2262), and its smallest value means "keep".
                match sec.checked_mul(1_000_000_000).and_then(|v| v.checked_add(nsec)).filter(|&v| v != ARMU_HOST_TIME_OMIT) {
                    Some(v) => v,
                    None => {
                        far = true;
                        0
                    }
                }
            };
        }
        if far {
            return self.limit("utimensat", "of a time outside the years 1678 to 2262", "");
        }
        // A kernel answers 0 for two omitted times before it looks at the file.
        if t[1] == UTIME_OMIT && t[3] == UTIME_OMIT {
            return 0;
        }
        // A time that is given is for the owner of the file; the time now (or no times) is for whoever may write it.
        let given = (0..2).any(|i| t[2 * i + 1] != UTIME_NOW && t[2 * i + 1] != UTIME_OMIT);
        let allowed = |this: &Proc, s: &ArmuHostStat| if given { this.owns(s) } else { this.owns(s) || this.permits_fs(s, 2) };
        if path_addr == 0 {
            let Some(f) = self.data_file(dirfd as u64) else { return err(ARMU_ERRNO_EBADF) };
            if f.socket().is_some() || f.pipe.is_some() {
                return 0;
            }
            // The times of a file of the tree are those of the run: who may set them is told so, and they stay.
            if let Some(Special::Proc(_)) = f.special {
                return match self.file_stat(&f) {
                    Ok(s) if allowed(self, &s) => 0,
                    Ok(_) => err(if given { ARMU_ERRNO_EPERM } else { ARMU_ERRNO_EACCES }),
                    Err(e) => e,
                };
            }
            if !f.reopen {
                return self.limit("utimensat", "of a descriptor that is a standard stream", "");
            }
            let fd = f.named_handle();
            if fd < 0 {
                return fd as i64;
            }
            // The host sets times by path. Keep the verified descriptor open and check that its name still refers to it.
            let mut named = ArmuHostStat::default();
            let path = f.path();
            let r = self.h.stat(&path, 0, &mut named);
            if r < 0 {
                return r as i64;
            }
            if named.ino != f.ino {
                return self.limit("utimensat", "of a descriptor whose path names another file", "");
            }
            if !capable(self, CAP_FOWNER) && !allowed(self, &named) {
                return err(if given { ARMU_ERRNO_EPERM } else { ARMU_ERRNO_EACCES });
            }
            return self.h.utimens(&path, 0, ns[0], ns[1]) as i64;
        }
        if !capable(self, CAP_FOWNER) {
            let found = self
                .resolve_following(dirfd, path_addr, flags & AT_SYMLINK_NOFOLLOW == 0)
                .ok()
                .and_then(|p| self.stat_of(&p, flags & AT_SYMLINK_NOFOLLOW == 0));
            if found.is_some_and(|s| !allowed(self, &s)) {
                return err(if given { ARMU_ERRNO_EPERM } else { ARMU_ERRNO_EACCES });
            }
        }
        match self.resolve_following(dirfd, path_addr, flags & AT_SYMLINK_NOFOLLOW == 0) {
            Ok(path) => self.h.utimens(&path, if flags & AT_SYMLINK_NOFOLLOW != 0 { ARMU_HOST_AT_SYMLINK_NOFOLLOW } else { 0 }, ns[0], ns[1]) as i64,
            Err(e) => e,
        }
    }

    fn readlinkat(&mut self, dirfd: i64, path_addr: u64, buf: u64, size: u64) -> i64 {
        if size == 0 || crate::abi!(self, (size as i64) < 0, false) {
            return err(ARMU_ERRNO_EINVAL);
        }
        // An empty name asks for the link that the descriptor is.
        let link = self.file(dirfd as u64).filter(|f| f.link && self.mem.read_u8(path_addr) == Some(0)).map(|f| f.path());
        let path = match link.map_or_else(|| self.resolve(dirfd, path_addr), Ok) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let mut out = vec![0u8; size.min(PATH_MAX) as usize]; // a link target never exceeds PATH_MAX
        let r = self.readlink_path(&path, &mut out);
        if r < 0 {
            return r as i64;
        }
        match out.get(..r as usize) {
            Some(b) if self.put(buf, b).is_some() => r as i64,
            _ => err(ARMU_ERRNO_EFAULT),
        }
    }

    // fchmodat: the permission bits of the file. The type bits of the mode are not the caller's to set. The mode of a symbolic link is 0777 and stays.
    fn chmodat(&mut self, dirfd: i64, path_addr: u64, mode: u64) -> i64 {
        match self.resolve_following(dirfd, path_addr, true) {
            Ok(path) => {
                if self.stat_of(&path, true).is_some_and(|s| !self.owns(&s)) {
                    return err(ARMU_ERRNO_EPERM);
                }
                self.h.chmod(&path, 0, (mode as u32) & 0o7777) as i64
            }
            Err(e) => e,
        }
    }

    // fchmod and fchown on a descriptor. A pipe or a socket keeps no mode or owner of its own, and the call is taken as done, as utimensat takes it.
    fn fchmod(&mut self, fd: u64, mode: u64) -> i64 {
        let Some(f) = self.data_file(fd) else { return err(ARMU_ERRNO_EBADF) };
        if let Some(memfd) = f.memfd() {
            return memfd.chmod(mode);
        }
        if f.special.is_some() && f.socket().is_none() {
            return err(ARMU_ERRNO_EOPNOTSUPP); // an anonymous inode takes no mode and no owner
        }
        if f.pipe.is_some() || f.socket().is_some() {
            return 0;
        }
        let hfd = f.handle();
        if hfd < 0 {
            return hfd as i64;
        }
        let mut s = ArmuHostStat::default();
        if self.h.fstat(hfd, &mut s) >= 0 && !self.owns(&s) {
            return err(ARMU_ERRNO_EPERM);
        }
        self.h.fchmod(hfd, (mode as u32) & 0o7777) as i64
    }

    fn fchown(&mut self, fd: u64, uid: u64, gid: u64) -> i64 {
        let Some(f) = self.data_file(fd) else { return err(ARMU_ERRNO_EBADF) };
        if let Some(memfd) = f.memfd() {
            return memfd.chown(self, uid as u32, gid as u32);
        }
        if f.special.is_some() && f.socket().is_none() {
            return err(ARMU_ERRNO_EOPNOTSUPP); // an anonymous inode takes no mode and no owner
        }
        if f.pipe.is_some() || f.socket().is_some() {
            return 0;
        }
        let hfd = f.handle();
        if hfd < 0 {
            return hfd as i64;
        }
        let mut s = ArmuHostStat::default();
        let known = self.h.fstat(hfd, &mut s) >= 0;
        if known {
            if let Err(e) = self.may_chown(&s, uid as u32, gid as u32) {
                return e;
            }
        }
        let r = self.h.fchown(hfd, uid as u32, gid as u32);
        if let Some(mode) = (known && r >= 0).then_some(s).and_then(Self::without_setid) {
            self.h.fchmod(hfd, mode);
        }
        r as i64
    }

    // fchownat: an id of 0xffffffff (-1) leaves that id as it is. With AT_EMPTY_PATH an empty path names the descriptor dirfd.
    fn chownat(&mut self, dirfd: i64, path_addr: u64, uid: u64, gid: u64, flags: u64) -> i64 {
        if flags & !(AT_SYMLINK_NOFOLLOW | AT_EMPTY_PATH) != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if !self.takes("fchownat", "flags", flags) {
            return 0;
        }
        let Some(first) = self.mem.read_u8(path_addr) else { return err(ARMU_ERRNO_EFAULT) };
        let empty = first == 0 && flags & AT_EMPTY_PATH != 0;
        // A descriptor of a link itself has no file open on the host: its path names it, and the link is not followed.
        let link = self.file(dirfd as u64).filter(|f| empty && f.link).map(|f| f.path());
        if empty && dirfd as i32 != AT_FDCWD && link.is_none() {
            return self.fchown(dirfd as u64, uid, gid);
        }
        let flags = if link.is_some() { flags | AT_SYMLINK_NOFOLLOW } else { flags };
        // The working directory, which AT_FDCWD names, is the file of an empty path.
        let named = match link {
            Some(path) => Ok(path),
            None if empty => self.cwd.named().ok_or(err(ARMU_ERRNO_ENOENT)),
            None => self.resolve_following(dirfd, path_addr, flags & AT_SYMLINK_NOFOLLOW == 0),
        };
        match named {
            Ok(path) => {
                let before = self.stat_of(&path, flags & AT_SYMLINK_NOFOLLOW == 0);
                if let Some(s) = &before {
                    if let Err(e) = self.may_chown(s, uid as u32, gid as u32) {
                        return e;
                    }
                }
                let r = self.h.chown(&path, if flags & AT_SYMLINK_NOFOLLOW != 0 { ARMU_HOST_AT_SYMLINK_NOFOLLOW } else { 0 }, uid as u32, gid as u32);
                if let Some(mode) = before.filter(|_| r >= 0).and_then(Self::without_setid) {
                    self.h.chmod(&path, 0, mode);
                }
                r as i64
            }
            Err(e) => e,
        }
    }

    // The mode that a file of mode `s` has after a change of owner (chown_common), when it is not the same: the set-user-id bit goes, and the set-group-id
    // bit with it when the group may execute the file (else the bit means mandatory locking, which stays). A directory keeps both. Whoever changes the owner,
    // also to the same owner, and a call that changes nothing.
    fn without_setid(s: ArmuHostStat) -> Option<u32> {
        let mode = s.mode & 0o7777;
        let kept = if s.mode & 0o170000 == 0o040000 { mode } else { mode & !0o4000 & !(if mode & 0o010 != 0 { 0o2000 } else { 0 }) };
        (kept != mode).then_some(kept)
    }

    // symlinkat: the target is kept as the guest wrote it, a path that need not exist.
    fn symlinkat(&mut self, target_addr: u64, dirfd: i64, path_addr: u64) -> i64 {
        let target = match self.string(target_addr) {
            Ok(t) => t,
            Err(e) => return e,
        };
        if target.is_empty() {
            return err(ARMU_ERRNO_ENOENT);
        }
        match self.resolve_entry(dirfd, path_addr) {
            Ok((path, tail)) => {
                if let Some(e) = self.create_refusal(&path, tail) {
                    return e;
                }
                if let Err(e) = self.may_create(&path, false) {
                    return e;
                }
                let born = self.birth(&path);
                let r = self.h.symlink(&target, &path);
                if r >= 0 && !born.plain() && !self.own_new_path(&path, &born, None) {
                    return 0;
                }
                r as i64
            }
            Err(e) => e,
        }
    }

    // The path a symbolic link at path leads to, as the last link in a chain of at most 40 (or path itself when it is none).
    pub(crate) fn follow_last(&self, path: &[u8]) -> Result<Vec<u8>, i64> {
        let mut p = path.to_vec();
        for _ in 0..40 {
            let mut s = ArmuHostStat::default();
            let r = self.lstat_path(&p, &mut s);
            if r < 0 {
                return Err(r as i64);
            }
            if s.mode & 0o170000 != 0o120000 {
                return Ok(p);
            }
            let mut target = vec![0u8; PATH_MAX as usize];
            let n = self.readlink_path(&p, &mut target);
            if n < 0 {
                return Err(n as i64);
            }
            target.truncate(n as usize);
            let mut joined = Vec::new();
            if target.first() != Some(&b'/') {
                joined.extend_from_slice(p.get(..p.iter().rposition(|&c| c == b'/').unwrap_or(0)).unwrap_or_default());
                joined.push(b'/');
            }
            joined.extend_from_slice(&target);
            let cut = joined.iter().rposition(|&c| c == b'/').unwrap_or(0);
            let last = joined.get(cut + 1..).unwrap_or_default().to_vec();
            if last.is_empty() || last == b"." || last == b".." {
                return self.canonical(&joined);
            }
            p = self.canonical(joined.get(..cut).unwrap_or_default())?;
            p.push(b'/');
            p.extend_from_slice(&last);
        }
        Err(err(ARMU_ERRNO_ELOOP))
    }

    // linkat: a second name for a file. A symbolic link is not followed unless AT_SYMLINK_FOLLOW says so.
    fn linkat(&mut self, from_fd: i64, from_addr: u64, to_fd: i64, to_addr: u64, flags: u64) -> i64 {
        if flags & !(AT_SYMLINK_FOLLOW | AT_EMPTY_PATH) != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if !self.takes("linkat", "flags", flags) {
            return 0;
        }
        let from = match self.resolve(from_fd, from_addr) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let from = if flags & AT_SYMLINK_FOLLOW != 0 {
            // A process without the privilege walks the link with the search permission of every directory checked.
            let followed = if self.searches_all() { self.follow_last(&from) } else { self.follow_end(&from) };
            match followed {
                Ok(p) => p,
                Err(e) => return e,
            }
        } else {
            from
        };
        // The source is looked up first: what is wrong with it is the answer, whatever the new name is.
        let mut source = ArmuHostStat::default();
        let r = self.h.stat(&from, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut source);
        if r < 0 {
            return r as i64;
        }
        let (to, to_tail) = match self.resolve_entry(to_fd, to_addr) {
            Ok(p) => p,
            Err(e) => return e,
        };
        if let Some(e) = self.create_refusal(&to, to_tail) {
            return e;
        }
        if let Err(e) = self.may_create(&to, false) {
            return e;
        }
        // The new name of the file of a socket is a name of the socket too: a restore finds the file by it (calls/sockets_state.rs, add_link).
        let mut named = ArmuHostStat::default();
        let socket = self.h.state().sockets.try_borrow().is_ok_and(|g| g.has_paths())
            && self.h.stat(&from, ARMU_HOST_AT_SYMLINK_NOFOLLOW, &mut named) >= 0
            && self.names_socket(&named);
        let cost = if socket { crate::syscall::calls::sockets_state::Global::name_cost(&to) } else { 0 };
        if cost != 0 && !self.charge(cost) {
            return err(ARMU_ERRNO_ENOMEM);
        }
        let r = self.h.link(&from, &to) as i64;
        let kept = r == 0 && socket && self.h.state().sockets.try_borrow_mut().is_ok_and(|mut g| g.add_link(named.ino, to.clone()));
        if !kept && cost != 0 {
            self.h.state().release(cost);
        }
        if r == err(ARMU_ERRNO_ENOSYS) {
            // The host has no link (a null entry of its table), or its file system would name the target of a link, not the link: a wrong answer the guest
            // could not tell from a right one.
            return self.stop(ARMU_STOP_UNIMPLEMENTED, "unimplemented link (the host has no link, or cannot name a symbolic link itself)");
        }
        r
    }

    // ftruncate: the size of the file of a descriptor opened for writing. The position does not move.
    fn ftruncate(&mut self, fd: u64, length: i64) -> i64 {
        if length < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(f) = self.data_file(fd) else { return err(ARMU_ERRNO_EBADF) };
        if let Some(kind) = f.special.as_ref().and_then(|s| s.kind()) {
            return kind.truncate(self, &f, length);
        }
        if f.pipe.is_some() || f.special.is_some() || f.dir || f.status.get() & 3 == 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let hfd = f.handle();
        if hfd < 0 {
            return hfd as i64;
        }
        let r = self.h.ftruncate(hfd, length);
        if r >= 0 {
            self.file_changed(crate::shared_file::key(&f), 0, 0);
        }
        r as i64
    }

    // truncate: the same by name, through a descriptor of its own that the call closes.
    fn truncate(&mut self, path_addr: u64, length: i64) -> i64 {
        if length < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let path = match self.resolve_following(AT_FDCWD as i64, path_addr, true) {
            Ok(p) => p,
            Err(e) => return e,
        };
        if self.stat_of(&path, true).is_some_and(|s| s.mode & 0o170000 != 0o040000 && !self.permits_fs(&s, 2)) {
            return err(ARMU_ERRNO_EACCES);
        }
        if self.runs(&path, true) {
            return err(ETXTBSY);
        }
        // The call is made again after a fetch: the fd it was asked with is used again, as execve's read of the program does (proc.rs).
        let (fetch, epoch) = (&self.h.state().source.fetch, self.h.state().epoch.get());
        let hfd = match fetch.take_held(&path, epoch) {
            Some(hfd) => hfd,
            None => self.h.open(&path, ARMU_HOST_O_WRONLY, 0),
        };
        if hfd < 0 {
            return hfd as i64;
        }
        let r = self.h.ftruncate(hfd, length);
        if r == crate::fetch::AGAIN {
            // The contents are not at hand and nothing was done: the fd stays open for the embedder to look the request up by it.
            fetch.file_range(0, length as u64, Some(&path));
            if let Some((old, _)) = fetch.hold(hfd, epoch, &path).filter(|&(_, at)| at == epoch) {
                self.h.close(old);
            }
            return r as i64;
        }
        let mut s = ArmuHostStat::default();
        if r >= 0 && !self.h.state().files.borrow().is_empty() && self.h.fstat(hfd, &mut s) >= 0 {
            self.file_changed(crate::shared_file::key_of(s.ino, s.file_identity), 0, 0);
        }
        self.h.close(hfd);
        r as i64
    }

    // faccessat: whether the file may be read, written or executed by the process, as the mode, the owner and the groups of the file say. access(2) walks
    // the path and tests with the real ids (identity_state::as_real), AT_EACCESS with the file-system ids, which a kernel checks files by; the root of either
    // passes the read and write tests whatever the bits say, and the execute test when any bit allows it.
    fn faccessat(&mut self, dirfd: i64, path_addr: u64, mode: u64, flags: u64) -> i64 {
        if mode & !7 != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if !self.takes("faccessat2", "flags", flags) {
            return 0;
        }
        if flags & 0x200 != 0 {
            self.access_path(dirfd, path_addr, mode as u32, flags)
        } else {
            as_real(self, |p| p.access_path(dirfd, path_addr, mode as u32, flags))
        }
    }

    fn access_path(&mut self, dirfd: i64, path_addr: u64, want: u32, flags: u64) -> i64 {
        let path = match self.resolve_following(dirfd, path_addr, flags & AT_SYMLINK_NOFOLLOW == 0) {
            Ok(p) => p,
            Err(e) => return e,
        };
        let mut s = ArmuHostStat::default();
        let r = self.stat_path(&path, if flags & AT_SYMLINK_NOFOLLOW != 0 { ARMU_HOST_AT_SYMLINK_NOFOLLOW } else { 0 }, &mut s);
        if r < 0 {
            return r as i64;
        }
        if self.permits_fs(&s, want) {
            0
        } else {
            err(ARMU_ERRNO_EACCES)
        }
    }

    // nanosleep and clock_nanosleep: the thread is parked until the deadline, so the other threads run meanwhile. rem is where a relative sleep that
    // a handler interrupts reports the time left, or 0.
    fn sleep_until(&mut self, clock_id: u64, flags: u64, req: u64, rem: u64) -> i64 {
        let clock_id = match self::clock_id(clock_id) {
            ClockId::None => return err(ARMU_ERRNO_EINVAL),
            // A sleep on a clock of CPU time: the same limit as for the two ids of the table (the row of clock_nanosleep).
            ClockId::Cpu { per_thread, .. } => 2 + per_thread as u64,
            ClockId::Table(id) => id,
        };
        // The kernel sleeps on the clocks of its timers. The clock of the CPU time of a thread and the raw and coarse clocks are none of them: the pinned kernel
        // answers EOPNOTSUPP (tests/e2e/linux/async_events.c).
        if matches!(clock_id, 3..=6) {
            return err(ARMU_ERRNO_EOPNOTSUPP);
        }
        if !self.takes("clock_nanosleep", "clock", clock_id) || !self.takes("clock_nanosleep", "flags", flags) {
            return 0;
        }
        let mut ns = match self.timespec(req) {
            Ok(ns) => ns,
            Err(e) => return e,
        };
        let wall = (flags & TIMER_ABSTIME != 0 && clock_id == 0).then_some(ns);
        if flags & TIMER_ABSTIME != 0 {
            let now = self.h.clock(if clock_id == 0 { ARMU_HOST_CLOCK_REALTIME } else { ARMU_HOST_CLOCK_MONOTONIC });
            if now < 0 {
                return now;
            }
            ns = ns.saturating_sub(now);
        }
        if ns <= 0 {
            return 0;
        }
        let now = self.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
        if now < 0 {
            return now;
        }
        let r = self.wait_for(Wait::Sleep { rem: if flags & TIMER_ABSTIME != 0 { 0 } else { rem } }, Some(now.saturating_add(ns)));
        self.th.wall = wall;
        r
    }

    fn sysinfo(&mut self, addr: u64) -> i64 {
        let up = self.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
        if up < 0 {
            return up;
        }
        let up = up.saturating_sub(self.h.state().start_ns.get()).max(0); // since the run began, as /proc/uptime
        let threads: usize = self.processes().map(|p| p.threads()).sum();
        let mut k = [0u8; 112]; // struct sysinfo of a 64-bit kernel
        put_u64(&mut k, 0, up as u64 / 1_000_000_000); // uptime
        put_u64(&mut k, 32, self.size); // totalram
        put_u64(&mut k, 40, self.mem.free_bytes()); // freeram: the pages of the process's memory that nothing holds
        put_u64(&mut k, 80, threads as u64); // procs (16 bits at byte 80)
        put_u64(&mut k, 104, 1); // mem_unit (32 bits at byte 104)
        if crate::abi!(self, self.put(addr, &crate::a32::layout::sysinfo(&k)), self.put(addr, &k)).is_some() {
            0
        } else {
            err(ARMU_ERRNO_EFAULT)
        }
    }

    // sched_getaffinity: the processors of the configuration, at most 64, which a kernel answers with a mask of one word.
    fn sched_getaffinity(&mut self, pid: u64, size: u64, mask: u64) -> i64 {
        if pid != 0 && pid != self.pid as u64 && pid != self.th.tid as u64 {
            return self.limit("sched_getaffinity", "of another process", "");
        }
        let processors = u64::from(self.h.state().processors.get().clamp(1, 64));
        // The mask is counted in the words of the guest: a 32-bit one takes a multiple of four bytes, and a kernel writes at most one word of 64 bits.
        if !size.is_multiple_of(crate::abi!(self, 4u64, 8u64)) || size.saturating_mul(8) < processors {
            return err(ARMU_ERRNO_EINVAL);
        }
        let n = size.min(8);
        if self.put(mask, &(u64::MAX >> (64 - processors)).to_le_bytes()[..n as usize]).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        n as i64
    }

    // Changes the capability sets as change says, which is false for a change a kernel does not permit.
    fn change_caps(&mut self, change: impl FnOnce(&mut Caps) -> bool) -> i64 {
        let mut sets = caps(self);
        if !change(&mut sets) {
            return err(ARMU_ERRNO_EPERM);
        }
        self.identity.caps = Some(sets);
        0
    }

    // prctl: the no_new_privs bit only ever goes from 0 to 1, and exec keeps it.
    fn prctl(&mut self, option: u64, a: [u64; 4]) -> i64 {
        // The default timer slack of a kernel, 50 us.
        const TIMER_SLACK: u64 = 50_000;
        let einval = err(ARMU_ERRNO_EINVAL);
        match option as i32 {
            // PR_SET_PDEATHSIG and PR_GET_PDEATHSIG, of the calling thread.
            1 if a[0] <= 64 => {
                self.th.pdeathsig = a[0] as u8;
                0
            }
            2 => {
                let sig = u32::from(self.th.pdeathsig).to_le_bytes();
                self.put(a[0], &sig).map_or(err(ARMU_ERRNO_EFAULT), |()| 0)
            }
            3 => !self.identity.undumpable as i64,
            4 if a[0] <= 1 => {
                self.identity.undumpable = a[0] == 0;
                0
            }
            7 => i64::from(caps(self).securebits & SECBIT_KEEP_CAPS != 0),
            8 if a[0] <= 1 => self.change_caps(|sets| sets.set_keep_caps(a[0] != 0)),
            27 => i64::from(caps(self).securebits),
            28 => self.change_caps(|sets| sets.set_securebits(a[0])),
            38 if a[0] == 1 && a[1..].iter().all(|&v| v == 0) => {
                self.no_new_privs = true;
                0
            }
            39 if a.iter().all(|&v| v == 0) => self.no_new_privs as i64,
            // The bounding set starts with every capability up to the last one of the pinned kernel: libcap probes the numbers until the kernel refuses one.
            23 if a[0] <= CAP_LAST_CAP => (caps(self).bounding >> a[0] & 1) as i64,
            24 if !capable(self, CAP_SETPCAP) => err(ARMU_ERRNO_EPERM),
            24 if a[0] <= CAP_LAST_CAP => self.change_caps(|sets| {
                sets.bounding &= !(1 << a[0]);
                true
            }),
            47 => match a[0] {
                4 if a[1..].iter().all(|&v| v == 0) => self.change_caps(|sets| {
                    sets.ambient = 0;
                    true
                }),
                1 if a[1] <= CAP_LAST_CAP && a[2] == 0 && a[3] == 0 => (caps(self).ambient >> a[1] & 1) as i64,
                2 if a[1] <= CAP_LAST_CAP && a[2] == 0 && a[3] == 0 => self.change_caps(|sets| sets.raise_ambient(a[1])),
                3 if a[1] <= CAP_LAST_CAP && a[2] == 0 && a[3] == 0 => self.change_caps(|sets| {
                    sets.ambient &= !(1 << a[1]);
                    true
                }),
                _ => einval,
            },
            29 => {
                self.identity.timer_slack = (a[0] as i64 > 0).then_some(a[0]);
                0
            }
            30 => self.identity.timer_slack.unwrap_or(TIMER_SLACK) as i64,
            36 => {
                self.identity.subreaper = a[0] != 0;
                0
            }
            37 => {
                if self.put(a[0], &(self.identity.subreaper as u32).to_le_bytes()).is_some() {
                    0
                } else {
                    err(ARMU_ERRNO_EFAULT)
                }
            }
            // PR_SET_PTRACER of Yama, whatever process it names: no process of the run can be traced.
            0x5961_6d61 => 0,
            // The name of the thread: at most 15 bytes of the string, and the 16 bytes of the field as they are.
            15 => {
                let mut name = [0u8; 16];
                for (i, slot) in name.iter_mut().enumerate().take(15) {
                    match a[0].checked_add(i as u64).and_then(|at| self.mem.read_u8(at)) {
                        Some(0) => break,
                        Some(c) => *slot = c,
                        None => return err(ARMU_ERRNO_EFAULT),
                    }
                }
                self.th.comm = name;
                0
            }
            16 => {
                let name = self.th.comm;
                if self.put(a[0], &name).is_none() {
                    return err(ARMU_ERRNO_EFAULT);
                }
                0
            }
            41 if a[1..].iter().all(|&v| v == 0) => {
                self.thp_disable = a[0] != 0;
                0
            }
            42 if a.iter().all(|&v| v == 0) => self.thp_disable as i64,
            // Every other option, and a value an option does not take, is what a kernel built without the feature answers: names of anonymous
            // memory (PR_SET_VMA), seccomp and MDWE among them.
            _ => einval,
        }
    }

    // capget: the sets of a process, which a kernel keeps for each thread. live is the ids a query can name, with the sets of their processes.
    pub(crate) fn capget(&mut self, header: u64, data: u64, live: &[(i64, [u64; 3])]) -> i64 {
        let (Some(version), Some(pid)) = (self.mem.read_u32(header), header.checked_add(4).and_then(|at| self.mem.read_u32(at))) else {
            return err(ARMU_ERRNO_EFAULT);
        };
        let groups = match version {
            CAP_V1 => 1,
            CAP_V2 | CAP_V3 => 2,
            _ => {
                // The kernel names the version it prefers, and answers EINVAL to a call that asks for data.
                if self.put(header, &CAP_V3.to_le_bytes()).is_none() {
                    return err(ARMU_ERRNO_EFAULT);
                }
                return if data == 0 { 0 } else { err(ARMU_ERRNO_EINVAL) };
            }
        };
        let pid = pid as i32;
        if pid < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let sets = if pid == 0 { Some(calls::identity_state::capabilities(self)) } else { live.iter().find(|l| l.0 == pid as i64).map(|l| l.1) };
        let Some(sets) = sets else { return err(ESRCH) };
        if data == 0 {
            return 0;
        }
        // Per group the effective, permitted and inheritable sets: the low 32 capabilities, then the ones up to CAP_LAST_CAP.
        let mut out = [0u8; 24];
        for (at, set) in [0, 4, 8].into_iter().zip(sets) {
            put_u32(&mut out, at, set as u32);
            put_u32(&mut out, at + 12, (set >> 32) as u32);
        }
        match out.get(..12 * groups) {
            Some(bytes) if self.put(data, bytes).is_some() => 0,
            _ => err(ARMU_ERRNO_EFAULT),
        }
    }

    // capset: of the calling thread alone.
    pub(crate) fn capset(&mut self, header: u64, data: u64) -> i64 {
        let (Some(version), Some(pid)) = (self.mem.read_u32(header), header.checked_add(4).and_then(|at| self.mem.read_u32(at))) else {
            return err(ARMU_ERRNO_EFAULT);
        };
        let groups = match version {
            CAP_V1 => 1,
            CAP_V2 | CAP_V3 => 2,
            _ => {
                let _ = self.put(header, &CAP_V3.to_le_bytes());
                return err(ARMU_ERRNO_EINVAL);
            }
        };
        if pid != 0 && pid as i64 != self.th.tid {
            return err(ARMU_ERRNO_EPERM);
        }
        let Some(raw) = self.mem.read_vec(data, 12 * groups) else { return err(ARMU_ERRNO_EFAULT) };
        let mut sets = [0u64; 3];
        for (i, c) in raw.as_slice().as_chunks::<12>().0.iter().enumerate() {
            for (set, at) in sets.iter_mut().zip([0, 4, 8]) {
                *set |= u64::from(u32::from_le_bytes([c[at], c[at + 1], c[at + 2], c[at + 3]])) << (32 * i);
            }
        }
        let [effective, permitted, inheritable] = sets;
        self.change_caps(|held| held.set(effective, permitted, inheritable))
    }

    // Whether the layer takes the value v of the argument arg of a call, as the row of the call says. If not, the run stops and names what was asked.
    pub(crate) fn takes(&mut self, call: &str, arg: &str, v: u64) -> bool {
        let refused = match table::arg(call, arg) {
            Some(a) => a.refuse(call, v),
            None => Some(format!("unimplemented {} {} (an argument the call table does not list)", call, arg)),
        };
        match refused {
            Some(why) => {
                self.stop(ARMU_STOP_UNIMPLEMENTED, &why);
                false
            }
            None => true,
        }
    }

    // Stops the run at one of the limits the row of a call lists. Returns 0 so that a system call can return it.
    pub(crate) fn limit(&mut self, call: &str, text: &str, detail: &str) -> i64 {
        self.stop(ARMU_STOP_UNIMPLEMENTED, &table::limit(call, text, detail))
    }

    pub(crate) fn dispatch<#[cfg(feature = "aarch32")] const ARM: bool>(&mut self, nr: u64, a: [u64; 6]) -> i64 {
        match crate::arm_only!(if ARM { self.th.call.and_then(|c| c.row.map(|row| row.name)) } else { syscall_name(nr) }, syscall_name(nr)) {
            Some(name) => match crate::arm_only!(if ARM { self.th.call.and_then(|c| c.row) } else { table::call(name) }, table::call(name)) {
                Some(&Call { class: Class::OutOfScope { errno } | Class::Todo { errno }, .. }) => err(errno),
                Some(call) => {
                    let brk_was = self.brk;
                    // The descriptors a call reads from or writes to. What the guest does to one may change what its file is ready for where the
                    // layer is told of no change (events::wakes): the call is counted, once (a call that waited and runs again is the same call).
                    // A pipe counts its own wake-ups, after the call moved its bytes.
                    let fds: &[usize] = match name {
                        "read" | "readv" | "write" | "writev" | "recvfrom" | "recvmsg" | "recvmmsg" | "sendto" | "sendmsg" | "sendmmsg"
                        | "accept" | "accept4" | "connect" | "shutdown" | "vmsplice" => &[0],
                        "sendfile" | "tee" => &[0, 1],
                        "splice" => &[0, 2],
                        _ => &[],
                    };
                    let used: Vec<Rc<File>> = fds.iter().filter_map(|&i| a.get(i).and_then(|&fd| self.file(fd)).cloned()).collect();
                    if !self.th.resumed {
                        for f in &used {
                            f.touched.set(f.touched.get().wrapping_add(1));
                        }
                    }
                    let again = self.th.resumed;
                    let at = if self.h.state().profile_period.get() != 0 { Some(self.profile_at()) } else { None };
                    let r = (call.run)(self, a);
                    if let Some(at) = &at {
                        self.profile_call(at, name, again);
                    }
                    for pipe in used.iter().filter_map(|f| f.pipe.as_ref()) {
                        pipe.note();
                    }
                    if self.mem.recording() {
                        let ok = !(-4095..0).contains(&r);
                        let call_kind = match name {
                            "mmap" if ok => Some((crate::touch::KIND_MMAP, a[1])),
                            "brk" => Some((crate::touch::KIND_BRK, (r as u64).saturating_sub(brk_was))),
                            "mremap" if ok => Some((crate::touch::KIND_MREMAP, a[2].saturating_sub(a[1]))),
                            _ => None,
                        };
                        self.record_touches(crate::touch::KIND_CALL, call_kind);
                    }
                    // A file that a restore opened again is not the one the guest had: what the call returned is not an answer.
                    if let Some(reason) = self.h.state().stale.take() {
                        return self.stop(ARMU_STOP_UNIMPLEMENTED, reason);
                    }
                    r
                }
                None => self.stop(ARMU_STOP_UNIMPLEMENTED, &format!("unimplemented system call {} ({})", name, nr)),
            },
            None => err(ARMU_ERRNO_ENOSYS), // a number no call has
        }
    }
}

const fn bits(name: &'static str, radix: u8, done: &'static [(&'static str, u64)], stop: &'static [(&'static str, u64)]) -> Arg {
    Arg { name, bits: true, radix, done, stop }
}
const fn value(name: &'static str, radix: u8, done: &'static [(&'static str, u64)], stop: &'static [(&'static str, u64)]) -> Arg {
    Arg { name, bits: false, radix, done, stop }
}
const fn call(
    name: &'static str,
    host: &'static str,
    args: &'static [Arg],
    limits: &'static [&'static str],
    run: fn(&mut Proc, [u64; 6]) -> i64,
) -> Call {
    Call { class: Class::Done, name, host, args, limits, names: crate::fetch::named(name), run }
}
fn enosys(_: &mut Proc, _: [u64; 6]) -> i64 {
    err(ARMU_ERRNO_ENOSYS)
}
// The rows of the calls the layer does not implement carry no handler: the dispatcher answers them from the class.
const fn absent(name: &'static str, major: u8, minor: u8) -> Call {
    Call { class: Class::Absent { since: (major, minor) }, name, host: "", args: &[], limits: &[], names: &[], run: enosys }
}
const fn out_of_scope(name: &'static str, errno: i32) -> Call {
    Call { class: Class::OutOfScope { errno }, name, host: "", args: &[], limits: &[], names: &[], run: enosys }
}
const fn todo(name: &'static str, errno: i32) -> Call {
    Call { class: Class::Todo { errno }, name, host: "", args: &[], limits: &[], names: &[], run: enosys }
}

// The root of a tree the layer answers itself, which no call removes or moves.
fn tree_root(path: &[u8]) -> bool {
    path == b"/proc" || path == b"/sys"
}

// One name of a path that a walk goes through (walk_from).
struct Step {
    part: Vec<u8>,
    kind: Kind,
    check: bool, // whether the search permission of the directory the name is looked up in is asked
}
// What a walk does with a name: looks it up and goes through it (Middle), appends it as the call's own (Last: the last name of a path, which the host follows
// or not as the call says), or appends it unless it is a symbolic link, which it follows (Followed: the last name of a call that follows).
#[derive(PartialEq, Clone, Copy)]
enum Kind {
    Middle,
    Last,
    Followed,
}

// How a guest path ends (path_resolution(7)): in a name, in a slash after a name (which asks for a directory), in "." or "..", or at the root.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Tail {
    Name,
    Slash,
    Dot,
    DotDot,
    Root,
}
// The kinds of call that name an entry to take away: unlink, rmdir and the two ends of rename.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Entry {
    Unlink,
    Remove,
    Move,
}
pub(crate) fn tail_of(rel: &[u8]) -> Tail {
    let kept = rel.iter().rposition(|&c| c != b'/').map_or(0, |i| i + 1);
    let Some(trimmed) = rel.get(..kept) else { return Tail::Name };
    if trimmed.is_empty() {
        return Tail::Root;
    }
    match trimmed.rsplit(|&c| c == b'/').next() {
        Some(b".") => Tail::Dot,
        Some(b"..") => Tail::DotDot,
        _ if kept < rel.len() => Tail::Slash,
        _ => Tail::Name,
    }
}

// One record of getdents64 at out[*pos..]: linux_dirent64 (d_ino (8), d_off (8), d_reclen (2), d_type (1), d_name with its NUL, padded to a multiple
// of 8), or with old linux_dirent (d_ino (4), d_off (4), d_reclen (2), d_name with its NUL, and d_type in the last byte, padded to a multiple of 4).
// False when it does not fit.
pub(crate) fn record(f: &File, out: &mut [u8], pos: &mut usize, old: bool, ino: u64, kind: u8, name: &[u8]) -> bool {
    let reclen = if old { (10 + name.len() + 2 + 3) & !3 } else { (19 + name.len() + 1 + 7) & !7 };
    let Some(rec) = pos.checked_add(reclen).and_then(|e| out.get_mut(*pos..e)) else { return false };
    let cookie = f.cookie.get().wrapping_add(1);
    f.cookie.set(cookie);
    rec.fill(0);
    let mut put = |at: usize, d: &[u8]| {
        if let Some(x) = rec.get_mut(at..at + d.len()) {
            x.copy_from_slice(d);
        }
    };
    if old {
        put(0, &(ino as u32).to_le_bytes());
        put(4, &(cookie as u32).to_le_bytes());
        put(8, &(reclen as u16).to_le_bytes());
        put(10, name);
        put(reclen - 1, &[kind]);
    } else {
        put(0, &ino.to_le_bytes());
        put(8, &cookie.to_le_bytes());
        put(16, &(reclen as u16).to_le_bytes());
        put(18, &[kind]);
        put(19, name);
    }
    *pos += reclen;
    true
}

// Whether two host files are one file: the same inode, or without one the same path. A stream the host redirected has neither, and is no other file's twin.
fn same_file(a: &File, b: &File) -> bool {
    if a.ino != 0 && b.ino != 0 {
        return a.ino == b.ino;
    }
    a.reopen && b.reopen && a.path() == b.path()
}

// What names a file for the record locks: its inode number, or without one its path (lock.rs).
fn lock_key(f: &File) -> Key {
    if f.ino != 0 {
        (f.ino, Vec::new())
    } else {
        (0, f.path())
    }
}

// The clocks clock_nanosleep tells apart (include/uapi/linux/time.h values).
const CLOCKS: &[(&str, u64)] = &[("CLOCK_REALTIME", 0), ("CLOCK_MONOTONIC", 1), ("CLOCK_BOOTTIME", 7)];
// The clocks clock_gettime tells apart: those above and the two that count the time a process or a thread ran.
const READ_CLOCKS: &[(&str, u64)] = &[
    ("CLOCK_REALTIME", 0),
    ("CLOCK_MONOTONIC", 1),
    ("CLOCK_PROCESS_CPUTIME_ID", 2),
    ("CLOCK_THREAD_CPUTIME_ID", 3),
    ("CLOCK_MONOTONIC_RAW", 4),
    ("CLOCK_REALTIME_COARSE", 5),
    ("CLOCK_MONOTONIC_COARSE", 6),
    ("CLOCK_BOOTTIME", 7),
];
const OTHER_CLOCKS: &[(&str, u64)] = &[("CLOCK_PROCESS_CPUTIME_ID", 2), ("CLOCK_REALTIME_ALARM", 8), ("CLOCK_BOOTTIME_ALARM", 9), ("CLOCK_TAI", 11)];
const AT_NOFOLLOW: &[(&str, u64)] = &[("AT_SYMLINK_NOFOLLOW", AT_SYMLINK_NOFOLLOW)];
// The flags of preadv2 and pwritev2 (the pwritev2 row is the same shape). RWF_HIPRI asks for nothing here, and RWF_DSYNC and RWF_SYNC for no more
// than fsync does.
const RWF: Arg =
    bits("flags", 16, &[("RWF_HIPRI", 1), ("RWF_DSYNC", 2), ("RWF_SYNC", 4), ("RWF_NOAPPEND", 0x20)], &[("RWF_NOWAIT", 8), ("RWF_APPEND", 0x10)]);
const IDS: fn(&mut Proc, [u64; 6]) -> i64 = |p, _| p.uid as i64;

// The highest or lowest priority of a policy: the real-time policies 1 and 2 have 1 to 99 and the others 0 (SCHED_OTHER 0, BATCH 3, IDLE 5, DEADLINE 6,
// EXT 7). A policy that does not exist is EINVAL.
fn sched_priority(policy: u64, real_time: i64) -> i64 {
    match policy as i32 {
        1 | 2 => real_time,
        0 | 3 | 5..=7 => 0,
        _ => err(ARMU_ERRNO_EINVAL),
    }
}

fn sign(v: u64) -> i64 {
    v as i64
}
// A call that concerns other processes: ArmuLinux::kernel answers it (proc.rs).
macro_rules! kernel {
    ($name:literal) => {
        |p, _| {
            p.after = After::Kernel($name);
            0
        }
    };
}

// The system calls the layer handles, one row each: the name, the host functions the call reaches, the flags and values it tells apart, its other
// limits, and the handler. A system call of the pinned table without a row stops the run by name. The rows are in calls/, one file per group.
#[path = "calls/mod.rs"]
pub(crate) mod calls;
pub(crate) static CALLS: &[Call] = &calls::ALL;

#[cfg(feature = "aarch32")]
impl Proc {
    fn arm_truncation(&self, flags: u64, path: &[u8], worst: u64) -> Option<i64> {
        if self.mem.is_arm()
            && flags & (O_TRUNC | O_LARGEFILE | O_DIRECTORY) == O_TRUNC
            && flags & (O_CREAT | O_EXCL) != O_CREAT | O_EXCL
            && self.stat_of(path, flags & O_NOFOLLOW == 0).is_some_and(|s| crate::a32::calls::large_regular(&s))
        {
            self.h.state().release(worst);
            return Some(err(ARMU_ERRNO_EOVERFLOW));
        }
        None
    }
    fn large_open(&self, flags: u64, s: &ArmuHostStat) -> bool {
        self.mem.is_arm() && flags & (O_PATH | O_LARGEFILE) == 0 && crate::a32::calls::large_regular(s)
    }
}

macro_rules! largefile {
    ($p:expr,$flags:expr) => {
        crate::abi!($p, $flags & O_LARGEFILE, O_LARGEFILE)
    };
}
use largefile;
#[cfg(feature = "aarch32")]
macro_rules! timeval {
    ($p:expr,$tv:expr,$t:expr) => {
        match $p.put_arm_time($tv, $t) {
            0 => false,
            e => return e,
        }
    };
}
#[cfg(feature = "aarch32")]
use timeval;
