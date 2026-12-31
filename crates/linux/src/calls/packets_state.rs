#![forbid(unsafe_code)]

use super::passing_state::{self, Delivery};
use super::sockets_state::*;
use crate::answer::{Answer, Halt};
use crate::events::{POLLIN, POLLOUT};
use crate::syscall::{ArmuHostStat, AT_FDCWD};
use crate::Proc;
use alloc::rc::{Rc, Weak};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{byte_count, Mode};
use armuser_linux_logic::sockets::{
    address::{Address, Local},
    queue::packet_size,
    transfer::total,
    Access, Direction,
};

// Charged for each message, so that empty ones are not free.
pub(crate) const MESSAGE_COST: u64 = 192;
// net.unix.max_dgram_qlen of the pinned kernel.
const QLEN: usize = 10;
// A kernel refuses a message longer than the send buffer less this.
const HEADROOM: u64 = 32;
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

impl Sock {
    fn packet_limit(&self) -> u64 {
        self.view(|st| {
            let [send, _] = st.bufs;
            u64::try_from(send).unwrap_or_default()
        })
    }
    // A kernel bounds the queue only against senders the receiver is not connected back to.
    fn full_for(&self, from: &Rc<Sock>) -> bool {
        let (count, back) = self.view(|st| (st.rx.count(), st.peer.upgrade()));
        !core::ptr::eq(self, Rc::as_ptr(from)) && !back.is_some_and(|b| Rc::ptr_eq(&b, from)) && count > QLEN
    }
    // A connected datagram socket takes messages from its peer only, and stays connected to a peer that closed.
    fn refuses(&self, from: &Rc<Sock>) -> bool {
        self.view(|st| st.linked && !st.peer.upgrade().is_some_and(|p| Rc::ptr_eq(&p, from)))
    }
    fn destination(&self) -> Option<Rc<Sock>> {
        self.view(|st| st.peer.upgrade())
    }
    pub(crate) fn poll_packets(self: &Sock, events: u16) -> u16 {
        let datagram = self.kind == SOCK_DGRAM;
        let (mut bits, listening) = self.view(|st| {
            let reads_end = st.rd_shut || st.fin;
            let writes_end = st.wr_shut || (!datagram && (st.gone || st.peer_rd_shut));
            let listening = matches!(st.phase, Phase::Listening { .. });
            let queued = match &st.phase {
                Phase::Listening { queue, .. } => !queue.is_empty(),
                Phase::Fresh | Phase::Connected | Phase::Connecting(_) => !st.rx.is_empty(),
            };
            let closed = !datagram && matches!(st.phase, Phase::Fresh);
            let bits = (if st.err != 0 { POLLERR } else { 0 })
                | (if reads_end { events & (POLLIN | POLLRDHUP) } else { 0 })
                | (if (reads_end && writes_end) || closed { POLLHUP } else { 0 })
                | (if queued { events & POLLIN } else { 0 });
            (bits, listening)
        });
        // A kernel's rule for when a socket of the local family is writable.
        let room = !listening && self.wmem.get().saturating_mul(4) <= self.packet_limit();
        let blocked = datagram
            && self.destination().is_some_and(|d| {
                let (count, back) = d.view(|st| (st.rx.count(), st.peer.upgrade()));
                !core::ptr::eq(Rc::as_ptr(&d), self) && !back.is_some_and(|b| core::ptr::eq(Rc::as_ptr(&b), self)) && count > QLEN
            });
        if room && !blocked {
            bits |= events & POLLOUT;
        }
        bits
    }
}

impl Proc {
    fn find_named(&mut self, call: &str, name: Local<'_>, kind: u8) -> Result<Rc<Sock>, Halt> {
        let found = match name {
            Local::Abstract(name) => self.h.state().sockets.try_borrow().ok().and_then(|g| g.at_name(name, kind)),
            Local::Path(given) => {
                let path = self.resolve_name(i64::from(AT_FDCWD), given).map_err(Halt::from_error)?;
                let path = self.physical(&path)?;
                let mut found = ArmuHostStat::default();
                let r = self.h.stat(&path, 0, &mut found);
                if r < 0 {
                    return Err(super::sockets::host_failure(r));
                }
                if !self.permits_fs(&found, 2) {
                    return Err(Errno::EACCES.into());
                }
                // A socket file that is the host's own may have a listener the layer cannot reach.
                if found.mode & 0o170000 == 0o140000 {
                    return Err(self.limit_halt(call, super::datagrams_state::TO_HOST_SOCKET, ""));
                }
                let regular = found.mode & 0o170000 == 0o100000;
                let named = self.h.state().sockets.try_borrow().ok().and_then(|g| g.at_inode(found.ino)).filter(|_| regular);
                if named.as_ref().is_some_and(|s| s.kind != kind) {
                    return Err(Errno::EPROTOTYPE.into());
                }
                named
            }
        };
        found.ok_or_else(|| Errno::ECONNREFUSED.into())
    }

    // A kernel names a socket with SO_PASSCRED at its first connect or send.
    pub(super) fn name_for_credentials(&mut self, s: &Rc<Sock>) {
        if !s.view(|st| st.passcred && st.local == Addr::None) {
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

    pub(super) fn packet_connect(&mut self, s: &Rc<Sock>, q: Address) -> Answer {
        if !(2..=128).contains(&q.len) {
            return Err(Errno::EINVAL.into());
        }
        let raw = self.socket_bytes(q.addr, q.len)?;
        let to = if raw.starts_with(&[0, 0]) {
            None
        } else {
            let name = Local::parse(&raw)?;
            self.name_for_credentials(s);
            let other = self.find_named("connect", name, SOCK_DGRAM)?;
            if other.refuses(s) {
                return Err(Errno::EPERM.into());
            }
            Some(other)
        };
        let (linked, old) = s.view(|st| (st.linked, st.peer.upgrade()));
        let remote = to.as_ref().map_or(Addr::None, |o| o.view(|st| st.local.clone()));
        let moved = linked && !matches!((&old,&to),(Some(old),Some(to)) if Rc::ptr_eq(old,to));
        s.with(|st| {
            st.linked = to.is_some();
            st.peer = to.as_ref().map(Rc::downgrade).unwrap_or_default();
            st.remote = remote;
        });
        if let Some(other) = to {
            other.with(|st| st.dgram_destination = true);
        }
        if moved && s.view(|st| !st.rx.is_empty()) {
            self.purge_messages(s);
            if let Some(old) = old.filter(|old| old.destination().is_some_and(|theirs| Rc::ptr_eq(&theirs, s))) {
                old.with(|st| st.err = Errno::ECONNRESET.get());
            }
        }
        Ok(0)
    }

    pub(super) fn packet_send(&mut self, s: &Rc<Sock>, q: SendRequest<'_>, target: Destination) -> Answer {
        let datagram = s.kind == SOCK_DGRAM;
        let raw = target.name.map(|(addr, len)| self.socket_bytes(addr, len)).transpose()?;
        let name = raw.as_deref().filter(|_| datagram).map(Local::parse).transpose()?;
        let connected = if datagram { name.is_some() || s.view(|st| st.linked) } else { s.connected() };
        if !connected {
            return Err(Errno::ENOTCONN.into());
        }
        self.name_for_credentials(s);
        let len = total(q.parts);
        let buffer = s.packet_limit();
        if len.saturating_add(HEADROOM) > buffer {
            // Taking and restoring a pending error also wakes edge-triggered pollers.
            let pending = s.with(|st| core::mem::take(&mut st.err));
            s.with(|st| st.err = pending);
            return Err(Errno::EMSGSIZE.into());
        }
        s.take_error()?;
        if s.view(|st| st.wr_shut || (!datagram && (st.gone || st.peer_rd_shut))) {
            return Err(Errno::EPIPE.into());
        }
        if s.wmem.get() >= buffer {
            return Err(self.packet_blocked(s, q.mode.wait));
        }
        let other = self.packet_destination(s, name, target.call)?;
        if datagram {
            if other.refuses(s) {
                return Err(Errno::EPERM.into());
            }
            if other.view(|st| st.rd_shut) {
                return Err(Errno::EPIPE.into());
            }
            if other.full_for(s) {
                return Err(self.packet_blocked(s, q.mode.wait));
            }
        }
        self.queue_packet(s, &other, (q, len))
    }

    fn packet_destination(&mut self, s: &Rc<Sock>, name: Option<Local<'_>>, call: &str) -> Result<Rc<Sock>, Halt> {
        let other = match name {
            Some(name) => Some(self.find_named(call, name, SOCK_DGRAM)?),
            None => s.destination(),
        };
        if let Some(other) = other.filter(|o| !o.view(|st| st.closed)) {
            return Ok(other);
        }
        if name.is_none() {
            s.with(|st| (st.linked, st.peer, st.remote) = (false, Weak::new(), Addr::None));
            self.purge_messages(s);
        }
        Err(Errno::ECONNREFUSED.into())
    }

    fn queue_packet(&self, s: &Rc<Sock>, other: &Sock, (q, len): (SendRequest<'_>, u64)) -> Answer {
        let cost = len.saturating_add(MESSAGE_COST);
        if !self.charge(cost) {
            return Err(Errno::ENOBUFS.into());
        }
        let bytes = self.gather_message(q.parts, len).inspect_err(|_| self.h.state().release(cost))?;
        let files = self.queue_rights(q.with).inspect_err(|_| self.h.state().release(cost))?;
        let size = packet_size(len);
        s.wmem.set(s.wmem.get().saturating_add(size));
        let packet = Packet { from: s.view(|st| st.local.clone()), _room: Room { sender: Rc::downgrade(s), size } };
        let cred = q.with.cred.or_else(|| self.stamp(s, other));
        other.with(|st| st.rx.push_packet(bytes, passing_state::Attachment { cred, files }, packet));
        Ok(len)
    }

    fn packet_blocked(&mut self, s: &Sock, mode: Mode) -> Halt {
        match mode {
            Mode::Nonblocking => Errno::EAGAIN.into(),
            Mode::Blocking => self.socket_pause(s, Direction::Send),
        }
    }

    pub(super) fn packet_receive(&mut self, s: &Rc<Sock>, q: ReadRequest<'_>) -> ReceiveResult {
        let datagram = s.kind == SOCK_DGRAM;
        if !datagram && !s.connected() {
            return Err(Errno::ENOTCONN.into());
        }
        s.take_error()?;
        let access = q.access();
        let skip = s.peek_skip(access);
        let Some((bytes, cred, from, files)) = s.view(|st| st.rx.peek_packet(skip)) else {
            let ended = s.view(|st| st.rd_shut || st.fin);
            if ended && (!datagram || q.mode != ReceiveMode::Nonblocking) {
                return Ok((0, Delivery::default()));
            }
            if q.mode == ReceiveMode::Nonblocking {
                return Err(Errno::EAGAIN.into());
            }
            return Err(self.socket_pause(s, Direction::Receive));
        };
        let passcred = s.view(|st| st.passcred);
        // A fault copying a consumed packet cannot put the packet back.
        if access == Access::Consume {
            let (before, sent, after) = s.with(|st| (st.rx.cost(), st.rx.pop_packet(), st.rx.cost()));
            self.h.state().release(before.saturating_sub(after));
            passing_state::release(self.h.state(), sent);
        }
        let copied = self.scatter_message(q.parts, &bytes)?;
        s.move_peek(access, if access == Access::Peek { copied } else { bytes.len() });
        let got = Delivery { files, cred: passcred.then_some(cred), from: Some(from), cut: copied < bytes.len(), ..Delivery::default() };
        Ok((byte_count(if q.truncate() { bytes.len() } else { copied }), got))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Shared;
    use crate::{GUEST_LO, PAGE};
    #[test]
    fn a_bad_destination_does_not_consume_a_peeked_packet() {
        let host = Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        assert!(p.mem.take(GUEST_LO, PAGE));
        assert_eq!(p.test_call(199, [1, 2, 0, GUEST_LO, 0, 0]), 0);
        let a = u64::from(p.mem.read_u32(GUEST_LO).unwrap());
        let b = u64::from(p.mem.read_u32(GUEST_LO + 4).unwrap());
        let buf = GUEST_LO + 16;
        p.put(buf, b"test").unwrap();
        assert_eq!(p.test_call(206, [a, buf, 4, 0, 0, 0]), 4);
        assert_eq!(p.test_call(207, [b, 0, 4, 2, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(207, [b, buf + 8, 2, 0x60, 0, 0]), 4);
        assert_eq!(p.mem.read_array::<2>(buf + 8), Some(*b"te"));
        assert_eq!(p.test_call(207, [b, buf, 4, 0x40, 0, 0]), Errno::EAGAIN.negated());
    }
}
