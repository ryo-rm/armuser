// The datagram sockets of the internet families, which reach the world outside the run through the host (host.h, "Datagrams"), and the ones of the local
// family, which name no peer: see Proc::datagram_peer_error. The rows are those
// of sockets.rs, whose handlers come here for a socket that has a Datagram. The kernel's answers are in tests/e2e/linux/datagram.c.
//
// A datagram socket is a Sock (sockets_state.rs) that never connects in the sense of a stream: its name, the destination a connect keeps and
// its options are in the state every socket has, and what is its own is here. A datagram the guest sends goes to the host at once, and one
// that arrived stays in the host until a receive of the guest takes it. The layer holds a datagram only when the guest asked for the length
// of the next one (FIONREAD), and then that one, charged to the budget, until the receive.
//
// The endpoint of the host is made at the first datagram the socket sends outside the run, and is a cache: a restore leaves the socket with
// an endpoint of a host that is gone, and the next send or receive makes one on the host of the restored run. Nothing the socket owns is lost
// by that. The datagrams that were on their way are lost, as any datagram may be, and the guest asks again as it does on a network.
//
// A datagram to an address of the run (the loopback addresses) goes to the socket of the run bound there (datagrams_run_state.rs). What is not
// here stops the run by name: a receive that waits on a socket that has no name and has sent nothing outside, since nothing can arrive at it.
use super::netlink_state::Netlink;
#[path = "datagrams_run_state.rs"]
mod run;
use super::sockets_state::{
    is_v4, overlap, Addr, Cred, Sock, AF_INET, AF_INET6, AF_UNIX, ANY4, ANY6, EADDRINUSE, EADDRNOTAVAIL, ECONNREFUSED, ENOBUFS, ENOTCONN, LOOPBACK4,
    LOOPBACK6, SOCKET_COST,
};
use crate::syscall::*;
use crate::thread::Wait;
use crate::{File, Proc};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

pub(crate) const IPPROTO_UDP: u64 = 17;
const EACCES: i32 = 13;
const EDESTADDRREQ: i32 = 89;
const EPROTOTYPE: i32 = 91;
const ENETUNREACH: i32 = 101;
const MSG_TRUNC: u32 = 0x20;
const MSG_PEEK: u64 = 2;
// The longest datagram each family carries: 65535 bytes less the headers of UDP and of IPv4, or of UDP alone.
const LONGEST4: u64 = 65507;
const LONGEST6: u64 = 65527;
// The ports the layer chooses from, in order, as it chooses the ports of streams (sockets_state.rs): two runs name the same ports.
const PORT_FIRST: u16 = 32768;
const PORT_LAST: u16 = 60999;
// The datagrams one receive drops (from another source than the one a connected socket has) before it answers that none has arrived, so that
// a host cannot keep a call of the guest in the layer.
const DROPS: usize = 64;
pub(crate) const TO_OUTSIDE: &str = "of a datagram to an address outside the run";
pub(crate) const NOTHING_SENT: &str = "that waits on a datagram socket that has no name and has sent nothing outside the run";
pub(crate) const BIND_LOCAL: &str = "of a datagram socket of the local family";
pub(crate) const TO_HOST_SOCKET: &str = "to a socket of the host";
pub(crate) const RECVERR_STREAM: &str = "of IP_RECVERR on a stream socket";
pub(crate) const IP_RECVERR: u64 = 11;
pub(crate) const IPV6_RECVERR: u64 = 25;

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
    // IP_RECVERR or IPV6_RECVERR: the socket asks for the errors of the path. It is kept and read back: a host reports none (host.h), so a
    // socket that asks sees what one that does not ask sees, and the queue of errors (MSG_ERRQUEUE) stays a stop of the receive flags.
    errors: Cell<bool>,
    // The datagram that FIONREAD took from the host to tell its length, until a receive takes it: its source, its bytes and its whole length.
    held: RefCell<Option<(Addr, Vec<u8>, usize)>>,
    // The datagrams that arrived from sockets of the run and wait for a receive (datagrams_run_state.rs), and whether the socket closed.
    inbox: RefCell<run::Inbox>,
    closed: Cell<bool>,
    // The socket was given its name by a bind, which a disconnect keeps; the name a send or a connect gave goes with the disconnect.
    named: Cell<bool>,
    // A netlink socket answers from the layer's own facts and has no endpoint at the host (netlink_state.rs).
    pub(crate) netlink: Option<Netlink>,
}

impl Datagram {
    pub(crate) fn of_netlink(n: Netlink) -> Datagram {
        Datagram { netlink: Some(n), ..Default::default() }
    }
}

// What a receive finds.
enum Next {
    Got(Addr, Vec<u8>, usize),
    // None has arrived yet.
    None,
    // None can arrive: the socket has sent nothing.
    Never,
    // The answer of the call: an errno of the host, or a stop.
    Answer(i64),
}

// What every process shares: HostState::datagrams. The ports of datagrams are their own, apart from the ports of streams.
#[derive(Default)]
pub(crate) struct Global {
    ports: Vec<Weak<Sock>>,
    last_port: u16,
}

impl Global {
    // The sockets that have a name, in the order they were bound.
    fn bound(&self) -> impl Iterator<Item = Rc<Sock>> + '_ {
        self.ports.iter().filter_map(|p| p.upgrade())
    }
    // Gives the socket the address with the port, or with one the layer chooses when it is 0: the next free one after the one chosen last.
    fn bind(&mut self, s: &Rc<Sock>, ip: [u8; 16], port: u16) -> Result<(), i32> {
        self.ports.retain(|p| p.strong_count() != 0);
        // The address, the port, SO_REUSEADDR and IPV6_V6ONLY of each socket that has a name.
        let used: Vec<([u8; 16], u16, bool, bool)> = self
            .bound()
            .filter_map(|p| p.with(|st| if let Addr::Inet(ip, port) = st.local { Some((ip, port, st.reuseaddr, st.v6only)) } else { None }))
            .collect();
        let (reuse, only) = s.with(|st| (st.reuseaddr, st.v6only));
        let port = match port {
            0 => {
                let span = (PORT_LAST - PORT_FIRST) as u32 + 1;
                let start = if (PORT_FIRST..=PORT_LAST).contains(&self.last_port) { (self.last_port - PORT_FIRST) as u32 + 1 } else { 0 };
                let free = (0..span).map(|i| PORT_FIRST + ((start + i) % span) as u16).find(|p| !used.iter().any(|u| u.1 == *p));
                self.last_port = free.ok_or(EADDRINUSE)?;
                self.last_port
            }
            // Two sockets share a port when both have SO_REUSEADDR, and sockets bound to addresses that no datagram reaches both of share it too.
            port if used.iter().any(|u| u.1 == port && overlap(&u.0, u.3, &ip, only) && !(u.2 && reuse)) => return Err(EADDRINUSE),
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
    // Whether the socket is a datagram socket that a connect gave a destination.
    pub(crate) fn aimed(&self) -> bool {
        self.datagram.is_some() && self.with(|st| st.remote != Addr::None)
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
            if let Some(held) = d.held.try_borrow_mut().ok().and_then(|mut h| h.take()) {
                h.state().release(held.1.len() as u64);
            }
        }
    }
    // The poll events of a datagram socket: the host says whether a datagram has arrived and whether it would take one. A socket without an
    // endpoint has nothing to read and can send, which makes the endpoint.
    pub(crate) fn poll_datagram(&self, h: &Host, events: u16) -> u16 {
        const POLLIN: u16 = 1;
        const POLLOUT: u16 = 4;
        const POLLERR: u16 = 8;
        let held =
            self.datagram.as_ref().is_some_and(|d| d.held.try_borrow().is_ok_and(|h| h.is_some())) || self.netlink_unread() || self.has_queued();
        let pending = (if self.with(|st| st.err != 0) { POLLERR } else { 0 }) | (if held { events & POLLIN } else { 0 });
        match self.endpoint(h.state()) {
            Some(fd) => {
                // The host can end a wait for this descriptor, whatever was asked of it.
                h.state().host_wait.set(true);
                (h.poll(fd, events & (POLLIN | POLLOUT)) & (POLLIN | POLLOUT)) | pending
            }
            None => (events & POLLOUT) | pending,
        }
    }
    // The source of the datagram received last as the socket's family names it, for recvfrom and recvmsg; and whether that datagram was cut.
    pub(crate) fn datagram_source(&self) -> Vec<u8> {
        // What a netlink socket receives comes from the kernel, whose port is 0.
        if self.netlink().is_some() {
            return self.netlink_name(true);
        }
        self.datagram.as_ref().and_then(|d| d.from.try_borrow().ok().map(|from| from.encode(self.family))).unwrap_or_default()
    }
    // The name of the socket as getsockname tells it: a socket bound to the wildcard address that is connected to an address of the run has the loopback
    // address it leaves from.
    pub(crate) fn datagram_local(&self) -> Vec<u8> {
        self.with(|st| match (&st.local, &st.remote) {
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

// The 18 bytes the host table names a destination or a source by (host.h, ARMU_HOST_DATAGRAM_UDP).
fn name_of(ip: &[u8; 16], port: u16) -> [u8; 18] {
    let mut name = [0u8; 18];
    for (to, from) in name.iter_mut().zip(ip.iter().chain(port.to_be_bytes().iter())) {
        *to = *from;
    }
    name
}
// The errno of an answer of the host, which the layer does not trust: a value no errno has is EIO.
pub(super) fn host_errno(r: i32) -> i64 {
    err(r.checked_neg().filter(|e| (1..4096).contains(e)).unwrap_or(ARMU_ERRNO_EIO))
}

impl Proc {
    // socket: a datagram socket of an internet family. Its protocol is UDP, by its number or by 0.
    pub(crate) fn datagram_new(&mut self, family: u16, protocol: u64) -> Result<Rc<Sock>, i64> {
        // The local family has one protocol, which is 0 or its own number (PF_UNIX).
        let own = if family == AF_UNIX { 1 } else { IPPROTO_UDP };
        if protocol != 0 && protocol != own {
            return Err(err(ARMU_ERRNO_EPROTONOSUPPORT));
        }
        if !self.charge(SOCKET_COST) {
            return Err(err(ENOBUFS));
        }
        Ok(Sock::new_datagram(family, self.cred()))
    }

    // The address at addr of len bytes, as a datagram socket of the family takes one for a bind, a connect or a send. A socket of AF_INET6
    // takes an address of AF_INET too, as its mapped address.
    fn datagram_address(&self, s: &Sock, addr: u64, len: u64) -> Result<Addr, i64> {
        let len = len as u32 as u64; // socklen_t is an int: the upper half of the register is not part of it
        if len > 128 {
            return Err(err(ARMU_ERRNO_EINVAL));
        }
        let raw = self.mem.read_vec(addr, len).ok_or(err(ARMU_ERRNO_EFAULT))?;
        let family = u16::from_le_bytes([raw.first().copied().unwrap_or(0), raw.get(1).copied().unwrap_or(0)]);
        if raw.len() < 16 {
            return Err(err(ARMU_ERRNO_EINVAL));
        }
        if family == AF_INET {
            return Addr::inet(AF_INET, &raw).ok_or(err(ARMU_ERRNO_EINVAL));
        }
        if s.family == AF_INET || family != AF_INET6 {
            return Err(err(ARMU_ERRNO_EAFNOSUPPORT));
        }
        if raw.len() < 24 {
            return Err(err(ARMU_ERRNO_EINVAL));
        }
        Addr::inet(AF_INET6, &raw).ok_or(err(ARMU_ERRNO_EINVAL))
    }

    // The socket takes a name of the layer's choosing when it has none: the unspecified address of its family and the next free port. The
    // address its datagrams leave from is the host's, which the table does not ask for.
    fn datagram_autobind(&mut self, s: &Rc<Sock>) -> Result<(), i64> {
        if s.with(|st| st.local != Addr::None) {
            return Ok(());
        }
        let Ok(mut global) = self.h.state().datagrams.try_borrow_mut() else { return Err(err(ARMU_ERRNO_EIO)) };
        global.bind(s, Addr::any(s.family), 0).map_err(|_| err(EADDRNOTAVAIL))
    }

    // bind: the wildcard address of the family and a port, which the layer keeps: a resolver binds so before its first query.
    pub(crate) fn datagram_bind(&mut self, s: &Rc<Sock>, addr: u64, len: u64) -> i64 {
        if s.netlink().is_some() {
            return self.netlink_bind(s, addr, len);
        }
        // A datagram socket of the local family names no peer: nobody in the run holds one with a name.
        if s.local() {
            return self.limit("bind", BIND_LOCAL, "");
        }
        let len = len as u32 as u64;
        if len > 128 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(raw) = self.mem.read_vec(addr, len) else { return err(ARMU_ERRNO_EFAULT) };
        if raw.len() < if s.family == AF_INET { 16 } else { 24 } {
            return err(ARMU_ERRNO_EINVAL);
        }
        if u16::from_le_bytes([raw.first().copied().unwrap_or(0), raw.get(1).copied().unwrap_or(0)]) != s.family {
            return err(ARMU_ERRNO_EAFNOSUPPORT);
        }
        let Some(Addr::Inet(ip, port)) = Addr::inet(s.family, &raw) else { return err(ARMU_ERRNO_EINVAL) };
        if Addr::Inet(ip, port).outside() {
            return self.limit("bind", "to an address outside the run", "");
        }
        if s.with(|st| st.local != Addr::None) {
            return err(ARMU_ERRNO_EINVAL);
        }
        // The ports below 1024 are root's.
        if (1..1024).contains(&port) && self.uid != 0 {
            return err(EACCES);
        }
        let Ok(mut global) = self.h.state().datagrams.try_borrow_mut() else { return err(ARMU_ERRNO_EIO) };
        match global.bind(s, ip, port) {
            Ok(()) => {
                if let Some(d) = &s.datagram {
                    d.named.set(true);
                }
                0
            }
            Err(e) => err(e),
        }
    }

    // connect: the socket keeps the destination, for the sends that name none and to drop what arrives from elsewhere. No datagram moves and
    // the host is not asked (host.h). An address of no family ends it.
    pub(crate) fn datagram_connect(&mut self, s: &Rc<Sock>, addr: u64, len: u64) -> i64 {
        let len = len as u32 as u64;
        if len > 128 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(raw) = self.mem.read_vec(addr, len) else { return err(ARMU_ERRNO_EFAULT) };
        if raw.len() < 2 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if s.netlink().is_some() {
            return self.netlink_connect(s, &raw);
        }
        if raw.get(..2) == Some(&[0, 0][..]) {
            // A name the kernel gave the socket goes with the destination; one a bind gave stays.
            let named = s.datagram.as_ref().is_some_and(|d| d.named.get());
            s.with(|st| {
                st.remote = Addr::None;
                if !named {
                    st.local = Addr::None;
                }
            });
            return 0;
        }
        if s.local() {
            return self.datagram_peer_error("connect", &raw);
        }
        let to = match self.datagram_address(s, addr, len) {
            Ok(to) => to,
            Err(e) => return e,
        };
        if s.family == AF_INET6 && to.is_v4() && s.with(|st| st.v6only) {
            return err(ENETUNREACH);
        }
        if let Err(e) = self.datagram_autobind(s) {
            return e;
        }
        s.with(|st| st.remote = to);
        0
    }

    // The answer for a datagram socket of the local family that names the peer raw (a sockaddr_un) in a connect or a send. Nobody in the run holds a datagram
    // socket with a name (bind stops), so no name has one, and the kernel's answers follow from what the name is: a path to nothing is the error of the walk,
    // the path of a stream socket of the run is of the wrong type, any other path (a file that is no socket, a directory, a socket nobody holds) and every
    // abstract name refuse (the abstract names are looked up by type). The kernel's answers are recorded in tests/e2e/linux/sockets.c.
    fn datagram_peer_error(&mut self, call: &str, raw: &[u8]) -> i64 {
        if !(3..=110).contains(&raw.len()) || raw.get(..2) != Some(&AF_UNIX.to_le_bytes()[..]) {
            return err(ARMU_ERRNO_EINVAL);
        }
        let name = raw.get(2..).unwrap_or_default();
        if name.first().is_none_or(|&c| c == 0) {
            return err(ECONNREFUSED);
        }
        let given: Vec<u8> = name.iter().copied().take_while(|&c| c != 0).collect();
        let path = match self.resolve_name(AT_FDCWD as i64, &given) {
            Ok(path) => path,
            Err(e) => return e,
        };
        let mut found = ArmuHostStat::default();
        let r = self.h.stat(&path, 0, &mut found);
        if r < 0 {
            return host_errno(r);
        }
        // A socket file that is the host's own may have a listener the layer cannot reach.
        if found.mode & 0o170000 == 0o140000 {
            return self.limit(call, TO_HOST_SOCKET, "");
        }
        let ours = found.mode & 0o170000 == 0o100000 && self.h.state().sockets.try_borrow().is_ok_and(|g| g.at_inode(found.ino).is_some());
        err(if ours { EPROTOTYPE } else { ECONNREFUSED })
    }

    // write, sendto, sendmsg, sendmmsg: the guest ranges parts are one datagram, to the address at name when the call has one and to the
    // destination of a connect otherwise. A host without room is a wait unless nonblock; the datagram is read again when the call runs again.
    // call names the call for a stop (a write is told as a sendto).
    pub(crate) fn datagram_send(&mut self, s: &Rc<Sock>, parts: &[(u64, u64)], name: Option<(u64, u64)>, nonblock: bool, call: &str) -> i64 {
        if s.netlink().is_some() {
            return self.netlink_send(s, parts, name, call);
        }
        if s.local() {
            let Some((addr, len)) = name else { return err(ENOTCONN) };
            if len > 128 {
                return err(ARMU_ERRNO_EINVAL);
            }
            return match self.mem.read_vec(addr, len) {
                Some(raw) => self.datagram_peer_error(call, &raw),
                None => err(ARMU_ERRNO_EFAULT),
            };
        }
        let to = match name {
            Some((addr, len)) => match self.datagram_address(s, addr, len) {
                Ok(to) => to,
                Err(e) => return e,
            },
            None => s.with(|st| st.remote.clone()),
        };
        // A send gives the socket its port, whether or not it then goes: a kernel does so before it looks for the destination.
        if let Err(e) = self.datagram_autobind(s) {
            return e;
        }
        let Addr::Inet(ip, port) = &to else { return err(EDESTADDRREQ) };
        if s.family == AF_INET6 && to.is_v4() && s.with(|st| st.v6only) {
            return err(ENETUNREACH);
        }
        if *port == 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let total = parts.iter().fold(0u64, |t, p| t.saturating_add(p.1));
        if total > if to.is_v4() { LONGEST4 } else { LONGEST6 } {
            return err(ARMU_ERRNO_EMSGSIZE);
        }
        // An error that an earlier datagram left (the kernel's ICMP error) is the answer of the next send, which sends nothing.
        let pending = s.with(|st| std::mem::take(&mut st.err));
        if pending != 0 {
            return err(pending);
        }
        let mut bytes = Vec::with_capacity(total as usize);
        for &(base, len) in parts {
            if len == 0 {
                continue;
            }
            let Some(part) = self.mem.read_vec(base, len) else { return err(ARMU_ERRNO_EFAULT) };
            bytes.extend_from_slice(&part);
        }
        if !to.outside() {
            // A socket that is connected to the address learns that no socket is bound there from the next call it makes.
            if !self.deliver(s, &to, bytes) && s.with(|st| st.remote == to) {
                s.with(|st| st.err = ECONNREFUSED);
            }
            return total as i64;
        }
        // The three functions come together; a table with only some of them would let a query go and its answer never come.
        if !self.h.has_datagrams() {
            return self.limit(call, TO_OUTSIDE, "");
        }
        let Some(d) = &s.datagram else { return err(ARMU_ERRNO_EINVAL) };
        let fd = match s.endpoint(self.h.state()) {
            Some(fd) => fd,
            None => {
                let fd = self.h.open_datagram(ARMU_HOST_DATAGRAM_UDP);
                if fd == -ARMU_ERRNO_ENOSYS {
                    return self.limit(call, TO_OUTSIDE, "");
                }
                if fd < 0 {
                    return host_errno(fd);
                }
                d.endpoint.set(Some((fd, self.h.state().epoch.get())));
                fd
            }
        };
        d.sent.set(true);
        let r = self.h.sendto(fd, &name_of(ip, *port), &bytes);
        if r >= 0 {
            return total as i64;
        }
        if r == -ARMU_ERRNO_ENOSYS {
            return self.limit(call, TO_OUTSIDE, "");
        }
        if r != -ARMU_ERRNO_EAGAIN {
            return host_errno(r);
        }
        if nonblock {
            return err(ARMU_ERRNO_EAGAIN);
        }
        self.h.state().host_wait.set(true);
        self.wait_for(Wait::Retry, None)
    }

    // The datagram that arrived first, of which the caller takes at most want bytes: the one the socket holds, or the next the host has for it.
    // call names the call for a stop.
    // With peek the datagram stays for the receive that follows.
    fn datagram_next(&mut self, s: &Rc<Sock>, want: usize, call: &str, peek: bool) -> Next {
        let Some(d) = &s.datagram else { return Next::Answer(err(ARMU_ERRNO_EINVAL)) };
        if peek {
            if let Some(held) = d.held.try_borrow().ok().and_then(|h| h.clone()) {
                return Next::Got(held.0, held.1, held.2);
            }
        } else if let Some(held) = d.held.try_borrow_mut().ok().and_then(|mut h| h.take()) {
            self.h.state().release(held.1.len() as u64);
            return Next::Got(held.0, held.1, held.2);
        }
        if let Some((from, bytes)) = s.dequeue(self.h.state(), peek) {
            let whole = bytes.len();
            return Next::Got(from, bytes, whole);
        }
        if s.netlink().is_some() {
            return match self.netlink_take(s) {
                Some(message) => {
                    let whole = message.len();
                    Next::Got(Addr::None, message, whole)
                }
                None => Next::Never,
            };
        }
        let fd = match s.endpoint(self.h.state()) {
            Some(fd) => fd,
            // A socket that sent nothing outside is reached by the sockets of the run, when it has a name; with none nobody knows it.
            None if !d.sent.get() && s.with(|st| st.local != Addr::None) => return Next::None,
            None if !d.sent.get() => return Next::Never,
            // The endpoint was one of a host that is gone (a restore): the socket goes on with one of this host.
            None => {
                let fd = self.h.open_datagram(ARMU_HOST_DATAGRAM_UDP);
                if fd == -ARMU_ERRNO_ENOSYS {
                    return Next::Answer(self.limit(call, TO_OUTSIDE, ""));
                }
                if fd < 0 {
                    return Next::Answer(host_errno(fd));
                }
                d.endpoint.set(Some((fd, self.h.state().epoch.get())));
                fd
            }
        };
        let mut buf = vec![0u8; want];
        let remote = s.with(|st| st.remote.clone());
        for _ in 0..DROPS {
            let mut name = [0u8; 18];
            let r = self.h.recvfrom(fd, &mut name, &mut buf);
            if r == -ARMU_ERRNO_EAGAIN {
                break;
            }
            if r == -ARMU_ERRNO_ENOSYS {
                return Next::Answer(self.limit(call, TO_OUTSIDE, ""));
            }
            if r < 0 {
                return Next::Answer(host_errno(r));
            }
            let mut ip = [0u8; 16];
            ip.copy_from_slice(name.get(..16).unwrap_or(&[0; 16]));
            let from = Addr::Inet(ip, u16::from_be_bytes([name[16], name[17]]));
            // A connected socket takes the datagrams of its destination alone, and a socket of AF_INET cannot name a source of the other family.
            if (remote != Addr::None && remote != from) || (s.family == AF_INET && !from.is_v4()) {
                continue;
            }
            buf.truncate(r as usize);
            // The host has no call that leaves a datagram where it is, so a peek takes it and the layer keeps it for the receive.
            if peek && self.charge(buf.len() as u64) {
                if let Ok(mut held) = d.held.try_borrow_mut() {
                    *held = Some((from.clone(), buf.clone(), r as usize));
                }
            }
            return Next::Got(from, buf, r as usize);
        }
        self.h.state().host_wait.set(true);
        Next::None
    }

    // read, recvfrom, recvmsg, recvmmsg: the datagram that arrived first, into the guest ranges parts; what does not fit them is dropped with
    // it. None yet is a wait unless nonblock. The socket keeps the source and whether the datagram was cut, for the call to tell.
    // flags are MSG_PEEK, which leaves the datagram, and MSG_TRUNC, which makes the result the whole length of a datagram that did not fit.
    pub(crate) fn datagram_receive(&mut self, s: &Rc<Sock>, parts: &[(u64, u64)], nonblock: bool, flags: u64) -> i64 {
        let Some(d) = &s.datagram else { return err(ARMU_ERRNO_EINVAL) };
        let peek = flags & MSG_PEEK != 0;
        // Each range must begin in guest memory before the host is asked, so that no datagram leaves it for a buffer that has no byte. A range
        // that runs out of memory takes what lies before the end, as a kernel's copy does: a datagram that is longer is lost with EFAULT.
        let mut want = 0u64;
        for &(base, len) in parts {
            if len != 0 && (!self.mem.contains(base, 1) || base.checked_add(len).is_none_or(|end| end > crate::syscall::USER_END)) {
                return err(ARMU_ERRNO_EFAULT);
            }
            want = want.saturating_add(len).min(65535);
        }
        // An error that an earlier send left comes before the datagrams that are waiting.
        let pending = s.with(|st| std::mem::take(&mut st.err));
        if pending != 0 {
            return err(pending);
        }
        let (from, bytes, whole) = match self.datagram_next(s, want as usize, "recvfrom", peek) {
            Next::Got(from, bytes, whole) => (from, bytes, whole),
            Next::Answer(answer) => return answer,
            Next::Never if !nonblock => return self.limit("recvfrom", NOTHING_SENT, ""),
            Next::Never | Next::None if nonblock => return err(ARMU_ERRNO_EAGAIN),
            Next::Never | Next::None => return self.socket_wait(s, "recvfrom"),
        };
        let got = bytes.len().min(want as usize);
        let mut at = 0usize;
        for &(base, len) in parts {
            let n = len.min((got - at) as u64) as usize; // the length is the guest's 64 bits, whatever the width of a usize
            if n != 0 && self.put(base, bytes.get(at..at + n).unwrap_or_default()).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
            at += n;
        }
        if let Ok(mut source) = d.from.try_borrow_mut() {
            *source = from;
        }
        d.cut.set(whole > got);
        if flags & MSG_TRUNC as u64 != 0 {
            whole as i64
        } else {
            got as i64
        }
    }

    // ioctl FIONREAD: the length of the datagram a receive would take, 0 when none has arrived. The table has no call that tells a length
    // without taking the datagram, so the layer takes it and holds it for the receive: the one datagram a socket ever holds, charged to the
    // budget while it waits. One the budget has no room for is lost, as it is when the buffer of a socket is full.
    pub(crate) fn datagram_pending(&mut self, s: &Rc<Sock>) -> Result<i64, i64> {
        let Some(d) = &s.datagram else { return Err(err(ARMU_ERRNO_EINVAL)) };
        if let Some(n) = s.queued_length() {
            return Ok(n as i64);
        }
        match self.datagram_next(s, 65535, "recvfrom", false) {
            Next::Got(from, bytes, whole) => {
                let n = bytes.len();
                if !self.charge(n as u64) {
                    return Ok(0);
                }
                if let Ok(mut held) = d.held.try_borrow_mut() {
                    *held = Some((from, bytes, whole));
                }
                Ok(n as i64)
            }
            Next::Answer(answer) => Err(answer),
            Next::Never | Next::None => Ok(0),
        }
    }

    // The message of sendmsg and sendmmsg at msg, whose vector is parts: its name is the destination, when it has one.
    pub(crate) fn datagram_sendmsg(&mut self, f: &File, s: &Rc<Sock>, msg: u64, parts: &[(u64, u64)], flags: u64, nonblock: bool, call: &str) -> i64 {
        let Some(head) = crate::abi!(self, self.arm_message_name(msg), self.mem.read_array::<16>(msg)) else { return err(ARMU_ERRNO_EFAULT) };
        let word = |at: usize| u64::from_le_bytes(head.get(at..at + 8).and_then(|b| b.try_into().ok()).unwrap_or([0; 8]));
        let (name, len) = (word(0), word(8) as u32 as u64);
        let nonblock = nonblock || f.status.get() as u64 & O_NONBLOCK != 0 || flags & MSG_DONTWAIT != 0;
        self.datagram_send(s, parts, (name != 0 && len != 0).then_some((name, len)), nonblock, call)
    }

    // setsockopt and getsockopt of IP_RECVERR and IPV6_RECVERR, which a resolver sets on its datagram socket. at is the value of a setsockopt
    // of n bytes, or the buffer of a getsockopt whose length is at n.
    pub(crate) fn receive_errors(&mut self, s: &Rc<Sock>, call: &str, at: u64, n: u64) -> i64 {
        let Some(d) = &s.datagram else { return self.limit(call, RECVERR_STREAM, "") };
        if call == "setsockopt" {
            if (n as i32) < 4 {
                return err(ARMU_ERRNO_EINVAL);
            }
            let Some(v) = self.mem.read_u32(at) else { return err(ARMU_ERRNO_EFAULT) };
            d.errors.set(v != 0);
            return 0;
        }
        let Some(len) = self.mem.read_u32(n) else { return err(ARMU_ERRNO_EFAULT) };
        if (len as i32) < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let answer = (d.errors.get() as i32).to_le_bytes();
        let k = (len as usize).min(answer.len());
        if self.put(at, answer.get(..k).unwrap_or_default()).is_none() || self.put(n, &(k as u32).to_le_bytes()).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        0
    }

    // setsockopt and getsockopt of a datagram socket ask for the levels a datagram socket has: the options of a stream are another protocol's.
    // Some is the answer of the call.
    pub(crate) fn datagram_level(&mut self, call: &str, level: u64, option: u64) -> Option<i64> {
        const IPPROTO_TCP: u64 = 6;
        match level {
            IPPROTO_TCP => Some(err(if call == "setsockopt" { ARMU_ERRNO_ENOPROTOOPT } else { ARMU_ERRNO_EOPNOTSUPP })),
            IPPROTO_UDP if !super::options_state::has_rule(level, option) => Some(self.limit(call, "of an option of IPPROTO_UDP", "")),
            _ => None,
        }
    }
}

impl Sock {
    // Whether a getpeername has a peer to tell: a connection, or the destination of a datagram socket.
    pub(crate) fn has_peer(&self) -> bool {
        self.connected() || self.aimed() || self.netlink().is_some()
    }
}
