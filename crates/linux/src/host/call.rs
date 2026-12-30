use super::*;
use crate::guest::{GuestSpan, GuestSpanMut};

// Spans keep the guest memory guard alive without making a Rust slice over memory shared with workers.
pub(crate) enum Ask<'a> {
    Read { fd: i32, buf: &'a mut [u8] },
    ReadSpan { fd: i32, span: &'a GuestSpanMut<'a> },
    WriteSpan { fd: i32, span: &'a GuestSpan<'a> },
    Write { fd: i32, buf: &'a [u8] },
    Seek { fd: i32, offset: i64, whence: i32 },
    Close { fd: i32 },
    Fstat { fd: i32, out: &'a mut ArmuHostStat },
    Readdir { fd: i32, buf: &'a mut [u8] },
    Clock { id: i32 },
    Random { buf: &'a mut [u8] },
    Sleep { ns: i64 },
    Fchmod { fd: i32, mode: u32 },
    Fchown { fd: i32, uid: u32, gid: u32 },
    Ftruncate { fd: i32, size: i64 },
    Poll { fd: i32, events: u16 },
    Kill { call: &'a ArmuHostKillCall },
    Ioctl { fd: i32, call: &'a ArmuHostIoctlCall },
    Mappable { fd: i32, offset: u64, len: u64, prot: u32 },
    Connect { kind: u32, name: &'a [u8] },
    ConnectStatus { fd: i32 },
    Shutdown { fd: i32, how: u32 },
    OpenDatagram { kind: u32 },
    Sendto { fd: i32, name: &'a [u8], buf: &'a [u8] },
    Recvfrom { fd: i32, name: &'a mut [u8; 18], buf: &'a mut [u8] },
    IoctlRead { proc: &'a crate::Proc, addr: u64, out: &'a mut [u8] },
    IoctlWrite { proc: &'a mut crate::Proc, addr: u64, data: &'a [u8] },
}

pub(super) enum Path<'a> {
    Open { path: &'a [u8], flags: u32, mode: u32 },
    Stat { path: &'a [u8], flags: u32, out: &'a mut ArmuHostStat },
    Mkdir { path: &'a [u8], mode: u32 },
    Unlink { path: &'a [u8], flags: u32 },
    Rename { from: &'a [u8], to: &'a [u8] },
    Utimens { path: &'a [u8], flags: u32, atime_ns: i64, mtime_ns: i64 },
    Readlink { path: &'a [u8], buf: &'a mut [u8] },
    Chmod { path: &'a [u8], flags: u32, mode: u32 },
    Chown { path: &'a [u8], flags: u32, uid: u32, gid: u32 },
    Symlink { target: &'a [u8], path: &'a [u8] },
    Link { from: &'a [u8], to: &'a [u8] },
    Statfs { path: &'a [u8], out: &'a mut ArmuHostStatfs },
}
#[allow(unsafe_code)]
impl Host {
    pub(super) fn t(&self) -> &ArmuHost {
        unsafe { &*self.0 }
    }
    pub fn state(&self) -> &HostState {
        unsafe { &*self.1 }
    }
    pub fn process_exit(&self, event: &ArmuHostProcessExit) {
        let t = self.t();
        if let Some(f) = t.process_exit {
            // The sized event remains valid until the observer returns.
            unsafe { f(t.user, event) }
        }
    }
    pub fn sock_diag(&self, rows: &mut ArmuHostSockRows, emit: ArmuHostSockEmit) -> i32 {
        let t = self.t();
        t.sock_diag.map_or(0, |f| f(t.user, rows.family, rows, emit))
    }
    pub fn job_change(&self, pid: i32, pgid: i32, word: u32) {
        let t = self.t();
        if let Some(f) = t.job_change {
            unsafe { f(t.user, pid, pgid, word) }
        }
    }

    // Keep the raw answer here. The wrappers apply the Linux limits and account for waits and fetches.
    // Each wrapper knows the variant, so inlining removes the dispatch even for the two clocks around a stretch.
    #[inline(always)]
    pub(crate) fn ask(&self, q: Ask<'_>) -> i64 {
        let t = self.t();
        // SAFETY: the table lives with the run. Each pointer covers the length of its borrowed buffer for the duration of the call.
        let r = match q {
            Ask::Read { fd, buf } => t.read.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, fd, buf.as_mut_ptr().cast(), buf.len()) }),
            Ask::ReadSpan { fd, span } => t.read.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, fd, span.raw().0.cast(), span.len()) }),
            Ask::WriteSpan { fd, span } => t.write.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, fd, span.raw().0.cast(), span.len()) }),
            Ask::Write { fd, buf } => t.write.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, fd, buf.as_ptr().cast(), buf.len()) }),
            Ask::Seek { fd, offset, whence } => return t.seek.map_or(Errno::ENOSYS.negated(), |f| unsafe { f(t.user, fd, offset, whence) }),
            Ask::Close { fd } => t.close.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, fd) }),
            Ask::Fstat { fd, out } => t.fstat.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, fd, out) }),
            Ask::Readdir { fd, buf } => t.readdir.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, fd, buf.as_mut_ptr().cast(), buf.len()) }),
            Ask::Clock { id } => return t.clock.map_or(Errno::ENOSYS.negated(), |f| unsafe { f(t.user, id) }),
            Ask::Random { buf } => t.random.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, buf.as_mut_ptr().cast(), buf.len()) }),
            Ask::Sleep { ns } => t.sleep.map_or(-ARMU_ERRNO_EAGAIN, |f| unsafe { f(t.user, ns) }),
            Ask::Fchmod { fd, mode } => t.fchmod.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, fd, mode) }),
            Ask::Fchown { fd, uid, gid } => t.fchown.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, fd, uid, gid) }),
            Ask::Ftruncate { fd, size } => t.ftruncate.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, fd, size) }),
            Ask::Poll { fd, events } => t.poll.map_or(i32::from(events), |f| unsafe { f(t.user, fd, u32::from(events)) }),
            Ask::Kill { call } => t.kill.map_or(-ARMU_ERRNO_ESRCH, |f| unsafe { f(t.user, call) }),
            Ask::Ioctl { fd, call } => t.ioctl.map_or(-ARMU_ERRNO_ENOTTY, |f| unsafe { f(t.user, fd, call) }),
            Ask::Mappable { fd, offset, len, prot } => t.mappable.map_or(-ARMU_ERRNO_ENODEV, |f| unsafe { f(t.user, fd, offset, len, prot) }),
            Ask::Connect { kind, name } => t.connect.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, kind, name.as_ptr(), name.len()) }),
            Ask::ConnectStatus { fd } => t.connect_status.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, fd) }),
            Ask::Shutdown { fd, how } => t.shutdown.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, fd, how) }),
            Ask::OpenDatagram { kind } => t.open_datagram.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, kind) }),
            Ask::Sendto { fd, name, buf } => {
                t.sendto.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, fd, name.as_ptr(), name.len(), buf.as_ptr().cast(), buf.len()) })
            }
            Ask::Recvfrom { fd, name, buf } => {
                t.recvfrom.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, fd, name.as_mut_ptr(), name.len(), buf.as_mut_ptr().cast(), buf.len()) })
            }
            Ask::IoctlRead { proc, addr, out } => proc.device_read(addr, out),
            Ask::IoctlWrite { proc, addr, data } => proc.device_write(addr, data),
        };
        i64::from(r)
    }

    #[inline(always)]
    pub(super) fn ask_path(&self, q: Path<'_>) -> i64 {
        let t = self.t();
        // The table and the path buffers remain live for the duration of the callback.
        let r = match q {
            Path::Open { path, flags, mode } => t.open.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, path.as_ptr(), path.len(), flags, mode) }),
            Path::Stat { path, flags, out } => t.stat.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, path.as_ptr(), path.len(), flags, out) }),
            Path::Mkdir { path, mode } => t.mkdir.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, path.as_ptr(), path.len(), mode) }),
            Path::Unlink { path, flags } => t.unlink.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, path.as_ptr(), path.len(), flags) }),
            Path::Rename { from, to } => {
                t.rename.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, from.as_ptr(), from.len(), to.as_ptr(), to.len()) })
            }
            Path::Utimens { path, flags, atime_ns, mtime_ns } => {
                t.utimens.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, path.as_ptr(), path.len(), flags, atime_ns, mtime_ns) })
            }
            Path::Readlink { path, buf } => {
                t.readlink.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, path.as_ptr(), path.len(), buf.as_mut_ptr().cast(), buf.len()) })
            }
            Path::Chmod { path, flags, mode } => t.chmod.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, path.as_ptr(), path.len(), flags, mode) }),
            Path::Chown { path, flags, uid, gid } => {
                t.chown.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, path.as_ptr(), path.len(), flags, uid, gid) })
            }
            Path::Symlink { target, path } => {
                t.symlink.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, target.as_ptr(), target.len(), path.as_ptr(), path.len()) })
            }
            Path::Link { from, to } => t.link.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, from.as_ptr(), from.len(), to.as_ptr(), to.len()) }),
            Path::Statfs { path, out } => t.statfs.map_or(-ARMU_ERRNO_ENOSYS, |f| unsafe { f(t.user, path.as_ptr(), path.len(), out) }),
        };
        i64::from(r)
    }
}
