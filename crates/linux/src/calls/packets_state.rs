// The datagram and sequenced-packet sockets of the local family (unix(7)). The kernel's answers are in tests/e2e/linux/unixmsg.c.
use super::passing_state::{self, Attachment, Delivery};
use super::sockets::MSG_PEEK;
use super::sockets_state::*;
use crate::events::{POLLIN, POLLOUT};
use crate::syscall::*;
use crate::Proc;
use std::rc::{Rc, Weak};

// Charged for each message, so that empty ones are not free.
pub(crate) const MESSAGE_COST: u64 = 192;
// net.unix.max_dgram_qlen of the pinned kernel.
const QLEN: usize = 10;
// A kernel refuses a message longer than the send buffer less this.
const HEADROOM: u64 = 32;
const POLLERR: u16 = 8;
const POLLHUP: u16 = 16;
const POLLRDHUP: u16 = 0x2000;
const EPERM: i32 = 1;
const EACCES: i32 = 13;
const EMSGSIZE: i32 = 90;
const EPROTOTYPE: i32 = 91;
const MSG_OOB: u64 = 1;
const MSG_TRUNC: u64 = 0x20;

pub(crate) struct Packet {
    pub from: Addr,
    _room: Room,
}

struct Room {
    sender: Weak<Sock>,
    size: u64,
}

impl Drop for Room {
    fn drop(&mut self) {
        if let Some(sender) = self.sender.upgrade() {
            sender.wmem.set(sender.wmem.get().saturating_sub(self.size));
            sender.wake_writers();
        }
    }
}

// What the pinned kernel takes of a send buffer for a message of n bytes; tests/e2e/linux/unixmsg.c counts the messages that go.
fn truesize(n: u64) -> u64 {
    const LINEAR: u64 = 16064;
    let pages = if n > LINEAR { (n - LINEAR).next_multiple_of(4096).min(17 * 4096) } else { 0 };
    let linear = n - pages;
    let linear = if pages != 0 && linear <= LINEAR { 16384 } else { (linear + 320).next_power_of_two().max(512) };
    pages + linear + 256
}

impl Sock {
    // A kernel bounds the queue only against senders the receiver is not connected back to.
    fn full_for(&self, from: &Rc<Sock>) -> bool {
        let (count, back) = self.with(|st| (st.rx.count(), st.peer.upgrade()));
        !std::ptr::eq(self, Rc::as_ptr(from)) && !back.is_some_and(|b| Rc::ptr_eq(&b, from)) && count > QLEN
    }
    // A connected datagram socket takes messages from its peer only, and stays connected to a peer that closed.
    fn refuses(&self, from: &Rc<Sock>) -> bool {
        self.with(|st| st.linked && !st.peer.upgrade().is_some_and(|p| Rc::ptr_eq(&p, from)))
    }
    fn destination(&self) -> Option<Rc<Sock>> {
        self.with(|st| st.peer.upgrade())
    }
    pub(crate) fn poll_packets(self: &Sock, events: u16) -> u16 {
        let datagram = self.kind == SOCK_DGRAM;
        let (mut bits, listening) = self.with(|st| {
            let reads_end = st.rd_shut || st.fin;
            let writes_end = st.wr_shut || (!datagram && (st.gone || st.peer_rd_shut));
            let listening = matches!(st.phase, Phase::Listening { .. });
            let queued = match &st.phase {
                Phase::Listening { queue, .. } => !queue.is_empty(),
                _ => !st.rx.is_empty(),
            };
            let closed = !datagram && matches!(st.phase, Phase::Fresh);
            let bits = (if st.err != 0 { POLLERR } else { 0 })
                | (if reads_end { events & (POLLIN | POLLRDHUP) } else { 0 })
                | (if (reads_end && writes_end) || closed { POLLHUP } else { 0 })
                | (if queued { events & POLLIN } else { 0 });
            (bits, listening)
        });
        // A kernel's rule for when a socket of the local family is writable.
        let room = !listening && self.wmem.get().saturating_mul(4) <= self.with(|st| st.bufs[0]).max(0) as u64;
        let blocked = datagram
            && self.destination().is_some_and(|d| {
                let (count, back) = d.with(|st| (st.rx.count(), st.peer.upgrade()));
                !std::ptr::eq(Rc::as_ptr(&d), self) && !back.is_some_and(|b| std::ptr::eq(Rc::as_ptr(&b), self)) && count > QLEN
            });
        if room && !blocked {
            bits |= events & POLLOUT;
        }
        bits
    }
}

impl Proc {
    fn find_named(&mut self, call: &str, name: &[u8], kind: u8) -> Result<Rc<Sock>, i64> {
        let found = if name.first() == Some(&0) {
            self.h.state().sockets.try_borrow().ok().and_then(|g| g.at_name(name.get(1..).unwrap_or_default(), kind))
        } else {
            let given: Vec<u8> = name.iter().copied().take_while(|&c| c != 0).collect();
            let path = self.resolve_name(AT_FDCWD as i64, &given)?;
            let path = self.physical(&path)?;
            let mut found = ArmuHostStat::default();
            let r = self.h.stat(&path, 0, &mut found);
            if r < 0 {
                return Err(super::datagrams_state::host_errno(r));
            }
            if !self.fs_privileged() && !self.permits_fs(&found, 2) {
                return Err(err(EACCES));
            }
            // A socket file that is the host's own may have a listener the layer cannot reach.
            if found.mode & 0o170000 == 0o140000 {
                return Err(self.limit(call, super::datagrams_state::TO_HOST_SOCKET, ""));
            }
            let regular = found.mode & 0o170000 == 0o100000;
            let named = self.h.state().sockets.try_borrow().ok().and_then(|g| g.at_inode(found.ino)).filter(|_| regular);
            if named.as_ref().is_some_and(|s| s.kind != kind) {
                return Err(err(EPROTOTYPE));
            }
            named
        };
        found.ok_or(err(ECONNREFUSED))
    }

    fn unix_name(&self, addr: u64, len: u64) -> Result<Vec<u8>, i64> {
        if !(3..=110).contains(&len) {
            return Err(err(ARMU_ERRNO_EINVAL));
        }
        let raw = self.mem.read_vec(addr, len).ok_or(err(ARMU_ERRNO_EFAULT))?;
        if raw.get(..2) != Some(&AF_UNIX.to_le_bytes()[..]) {
            return Err(err(ARMU_ERRNO_EINVAL));
        }
        Ok(raw.get(2..).unwrap_or_default().to_vec())
    }

    // A kernel names a socket with SO_PASSCRED at its first connect or send.
    fn name_for_credentials(&mut self, s: &Rc<Sock>) {
        if !s.with(|st| st.passcred && st.local == Addr::None) {
            return;
        }
        if let Ok(mut global) = self.h.state().sockets.try_borrow_mut() {
            global.autobind(s);
        }
        renamed(s);
    }

    fn purge_messages(&mut self, s: &Sock) {
        let (cost, files) = s.with(|st| (st.rx.cost(), st.rx.clear()));
        self.h.state().release(cost);
        passing_state::release(self.h.state(), files);
    }

    pub(crate) fn packet_connect(&mut self, s: &Rc<Sock>, addr: u64, len: u64) -> i64 {
        let len = len as u32 as u64;
        if !(2..=128).contains(&len) {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(raw) = self.mem.read_vec(addr, len) else { return err(ARMU_ERRNO_EFAULT) };
        let to = if raw.get(..2) == Some(&[0, 0][..]) {
            None
        } else {
            let name = match self.unix_name(addr, len) {
                Ok(name) => name,
                Err(e) => return e,
            };
            self.name_for_credentials(s);
            let other = match self.find_named("connect", &name, SOCK_DGRAM) {
                Ok(other) => other,
                Err(e) => return e,
            };
            if other.refuses(s) {
                return err(EPERM);
            }
            Some(other)
        };
        let (was_linked, old) = s.with(|st| (st.linked, st.peer.upgrade()));
        let remote = to.as_ref().map_or(Addr::None, |o| o.with(|st| st.local.clone()));
        let moved = was_linked && !matches!((&old, &to), (Some(old), Some(to)) if Rc::ptr_eq(old, to));
        s.with(|st| {
            st.linked = to.is_some();
            st.peer = to.as_ref().map(Rc::downgrade).unwrap_or_default();
            st.remote = remote;
        });
        if moved && s.with(|st| !st.rx.is_empty()) {
            self.purge_messages(s);
            if let Some(old) = old.filter(|old| old.destination().is_some_and(|theirs| Rc::ptr_eq(&theirs, s))) {
                old.with(|st| st.err = ECONNRESET);
            }
        }
        0
    }

    fn gather(&self, parts: &[(u64, u64)]) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        for &(base, len) in parts.iter().filter(|p| p.1 != 0) {
            bytes.extend_from_slice(&self.mem.read_vec(base, len)?);
        }
        Some(bytes)
    }

    pub(crate) fn packet_send(
        &mut self,
        s: &Rc<Sock>,
        parts: &[(u64, u64)],
        name: Option<(u64, u64)>,
        nonblock: bool,
        with: Attachment,
        call: &str,
    ) -> i64 {
        let datagram = s.kind == SOCK_DGRAM;
        // The address is read before it is looked at, and a sequenced-packet socket ignores what it says.
        let name = match name {
            Some((_, len)) if len > 128 => return err(ARMU_ERRNO_EINVAL),
            Some((addr, len)) if self.mem.read_vec(addr, len).is_none() => return err(ARMU_ERRNO_EFAULT),
            Some((addr, len)) if datagram => match self.unix_name(addr, len) {
                Ok(name) => Some(name),
                Err(e) => return e,
            },
            _ => None,
        };
        let connected = if datagram { name.is_some() || s.with(|st| st.linked) } else { s.connected() };
        if !connected {
            return err(ENOTCONN);
        }
        self.name_for_credentials(s);
        let total = parts.iter().fold(0u64, |t, p| t.saturating_add(p.1));
        let (buffer, pending, shut) = s.with(|st| (st.bufs[0].max(0) as u64, std::mem::take(&mut st.err), st.wr_shut));
        if total.saturating_add(HEADROOM) > buffer {
            s.with(|st| st.err = pending);
            return err(EMSGSIZE);
        }
        if pending != 0 {
            return err(pending);
        }
        if shut || (!datagram && s.with(|st| st.gone || st.peer_rd_shut)) {
            return err(ARMU_ERRNO_EPIPE);
        }
        if s.wmem.get() >= buffer {
            return self.send_waits(s, nonblock);
        }
        let other = match &name {
            Some(name) => match self.find_named(call, name, SOCK_DGRAM) {
                Ok(other) => Some(other),
                Err(e) => return e,
            },
            None => s.destination(),
        };
        let Some(other) = other.filter(|o| !o.with(|st| st.closed)) else {
            // A send to the connected peer that finds it closed disconnects, and drops what waits to be received.
            if name.is_none() {
                s.with(|st| (st.linked, st.peer, st.remote) = (false, Weak::new(), Addr::None));
                self.purge_messages(s);
            }
            return err(ECONNREFUSED);
        };
        if datagram {
            if other.refuses(s) {
                return err(EPERM);
            }
            if other.with(|st| st.rd_shut) {
                return err(ARMU_ERRNO_EPIPE);
            }
            if other.full_for(s) {
                return self.send_waits(s, nonblock);
            }
        }
        let cost = total + MESSAGE_COST;
        if !self.charge(cost) {
            return err(ENOBUFS);
        }
        let Some(bytes) = self.gather(parts) else {
            self.h.state().release(cost);
            return err(ARMU_ERRNO_EFAULT);
        };
        let size = truesize(total);
        s.wmem.set(s.wmem.get().saturating_add(size));
        let packet = Packet { from: s.with(|st| st.local.clone()), _room: Room { sender: Rc::downgrade(s), size } };
        let cred = with.cred.or_else(|| (s.with(|st| st.passcred) || other.with(|st| st.passcred || st.unaccepted)).then(|| self.sender_cred()));
        other.with(|st| st.rx.push_packet(&bytes, cred, with.files, packet));
        total as i64
    }

    fn send_waits(&mut self, s: &Sock, nonblock: bool) -> i64 {
        if nonblock {
            return err(ARMU_ERRNO_EAGAIN);
        }
        self.socket_wait(s, true)
    }

    pub(crate) fn packet_receive(&mut self, s: &Rc<Sock>, parts: &[(u64, u64)], nonblock: bool, flags: u64, got: &mut Delivery) -> i64 {
        if flags & MSG_OOB != 0 {
            return err(ARMU_ERRNO_EOPNOTSUPP);
        }
        let datagram = s.kind == SOCK_DGRAM;
        if !datagram && !s.connected() {
            return err(ENOTCONN);
        }
        let pending = s.with(|st| std::mem::take(&mut st.err));
        if pending != 0 {
            return err(pending);
        }
        let Some((bytes, cred, from, files)) = s.with(|st| st.rx.peek_packet()) else {
            let ended = s.with(|st| st.rd_shut || st.fin);
            return match (ended, nonblock) {
                (true, false) => 0,
                (true, true) if !datagram => 0,
                (_, true) => err(ARMU_ERRNO_EAGAIN),
                (false, false) => self.socket_wait(s, false),
            };
        };
        let passcred = s.with(|st| st.passcred);
        if flags & MSG_PEEK == 0 {
            let (before, sent, after) = s.with(|st| (st.rx.cost(), st.rx.pop_packet(), st.rx.cost()));
            self.h.state().release(before - after);
            passing_state::release(self.h.state(), sent);
        }
        let mut at = 0usize;
        for &(base, len) in parts {
            let n = len.min((bytes.len() - at) as u64) as usize;
            if n != 0 && self.put(base, bytes.get(at..at + n).unwrap_or_default()).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
            at += n;
        }
        got.files = files;
        got.cred = passcred.then_some(cred);
        got.from = Some(from);
        got.cut = at < bytes.len();
        if flags & MSG_TRUNC != 0 {
            bytes.len() as i64
        } else {
            at as i64
        }
    }
}
