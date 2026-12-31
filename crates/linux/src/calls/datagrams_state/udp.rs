#![forbid(unsafe_code)]

use super::*;
use crate::answer::{Answer, Halt};
use crate::syscall::calls::sockets::host_failure;
use crate::syscall::calls::sockets_state::{Destination, ReadRequest, ReceiveMode, SendRequest};
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::sockets::transfer::total;

struct Incoming {
    want: usize,
    access: Access,
    skip: usize,
}

enum Next {
    Got(Addr, Vec<u8>, usize),
    Empty,
    Never,
}

impl Next {
    fn queued(from: Addr, bytes: Vec<u8>) -> Self {
        let size = bytes.len();
        Self::Got(from, bytes, size)
    }
}

impl Proc {
    fn datagram_autobind(&self, s: &Rc<Sock>) -> Result<(), Errno> {
        if s.view(|st| st.local != Addr::None) {
            return Ok(());
        }
        let mut global = self.h.state().datagrams.try_borrow_mut().map_err(|_| Errno::EIO)?;
        global.bind(s, Inet { ip: Addr::any(s.family), port: 0 }).map_err(|_| Errno::EADDRNOTAVAIL)
    }

    pub(in crate::syscall::calls) fn datagram_connect(&mut self, s: &Rc<Sock>, q: Address) -> Answer {
        let raw = self.socket_bytes(q.addr, q.len)?;
        if raw.len() < 2 {
            return Err(Errno::EINVAL.into());
        }
        if s.netlink().is_some() {
            return self.netlink_connect(s, &raw);
        }
        if raw.starts_with(&[0, 0]) {
            let named = s.datagram.as_ref().is_some_and(|d| {
                d.mapped_source.set(None);
                d.named.get()
            });
            s.with(|st| {
                st.remote = Addr::None;
                if !named {
                    st.local = Addr::None
                }
            });
            return Ok(0);
        }
        let to = Addr::from(Inet::datagram(s.family, &raw)?);
        if let Some(e) = s.destination_error(&to) {
            return Err(e.into());
        }
        self.datagram_autobind(s)?;
        if let Some(d) = &s.datagram {
            d.mapped_source.set(d.mapped_source.get().or(Some(to.is_v4())))
        }
        s.with(|st| st.remote = to);
        Ok(0)
    }

    pub(in crate::syscall::calls) fn datagram_send(&mut self, s: &Rc<Sock>, q: SendRequest<'_>, target: Destination) -> Answer {
        if s.netlink().is_some() {
            return self.netlink_send(s, q.parts, target.name);
        }
        let destination = self.datagram_destination(s, target.name)?;
        let to = Addr::from(destination);
        let total = total(q.parts);
        if total > if to.is_v4() { LONGEST4 } else { LONGEST6 } {
            return Err(Errno::EMSGSIZE.into());
        }
        s.take_error()?;
        let bytes = self.gather_message(q.parts, total)?;
        if !to.outside() {
            if !self.deliver(s, &to, bytes) && s.view(|st| st.remote == to) {
                s.with(|st| st.err = Errno::ECONNREFUSED.get())
            }
            return Ok(total);
        }
        if !self.h.has_datagrams() {
            return Err(self.limit_halt(target.call, TO_OUTSIDE, ""));
        }
        let fd = self.datagram_fd(s, target.call)?;
        let d = s.datagram.as_ref().ok_or(Errno::EINVAL)?;
        d.sent.set(true);
        let r = self.h.sendto(fd, &destination.host_name(), &bytes);
        if r >= 0 {
            return Ok(total);
        }
        if r == Errno::ENOSYS.get().saturating_neg() {
            return Err(self.limit_halt(target.call, TO_OUTSIDE, ""));
        }
        if r != Errno::EAGAIN.get().saturating_neg() || q.mode.wait == Mode::Nonblocking {
            return Err(host_failure(r));
        }
        self.h.state().host_wait.set(true);
        Err(self.socket_pause(s, Direction::Send))
    }

    fn datagram_destination(&self, s: &Rc<Sock>, name: Option<(u64, u64)>) -> Result<Inet, Halt> {
        let to = match name {
            Some((addr, len)) => Addr::from(Inet::datagram(s.family, &self.socket_bytes(addr, len)?)?),
            None => s.view(|st| st.remote.clone()),
        };
        // An unconnected send acquires its port before failing for lack of a destination.
        self.datagram_autobind(s)?;
        let Addr::Inet(ip, port) = to else { return Err(Errno::EDESTADDRREQ.into()) };
        if let Some(e) = s.destination_error(&to) {
            return Err(e.into());
        }
        if port == 0 {
            return Err(Errno::EINVAL.into());
        }
        Ok(Inet { ip, port })
    }
    fn datagram_fd(&self, s: &Sock, call: &str) -> Result<i32, Halt> {
        let unavailable = || self.limit_halt(call, TO_OUTSIDE, "");
        if let Some(fd) = s.endpoint(self.h.state()) {
            return Ok(fd);
        }
        let d = s.datagram.as_ref().ok_or(Errno::EINVAL)?;
        let fd = self.h.open_datagram(ARMU_HOST_DATAGRAM_UDP);
        if fd == Errno::ENOSYS.get().saturating_neg() {
            return Err(unavailable());
        }
        if fd < 0 {
            return Err(host_failure(fd));
        }
        d.endpoint.set(Some((fd, self.h.state().epoch.get())));
        Ok(fd)
    }

    fn datagram_next(&mut self, s: &Rc<Sock>, q: Incoming) -> Result<Next, Halt> {
        let d = s.datagram.as_ref().ok_or(Errno::EINVAL)?;
        d.info.set(None);
        if let Some((from, bytes)) = s.dequeue(self.h.state(), q.access, q.skip) {
            return Ok(Next::queued(from, bytes));
        }
        if s.netlink().is_some() {
            return Ok(self.netlink_take(s).map_or(Next::Never, |msg| Next::queued(Addr::None, msg)));
        }
        if s.endpoint(self.h.state()).is_none() && !d.sent.get() {
            return Ok(if s.view(|st| st.local != Addr::None) { Next::Empty } else { Next::Never });
        }
        let fd = self.datagram_fd(s, "recvfrom")?;
        self.read_datagram(s, q, fd)
    }

    fn read_datagram(&self, s: &Sock, q: Incoming, fd: i32) -> Result<Next, Halt> {
        let mut buf = vec![0u8; if q.access == Access::Peek { 65535 } else { q.want }];
        let remote = s.view(|st| st.remote.clone());
        // A stream of datagrams from the wrong source must yield to other threads.
        for _ in 0..DROPS {
            let mut name = [0u8; 18];
            let r = self.h.recvfrom(fd, &mut name, &mut buf);
            if r == Errno::EAGAIN.get().saturating_neg() {
                break;
            }
            if r == Errno::ENOSYS.get().saturating_neg() {
                return Err(self.limit_halt("recvfrom", TO_OUTSIDE, ""));
            }
            let whole = usize::try_from(r).map_err(|_| host_failure(r))?;
            let from = Addr::from(Inet::from_host(name));
            if (remote != Addr::None && remote != from) || (s.family == AF_INET && !from.is_v4()) {
                continue;
            }
            buf.truncate(whole);
            if q.access == Access::Consume {
                return Ok(Next::Got(from, buf, whole));
            }
            if !s.enqueue(self, from, (buf, None)) {
                return Err(Errno::ENOBUFS.into());
            }
            if let Some((from, bytes)) = s.dequeue(self.h.state(), Access::Peek, q.skip) {
                return Ok(Next::queued(from, bytes));
            }
            buf = vec![0u8; 65535];
        }
        self.h.state().host_wait.set(true);
        Ok(Next::Empty)
    }

    pub(in crate::syscall::calls) fn datagram_receive(&mut self, s: &Rc<Sock>, q: ReadRequest<'_>) -> Answer {
        let d = s.datagram.as_ref().ok_or(Errno::EINVAL)?;
        let access = q.access();
        let mut want = 0u64;
        for &(base, len) in q.parts {
            if len != 0 && (!self.mem.contains(base, 1) || base.checked_add(len).is_none_or(|end| end > crate::syscall::USER_END)) {
                return Err(Errno::EFAULT.into());
            }
            want = want.saturating_add(len).min(65535)
        }
        s.take_error()?;
        let want = usize::try_from(want).map_err(|_| Errno::EINVAL)?;
        let incoming = Incoming { want, access, skip: s.peek_skip(access) };
        let (from, bytes, whole) = match self.datagram_next(s, incoming)? {
            Next::Got(from, bytes, whole) => (from, bytes, whole),
            Next::Never | Next::Empty if q.mode == ReceiveMode::Nonblocking => return Err(Errno::EAGAIN.into()),
            Next::Never => return Err(self.limit_halt("recvfrom", NOTHING_SENT, "")),
            Next::Empty => return Err(self.socket_pause(s, Direction::Receive)),
        };
        let got = self.scatter_message(q.parts, bytes.get(..want).unwrap_or(&bytes))?;
        if let Ok(mut source) = d.from.try_borrow_mut() {
            *source = from
        }
        s.move_peek(access, got);
        d.cut.set(whole > got);
        Ok(byte_count(if q.truncate() { whole } else { got }))
    }

    // FIONREAD always starts at the front, independent of SO_PEEK_OFF.
    pub(crate) fn datagram_pending(&mut self, s: &Rc<Sock>) -> Result<i64, i64> {
        if let Some(n) = s.queued_length() {
            return Ok(byte_count(n).cast_signed());
        }
        match self.datagram_next(s, Incoming { want: 65535, access: Access::Peek, skip: 0 }) {
            Ok(Next::Got(_, _, whole)) => Ok(byte_count(whole).cast_signed()),
            Ok(Next::Never | Next::Empty) => Ok(0),
            Err(halt) => Err(self.halt(halt)),
        }
    }
}
