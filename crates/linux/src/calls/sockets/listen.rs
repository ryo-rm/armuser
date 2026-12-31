#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::sockets::create::{descriptor, Accept, Listen, Shutdown, SocketName};

enum Name {
    Local,
    Peer,
}

impl Proc {
    pub(super) fn listen(&mut self, args: Args) -> Answer {
        let Listen { fd, limit } = Listen::parse(args)?;
        let (_, s) = self.socket_at(fd)?;
        if s.datagram.is_some() || s.kind == SOCK_DGRAM {
            return Err(Errno::EOPNOTSUPP.into());
        }
        let named = s.view(|st| st.local != Addr::None);
        if s.view(|st| matches!(st.phase, Phase::Connected | Phase::Connecting(_))) || s.local() && !named {
            return Err(Errno::EINVAL.into());
        }
        if !s.local() {
            let mut global = self.h.state().sockets.try_borrow_mut().map_err(|_| Errno::EIO)?;
            if !named {
                global.bind_inet(&s, Inet { ip: Addr::any(s.family), port: 0 })?
            }
            if !s.listening() && global.listen_clash(&s) {
                return Err(Errno::EADDRINUSE.into());
            }
        }
        let cred = self.cred();
        s.with(|st| {
            st.cred = cred;
            st.refused = false;
            match &mut st.phase {
                Phase::Listening { limit: old, .. } => *old = limit,
                Phase::Fresh | Phase::Connected | Phase::Connecting(_) => {
                    st.phase = Phase::Listening { limit, queue: Default::default(), knocking: Default::default() }
                }
            }
        });
        s.admit();
        Ok(0)
    }

    pub(super) fn accept(&mut self, [fd, addr, length, ..]: Args) -> Answer {
        self.accept4([fd, addr, length, 0, 0, 0])
    }

    pub(super) fn accept4(&mut self, args: Args) -> Answer {
        let q = Accept::parse(args)?;
        let (file, s) = self.socket_at(q.fd)?;
        if s.datagram.is_some() || s.kind == SOCK_DGRAM {
            return Err(Errno::EOPNOTSUPP.into());
        }
        if !s.listening() {
            return Err(Errno::EINVAL.into());
        }
        let next = s.view(|st| if let Phase::Listening { queue, .. } = &st.phase { queue.front().cloned() } else { None });
        let Some(next) = next else {
            if u64::from(file.status.get()) & O_NONBLOCK != 0 {
                return Err(Errno::EAGAIN.into());
            }
            if s.refusing() {
                return Err(Errno::EINVAL.into());
            }
            inbound_state::watch(&s, self.h.state());
            return Err(self.socket_pause(&s, Direction::Receive));
        };
        // Descriptor exhaustion preserves the connection. A failed address copy loses it.
        if self.fds.iter().take_while(|e| e.file.is_some()).count() >= self.max_fds() {
            return Err(Errno::EMFILE.into());
        }
        s.with(|st| {
            if let Phase::Listening { queue, .. } = &mut st.phase {
                queue.pop_front();
            }
        });
        next.with(|st| st.unaccepted = false);
        s.admit();
        if q.addr != 0 {
            let name = next.view(|st| st.remote.encode(next.family));
            self.put_socket_name(q.addr, q.length, &name).inspect_err(|_| next.close(self.h.state()))?;
        }
        self.open_socket(next, q.flags)
    }

    pub(super) fn getsockname(&mut self, args: Args) -> Answer {
        self.socket_name(SocketName::parse(args)?, Name::Local)
    }

    pub(super) fn getpeername(&mut self, args: Args) -> Answer {
        self.socket_name(SocketName::parse(args)?, Name::Peer)
    }

    fn socket_name(&mut self, SocketName { fd, addr, length }: SocketName, which: Name) -> Answer {
        let (_, s) = self.socket_at(fd)?;
        s.settle(&self.h);
        if matches!(which, Name::Peer) && (!s.has_peer() || (!s.local() && s.datagram.is_none() && s.view(|st| st.broken))) {
            return Err(Errno::ENOTCONN.into());
        }
        let bytes = if s.netlink().is_some() {
            match which {
                Name::Local => s.netlink_name(),
                Name::Peer => armuser_linux_logic::sockets::address::NetlinkAddr::KERNEL.encode(),
            }
        } else {
            match which {
                Name::Peer => s.view(|st| st.remote.encode(s.family)),
                Name::Local if s.datagram.is_some() => s.datagram_local(),
                Name::Local => s.view(|st| st.local.encode(s.family)),
            }
        };
        self.put_socket_name(addr, length, &bytes)?;
        Ok(0)
    }

    pub(super) fn put_socket_name(&mut self, addr: u64, length: u64, name: &[u8]) -> Result<(), Errno> {
        let n = self.mem.read_u32(length).ok_or(Errno::EFAULT)?.cast_signed();
        let n = usize::try_from(n).map_err(|_| Errno::EINVAL)?;
        if n != 0 && !name.is_empty() {
            self.put(addr, name.get(..n).unwrap_or(name)).ok_or(Errno::EFAULT)?;
        }
        let len = u32::try_from(name.len()).map_err(|_| Errno::EINVAL)?;
        self.put(length, &len.to_le_bytes()).ok_or(Errno::EFAULT)
    }

    pub(super) fn shutdown(&mut self, [fd, raw, ..]: Args) -> Answer {
        let (file, s) = self.socket_at(descriptor(fd)?)?;
        let how = Shutdown::parse(raw)?;
        if s.listening() {
            if s.local() {
                s.shut_down(how.bits())
            } else if !matches!(how, Shutdown::Write) {
                s.drop_endpoint(&file.host);
                s.stop_listening(self.h.state());
            }
            return Ok(0);
        }
        if s.netlink().is_some() {
            return Err(Errno::EOPNOTSUPP.into());
        }
        if s.datagram.is_some() {
            return Err(self.limit_halt("shutdown", "of a datagram socket", ""));
        }
        if s.packets() {
            s.shut_down(how.bits());
            return Ok(0);
        }
        self.shutdown_stream(&s, how)
    }
    fn shutdown_stream(&self, s: &Sock, how: Shutdown) -> Answer {
        s.settle(&self.h);
        if !s.connected() {
            return Err(Errno::ENOTCONN.into());
        }
        // A failed host shutdown leaves the local directions alone.
        if let Some(stream) = s.stream(self.h.state()) {
            // The host can discard its input on shutdown. Keep everything already readable.
            if matches!(how, Shutdown::Read | Shutdown::Both) {
                if !s.buffer_host(&self.h, stream, usize::MAX) {
                    return Err(Errno::ENOBUFS.into());
                }
                if s.stream(self.h.state()).is_none() {
                    return Err(Errno::ENOTCONN.into());
                }
            }
            let request = match how {
                Shutdown::Read => crate::host::ARMU_HOST_SHUT_RD,
                Shutdown::Write => crate::host::ARMU_HOST_SHUT_WR,
                Shutdown::Both => crate::host::ARMU_HOST_SHUT_RDWR,
            };
            let result = self.h.shutdown(stream, request);
            if result == Errno::ENOSYS.get().saturating_neg() {
                return Err(self.limit_halt("shutdown", NO_SHUTDOWN, ""));
            }
            if result < 0 {
                return Err(host_failure(result));
            }
        }
        s.shut_down(how.bits());
        if !s.local() && s.broken() {
            return Err(Errno::ENOTCONN.into());
        }
        Ok(0)
    }
}
