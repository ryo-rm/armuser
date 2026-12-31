#![forbid(unsafe_code)]

use super::datagrams_run_state;
use super::netlink_state::Netlink;
use super::sockets_state::{is_v4, overlap, Addr, Cred, Sock, AF_INET, AF_INET6, ANY4, ANY6, LOOPBACK4, LOOPBACK6};
use crate::syscall::*;
use crate::Proc;
use alloc::rc::{Rc, Weak};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::Mode;
use armuser_linux_logic::sockets::address::Inet;
use armuser_linux_logic::sockets::{address::Address, Access, Direction};
use core::cell::{Cell, RefCell};

mod udp;

const MSG_TRUNC: u32 = 0x20;
// The longest datagram each family carries: 65535 bytes less the headers of UDP and of IPv4, or of UDP alone.
const LONGEST4: u64 = 65507;
const LONGEST6: u64 = 65527;
// The datagrams one receive drops (from another source than the one a connected socket has) before it answers that none has arrived, so that
// a host cannot keep a call of the guest in the layer.
const DROPS: usize = 64;
pub(crate) const TO_OUTSIDE: &str = "of a datagram to an address outside the run";
pub(crate) const NOTHING_SENT: &str = "that waits on a datagram socket that has no name and has sent nothing outside the run";
pub(crate) const TO_HOST_SOCKET: &str = "to a socket of the host";
pub(crate) const IP_RECVERR: u64 = 11;
pub(crate) const IPV6_RECVERR: u64 = 25;

#[derive(Clone, Copy)]
pub(super) struct PacketInfo {
    pub(super) dst: [u8; 16],
    pub(super) port: u16,
    pub(super) ttl: i32,
    pub(super) tos: i32,
}

// What a datagram socket has beside the state of every socket.
#[derive(Default)]
pub(crate) struct Datagram {
    // The endpoint of the host and the epoch of the host that made it (HostState::epoch).
    endpoint: Cell<Option<(i32, u32)>>,
    // The socket has sent a datagram outside the run: from then on one may arrive, and a receive asks the host.
    sent: Cell<bool>,
    // The source of the datagram a receive took last, and whether the datagram was longer than the buffer: what recvfrom and recvmsg tell.
    from: RefCell<Addr>,
    cut: Cell<bool>,
    pub(super) info: Cell<Option<PacketInfo>>,
    // The datagrams that arrived from sockets of the run and wait for a receive (datagrams_run_state.rs), and whether the socket closed.
    pub(super) inbox: RefCell<datagrams_run_state::Inbox>,
    pub(super) closed: Cell<bool>,
    // The socket was given its name by a bind, which a disconnect keeps; the name a send or a connect gave goes with the disconnect.
    named: Cell<bool>,
    // The first connect selects a source family until disconnect, even if the peer changes.
    mapped_source: Cell<Option<bool>>,
    // A netlink socket answers from the layer's own facts and has no endpoint at the host (netlink_state.rs).
    pub(crate) netlink: Option<Netlink>,
}

impl Datagram {
    pub(crate) fn reached_outside(&self) -> bool {
        self.endpoint.get().is_some()
    }
    pub(crate) fn of_netlink(n: Netlink) -> Datagram {
        Datagram { netlink: Some(n), ..Default::default() }
    }
}

// What every process shares: HostState::datagrams. The ports of datagrams are their own, apart from the ports of streams.
#[derive(Default)]
pub(crate) struct Global {
    ports: Vec<Weak<Sock>>,
    last_port: u16,
}

impl Global {
    // The sockets that have a name, in the order they were bound.
    pub(super) fn bound(&self) -> impl Iterator<Item = Rc<Sock>> + '_ {
        self.ports.iter().filter_map(|p| p.upgrade())
    }
    // Gives the socket the address with the port, or with one the layer chooses when it is 0: the next free one after the one chosen last.
    fn bind(&mut self, s: &Rc<Sock>, Inet { ip, port }: Inet) -> Result<(), Errno> {
        self.ports.retain(|p| p.strong_count() != 0);
        // The address, the port, SO_REUSEADDR and IPV6_V6ONLY of each socket that has a name.
        let used: Vec<([u8; 16], u16, bool, armuser_linux_logic::sockets::address::Stack)> = self
            .bound()
            .filter_map(|p| p.view(|st| if let Addr::Inet(ip, port) = st.local { Some((ip, port, st.reuseaddr, st.stack())) } else { None }))
            .collect();
        let (reuse, only) = s.view(|st| (st.reuseaddr, st.stack()));
        let port = match port {
            0 => {
                let free = armuser_linux_logic::sockets::address::free_port(self.last_port, |p| used.iter().any(|u| u.1 == p));
                self.last_port = free.ok_or(Errno::EADDRINUSE)?;
                self.last_port
            }
            // Two sockets share a port when both have SO_REUSEADDR, and sockets bound to addresses that no datagram reaches both of share it too.
            port if used.iter().any(|u| u.1 == port && overlap(&u.0, u.3, &ip, only) && !(u.2 && reuse)) => return Err(Errno::EADDRINUSE),
            port => port,
        };
        s.with(|st| st.local = Addr::Inet(ip, port));
        self.ports.push(Rc::downgrade(s));
        Ok(())
    }
}

impl Sock {
    // A datagram socket of an internet family, with the sizes the kernel reports for one (net.core.wmem_default and rmem_default).
    pub(crate) fn new_datagram(family: u16, cred: Cred) -> Rc<Sock> {
        let mut s = Sock::new(family, cred);
        if let Some(own) = Rc::get_mut(&mut s) {
            own.datagram = Some(Datagram::default());
        }
        s.with(|st| st.bufs = [212992; 2]);
        s
    }
    pub(super) fn destination_error(&self, to: &Addr) -> Option<Errno> {
        if self.family != AF_INET6 {
            return None;
        }
        self.view(|st| {
            if to.is_v4() && (st.v6only || matches!(st.local, Addr::Inet(ip,_) if ip != ANY6 && !is_v4(&ip))) {
                Some(Errno::ENETUNREACH)
            } else if !to.is_v4()
                && !matches!(to, Addr::Inet(ANY6, _))
                && (st.local.is_v4() || self.datagram.as_ref().is_some_and(|d| d.mapped_source.get() == Some(true)))
            {
                Some(Errno::EAFNOSUPPORT)
            } else {
                None
            }
        })
    }
    // Whether a connect gave the socket a destination.
    pub(crate) fn aimed(&self) -> bool {
        self.datagram.is_some() && self.view(|st| !matches!(st.remote, Addr::None | Addr::Inet(_, 0)))
    }
    // The endpoint of a datagram socket, while the host that made it serves the run.
    fn endpoint(&self, state: &HostState) -> Option<i32> {
        let (fd, epoch) = self.datagram.as_ref()?.endpoint.get()?;
        (epoch == state.epoch.get()).then_some(fd)
    }
    // The socket closes: its endpoint closes with it, unless it is one of a host that is gone, whose numbers are not this host's to close.
    pub(crate) fn drop_endpoint(&self, h: &Host) {
        self.drop_netlink(h.state());
        self.empty_queue(h.state());
        if let Some(fd) = self.endpoint(h.state()) {
            h.close(fd);
        }
        if let Some(d) = &self.datagram {
            d.endpoint.set(None);
        }
    }
    // The poll events of a datagram socket: the host says whether a datagram has arrived and whether it would take one. A socket without an
    // endpoint has nothing to read and can send, which makes the endpoint.
    pub(crate) fn poll_datagram(&self, h: &Host, events: u16) -> u16 {
        const POLLIN: u16 = 1;
        const POLLOUT: u16 = 4;
        const POLLERR: u16 = 8;
        let held = self.netlink_unread() || self.has_queued();
        let pending = (if self.view(|st| st.err != 0) { POLLERR } else { 0 }) | (if held { events & POLLIN } else { 0 });
        match self.endpoint(h.state()) {
            Some(fd) => {
                // The host can end a wait for this descriptor, whatever was asked of it.
                h.state().host_wait.set(true);
                (h.poll(fd, events & (POLLIN | POLLOUT)) & (POLLIN | POLLOUT)) | pending
            }
            None => (events & POLLOUT) | pending,
        }
    }
    pub(super) fn packet_control(&self) -> Vec<(i32, i32, Vec<u8>)> {
        let Some(info) = self.datagram.as_ref().and_then(|d| d.info.get()) else { return Vec::new() };
        let mut out = Vec::new();
        let destination = Addr::Inet(info.dst, info.port);
        if is_v4(&info.dst) {
            let ip = info.dst.get(12..).unwrap_or_default();
            if self.kept_value(0, 8, 0) != 0 {
                out.push((0, 8, [1u32.to_le_bytes().as_slice(), ip, ip].concat()));
            }
            if self.kept_value(0, 12, 0) != 0 {
                out.push((0, 2, info.ttl.to_le_bytes().to_vec()));
            }
            if self.kept_value(0, 13, 0) != 0 {
                out.push((0, 1, vec![info.tos.to_le_bytes()[0]]));
            }
            if self.kept_value(0, 20, 0) != 0 {
                out.push((0, 20, destination.encode(AF_INET)));
            }
        } else {
            if self.kept_value(41, 49, 0) != 0 {
                out.push((41, 50, [info.dst.as_slice(), &1u32.to_le_bytes()].concat()));
            }
            if self.kept_value(41, 51, 0) != 0 {
                out.push((41, 52, info.ttl.to_le_bytes().to_vec()));
            }
            if self.kept_value(41, 66, 0) != 0 {
                out.push((41, 67, info.tos.to_le_bytes().to_vec()));
            }
            if self.kept_value(41, 74, 0) != 0 {
                out.push((41, 74, destination.encode(AF_INET6)));
            }
        }
        out
    }

    // The source of the datagram received last as the socket's family names it, for recvfrom and recvmsg; and whether that datagram was cut.
    pub(crate) fn datagram_source(&self) -> Vec<u8> {
        // What a netlink socket receives comes from the kernel, whose port is 0.
        if self.netlink().is_some() {
            return armuser_linux_logic::sockets::address::NetlinkAddr::KERNEL.encode();
        }
        self.datagram.as_ref().and_then(|d| d.from.try_borrow().ok().map(|from| from.encode(self.family))).unwrap_or_default()
    }
    // The name of the socket as getsockname tells it: a socket bound to the wildcard address that is connected to an address of the run has the loopback
    // address it leaves from.
    pub(crate) fn datagram_local(&self) -> Vec<u8> {
        self.view(|st| match (&st.local, &st.remote) {
            (Addr::Inet(ip, port), Addr::Inet(to, _)) if (*ip == ANY4 || *ip == ANY6) && !st.remote.outside() => {
                Addr::Inet(if is_v4(to) || *ip == ANY4 { LOOPBACK4 } else { LOOPBACK6 }, *port).encode(self.family)
            }
            (local, _) => local.encode(self.family),
        })
    }
    pub(crate) fn datagram_flags(&self) -> u32 {
        if self.datagram.as_ref().is_some_and(|d| d.cut.get()) {
            MSG_TRUNC
        } else {
            0
        }
    }
}

impl Proc {
    pub(super) fn bind_datagram(&self, s: &Rc<Sock>, Inet { ip, port }: Inet) -> Result<(), Errno> {
        let mut global = self.h.state().datagrams.try_borrow_mut().map_err(|_| Errno::EIO)?;
        global.bind(s, Inet { ip, port })?;
        if let Some(d) = &s.datagram {
            d.named.set(port != 0 || ip != Addr::any(s.family))
        }
        Ok(())
    }
}
impl Sock {
    // Whether a getpeername has a peer to tell: a connection, or the destination of a datagram socket.
    pub(crate) fn has_peer(&self) -> bool {
        self.connected() || self.aimed() || self.netlink().is_some() || self.view(|st| st.linked)
    }
}
