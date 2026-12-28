// Sockets: the rows of the call table (table.rs) that belong to this group, one each, and their handlers. What a socket is and holds is in
// sockets_state.rs, and what a datagram socket does in datagrams_state.rs. The kernel's answers are in tests/e2e/linux/sockets.c.
use super::datagrams_state::{IPPROTO_UDP, IPV6_RECVERR, IP_RECVERR, NOTHING_SENT, TO_HOST_SOCKET, TO_OUTSIDE};
use super::netlink_state::AF_NETLINK;
use super::passing_state::{Attachment, Delivery};
use super::sockets_state::*;
use crate::syscall::*;
use crate::thread::Wait;
use crate::{After, File, Proc, Special};
use std::rc::Rc;

const CLOSED_WHILE_WAITING: &str = "of a socket that another thread closes while the receive waits on it";
const SOCK_NONBLOCK: u64 = O_NONBLOCK;
const SOCK_CLOEXEC: u64 = O_CLOEXEC;
const SOCK_MAX: u64 = 11;
const SOCK_PACKET: u64 = 10;
const IPPROTO_MAX: i32 = 263;
pub(crate) const MIN_RCVBUF: i32 = 2304;
const SO_REUSEADDR: u64 = 2;
const SO_KEEPALIVE: u64 = 9;
const SO_LINGER: u64 = 13;
const SO_PEERCRED: u64 = 17;
const SO_ACCEPTCONN: u64 = 30;
const IPPROTO_IP: u64 = 0;
const IPPROTO_TCP: u64 = 6;
const IPPROTO_IPV6: u64 = 41;
const TCP_NODELAY: u64 = 1;
const TCP_CORK: u64 = 3;
const TCP_INFO: u64 = 11;
const TCP_KEEPIDLE: u64 = 4;
const TCP_KEEPINTVL: u64 = 5;
const TCP_KEEPCNT: u64 = 6;
const TCP_FASTOPEN_CONNECT: u64 = 30;
const MSG_FASTOPEN: u64 = 0x2000_0000;
const FAST_OPEN_WAITS: &str = "with MSG_FASTOPEN on a socket that waits";
const FAST_OPEN_CONNECT: &str = "of a socket with TCP_FASTOPEN_CONNECT";
const IPV6_V6ONLY: u64 = 26;
const MSG_WAITFORONE: u64 = 0x10000;
pub(crate) const MSG_PEEK: u64 = 2;
const MSG_CTRUNC: u32 = 8;
const MSG_CMSG_CLOEXEC: u64 = 0x4000_0000;
pub(crate) const MSG_TRUNC: u64 = 0x20;
const EACCES: i32 = 13;
const ENETUNREACH: i32 = 101;
const EPROTOTYPE: i32 = 91;
// struct mmsghdr: a struct msghdr of 56 bytes, then the length of the message as an unsigned int.
const MMSGHDR: u64 = 64;
// The most messages one sendmmsg or recvmmsg takes (UIO_MAXIOV): a longer vector is cut to it.
const MESSAGES_MAX: u64 = 1024;

const TCP_KEPT: &[(&str, u64)] = &[
    ("TCP_NODELAY", TCP_NODELAY),
    ("TCP_CORK", TCP_CORK),
    ("TCP_INFO", TCP_INFO),
    ("TCP_KEEPIDLE", TCP_KEEPIDLE),
    ("TCP_KEEPINTVL", TCP_KEEPINTVL),
    ("TCP_KEEPCNT", TCP_KEEPCNT),
    ("TCP_FASTOPEN_CONNECT", TCP_FASTOPEN_CONNECT),
];
const OUTSIDE: &str = "to an address outside the run";
const NO_SHUTDOWN: &str = "of a connection outside the run on a host without shutdown";
const BOUND_OUTSIDE: &str = "of a socket bound to a loopback address to an address outside the run";
const AF_PACKET: u16 = 17;
const EPERM: i32 = 1;
const ESOCKTNOSUPPORT: i32 = 94;
const PF_UNIX: u64 = 1;
const WAITALL: &str = "with MSG_WAITALL that waits for all the bytes";
const MSG_OOB: u64 = 1;
const MSG_ERRQUEUE: u64 = 0x2000;
const MSG_WAITALL: u64 = 0x100;
const MSG_MORE: u64 = 0x8000;

pub(crate) const ROWS: &[Call] = &[
    call("socketpair", "", &[], &[], |p, a| {
        let a = ints(a, [0, 1, 2]);
        p.socketpair(a[0], a[1], a[2], a[3])
    }),
    // The host functions of these rows are those of a connection outside the run (host.h, "Streams"); a connection of the run reaches none.
    call("shutdown", "shutdown", &[], &[NO_SHUTDOWN, "of a datagram socket"], |p, a| {
        let a = ints(a, [0, 1]);
        p.shutdown(a[0], a[1])
    }),
    call("getsockname", "", &[], &[], |p, a| {
        let a = ints(a, [0]);
        p.socket_name(a[0], a[1], a[2], false)
    }),
    call("getpeername", "", &[], &[], |p, a| {
        let a = ints(a, [0]);
        p.socket_name(a[0], a[1], a[2], true)
    }),
    call("sendto", "write close datagram send connect status", &[], &[TO_OUTSIDE, TO_HOST_SOCKET, FAST_OPEN_WAITS], |p, a| {
        let a = ints(a, [0, 3, 5]);
        p.sendto(a)
    }),
    call(
        "sendmsg",
        "write close datagram send connect status",
        &[],
        &["with ancillary data", TO_OUTSIDE, TO_HOST_SOCKET, FAST_OPEN_WAITS],
        |p, a| {
            let a = ints(a, [0, 2]);
            p.sendmsg(a[0], a[1], a[2])
        },
    ),
    // The stops of a datagram socket name recvfrom, whichever call receives.
    call("recvfrom", "read close datagram receive", &[], &[NOTHING_SENT, TO_OUTSIDE, CLOSED_WHILE_WAITING, WAITALL], |p, a| {
        let a = ints(a, [0, 3]);
        p.recvfrom(a)
    }),
    call("recvmsg", "read close datagram receive", &[], &[CLOSED_WHILE_WAITING, WAITALL], |p, a| {
        let a = ints(a, [0, 2]);
        p.recvmsg(a[0], a[1], a[2])
    }),
    // The options a socket takes are the same inside and outside the run, and none of them reaches the host: a stream of the host does not hold
    // bytes back (TCP_NODELAY is what it does), probing an idle connection (SO_KEEPALIVE and its times) is the embedder's policy, and the sizes of
    // the buffers are the host's. They are kept and read back. SO_LINGER acts at the close. An option the layer does not have is ENOPROTOOPT.
    call(
        "setsockopt",
        "",
        &[
            value(
                "option",
                10,
                &[
                    ("SO_SNDBUF", SO_SNDBUF),
                    ("SO_RCVBUF", SO_RCVBUF),
                    ("SO_REUSEADDR", SO_REUSEADDR),
                    ("SO_KEEPALIVE", SO_KEEPALIVE),
                    ("SO_LINGER", SO_LINGER),
                ],
                &[],
            ),
            value("TCP option", 10, TCP_KEPT, &[]),
            value("IPv6 option", 10, &[("IPV6_V6ONLY", IPV6_V6ONLY), ("IPV6_RECVERR", IPV6_RECVERR)], &[]),
            value("IP option", 10, &[("IP_RECVERR", IP_RECVERR)], &[]),
        ],
        &[],
        |p, a| {
            let a = ints(a, [0, 1, 2, 4]);
            p.setsockopt(a[0], a[1], a[2], a[3], a[4])
        },
    ),
    call(
        "getsockopt",
        "status close",
        &[
            value(
                "option",
                10,
                &[
                    ("SO_TYPE", SO_TYPE),
                    ("SO_ERROR", SO_ERROR),
                    ("SO_SNDBUF", SO_SNDBUF),
                    ("SO_RCVBUF", SO_RCVBUF),
                    ("SO_PROTOCOL", SO_PROTOCOL),
                    ("SO_DOMAIN", SO_DOMAIN),
                    ("SO_REUSEADDR", SO_REUSEADDR),
                    ("SO_KEEPALIVE", SO_KEEPALIVE),
                    ("SO_LINGER", SO_LINGER),
                    ("SO_PEERCRED", SO_PEERCRED),
                    ("SO_ACCEPTCONN", SO_ACCEPTCONN),
                ],
                &[],
            ),
            value("TCP option", 10, TCP_KEPT, &[]),
            value("IPv6 option", 10, &[("IPV6_V6ONLY", IPV6_V6ONLY), ("IPV6_RECVERR", IPV6_RECVERR)], &[]),
            value("IP option", 10, &[("IP_RECVERR", IP_RECVERR)], &[]),
        ],
        &[],
        |p, a| {
            let a = ints(a, [0, 1, 2]);
            p.getsockopt(a[0], a[1], a[2], a[3], a[4])
        },
    ),
    call("socket", "", &[], &[], |p, a| {
        let a = ints(a, [0, 1, 2]);
        p.socket(a[0], a[1], a[2])
    }),
    // OUTSIDE is the stop of a host table without streams; with them the host makes the connection.
    call(
        "connect",
        "stat connect status close",
        &[],
        &[TO_HOST_SOCKET, OUTSIDE, BOUND_OUTSIDE, "to the family AF_UNSPEC", FAST_OPEN_CONNECT],
        |p, a| {
            let a = ints(a, [0, 2]);
            p.connect_call(a[0], a[1], a[2])
        },
    ),
    call("bind", "stat open fchown fstat close", &[], &[OUTSIDE], |p, a| {
        let a = ints(a, [0, 2]);
        p.bind(a[0], a[1], a[2])
    }),
    call("listen", "", &[], &[], |p, a| {
        let a = ints(a, [0, 1]);
        p.listen(a[0], a[1])
    }),
    call("accept", "", &[], &[], |p, a| {
        let a = ints(a, [0]);
        p.accept(a[0], a[1], a[2], 0)
    }),
    call("accept4", "", &[], &[], |p, a| {
        let a = ints(a, [0, 3]);
        p.accept(a[0], a[1], a[2], a[3])
    }),
    call(
        "recvmmsg",
        "datagram receive",
        &[],
        &["with a timeout that waits", "that waits for more messages after the first", CLOSED_WHILE_WAITING, WAITALL],
        |p, a| {
            let a = ints(a, [0, 2, 3]);
            p.recvmmsg(a)
        },
    ),
    call("sendmmsg", "datagram send connect status", &[], &["with ancillary data", TO_OUTSIDE, TO_HOST_SOCKET, FAST_OPEN_WAITS], |p, a| {
        let a = ints(a, [0, 2, 3]);
        p.sendmmsg(a[0], a[1], a[2], a[3])
    }),
];

// The arguments of a call that are an int or an unsigned int are the low half of their registers: what the caller left in the upper half is not part of them.
fn ints<const N: usize>(mut a: [u64; 6], which: [usize; N]) -> [u64; 6] {
    for i in which {
        if let Some(v) = a.get_mut(i) {
            *v = *v as u32 as u64;
        }
    }
    a
}

// The answer of a send with a flag the layer does not act on. MSG_MORE holds a datagram back for the next send; on a stream it is a hint, as the
// other flags are.
fn send_refusal(s: &Sock, flags: u64) -> Option<i64> {
    let held = s.datagram.is_some() && flags & MSG_MORE != 0;
    (flags & MSG_OOB != 0 || held).then_some(err(ARMU_ERRNO_EOPNOTSUPP))
}

fn word(raw: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(raw.get(at..at + 8).and_then(|b| b.try_into().ok()).unwrap_or([0; 8]))
}

// What a struct msghdr asks for.
struct Message {
    parts: Vec<(u64, u64)>,
    // Whether there is a name: one whose length is 0 is none, whatever the pointer.
    named: bool,
    control: u64,
    control_len: u64,
}

impl Proc {
    // The socket a call acts on: EBADF for no descriptor, ENOTSOCK for what is none.
    // The socket of a receive. A receive that waited and runs again finds its descriptor closed when another thread closed it: a kernel keeps the wait on the
    // socket, which the layer does not, so the run stops where the receive would go on.
    fn receive_sock(&mut self, fd: u64, call: &str) -> Result<(Rc<File>, Rc<Sock>), i64> {
        match self.sock(fd) {
            Err(e) if self.th.resumed && e == err(ARMU_ERRNO_EBADF) => Err(self.limit(call, CLOSED_WHILE_WAITING, "")),
            found => found,
        }
    }
    // The answer of a receive with a flag the layer does not act on. No socket has out-of-band data or an error in a queue. A datagram socket acts on
    // MSG_PEEK and MSG_TRUNC and ignores MSG_WAITALL, which also asks nothing of a receive that need not wait.
    fn receive_refusal(&mut self, s: &Rc<Sock>, flags: u64, wanted: u64, nonblock: bool, call: &str) -> Option<i64> {
        if flags & MSG_OOB != 0 {
            return Some(err(ARMU_ERRNO_EOPNOTSUPP));
        }
        if flags & MSG_ERRQUEUE != 0 {
            return Some(err(ARMU_ERRNO_EAGAIN));
        }
        if s.datagram.is_some() || s.packets() {
            return None;
        }
        if flags & MSG_WAITALL != 0 && !nonblock && s.short_of(wanted, &self.h) {
            return Some(self.limit(call, WAITALL, ""));
        }
        None
    }
    fn sock(&self, fd: u64) -> Result<(Rc<File>, Rc<Sock>), i64> {
        let Some(f) = self.file(fd).filter(|f| f.status.get() as u64 & O_PATH == 0).cloned() else { return Err(err(ARMU_ERRNO_EBADF)) };
        match f.socket().cloned() {
            Some(s) => Ok((f, s)),
            None => Err(err(ARMU_ERRNO_ENOTSOCK)),
        }
    }
    // Whether the process has a free descriptor, which accept asks before it takes a connection out of the queue.
    fn has_fd(&self) -> bool {
        self.fds.iter().take_while(|e| e.file.is_some()).count() < self.max_fds()
    }
    fn open_socket(&mut self, s: Rc<Sock>, status: u64, cloexec: bool) -> i64 {
        let mut f = File::new(self.h, -1, (O_RDWR | status) as u32);
        f.special = Some(Special::Socket(Socket(s)));
        self.install(Rc::new(f), cloexec, 0)
    }

    fn socket(&mut self, domain: u64, kind: u64, protocol: u64) -> i64 {
        if kind & !(0xf | SOCK_NONBLOCK | SOCK_CLOEXEC) != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if let Some(refusal) = Self::socket_refusal(domain, kind, protocol) {
            return refusal;
        }
        let family = domain as u16;
        // A netlink socket (netlink_state.rs).
        if family == AF_NETLINK {
            return match self.netlink_new(kind & 0xf) {
                Ok(s) => self.open_socket(s, kind & SOCK_NONBLOCK, kind & SOCK_CLOEXEC != 0),
                Err(e) => e,
            };
        }
        if family == AF_UNIX {
            return self.local_socket(kind, protocol);
        }
        // A datagram socket of an internet family (datagrams_state.rs).
        if matches!(family, AF_INET | AF_INET6) && kind & 0xf == 2 {
            return match self.datagram_new(family) {
                Ok(s) => self.open_socket(s, kind & SOCK_NONBLOCK, kind & SOCK_CLOEXEC != 0),
                Err(e) => e,
            };
        }
        if !self.charge(SOCKET_COST) {
            return err(ENOBUFS);
        }
        self.open_socket(Sock::new(family, self.cred()), kind & SOCK_NONBLOCK, kind & SOCK_CLOEXEC != 0)
    }

    // In the order of a kernel.
    fn socket_refusal(domain: u64, kind: u64, protocol: u64) -> Option<i64> {
        if domain == 0 || domain >= 46 {
            return Some(err(ARMU_ERRNO_EAFNOSUPPORT));
        }
        if kind & 0xf >= SOCK_MAX {
            return Some(err(ARMU_ERRNO_EINVAL));
        }
        // A kernel makes SOCK_PACKET of the internet family a packet socket, and the internet families check the protocol before the type.
        if domain as u16 == AF_INET && kind & 0xf == SOCK_PACKET {
            return Some(err(EPERM));
        }
        if matches!(domain as u16, AF_INET | AF_INET6) && !(0..IPPROTO_MAX).contains(&(protocol as i32)) {
            return Some(err(ARMU_ERRNO_EINVAL));
        }
        let unless = |known: u64| (protocol != 0 && protocol != known).then_some(err(ARMU_ERRNO_EPROTONOSUPPORT));
        match (domain as u16, kind & 0xf) {
            (AF_UNIX, _) => Self::local_kind(kind, protocol).err(),
            (AF_NETLINK, kind) => Self::netlink_refusal(kind, protocol),
            (AF_INET | AF_INET6, 1) => unless(IPPROTO_TCP),
            (AF_INET | AF_INET6, 2) => unless(IPPROTO_UDP),
            // Raw and packet sockets need a privilege. A raw one of the internet families has no protocol of its own.
            (AF_INET | AF_INET6, 3) if protocol == 0 => Some(err(ARMU_ERRNO_EPROTONOSUPPORT)),
            (AF_INET | AF_INET6, 3) | (AF_PACKET, _) => Some(err(EPERM)),
            (AF_INET | AF_INET6, _) => Some(err(ESOCKTNOSUPPORT)),
            _ => Some(err(ARMU_ERRNO_EAFNOSUPPORT)),
        }
    }

    // A kernel makes a datagram socket of a raw one in the local family.
    fn local_kind(kind: u64, protocol: u64) -> Result<u8, i64> {
        if protocol != 0 && protocol != PF_UNIX {
            return Err(err(ARMU_ERRNO_EPROTONOSUPPORT));
        }
        let kind = match kind & 0xf {
            1 => SOCK_STREAM,
            2 | 3 => SOCK_DGRAM,
            5 => SOCK_SEQPACKET,
            _ => return Err(err(ESOCKTNOSUPPORT)),
        };
        Ok(kind)
    }
    fn local_socket(&mut self, kind: u64, protocol: u64) -> i64 {
        let own = match Self::local_kind(kind, protocol) {
            Ok(own) => own,
            Err(e) => return e,
        };
        if !self.charge(SOCKET_COST) {
            return err(ENOBUFS);
        }
        self.open_socket(Sock::new_local(own, self.cred()), kind & SOCK_NONBLOCK, kind & SOCK_CLOEXEC != 0)
    }

    fn socketpair(&mut self, domain: u64, kind: u64, protocol: u64, addr: u64) -> i64 {
        if kind & !(0xf | SOCK_NONBLOCK | SOCK_CLOEXEC) != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        // A kernel writes the numbers of the pair before it looks at the family.
        if !self.mem.contains(addr, 8) {
            return err(ARMU_ERRNO_EFAULT);
        }
        if let Some(refusal) = Self::socket_refusal(domain, kind, protocol) {
            return refusal;
        }
        if domain != AF_UNIX as u64 {
            return err(ARMU_ERRNO_EOPNOTSUPP);
        }
        let own = match Self::local_kind(kind, protocol) {
            Ok(own) => own,
            Err(e) => return e,
        };
        if !self.charge(2 * SOCKET_COST) {
            return err(ENOBUFS);
        }
        // From here each socket is in an open file, whose close gives its cost back.
        let (a, b) = Sock::pair(own, self.cred());
        let (a, b) = (Rc::new(self.socket_file(a, kind & SOCK_NONBLOCK)), Rc::new(self.socket_file(b, kind & SOCK_NONBLOCK)));
        let cloexec = kind & SOCK_CLOEXEC != 0;
        let first = self.install(a, cloexec, 0);
        if first < 0 {
            return first;
        }
        let second = self.install(b, cloexec, 0);
        if second < 0 {
            if let Some(slot) = self.fds.get_mut(first as usize) {
                *slot = Default::default();
            }
            return second;
        }
        let mut out = [0u8; 8];
        out[0..4].copy_from_slice(&(first as i32).to_le_bytes());
        out[4..8].copy_from_slice(&(second as i32).to_le_bytes());
        if self.put(addr, &out).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        0
    }
    fn socket_file(&self, s: Rc<Sock>, status: u64) -> File {
        let mut f = File::new(self.h, -1, (O_RDWR | status) as u32);
        f.special = Some(Special::Socket(Socket(s)));
        f
    }

    // The sockaddr of len bytes at addr. A length no family has is refused before the bytes are read.
    fn sockaddr(&self, addr: u64, len: u64) -> Result<Vec<u8>, i64> {
        let len = len as u32 as u64; // socklen_t is an int: the upper half of the register is not part of it
        if len > 128 {
            return Err(err(ARMU_ERRNO_EINVAL));
        }
        self.mem.read_vec(addr, len).ok_or(err(ARMU_ERRNO_EFAULT))
    }
    // The address of an internet family in raw, for a socket of the family: the lengths and the family the kernel refuses, as it refuses them.
    fn inet_address(&self, s: &Sock, raw: &[u8]) -> Result<Addr, i64> {
        if raw.len() < if s.family == AF_INET { 16 } else { 24 } {
            return Err(err(ARMU_ERRNO_EINVAL));
        }
        if u16::from_le_bytes([raw.first().copied().unwrap_or(0), raw.get(1).copied().unwrap_or(0)]) != s.family {
            return Err(err(ARMU_ERRNO_EAFNOSUPPORT));
        }
        Addr::inet(s.family, raw).ok_or(err(ARMU_ERRNO_EINVAL))
    }

    // bind: the socket takes a name. A path is a file the layer creates (sockets_state.rs says what that file is); an abstract name and a port are
    // kept by the layer alone.
    fn bind(&mut self, fd: u64, addr: u64, len: u64) -> i64 {
        let (_, s) = match self.sock(fd) {
            Ok(found) => found,
            Err(e) => return e,
        };
        if s.datagram.is_some() {
            return self.datagram_bind(&s, addr, len);
        }
        let raw = match self.sockaddr(addr, len) {
            Ok(raw) => raw,
            Err(e) => return e,
        };
        if !s.local() {
            let (ip, port) = match self.inet_address(&s, &raw) {
                Ok(Addr::Inet(ip, port)) => (ip, port),
                Ok(_) => return err(ARMU_ERRNO_EINVAL),
                Err(e) => return e,
            };
            if Addr::Inet(ip, port).outside() {
                return self.limit("bind", OUTSIDE, "");
            }
            if s.with(|st| st.local != Addr::None) {
                return err(ARMU_ERRNO_EINVAL);
            }
            // The ports below 1024 are root's.
            if (1..1024).contains(&port) && !identity_state::capable(self, identity_state::CAP_NET_BIND_SERVICE) {
                return err(EACCES);
            }
            let Ok(mut global) = self.h.state().sockets.try_borrow_mut() else { return err(ARMU_ERRNO_EIO) };
            return match global.bind_inet(&s, ip, port) {
                Ok(()) => 0,
                Err(e) => err(e),
            };
        }
        if raw.len() < 2 || raw.len() > 110 || raw.get(..2) != Some(&AF_UNIX.to_le_bytes()[..]) {
            return err(ARMU_ERRNO_EINVAL);
        }
        let name = raw.get(2..).unwrap_or_default();
        if s.with(|st| st.local != Addr::None) {
            return match name.first() {
                None => 0,
                Some(0) => err(ARMU_ERRNO_EINVAL),
                Some(_) => err(if self.file_at(name) { EADDRINUSE } else { ARMU_ERRNO_EINVAL }),
            };
        }
        let Ok(mut global) = self.h.state().sockets.try_borrow_mut() else { return err(ARMU_ERRNO_EIO) };
        let Some(&first) = name.first() else {
            global.autobind(&s);
            drop(global);
            renamed(&s);
            return 0;
        };
        if first == 0 {
            let name = name.get(1..).unwrap_or_default().to_vec();
            if global.at_name(&name, s.kind).is_some() {
                return err(EADDRINUSE);
            }
            global.add_name(name.clone(), &s);
            s.with(|st| st.local = Addr::Abstract(name));
        } else {
            let given: Vec<u8> = name.iter().copied().take_while(|&c| c != 0).collect();
            let path = match self.resolve_name(AT_FDCWD as i64, &given) {
                // The name is recorded as a rename or an unlink will give it (place.rs): without the links of its directories.
                Ok(path) => self.real_name(AT_FDCWD as i64, &given, path),
                Err(e) => return e,
            };
            // The file is a name the process makes in its directory: write and search permission on it, unless the name is taken (then it is in use).
            if let Err(e) = self.may_create(&path, false) {
                return e;
            }
            let cost = Global::name_cost(&path);
            if !self.charge(cost) {
                return err(ENOBUFS);
            }
            // The name is taken by creating its file: one that exists, of any kind, is a name in use. The file belongs to the process, as the socket of a kernel does.
            let born = self.birth(&path);
            let hfd = self.h.open(&path, ARMU_HOST_O_WRONLY | ARMU_HOST_O_CREAT | ARMU_HOST_O_EXCL, 0o777 & !self.umask);
            let owned = hfd < 0 || born.plain() || self.chown_new_fd(hfd, &born);
            let mut made = ArmuHostStat::default();
            let r = if hfd < 0 {
                hfd
            } else if !owned {
                -ARMU_ERRNO_EIO
            } else {
                self.h.fstat(hfd, &mut made)
            };
            if hfd >= 0 {
                self.h.close(hfd);
            }
            if r < 0 {
                self.h.state().release(cost);
                // A file that was made and could not be finished is not left behind: it would keep the name from the next bind.
                if hfd >= 0 {
                    self.h.unlink(&path, 0);
                }
                return if r == -ARMU_ERRNO_EEXIST { err(EADDRINUSE) } else { super::datagrams_state::host_errno(r) };
            }
            global.add_path(made.ino, path, &s, self.h.state());
            s.with(|st| st.local = Addr::Path(given));
        }
        drop(global);
        renamed(&s);
        0
    }

    fn file_at(&mut self, name: &[u8]) -> bool {
        let given: Vec<u8> = name.iter().copied().take_while(|&c| c != 0).collect();
        let mut found = ArmuHostStat::default();
        self.resolve_name(AT_FDCWD as i64, &given).is_ok_and(|path| self.h.stat(&path, 0, &mut found) >= 0)
    }

    // listen: the socket takes connections, backlog and one more of them at a time before accept (what the kernel holds for a backlog).
    fn listen(&mut self, fd: u64, backlog: u64) -> i64 {
        let (_, s) = match self.sock(fd) {
            Ok(found) => found,
            Err(e) => return e,
        };
        if s.datagram.is_some() || s.kind == SOCK_DGRAM {
            return err(ARMU_ERRNO_EOPNOTSUPP);
        }
        // A negative backlog asks for the longest queue.
        let limit = if (backlog as i32) < 0 { SOMAXCONN } else { (backlog as u32 as u64).min(SOMAXCONN) } as usize + 1;
        let named = s.with(|st| st.local != Addr::None);
        if s.with(|st| matches!(st.phase, Phase::Connected | Phase::Connecting(_))) || (s.local() && !named) {
            return err(ARMU_ERRNO_EINVAL);
        }
        if !s.local() {
            let Ok(mut global) = self.h.state().sockets.try_borrow_mut() else { return err(ARMU_ERRNO_EIO) };
            // A socket that was not bound listens at the wildcard address of its family, at a port the layer chooses.
            if !named {
                if let Err(e) = global.bind_inet(&s, Addr::any(s.family), 0) {
                    return err(e);
                }
            }
            if !s.listening() && global.listen_clash(&s) {
                return err(EADDRINUSE);
            }
        }
        let cred = self.cred();
        s.with(|st| {
            st.cred = cred;
            st.refused = false;
            match &mut st.phase {
                Phase::Listening { limit: old, .. } => *old = limit,
                phase => *phase = Phase::Listening { limit, queue: Default::default(), knocking: Default::default() },
            }
        });
        s.admit();
        0
    }

    // accept and accept4: the first connection of the queue as a new descriptor, with the address of its peer when the caller asks for it. An
    // empty queue is a wait, or EAGAIN.
    fn accept(&mut self, fd: u64, addr: u64, length: u64, flags: u64) -> i64 {
        if flags & !(SOCK_NONBLOCK | SOCK_CLOEXEC) != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let (f, s) = match self.sock(fd) {
            Ok(found) => found,
            Err(e) => return e,
        };
        if s.datagram.is_some() || s.kind == SOCK_DGRAM {
            return err(ARMU_ERRNO_EOPNOTSUPP);
        }
        if !s.listening() {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(next) = s.with(|st| if let Phase::Listening { queue, .. } = &st.phase { queue.front().cloned() } else { None }) else {
            if f.status.get() as u64 & O_NONBLOCK != 0 {
                return err(ARMU_ERRNO_EAGAIN);
            }
            if s.refusing() {
                return err(ARMU_ERRNO_EINVAL);
            }
            inbound_state::watch(&s, self.h.state());
            return self.socket_wait(&s, false);
        };
        // The descriptor comes first, so that a process without a free one loses no connection.
        if !self.has_fd() {
            return err(ARMU_ERRNO_EMFILE);
        }
        s.with(|st| {
            if let Phase::Listening { queue, .. } = &mut st.phase {
                queue.pop_front();
            }
        });
        next.with(|st| st.unaccepted = false);
        s.admit();
        // The address of the peer is written after the connection left the queue: a caller that gives no room for it loses the connection.
        let name = next.with(|st| st.remote.encode(next.family));
        let mut answer = 0;
        if addr != 0 {
            answer = match self.mem.read_u32(length) {
                None => err(ARMU_ERRNO_EFAULT),
                Some(given) if (given as i32) < 0 => err(ARMU_ERRNO_EINVAL),
                Some(given) if self.put(addr, name.get(..(given as usize).min(name.len())).unwrap_or_default()).is_none() => err(ARMU_ERRNO_EFAULT),
                Some(_) if self.put(length, &(name.len() as u32).to_le_bytes()).is_none() => err(ARMU_ERRNO_EFAULT),
                Some(_) => 0,
            };
        }
        if answer < 0 {
            next.close(self.h.state());
            return answer;
        }
        self.open_socket(next, flags & SOCK_NONBLOCK, flags & SOCK_CLOEXEC != 0)
    }

    // connect. The local family: the address is a path or an abstract name, and the connection is made at once or not at all. The internet
    // families: a connect that does not wait answers EINPROGRESS whatever it found, which SO_ERROR and the next connect then tell. An address of
    // the run is looked up here; one outside it (Addr::outside) is the host's to reach, and a connect that waits runs again until the host knows.
    fn connect(&mut self, fd: u64, addr: u64, len: u64) -> i64 {
        let (f, s) = match self.sock(fd) {
            Ok(found) => found,
            Err(e) => return e,
        };
        let nonblock = f.status.get() as u64 & O_NONBLOCK != 0;
        if s.datagram.is_some() {
            return self.datagram_connect(&s, addr, len);
        }
        if s.kind == SOCK_DGRAM {
            return self.packet_connect(&s, addr, len);
        }
        if !s.local() {
            let raw = match self.sockaddr(addr, len) {
                Ok(raw) => raw,
                Err(e) => return e,
            };
            if raw.len() >= 2 && raw.get(..2) == Some(&[0, 0][..]) {
                return self.limit("connect", "to the family AF_UNSPEC", "");
            }
            let to = match self.inet_address(&s, &raw) {
                Ok(to) => to,
                Err(e) => return e,
            };
            // A connect outside the run that is in progress learns here what the host found.
            s.settle(&self.h);
            // A blocking connect waits for a connection in progress: one the host is making, or one that waits for room at the listener of the run.
            let waits = !nonblock && (s.stream(self.h.state()).is_some() || s.with(|st| matches!(st.phase, Phase::Connecting(_))));
            if let Some(answer) = self.connect_phase(&s, waits) {
                return answer;
            }
            // A socket that takes only its own family does not reach an address of the other.
            if s.family == AF_INET6 && to.is_v4() && s.with(|st| st.v6only) {
                return err(ENETUNREACH);
            }
            if to.outside() {
                let Addr::Inet(ip, port) = &to else { return err(ARMU_ERRNO_EINVAL) };
                // A socket bound to the wildcard address keeps its port; one bound to a loopback address would leave from an address that
                // reaches nothing outside.
                if s.with(|st| st.local.is_loopback()) {
                    return self.limit("connect", BOUND_OUTSIDE, "");
                }
                let mut name = [0u8; 18];
                for (to, from) in name.iter_mut().zip(ip.iter().chain(port.to_be_bytes().iter())) {
                    *to = *from;
                }
                // The host answers at once: with a stream that it is still connecting, or with the errno of a destination it does not have,
                // which a socket that waits and one that does not are told alike, as a kernel tells both that it has no route.
                // The three functions come together; a table with only some of them would let a half-close or a reset do nothing.
                if !self.h.has_streams() {
                    return self.limit("connect", OUTSIDE, "");
                }
                let stream = self.h.connect(ARMU_HOST_STREAM_TCP, &name);
                if stream == -ARMU_ERRNO_ENOSYS {
                    return self.limit("connect", OUTSIDE, "");
                }
                if stream < 0 {
                    return super::datagrams_state::host_errno(stream);
                }
                // A host of the WebAssembly module has every entry and may answer ENOSYS to the others: the first status says so.
                if self.h.connect_status(stream) == -ARMU_ERRNO_ENOSYS {
                    self.h.close(stream);
                    return self.limit("connect", OUTSIDE, "");
                }
                // The socket's own name: the address the connection leaves from is the host's, which the table does not ask for and which would
                // differ from host to host, so the socket shows the unspecified address of its family, with a port the layer chooses as it
                // chooses every port.
                if s.with(|st| st.local == Addr::None) {
                    let bound = self
                        .h
                        .state()
                        .sockets
                        .try_borrow_mut()
                        .map_or(Err(ARMU_ERRNO_EIO), |mut global| global.bind_inet(&s, Addr::any(s.family), 0));
                    if bound.is_err() {
                        self.h.close(stream);
                        return err(EADDRNOTAVAIL);
                    }
                }
                s.carry(stream, self.h.state(), to);
                if nonblock {
                    return err(EINPROGRESS);
                }
                // The call waits, as it does when it runs again: this is its first turn.
                return self.connect(fd, addr, len);
            }
            // The other side of the connection is a socket too.
            if !self.charge(SOCKET_COST) {
                return err(ENOBUFS);
            }
            let Ok(mut global) = self.h.state().sockets.try_borrow_mut() else { return err(ARMU_ERRNO_EIO) };
            let found = global.connect_inet(&s, &to, nonblock);
            drop(global);
            return match found {
                Connect::Done if nonblock => {
                    s.with(|st| st.told = true);
                    err(EINPROGRESS)
                }
                Connect::Done => 0,
                Connect::Full if nonblock => err(EINPROGRESS),
                Connect::Full => {
                    self.h.state().release(SOCKET_COST);
                    self.wait_for(Wait::Retry, None)
                }
                Connect::Refused => {
                    self.h.state().release(SOCKET_COST);
                    if nonblock {
                        s.with(|st| (st.refused, st.err) = (true, ECONNREFUSED));
                        err(EINPROGRESS)
                    } else {
                        err(ECONNREFUSED)
                    }
                }
                Connect::Fail(e) => {
                    self.h.state().release(SOCKET_COST);
                    err(e)
                }
            };
        }
        // A name of no byte (a length of 2) is as invalid as a shorter one.
        let len = len as u32 as u64;
        if !(3..=110).contains(&len) {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(raw) = self.mem.read_vec(addr, len) else { return err(ARMU_ERRNO_EFAULT) };
        if raw.get(..2) != Some(&AF_UNIX.to_le_bytes()[..]) {
            return err(ARMU_ERRNO_EINVAL);
        }
        let name = raw.get(2..).unwrap_or_default();
        let Some(&first) = name.first() else { return err(ARMU_ERRNO_EINVAL) };
        // A socket with SO_PASSCRED and no name gets one, whatever the connect then finds.
        if s.with(|st| st.passcred && st.local == Addr::None) {
            if let Ok(mut global) = self.h.state().sockets.try_borrow_mut() {
                global.autobind(&s);
            }
            renamed(&s);
        }
        // A connection to a path the host serves that is made or in progress.
        if s.carried(self.h.state()) || s.with(|st| st.refused) {
            s.settle(&self.h);
            let waits = !nonblock && s.stream(self.h.state()).is_some();
            if let Some(answer) = self.connect_phase(&s, waits) {
                return answer;
            }
        }
        if s.listening() {
            return err(ARMU_ERRNO_EINVAL);
        }
        if s.connected() {
            return err(EISCONN);
        }
        let listener = if first == 0 {
            self.h.state().sockets.try_borrow().ok().and_then(|g| g.at_name(name.get(1..).unwrap_or_default(), s.kind))
        } else {
            let given: Vec<u8> = name.iter().copied().take_while(|&c| c != 0).collect();
            let path = match self.resolve_name(AT_FDCWD as i64, &given) {
                Ok(path) => match self.physical(&path) {
                    Ok(path) => path,
                    Err(e) => return e,
                },
                Err(e) => return e,
            };
            let mut found = ArmuHostStat::default();
            let r = self.h.stat(&path, 0, &mut found);
            let missing = r == -ARMU_ERRNO_ENOENT;
            if r < 0 && !missing {
                return super::datagrams_state::host_errno(r);
            }
            // A name that ends in a slash is a directory, which no file the host serves is: a name nothing made as a file is not there for it.
            if missing && tail_of(&given) != Tail::Name {
                return err(ARMU_ERRNO_ENOENT);
            }
            // Write permission on the file is what a kernel asks of the one who connects to it, before it asks what the file is.
            if !missing && !self.permits_fs(&found, 2) {
                return err(EACCES);
            }
            // No file, or a socket file that is the host's own (the names of the run are regular files to the host): the host may serve the path.
            if missing || found.mode & 0o170000 == 0o140000 {
                // The host serves streams alone.
                if s.packets() {
                    return if missing { err(ARMU_ERRNO_ENOENT) } else { self.limit("connect", TO_HOST_SOCKET, "") };
                }
                return self.connect_unix(&s, &path, given, missing, nonblock, (fd, addr, len));
            }
            self.h.state().sockets.try_borrow().ok().and_then(|g| g.at_inode(found.ino)).filter(|_| found.mode & 0o170000 == 0o100000)
        };
        if listener.as_ref().is_some_and(|l| l.kind != s.kind) {
            return err(EPROTOTYPE);
        }
        // A name nothing listens at refuses, as the path of a file that is no socket does.
        let Some(listener) = listener.filter(|l| l.listening() && !l.refusing()) else { return err(ECONNREFUSED) };
        if !self.charge(SOCKET_COST) {
            return err(ENOBUFS);
        }
        let cred = self.cred();
        s.with(|st| st.cred = cred);
        if !connect_local(&s, &listener) {
            // The queue of the listener is full: the local family waits for room, or says so.
            self.h.state().release(SOCKET_COST);
            if nonblock {
                return err(ARMU_ERRNO_EAGAIN);
            }
            return self.socket_wait(&s, true);
        }
        0
    }

    // The path with the symbolic links followed, those of its directories and the one at its end: the place the file is, which is what the host is asked for
    // (a host keeps its routes by that path, and a name that leads to it through a link is not the path). It is the shared walk, so its bound and its errors
    // (ELOOP, search permission) are those of every call; a missing end is left to the caller.
    pub(super) fn physical(&self, path: &[u8]) -> Result<Vec<u8>, i64> {
        let Some(cut) = path.iter().rposition(|&c| c == b'/') else { return Ok(path.to_vec()) };
        let dir = path.get(..cut).unwrap_or_default();
        // A directory no file of the host has is where the host may still serve a path (a handler of the embedder): the name stays as it was given.
        let mut joined = if cut == 0 {
            Vec::new()
        } else {
            match self.canonical(dir) {
                Ok(dir) => dir,
                Err(e) if e == err(ARMU_ERRNO_ENOENT) => dir.to_vec(),
                Err(e) => return Err(e),
            }
        };
        joined.push(b'/');
        joined.extend_from_slice(path.get(cut + 1..).unwrap_or_default());
        self.follow_end(&joined)
    }

    // What a connect finds of the connection outside the run the socket carries or has carried: Some(answer) when the call ends here, None when the
    // socket is fresh and the connect goes on. waits: the call waits for a connection in progress.
    fn connect_phase(&mut self, s: &Rc<Sock>, waits: bool) -> Option<i64> {
        let phase = s.with(|st| match st.phase {
            // A connection made without waiting that was reset since tells the error, as a kernel does, or that it was aborted.
            Phase::Connected if std::mem::take(&mut st.told) => match (st.broken, std::mem::take(&mut st.err)) {
                (false, _) => 0,
                (true, 0) => err(ECONNABORTED),
                (true, e) => err(e),
            },
            Phase::Connected | Phase::Listening { .. } => err(EISCONN),
            Phase::Connecting(_) if waits => 2,
            Phase::Connecting(_) => err(EALREADY),
            // A connect that did not wait and was refused leaves the socket connecting: this call tells the error, as SO_ERROR would, and the one
            // after it starts again.
            Phase::Fresh if st.refused => {
                st.refused = false;
                match std::mem::take(&mut st.err) {
                    0 => err(ECONNABORTED),
                    e => err(e),
                }
            }
            Phase::Fresh => 1,
        });
        match phase {
            2 => Some(self.wait_for(Wait::Retry, None)),
            1 => None,
            answer => Some(answer),
        }
    }

    // A connect of a local socket to a path the guest's file system does not answer for: no file there (missing), or a socket file of the host
    // (host.h, ARMU_HOST_STREAM_UNIX). The host is asked with the absolute path. A host that does not serve it, which says ENOENT, or ENETUNREACH
    // as one that does not know the kind, leaves the guest what a kernel gives for it: ENOENT for no file, ECONNREFUSED for a socket nobody
    // listens at. A table without streams cannot say, so a socket file of the host stops the run by name and a missing one is ENOENT.
    fn connect_unix(&mut self, s: &Rc<Sock>, path: &[u8], given: Vec<u8>, missing: bool, nonblock: bool, (fd, addr, len): (u64, u64, u64)) -> i64 {
        let cannot = |p: &mut Proc| if missing { err(ARMU_ERRNO_ENOENT) } else { p.limit("connect", TO_HOST_SOCKET, "") };
        if !self.h.has_streams() {
            return cannot(self);
        }
        let stream = self.h.connect(ARMU_HOST_STREAM_UNIX, path);
        if stream == -ARMU_ERRNO_ENOSYS {
            return cannot(self);
        }
        if stream == -ARMU_ERRNO_ENOENT || stream == -ENETUNREACH {
            return if missing { err(ARMU_ERRNO_ENOENT) } else { err(ECONNREFUSED) };
        }
        if stream < 0 {
            // The layer does not trust the value: one that is no errno is EIO.
            return stream.checked_neg().filter(|e| (1..4096).contains(e)).map_or(err(ARMU_ERRNO_EIO), err);
        }
        if self.h.connect_status(stream) == -ARMU_ERRNO_ENOSYS {
            self.h.close(stream);
            return cannot(self);
        }
        s.carry(stream, self.h.state(), Addr::Path(given));
        if nonblock {
            // A host that answers at once makes the connection here, as a kernel does for the local family; one that is still making it is the
            // connect that did not wait of an internet socket.
            s.settle(&self.h);
            if s.with(|st| matches!(st.phase, Phase::Connecting(_))) {
                return err(EINPROGRESS);
            }
        }
        self.connect(fd, addr, len)
    }

    // The connect of a program. A socket with TCP_FASTOPEN_CONNECT would answer 0 at once and connect at its first write, which the layer does
    // not do: its connect stops by name. The send that opens such a socket is fast_open.
    fn connect_call(&mut self, fd: u64, addr: u64, len: u64) -> i64 {
        if self.sock(fd).is_ok_and(|(_, s)| s.with(|st| st.fastopen && matches!(st.phase, Phase::Fresh))) {
            return self.limit("connect", FAST_OPEN_CONNECT, "");
        }
        self.connect(fd, addr, len)
    }
    // sendmsg with MSG_FASTOPEN and the address of the peer, on a stream that is not connected: the send is the connect. The resolver of a C
    // library sends a query so when the answer did not fit a datagram. A socket that does not wait is told EINPROGRESS and no byte goes, which
    // is what a kernel answers that has no cookie of the peer (tests/e2e/linux/datagram.c); the wait for the connection and the send on it follow.
    fn fast_open(&mut self, call: &str, f: &File, fd: u64, msg: u64, flags: u64) -> i64 {
        let Some(head) = crate::abi!(self, self.arm_message_name(msg), self.mem.read_array::<16>(msg)) else { return err(ARMU_ERRNO_EFAULT) };
        self.fast_open_to(call, f, fd, word(&head, 0), word(&head, 8) as u32 as u64, flags)
    }
    // The same for sendto, whose address and length are arguments.
    // MSG_DONTWAIT makes the one send a send of a socket that does not wait: the connect inside it does not wait either.
    fn fast_open_to(&mut self, call: &str, f: &File, fd: u64, addr: u64, len: u64, flags: u64) -> i64 {
        let status = f.status.get();
        if status as u64 & O_NONBLOCK == 0 && flags & MSG_DONTWAIT == 0 {
            return self.limit(call, FAST_OPEN_WAITS, "");
        }
        f.status.set(status | O_NONBLOCK as u32);
        let r = self.connect(fd, addr, len);
        f.status.set(status);
        r
    }

    // getsockname and getpeername: the length is the size of the buffer going in and the size of the name coming out, whatever fits of it is written.
    fn socket_name(&mut self, fd: u64, addr: u64, length: u64, peer: bool) -> i64 {
        let (_, s) = match self.sock(fd) {
            Ok(found) => found,
            Err(e) => return e,
        };
        s.settle(&self.h);
        // A connection of the internet families that was reset or failed is TCP_CLOSE, which has no peer to name.
        if peer && (!s.has_peer() || (!s.local() && s.datagram.is_none() && s.with(|st| st.broken))) {
            return err(ENOTCONN);
        }
        let Some(len) = self.mem.read_u32(length) else { return err(ARMU_ERRNO_EFAULT) };
        if (len as i32) < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let name = if s.netlink().is_some() {
            s.netlink_name(peer)
        } else {
            if peer {
                s.with(|st| st.remote.encode(s.family))
            } else if s.datagram.is_some() {
                s.datagram_local()
            } else {
                s.with(|st| st.local.encode(s.family))
            }
        };
        let n = (len as usize).min(name.len());
        if self.put(addr, name.get(..n).unwrap_or_default()).is_none() || self.put(length, &(name.len() as u32).to_le_bytes()).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        0
    }

    // shutdown of a connected socket: reading, writing, or both.
    fn shutdown(&mut self, fd: u64, how: u64) -> i64 {
        let (f, s) = match self.sock(fd) {
            Ok(found) => found,
            Err(e) => return e,
        };
        // `how` is an int: its low 32 bits, like the check and the dispatch below.
        let how = how as u32;
        if how > 2 {
            return err(ARMU_ERRNO_EINVAL);
        }
        // A listener of the internet families stops listening when its reading side is shut: the connections that wait are reset and an accept is
        // EINVAL. One of the local family goes on listening: what waits can be accepted, a connect is refused and an accept that would wait is EINVAL.
        if s.listening() {
            if s.local() {
                s.shut_down(how as u8 + 1); // the bits of shut_down are SHUT_RD, SHUT_WR and SHUT_RDWR plus one
            } else if how != 1 {
                s.drop_endpoint(&f.host);
                s.stop_listening(self.h.state());
            }
            return 0;
        }
        if s.netlink().is_some() {
            return err(ARMU_ERRNO_EOPNOTSUPP);
        }
        if s.datagram.is_some() {
            return self.limit("shutdown", "of a datagram socket", "");
        }
        if s.packets() {
            s.shut_down(how as u8 + 1);
            return 0;
        }
        s.settle(&self.h);
        if !s.connected() {
            return err(ENOTCONN);
        }
        // The host takes the value of Linux (ARMU_HOST_SHUT_*); way holds the bits of Sock::shut_down: 1 reading, 2 writing. The host is asked first,
        // so a shutdown that it fails leaves the socket as it was.
        let (host_how, way) = match how {
            0 => (crate::host::ARMU_HOST_SHUT_RD, 1),
            1 => (crate::host::ARMU_HOST_SHUT_WR, 2),
            _ => (crate::host::ARMU_HOST_SHUT_RDWR, 3),
        };
        if let Some(stream) = s.stream(self.h.state()) {
            match self.h.shutdown(stream, host_how) {
                r if r == -ARMU_ERRNO_ENOSYS => return self.limit("shutdown", NO_SHUTDOWN, ""),
                r if r < 0 => return super::datagrams_state::host_errno(r),
                _ => {}
            }
        }
        s.shut_down(way);
        // A reset closed an internet connection: a kernel marks the directions all the same and answers that there is none.
        if !s.local() && s.broken() {
            return err(ENOTCONN);
        }
        0
    }

    // setsockopt and getsockopt. The options the layer takes are the ones that say what a socket is, and the ones a server sets that change nothing
    // inside one machine: they are kept and read back, and a listener hands them to the sockets it accepts. SO_LINGER alone acts (a close that
    // lingers for 0 seconds is a reset). The sizes of the buffers are kept as the kernel reports them: twice what was set, between a smallest size
    // and the largest the system allows (the pinned kernel's net.core.wmem_max and rmem_max); what a connection holds does not follow them.
    fn setsockopt(&mut self, fd: u64, level: u64, option: u64, value: u64, len: u64) -> i64 {
        let (_, s) = match self.sock(fd) {
            Ok(found) => found,
            Err(e) => return e,
        };
        if s.netlink().is_some() {
            if let Some(answer) = self.netlink_level(level) {
                return answer;
            }
        } else if let Some(answer) = s.datagram.as_ref().filter(|_| !s.local()).and_then(|_| self.datagram_level("setsockopt", level, option)) {
            return answer;
        }
        let arg = match self.option_level(&s, "setsockopt", level, option) {
            Ok(arg) => arg,
            Err(e) => return e,
        };
        if let Some(answer) = self.kept_option(&s, level, option, value, len) {
            return answer;
        }
        if table::arg("setsockopt", arg).is_some_and(|a| a.refuse("setsockopt", option).is_some()) {
            return err(ARMU_ERRNO_ENOPROTOOPT);
        }
        if matches!((level, option), (IPPROTO_IP, IP_RECVERR) | (IPPROTO_IPV6, IPV6_RECVERR)) {
            return self.receive_errors(&s, "setsockopt", value, len);
        }
        if (len as i32) < 4 {
            return err(ARMU_ERRNO_EINVAL);
        }
        // TCP_INFO only reads.
        if (level, option) == (IPPROTO_TCP, TCP_INFO) {
            return err(ARMU_ERRNO_ENOPROTOOPT);
        }
        let Some(v) = self.mem.read_u32(value).map(|v| v as i32) else { return err(ARMU_ERRNO_EFAULT) };
        match (level, option) {
            (SOL_SOCKET, SO_LINGER) => {
                if len < 8 {
                    return err(ARMU_ERRNO_EINVAL);
                }
                let Some(seconds) = self.mem.read_u32(value.saturating_add(4)) else { return err(ARMU_ERRNO_EFAULT) };
                s.with(|st| st.linger = [(v != 0) as i32, seconds as i32]);
            }
            (SOL_SOCKET, SO_REUSEADDR) => s.with(|st| st.reuseaddr = v != 0),
            (SOL_SOCKET, SO_KEEPALIVE) => s.with(|st| st.keepalive = v != 0),
            (SOL_SOCKET, _) => {
                // A negative value is a large one, as the kernel reads it as unsigned before it limits it.
                let size = (v as u32).min(4_194_304) as i32 * 2;
                s.with(|st| if option == SO_SNDBUF { st.bufs[0] = size.max(4608) } else { st.bufs[1] = size.max(MIN_RCVBUF) });
            }
            (IPPROTO_TCP, TCP_NODELAY) => s.with(|st| st.nodelay = v != 0),
            (IPPROTO_TCP, TCP_CORK) => s.with(|st| st.cork = v != 0),
            (IPPROTO_TCP, TCP_FASTOPEN_CONNECT) => s.with(|st| st.fastopen = v != 0),
            (IPPROTO_TCP, _) => {
                // The times are seconds of at most 32767, the count at most 127; 0 is none of them.
                let (at, most) = if option == TCP_KEEPCNT { (2, 127) } else { ((option - TCP_KEEPIDLE) as usize, 32767) };
                if !(1..=most).contains(&v) {
                    return err(ARMU_ERRNO_EINVAL);
                }
                s.with(|st| {
                    if let Some(slot) = st.keep.get_mut(at) {
                        *slot = v
                    }
                });
            }
            _ => {
                // IPV6_V6ONLY says which connections a name takes, and is fixed once the socket has one.
                if s.with(|st| st.local != Addr::None) {
                    return err(ARMU_ERRNO_EINVAL);
                }
                s.with(|st| st.v6only = v != 0);
            }
        }
        0
    }
    fn getsockopt(&mut self, fd: u64, level: u64, option: u64, value: u64, length: u64) -> i64 {
        let (_, s) = match self.sock(fd) {
            Ok(found) => found,
            Err(e) => return e,
        };
        if s.netlink().is_some() {
            if let Some(answer) = self.netlink_level(level) {
                return answer;
            }
        } else if let Some(answer) = s.datagram.as_ref().filter(|_| !s.local()).and_then(|_| self.datagram_level("getsockopt", level, option)) {
            return answer;
        }
        let arg = match self.option_level(&s, "getsockopt", level, option) {
            Ok(arg) => arg,
            Err(e) => return e,
        };
        if let Some(answer) = self.kept_answer(&s, level, option, value, length) {
            return answer;
        }
        if table::arg("getsockopt", arg).is_some_and(|a| a.refuse("getsockopt", option).is_some()) {
            return err(ARMU_ERRNO_ENOPROTOOPT);
        }
        if matches!((level, option), (IPPROTO_IP, IP_RECVERR) | (IPPROTO_IPV6, IPV6_RECVERR)) {
            return self.receive_errors(&s, "getsockopt", value, length);
        }
        let Some(len) = self.mem.read_u32(length) else { return err(ARMU_ERRNO_EFAULT) };
        if (len as i32) < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        // The error of a connection outside the run is the host's to tell.
        if matches!((level, option), (SOL_SOCKET, SO_ERROR) | (IPPROTO_TCP, TCP_INFO)) {
            s.check(&self.h);
        }
        let one = |v: i32| v.to_le_bytes().to_vec();
        let answer: Vec<u8> = s.with(|st| match (level, option) {
            (SOL_SOCKET, SO_TYPE) => one(s.netlink_type().unwrap_or(if s.datagram.is_some() { 2 } else { s.kind as i32 })),
            (SOL_SOCKET, SO_ERROR) => one(std::mem::take(&mut st.err)),
            (SOL_SOCKET, SO_DOMAIN) => one(s.family as i32),
            (SOL_SOCKET, SO_PROTOCOL) => one(if s.local() || s.netlink().is_some() {
                0
            } else if s.datagram.is_some() {
                17
            } else {
                IPPROTO_TCP as i32
            }), // NETLINK_ROUTE is 0
            (SOL_SOCKET, SO_SNDBUF) => one(st.bufs[0]),
            (SOL_SOCKET, SO_RCVBUF) => one(st.bufs[1]),
            (SOL_SOCKET, SO_REUSEADDR) => one(st.reuseaddr as i32),
            (SOL_SOCKET, SO_KEEPALIVE) => one(st.keepalive as i32),
            (SOL_SOCKET, SO_ACCEPTCONN) => one(matches!(st.phase, Phase::Listening { .. }) as i32),
            (SOL_SOCKET, SO_LINGER) => [one(st.linger[0]), one(st.linger[1])].concat(),
            // A kernel gives a listener its own credentials as those of its peer.
            (SOL_SOCKET, _) => match st.peer_cred.or_else(|| matches!(st.phase, Phase::Listening { .. }).then_some(st.cred)).filter(|_| s.local()) {
                Some(c) => [c.pid.to_le_bytes(), c.uid.to_le_bytes(), c.gid.to_le_bytes()].concat(),
                None => [one(0), one(-1), one(-1)].concat(),
            },
            (IPPROTO_TCP, TCP_NODELAY) => one(st.nodelay as i32),
            (IPPROTO_TCP, TCP_CORK) => one(st.cork as i32),
            (IPPROTO_TCP, TCP_INFO) => st.tcp_info(),
            (IPPROTO_TCP, TCP_FASTOPEN_CONNECT) => one(st.fastopen as i32),
            (IPPROTO_TCP, TCP_KEEPCNT) => one(st.keep[2]),
            (IPPROTO_TCP, _) => one(st.keep.get((option - TCP_KEEPIDLE) as usize).copied().unwrap_or(0)),
            _ => one(st.v6only as i32),
        });
        let n = (len as usize).min(answer.len());
        if self.put(value, answer.get(..n).unwrap_or_default()).is_none() || self.put(length, &(n as u32).to_le_bytes()).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        0
    }
    // The argument of the row that lists the options of a level, for a socket that has the level. Err is the answer of the call: the errno of a
    // level or an option number no kernel has for the socket.
    fn option_level(&mut self, s: &Sock, call: &str, level: u64, option: u64) -> Result<&'static str, i64> {
        // A level no protocol of the socket has: each call has its own errno for it.
        let unknown = if call == "setsockopt" { ARMU_ERRNO_ENOPROTOOPT } else { ARMU_ERRNO_EOPNOTSUPP };
        match level {
            SOL_SOCKET if option > 70 || option == 0 => Err(err(ARMU_ERRNO_ENOPROTOOPT)),
            SOL_SOCKET => Ok("option"),
            // The local family has no levels of its own.
            _ if s.local() => Err(err(ARMU_ERRNO_EOPNOTSUPP)),
            IPPROTO_TCP if option > 44 => Err(err(ARMU_ERRNO_ENOPROTOOPT)),
            IPPROTO_TCP => Ok("TCP option"),
            IPPROTO_IPV6 if s.family != AF_INET6 => Err(err(unknown)),
            IPPROTO_IPV6 => Ok("IPv6 option"),
            IPPROTO_IP => Ok("IP option"),
            IPPROTO_UDP if s.datagram.is_some() => Ok("UDP option"),
            _ => Err(err(unknown)),
        }
    }

    // sendto, sendmsg, sendmmsg: the bytes go to the peer of a connected socket, as a write does, with the flags of the call. An address is
    // ignored by a stream of the internet families and refused by a connected one of the local family.
    fn send_call(&mut self, f: &File, s: &Rc<Sock>, parts: &[(u64, u64)], flags: u64, named: bool, nonblock: bool, with: Attachment) -> i64 {
        if named && s.local() {
            // A stream of the local family refuses an address whether it is connected (EISCONN) or not (EOPNOTSUPP): the address is for a datagram.
            return err(if s.connected() { EISCONN } else { ARMU_ERRNO_EOPNOTSUPP });
        }
        let nonblock = nonblock || f.status.get() as u64 & O_NONBLOCK != 0 || flags & MSG_DONTWAIT != 0;
        self.socket_send_with(s, parts, nonblock, flags & MSG_NOSIGNAL != 0, with)
    }
    fn sendto(&mut self, a: [u64; 6]) -> i64 {
        let (f, s) = match self.sock(a[0]) {
            Ok(found) => found,
            Err(e) => return e,
        };
        if let Some(e) = send_refusal(&s, a[3]) {
            return e;
        }
        if s.datagram.is_some() {
            let name = (a[4] != 0 && (a[5] as u32) != 0).then_some((a[4], a[5] as u32 as u64));
            let nonblock = f.status.get() as u64 & O_NONBLOCK != 0 || a[3] & MSG_DONTWAIT != 0;
            return self.datagram_send(&s, &[(a[1], a[2])], name, nonblock, "sendto");
        }
        let named = a[4] != 0 && (a[5] as u32) != 0;
        if s.packets() {
            let nonblock = f.status.get() as u64 & O_NONBLOCK != 0 || a[3] & MSG_DONTWAIT != 0;
            let name = named.then_some((a[4], a[5] as u32 as u64));
            return self.packet_send(&s, &[(a[1], a[2])], name, nonblock, Attachment::default(), "sendto");
        }
        if named && a[3] & MSG_FASTOPEN != 0 && !s.local() && !s.connected() {
            return self.fast_open_to("sendto", &f, a[0], a[4], a[5] as u32 as u64, a[3]);
        }
        self.send_call(&f, &s, &[(a[1], a[2])], a[3], named, false, Attachment::default())
    }
    fn recvfrom(&mut self, a: [u64; 6]) -> i64 {
        let (f, s) = match self.receive_sock(a[0], "recvfrom") {
            Ok(found) => found,
            Err(e) => return e,
        };
        let nonblock = f.status.get() as u64 & O_NONBLOCK != 0 || a[3] & MSG_DONTWAIT != 0;
        if let Some(e) = self.receive_refusal(&s, a[3], a[2].min(IO_MAX), nonblock, "recvfrom") {
            return e;
        }
        let mut got = Delivery::default();
        let r = self.socket_receive_with(&s, &[(a[1], a[2].min(IO_MAX))], nonblock, a[3], &mut got);
        if r >= 0 && matches!(self.after, After::Return) && a[4] != 0 && a[5] != 0 {
            let e = self.give_sender(&s, &got, a[4], a[5]);
            if e < 0 {
                return e;
            }
        }
        r
    }
    // The struct msghdr at addr.
    fn message(&mut self, addr: u64) -> Result<Message, i64> {
        let Some(raw) = crate::abi!(self, self.arm_message(addr), self.mem.read_array::<56>(addr)) else { return Err(err(ARMU_ERRNO_EFAULT)) };
        let (name, name_len, iov, count) = (word(&raw, 0), word(&raw, 8) as u32, word(&raw, 16), word(&raw, 24));
        let message = |parts| Message { parts, named: name != 0 && name_len != 0, control: word(&raw, 32), control_len: word(&raw, 40) };
        if name != 0 && (name_len as i32) < 0 {
            return Err(err(ARMU_ERRNO_EINVAL));
        }
        if count > 1024 {
            return Err(err(ARMU_ERRNO_EMSGSIZE));
        }
        Ok(message(self.read_iovec(iov, count)?))
    }
    // The name of the socket that sent what a receive on s took: on the local family the peer's, which is empty while the peer has none; a stream of
    // the internet families has no sender, and the length is 0.
    fn sender(s: &Rc<Sock>, got: &Delivery) -> Vec<u8> {
        if s.packets() {
            return got.from.as_ref().filter(|from| **from != Addr::None).map(|from| from.encode(AF_UNIX)).unwrap_or_default();
        }
        if s.datagram.is_some() {
            return s.datagram_source();
        }
        s.with(|st| if s.local() && st.remote != Addr::None { st.remote.encode(AF_UNIX) } else { Vec::new() })
    }
    // recvfrom: the sender goes to the buffer at addr as long as the length at length says, and the whole length goes to length.
    fn give_sender(&mut self, s: &Rc<Sock>, got: &Delivery, addr: u64, length: u64) -> i64 {
        let name = Self::sender(s, got);
        match self.mem.read_u32(length) {
            None => err(ARMU_ERRNO_EFAULT),
            Some(given) if (given as i32) < 0 => err(ARMU_ERRNO_EINVAL),
            Some(given) => {
                let n = (given as usize).min(name.len());
                if (n != 0 && self.put(addr, name.get(..n).unwrap_or_default()).is_none())
                    || self.put(length, &(name.len() as u32).to_le_bytes()).is_none()
                {
                    return err(ARMU_ERRNO_EFAULT);
                }
                0
            }
        }
    }
    // What a message that was received says of itself: the sender where the caller gave room for a name, the ancillary data and the flags.
    fn message_received(&mut self, s: &Rc<Sock>, msg: u64, m: &Message, got: Delivery, flags: u64) {
        let name = Self::sender(s, &got);
        let long = if got.cut { MSG_TRUNC as u32 } else { 0 };
        let (used, cut) = self.give_control(m.control, m.control_len, got, flags & MSG_CMSG_CLOEXEC != 0);
        let flags = s.datagram_flags() | long | if cut { MSG_CTRUNC } else { 0 } | (flags & MSG_CMSG_CLOEXEC) as u32;
        let given = crate::abi!(self, self.arm_message_name(msg), self.mem.read_array::<16>(msg)).map(|h| (word(&h, 0), word(&h, 8) as u32));
        let n = given.map_or(0, |(_, len)| (len as usize).min(name.len()));
        if let Some((at, _)) = given.filter(|&(at, _)| at != 0 && n != 0) {
            let _ = self.put(at, name.get(..n).unwrap_or_default());
        }
        let _ = self.put(
            msg.saturating_add(crate::abi!(self, 4, 8)),
            &(if given.is_some_and(|(at, _)| at != 0) { name.len() as u32 } else { 0 }).to_le_bytes(),
        );
        let _ = crate::abi!(self, self.put_word(msg.saturating_add(20), used), self.put(msg.saturating_add(40), &used.to_le_bytes()));
        let _ = self.put(msg.saturating_add(crate::abi!(self, 24, 48)), &flags.to_le_bytes());
    }
    fn sendmsg(&mut self, fd: u64, msg: u64, flags: u64) -> i64 {
        let (f, s) = match self.sock(fd) {
            Ok(found) => found,
            Err(e) => return e,
        };
        self.send_message(&f, &s, fd, msg, flags, false, "sendmsg")
    }
    // One message of sendmsg or sendmmsg. nonblock: a message after the first of a sendmmsg.
    fn send_message(&mut self, f: &File, s: &Rc<Sock>, fd: u64, msg: u64, flags: u64, nonblock: bool, call: &str) -> i64 {
        let m = match self.message(msg) {
            Ok(m) => m,
            Err(e) => return e,
        };
        let with = match self.outgoing(s, m.control, m.control_len, self.th.wrote != 0, call) {
            Ok(with) => with,
            Err(e) => return e,
        };
        if let Some(e) = send_refusal(s, flags) {
            return e;
        }
        if s.datagram.is_some() {
            return self.datagram_sendmsg(f, s, msg, &m.parts, flags, nonblock, call);
        }
        if s.packets() {
            let nonblock = nonblock || f.status.get() as u64 & O_NONBLOCK != 0 || flags & MSG_DONTWAIT != 0;
            let name = match crate::abi!(self, self.arm_message_name(msg), self.mem.read_array::<16>(msg)) {
                Some(head) if m.named => Some((word(&head, 0), (word(&head, 8) as u32).min(128) as u64)),
                _ => None,
            };
            return self.packet_send(s, &m.parts, name, nonblock, with, call);
        }
        if m.named && flags & MSG_FASTOPEN != 0 && !s.local() && !s.connected() {
            return self.fast_open(call, f, fd, msg, flags);
        }
        self.send_call(f, s, &m.parts, flags, m.named, nonblock, with)
    }
    fn recvmsg(&mut self, fd: u64, msg: u64, flags: u64) -> i64 {
        let (f, s) = match self.receive_sock(fd, "recvmsg") {
            Ok(found) => found,
            Err(e) => return e,
        };
        let m = match self.message(msg) {
            Ok(m) => m,
            Err(e) => return e,
        };
        let nonblock = f.status.get() as u64 & O_NONBLOCK != 0 || flags & MSG_DONTWAIT != 0;
        if let Some(e) = self.receive_refusal(&s, flags, m.parts.iter().fold(0, |n: u64, p| n.saturating_add(p.1)), nonblock, "recvmsg") {
            return e;
        }
        let mut got = Delivery::default();
        let r = self.socket_receive_with(&s, &m.parts, nonblock, flags, &mut got);
        if r >= 0 && matches!(self.after, After::Return) {
            self.message_received(&s, msg, &m, got, flags);
        }
        r
    }

    // sendmmsg: the messages of the vector one after the other, each as sendmsg sends it, and the count of those that went. Only the first one
    // waits: a message after it that finds no room ends the call with what went, as an error after the first does.
    fn sendmmsg(&mut self, fd: u64, vec: u64, count: u64, flags: u64) -> i64 {
        let (f, s) = match self.sock(fd) {
            Ok(found) => found,
            Err(e) => return e,
        };
        if let Some(e) = send_refusal(&s, flags) {
            return e;
        }
        let mut sent = 0u64;
        while sent < count.min(MESSAGES_MAX) {
            let at = vec.saturating_add(crate::abi!(self, 32, MMSGHDR) * sent);
            let r = self.send_message(&f, &s, fd, at, flags, sent != 0, "sendmmsg");
            if !matches!(self.after, After::Return) || self.stopped.is_some() {
                return r; // the first message waits, or the run stopped
            }
            if r < 0 || self.put(at.saturating_add(crate::abi!(self, 28, 56)), &(r as u32).to_le_bytes()).is_none() {
                return if sent != 0 {
                    sent as i64
                } else if r < 0 {
                    r
                } else {
                    err(ARMU_ERRNO_EFAULT)
                };
            }
            sent += 1;
        }
        sent as i64
    }

    // recvmmsg: the messages of the vector one after the other, each as recvmsg receives it, and the count of those that came. The first one
    // waits; the ones after it take what is there when the caller says so (MSG_WAITFORONE, or no waiting at all).
    fn recvmmsg(&mut self, a: [u64; 6]) -> i64 {
        let (fd, vec, count, flags, timeout) = (a[0], a[1], a[2], a[3], a[4]);
        // A kernel reads and checks the timeout before it looks at the descriptor.
        let span = match (timeout != 0).then(|| self.timespec(timeout)).transpose() {
            Ok(span) => span,
            Err(e) => return e,
        };
        let (f, s) = match self.receive_sock(fd, "recvmmsg") {
            Ok(found) => found,
            Err(e) => return e,
        };
        let deadline = span.map(|span| self.h.clock(crate::host::ARMU_HOST_CLOCK_MONOTONIC).saturating_add(span));
        let nonblock = f.status.get() as u64 & O_NONBLOCK != 0 || flags & MSG_DONTWAIT != 0;
        if let Some(e) = self.receive_refusal(&s, flags, u64::MAX, nonblock, "recvmmsg") {
            return e;
        }
        let mut received = 0u64;
        while received < count.min(MESSAGES_MAX) {
            let at = vec.saturating_add(crate::abi!(self, 32, MMSGHDR) * received);
            let mut got = Delivery::default();
            let m = self.message(at);
            let r = match &m {
                Ok(m) => self.socket_receive_with(&s, &m.parts, nonblock || received != 0, flags, &mut got),
                Err(e) => *e,
            };
            if !matches!(self.after, After::Return) || self.stopped.is_some() {
                // The time a call has left is not known once it has waited.
                return if span.is_some() && self.stopped.is_none() { self.limit("recvmmsg", "with a timeout that waits", "") } else { r };
            }
            if r == err(ARMU_ERRNO_EAGAIN) && received != 0 && !nonblock && flags & MSG_WAITFORONE == 0 {
                return self.limit("recvmmsg", "that waits for more messages after the first", "");
            }
            if r < 0 || self.put(at.saturating_add(crate::abi!(self, 28, 56)), &(r as u32).to_le_bytes()).is_none() {
                if received != 0 {
                    break;
                }
                return if r < 0 { r } else { err(ARMU_ERRNO_EFAULT) };
            }
            if let Ok(m) = &m {
                self.message_received(&s, at, m, got, flags);
            }
            received += 1;
            // The time is looked at after each message, as a kernel does.
            if span == Some(0) {
                break;
            }
        }
        if let (Some(deadline), true) = (deadline, received != 0) {
            self.leave_time(timeout, deadline);
        }
        received as i64
    }
}
