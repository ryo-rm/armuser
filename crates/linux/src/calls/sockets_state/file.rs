#![forbid(unsafe_code)]

use super::*;
use crate::answer::Answer;
use armuser_linux_logic::io::Buffer;

impl Kind for Socket {
    fn read(&self, p: &mut Proc, f: &File, Buffer { addr, len: n }: Buffer) -> Answer {
        // A read of no bytes returns at once; a receive of none waits for something to receive.
        if n == 0 && (self.0.packets() || self.0.datagram.is_some()) {
            return Ok(0);
        }
        p.socket_receive(f, &self.0, &[(addr, n)])
    }
    fn write(&self, p: &mut Proc, f: &File, Buffer { addr, len: n }: Buffer) -> Answer {
        p.socket_send(f, &self.0, &[(addr, n)])
    }
    // A socket of the run counts its wake-ups. One the host carries or serves (a connection outside the run, a datagram socket) is known by its
    // level alone, so the calls the guest made on it count as well.
    fn wakes(&self, f: &File, _posted: u64) -> (u64, u64) {
        let (reads, writes) = self.0.wakes();
        let outside = if self.0.datagram.is_some() || self.0.stream(f.host.state()).is_some() { f.touched.get() } else { 0 };
        (reads.wrapping_add(outside), writes.wrapping_add(outside))
    }
    fn poll(&self, f: &File, events: u16, _pending: u64) -> u16 {
        use crate::events::{POLLRDNORM, POLLWRBAND, POLLWRNORM};
        let write = if self.0.local() || self.0.datagram.is_some() { POLLWRNORM | POLLWRBAND } else { POLLWRNORM };
        let ask = events | if events & POLLRDNORM != 0 { POLLIN } else { 0 } | if events & write != 0 { POLLOUT } else { 0 };
        let ready = self.0.poll_host(&f.host, ask);
        let normal = if ready & POLLIN != 0 { POLLRDNORM } else { 0 } | if ready & POLLOUT != 0 { write } else { 0 };
        (ready | normal) & (events | POLLERR | POLLHUP)
    }
    // A socket of sockfs: it has no time of its own to report, and the layer says now.
    fn stat(&self, p: &Proc, _f: &File) -> Option<ArmuHostStat> {
        let now = p.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0);
        Some(ArmuHostStat {
            mode: S_IFSOCK | self.0.view(|st| st.mode),
            nlink: 1,
            uid: p.uid,
            gid: p.gid,
            atime_ns: now,
            mtime_ns: now,
            ctime_ns: now,
            ..ArmuHostStat::default()
        })
    }
    fn fs_magic(&self) -> u64 {
        SOCKFS_MAGIC
    }
    fn close(&self, f: &File) {
        self.0.drop_stream(&f.host);
        self.0.drop_endpoint(&f.host);
        self.0.close(f.host.state());
    }
}

impl File {
    // The socket of the open file, when it is one.
    pub(crate) fn socket(&self) -> Option<&Rc<Sock>> {
        let crate::Special::Socket(s) = self.special.as_ref()? else { return None };
        Some(&s.0)
    }
}
