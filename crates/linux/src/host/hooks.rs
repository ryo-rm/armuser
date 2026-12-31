#![forbid(unsafe_code)]

use super::call::Path;
use super::*;
use crate::answer::Halt;
use crate::fetch::{AGAIN, ARMU_HOST_FETCH_FIRST};
use crate::guest::{GuestSpan, GuestSpanMut};
use armuser_linux_logic::open::OpenFlags;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    Errno(Errno),
    FetchFirst,
    Again,
}

impl Failure {
    fn raw(self) -> i32 {
        match self {
            Self::Errno(error) => error.get().wrapping_neg(),
            Self::FetchFirst => ARMU_HOST_FETCH_FIRST,
            Self::Again => AGAIN,
        }
    }

    fn halt(self) -> Halt {
        match self {
            Self::Errno(error) => error.into(),
            Self::Again => Halt::FetchFirst,
            Self::FetchFirst => Halt::from_error(i64::from(ARMU_HOST_FETCH_FIRST)),
        }
    }
}

type Reply = Result<i32, Failure>;

fn split(raw: i64) -> Reply {
    let value = i32::try_from(raw).map_err(|_| Failure::Errno(Errno::EIO))?;
    match value {
        0.. => Ok(value),
        AGAIN => Err(Failure::Again),
        ARMU_HOST_FETCH_FIRST => Err(Failure::FetchFirst),
        _ => Err(Failure::Errno(Errno::from_negated(raw).unwrap_or(Errno::EIO))),
    }
}

fn clamp(reply: Reply, len: usize) -> Reply {
    reply.map(|n| n.min(i32::try_from(len).unwrap_or(i32::MAX)))
}

impl Host {
    // Only seek and clock return a full-width answer.
    fn narrow(r: i64) -> i32 {
        i32::try_from(r).unwrap_or(-ARMU_ERRNO_EIO)
    }

    // Signed adapters used by the callers that still inspect the raw return.
    fn bounded(raw: i64) -> i32 {
        split(raw).unwrap_or_else(Failure::raw)
    }

    // Record the request before returning the retry. The stream position is resolved at replay.
    fn fetched(&self, fd: i32, range: (Option<u64>, u64), reply: Reply) -> Reply {
        if reply != Err(Failure::FetchFirst) {
            return reply;
        }
        let (at, len) = range;
        self.state().source.fetch.file(fd, at.unwrap_or(crate::fetch::AT_POSITION), len);
        Err(Failure::Again)
    }

    fn transferred(&self, fd: i32, len: usize, raw: i64) -> i32 {
        let range = (None, u64::try_from(len).unwrap_or(u64::MAX));
        clamp(self.fetched(fd, range, split(raw)), len).unwrap_or_else(Failure::raw)
    }
    pub fn read(&self, fd: i32, buf: &mut [u8]) -> i32 {
        self.transferred(fd, buf.len(), self.ask(Ask::Read { fd, buf }))
    }
    // read into and write from a span of guest memory, without a copy.
    pub fn read_span(&self, fd: i32, span: &GuestSpanMut) -> i32 {
        self.transferred(fd, span.len(), self.ask(Ask::ReadSpan { fd, span }))
    }
    pub fn write_span(&self, fd: i32, span: &GuestSpan) -> i32 {
        self.transferred(fd, span.len(), self.ask(Ask::WriteSpan { fd, span }))
    }
    pub fn write(&self, fd: i32, buf: &[u8]) -> i32 {
        self.transferred(fd, buf.len(), self.ask(Ask::Write { fd, buf }))
    }
    pub fn seek(&self, fd: i32, offset: i64, whence: i32) -> i64 {
        let r = self.ask(Ask::Seek { fd, offset, whence });
        if r < -4095 {
            Errno::EIO.negated()
        } else {
            r
        }
    }
    pub fn close(&self, fd: i32) -> i32 {
        Self::bounded(self.ask(Ask::Close { fd }))
    }
    pub fn open(&self, path: &[u8], flags: u32, mode: u32) -> i32 {
        Self::bounded(self.ask_path(Path::Open { path, flags, mode }))
    }
    pub fn stat(&self, path: &[u8], flags: u32, out: &mut ArmuHostStat) -> i32 {
        self.stat_reply(path, flags, out).unwrap_or_else(Failure::raw)
    }

    fn stat_reply(&self, path: &[u8], flags: u32, out: &mut ArmuHostStat) -> Reply {
        out.file_identity = 0;
        out.reserved = [0; 3];
        let result = split(self.ask_path(Path::Stat { path, flags, out }));
        out.reserved[2] = 0;
        result
    }
    pub fn fstat(&self, fd: i32, out: &mut ArmuHostStat) -> i32 {
        self.fstat_reply(fd, out).unwrap_or_else(Failure::raw)
    }

    fn fstat_reply(&self, fd: i32, out: &mut ArmuHostStat) -> Reply {
        out.file_identity = 0;
        out.reserved = [0; 3];
        let result = split(self.ask(Ask::Fstat { fd, out }));
        out.reserved[2] = 0;
        result
    }
    pub fn readdir(&self, fd: i32, buf: &mut [u8]) -> i32 {
        clamp(split(self.ask(Ask::Readdir { fd, buf })), buf.len()).unwrap_or_else(Failure::raw)
    }
    // Only successful monotonic readings are adjusted on restore.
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
        self.ask(Ask::Clock { id })
    }
    pub fn random(&self, buf: &mut [u8]) -> i32 {
        Self::narrow(self.ask(Ask::Random { buf }))
    }
    pub fn mkdir(&self, path: &[u8], mode: u32) -> i32 {
        Self::bounded(self.ask_path(Path::Mkdir { path, mode }))
    }
    pub fn unlink(&self, path: &[u8], flags: u32) -> i32 {
        Self::bounded(self.ask_path(Path::Unlink { path, flags }))
    }
    pub fn rename(&self, from: &[u8], to: &[u8]) -> i32 {
        Self::bounded(self.ask_path(Path::Rename { from, to }))
    }
    #[expect(clippy::too_many_arguments, reason = "path dispatch supplies the two time fields separately")]
    pub fn utimens(&self, path: &[u8], flags: u32, atime_ns: i64, mtime_ns: i64) -> i32 {
        Self::bounded(self.ask_path(Path::Utimens { path, flags, atime_ns, mtime_ns }))
    }
    pub fn readlink(&self, path: &[u8], buf: &mut [u8]) -> i32 {
        clamp(split(self.ask_path(Path::Readlink { path, buf })), buf.len()).unwrap_or_else(Failure::raw)
    }
    pub fn sleep(&self, ns: i64) -> i32 {
        Self::narrow(self.ask(Ask::Sleep { ns }))
    }
    pub fn chmod(&self, path: &[u8], flags: u32, mode: u32) -> i32 {
        Self::bounded(self.ask_path(Path::Chmod { path, flags, mode }))
    }
    pub fn fchmod(&self, fd: i32, mode: u32) -> i32 {
        Self::bounded(self.ask(Ask::Fchmod { fd, mode }))
    }
    #[expect(clippy::too_many_arguments, reason = "identity and path dispatch pass separate owner and group ids")]
    pub fn chown(&self, path: &[u8], flags: u32, uid: u32, gid: u32) -> i32 {
        Self::bounded(self.ask_path(Path::Chown { path, flags, uid, gid }))
    }
    pub fn fchown(&self, fd: i32, uid: u32, gid: u32) -> i32 {
        Self::bounded(self.ask(Ask::Fchown { fd, uid, gid }))
    }
    pub fn symlink(&self, target: &[u8], path: &[u8]) -> i32 {
        Self::bounded(self.ask_path(Path::Symlink { target, path }))
    }
    pub fn link(&self, from: &[u8], to: &[u8]) -> i32 {
        Self::bounded(self.ask_path(Path::Link { from, to }))
    }
    pub fn ftruncate(&self, fd: i32, size: i64) -> i32 {
        let range = (Some(0), u64::try_from(size).unwrap_or(0));
        self.fetched(fd, range, split(self.ask(Ask::Ftruncate { fd, size }))).unwrap_or_else(Failure::raw)
    }
    pub fn statfs(&self, path: &[u8], out: &mut ArmuHostStatfs) -> i32 {
        out.reserved = [0; 4];
        Self::bounded(self.ask_path(Path::Statfs { path, out }))
    }
    // The poll events, of those asked, that the stream fd of the host is ready for, with POLLERR and POLLHUP when the host reports them. A host
    // that fails the call is taken as ready, so that the read or the write that follows gets the error.
    pub fn poll(&self, fd: i32, events: u16) -> u16 {
        const ALWAYS: u16 = 8 | 16 | 0x2000; // POLLERR, POLLHUP, POLLRDHUP
        let asked = events & (1 | 4); // POLLIN, POLLOUT: all a host answers for
        let r = self.ask(Ask::Poll { fd, events: asked });
        if r < 0 {
            return asked;
        }
        let ready = u16::try_from(r & i64::from(asked | ALWAYS)).unwrap_or_default();
        if ready & asked != asked {
            self.state().host_wait.set(true);
        }
        ready
    }
    // The ioctl of the host (host.h): a result, or a negated errno, ARMU_HOST_NOT_NOW or ARMU_HOST_FETCH_FIRST as the host answered. A value that is none of
    // those is Err with the number, and the caller stops the run. A table without the function answers ENOTTY, as a file that has no such request does.
    pub fn ioctl(&self, fd: i32, call: &ArmuHostIoctlCall) -> Result<i32, i32> {
        let r = Self::narrow(self.ask(Ask::Ioctl { fd, call }));
        if r >= -4095 || r == crate::fetch::ARMU_HOST_FETCH_FIRST || r == ARMU_HOST_NOT_NOW {
            Ok(r)
        } else {
            Err(r)
        }
    }
    // Whether the host lets the device fd be mapped (host.h): Ok(0) grants, Ok(negated errno) refuses, and Err is an answer that is none of them. A table without the
    // function refuses with ENODEV.
    #[expect(clippy::too_many_arguments, reason = "adapter for the device mapping handler")]
    pub fn mappable(&self, fd: i32, offset: u64, len: u64, prot: u32) -> Result<i32, i32> {
        let r = Self::narrow(self.ask(Ask::Mappable { fd, offset, len, prot }));
        if (-4095..=0).contains(&r) {
            Ok(r)
        } else {
            Err(r)
        }
    }
    pub fn kill(&self, call: &ArmuHostKillCall) -> i32 {
        let r = Self::narrow(self.ask(Ask::Kill { call }));
        if (-4095..=0).contains(&r) {
            r
        } else {
            -ARMU_ERRNO_EIO
        }
    }
    // Whether the table has all three stream functions, which come together (host.h, "Streams").
    pub fn has_streams(&self) -> bool {
        let t = self.t();
        t.connect.is_some() && t.connect_status.is_some() && t.shutdown.is_some()
    }
    // The stream calls. A table without them answers ARMU_ERRNO_ENOSYS, which is also what a host that has the entry and no streams answers.
    pub fn connect(&self, kind: u32, name: &[u8]) -> i32 {
        Self::bounded(self.ask(Ask::Connect { kind, name }))
    }
    // A host that answers "not now" can end the wait of the call that asked.
    pub fn connect_status(&self, fd: i32) -> i32 {
        let r = Self::bounded(self.ask(Ask::ConnectStatus { fd }));
        if r == -ARMU_ERRNO_EAGAIN {
            self.state().host_wait.set(true);
        }
        r
    }
    pub fn shutdown(&self, fd: i32, how: u32) -> i32 {
        Self::bounded(self.ask(Ask::Shutdown { fd, how }))
    }
    // Whether the table has all three datagram functions, which come together (host.h, "Datagrams").
    pub fn has_datagrams(&self) -> bool {
        let t = self.t();
        t.open_datagram.is_some() && t.sendto.is_some() && t.recvfrom.is_some()
    }
    // The datagram calls. A table without them answers ARMU_ERRNO_ENOSYS, which is also what a host that has the entry and no datagrams answers.
    pub fn open_datagram(&self, kind: u32) -> i32 {
        Self::bounded(self.ask(Ask::OpenDatagram { kind }))
    }
    pub fn sendto(&self, fd: i32, name: &[u8], buf: &[u8]) -> i32 {
        Self::bounded(self.ask(Ask::Sendto { fd, name, buf }))
    }
    // The result is the whole length of the datagram, of which the host wrote at most buf.len() bytes: a length no datagram has is cut to the
    // longest one.
    pub fn recvfrom(&self, fd: i32, name: &mut [u8; 18], buf: &mut [u8]) -> i32 {
        Self::bounded(self.ask(Ask::Recvfrom { fd, name, buf })).min(65535)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileKind {
    Regular,
    Directory,
    Symlink,
    Character,
    Other,
}

impl ArmuHostStat {
    pub(crate) fn kind(&self) -> FileKind {
        match self.mode & 0o170000 {
            0o100000 => FileKind::Regular,
            0o040000 => FileKind::Directory,
            0o120000 => FileKind::Symlink,
            0o020000 => FileKind::Character,
            _ => FileKind::Other,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Clock {
    Realtime,
    Monotonic,
}

impl Host {
    pub(crate) fn now(&self, clock: Clock) -> Result<i64, Halt> {
        let ns = self.clock(match clock {
            Clock::Realtime => ARMU_HOST_CLOCK_REALTIME,
            Clock::Monotonic => ARMU_HOST_CLOCK_MONOTONIC,
        });
        if ns < 0 {
            Err(Halt::from_error(ns))
        } else {
            Ok(ns)
        }
    }

    pub(crate) fn open_checked(&self, path: &[u8], flags: OpenFlags, mode: u32) -> Result<(i32, u32), Halt> {
        // The host ABI uses the Linux bit positions for the flags it accepts.
        let mask = ARMU_HOST_O_ACCMODE
            | ARMU_HOST_O_CREAT
            | ARMU_HOST_O_EXCL
            | ARMU_HOST_O_TRUNC
            | ARMU_HOST_O_APPEND
            | ARMU_HOST_O_DIRECTORY
            | ARMU_HOST_O_NOFOLLOW;
        let mut host_flags = flags.bits() & mask;
        if host_flags & ARMU_HOST_O_ACCMODE == ARMU_HOST_O_ACCMODE {
            host_flags = (host_flags & !ARMU_HOST_O_ACCMODE) | ARMU_HOST_O_RDWR;
        }
        let fd = split(self.ask_path(Path::Open { path, flags: host_flags, mode })).map_err(Failure::halt)?;
        Ok((fd, host_flags))
    }

    pub(crate) fn path_stat(&self, path: &[u8], flags: u32) -> Result<ArmuHostStat, Halt> {
        let mut stat = ArmuHostStat::default();
        self.stat_reply(path, flags, &mut stat).map_err(Failure::halt)?;
        Ok(stat)
    }

    pub(crate) fn file_stat(&self, fd: i32) -> Result<ArmuHostStat, Halt> {
        let mut stat = ArmuHostStat::default();
        self.fstat_reply(fd, &mut stat).map_err(Failure::halt)?;
        Ok(stat)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_are_clamped_only_on_success() {
        assert_eq!(clamp(split(9), 4), Ok(4));
        assert_eq!(clamp(split(Errno::EBADF.negated()), 0), Err(Failure::Errno(Errno::EBADF)));
        assert_eq!(split(-4096), Err(Failure::Errno(Errno::EIO)));
        assert_eq!(Host::bounded(-4095), -4095);
    }
    #[test]
    fn retry_and_fetch_are_distinct_from_errno() {
        assert_eq!(split(i64::from(AGAIN)), Err(Failure::Again));
        assert_eq!(split(i64::from(ARMU_HOST_FETCH_FIRST)), Err(Failure::FetchFirst));
        assert!(matches!(Failure::Again.halt(), Halt::FetchFirst));
    }

    #[test]
    fn a_transfer_records_the_missing_bytes_before_retry() {
        let shared = Shared::new(HostState::default());
        let h = shared.host();
        assert_eq!(h.transferred(3, 7, i64::from(AGAIN)), AGAIN);
        assert!(!shared.source.fetch.file_wanted());
        assert_eq!(h.transferred(4, 8, i64::from(ARMU_HOST_FETCH_FIRST)), AGAIN);
        let (file, _) = shared.source.fetch.take_file().unwrap();
        assert_eq!((file.hfd, file.offset, file.size), (4, crate::fetch::AT_POSITION, 8));
    }

    #[test]
    fn stat_clears_host_owned_outputs_even_on_failure() {
        let shared = Shared::new(HostState::default());
        let mut stat = ArmuHostStat { file_identity: 1, reserved: [1; 3], ..Default::default() };
        assert_eq!(shared.host().stat(b"/", 0, &mut stat), -ARMU_ERRNO_ENOSYS);
        assert_eq!(stat.file_identity, 0);
        assert_eq!(stat.reserved, [0; 3]);
    }
}
