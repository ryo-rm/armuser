// The routing netlink socket (NETLINK_ROUTE): what a C library or a language runtime asks for the addresses of the machine. getifaddrs of musl and glibc
// (Ruby's Socket.getifaddrs, which Puma calls at start) sends RTM_GETLINK and RTM_GETADDR dumps, and so does the address sorting of getaddrinfo. A guest of the
// layer has one interface, the loopback interface with 127.0.0.1 and ::1: the destinations outside the run are reached through the host, which names no
// interface. The answers are the messages a kernel gives for that interface, attribute by attribute (the kernel's are in tests/e2e/linux/netlink.c; the
// counters and the time stamps are zero here, as they are of an interface that moved nothing).
//
// A netlink socket is a Sock (sockets_state.rs) with a Datagram (datagrams_state.rs) that holds a Netlink: the datagram handlers of the group go here for it.
// A request is answered at once from the layer's own facts: the messages wait in the socket until a receive takes them, as a kernel's do. What is not here
// stops by name: another netlink protocol, another request, a message to another port, the groups of multicast.
use super::datagrams_state::Datagram;
use super::sockets_state::{Cred, Sock, SOCKET_COST};
use crate::syscall::*;
use crate::Proc;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::{Rc, Weak};

pub(crate) const AF_NETLINK: u16 = 16;
const SOCK_RAW: u64 = 3;
const SOCK_DGRAM: u64 = 2;
// The protocols a kernel numbers (MAX_LINKS) and the one the layer has.
const MAX_LINKS: i32 = 32;
const NETLINK_ROUTE: i32 = 0;
pub(crate) const SOL_NETLINK: u64 = 270;
const ENODATA: i32 = 61;
const ENODEV: i32 = 19;
const ENOTTY: i32 = 25;
const EBUSY: i32 = 16;
const ESOCKTNOSUPPORT: i32 = 94;
const EMSGSIZE: i32 = 90;
const ECONNREFUSED: i32 = 111;
const ENOBUFS: i32 = 105;
const EADDRINUSE: i32 = 98;
// The most a request is: what the send buffer of a socket holds, less the 32 bytes the kernel keeps (net.core.wmem_default).
const SEND_MAX: usize = 212992 - 32;
// The messages that wait in a socket: more than a program that reads its answers leaves unread stops by name.
const WAITING_MAX: usize = 64;
pub(crate) const NOT_ROUTE: &str = "of a netlink protocol other than NETLINK_ROUTE";
pub(crate) const REQUEST_STOP: &str = "of a netlink request other than the dump of RTM_GETLINK or RTM_GETADDR";
pub(crate) const TO_PORT: &str = "of a netlink message to a port of the run, or to groups";
pub(crate) const WAITING_STOP: &str = "of netlink requests while 64 answers are not read";
pub(crate) const OPTION_STOP: &str = "of an option of SOL_NETLINK";
pub(crate) const CONNECT_STOP: &str = "of a netlink socket to a port or to groups";

const NLM_F_REQUEST: u16 = 1;
const NLM_F_MULTI: u16 = 2;
const NLM_F_DUMP: u16 = 0x300;
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const NLMSG_MIN_TYPE: u16 = 16;
const RTM_NEWLINK: u16 = 16;
const RTM_GETLINK: u16 = 18;
const RTM_NEWADDR: u16 = 20;
const RTM_GETADDR: u16 = 22;
const AF_INET: u8 = 2;
const AF_INET6: u8 = 10;

// An answer that waits in the socket, and the message that ends its dump, which a kernel makes when the guest has read the answer.
struct Waiting {
    bytes: Vec<u8>,
    then: Option<Vec<u8>>,
}

// What a netlink socket has beside the state of every socket.
#[derive(Default)]
pub(crate) struct Netlink {
    raw: bool,
    // The port the socket is bound to (0: none yet), and the groups it asked for. No group ever sends: the interface of the guest does not change.
    portid: Cell<u32>,
    groups: Cell<u32>,
    queue: RefCell<VecDeque<Waiting>>,
}

// The sockets of the run, for the ports they hold.
#[derive(Default)]
pub(crate) struct Global {
    socks: Vec<Weak<Sock>>,
}

impl Global {
    fn live(&mut self) -> Vec<Rc<Sock>> {
        self.socks.retain(|s| s.strong_count() != 0);
        self.socks.iter().filter_map(|s| s.upgrade()).collect()
    }
    fn used(&mut self, portid: u32) -> bool {
        self.live().iter().any(|s| s.netlink().is_some_and(|n| n.portid.get() == portid))
    }
    // A port nobody holds: the process id, then the ports a kernel chooses when that one is taken (it chooses at random below -4096; the layer counts down).
    fn free(&mut self, pid: u32) -> u32 {
        let mut candidate = pid.max(1);
        let mut rover = -4097i32;
        while self.used(candidate) {
            candidate = rover as u32;
            rover -= 1;
        }
        candidate
    }
}

impl Sock {
    pub(crate) fn new_netlink(raw: bool, cred: Cred) -> Rc<Sock> {
        let mut s = Sock::new(AF_NETLINK, cred);
        if let Some(own) = Rc::get_mut(&mut s) {
            own.datagram = Some(Datagram::of_netlink(Netlink { raw, ..Default::default() }));
        }
        // net.core.wmem_default and rmem_default, which a datagram socket has.
        s.with(|st| st.bufs = [212992; 2]);
        s
    }
    pub(crate) fn netlink(&self) -> Option<&Netlink> {
        self.datagram.as_ref().and_then(|d| d.netlink.as_ref())
    }
    // The type the socket was made with, for SO_TYPE.
    pub(crate) fn netlink_type(&self) -> Option<i32> {
        self.netlink().map(|n| if n.raw { SOCK_RAW as i32 } else { SOCK_DGRAM as i32 })
    }
    // Whether an answer waits.
    pub(crate) fn netlink_unread(&self) -> bool {
        self.netlink().is_some_and(|n| n.queue.try_borrow().is_ok_and(|q| !q.is_empty()))
    }
    // The name of the socket as a sockaddr_nl, or that of the kernel, its only peer.
    pub(crate) fn netlink_name(&self, peer: bool) -> Vec<u8> {
        let (port, groups) = match self.netlink() {
            Some(n) if !peer => (n.portid.get(), n.groups.get()),
            _ => (0, 0),
        };
        let mut name = vec![0u8; 12];
        name[..2].copy_from_slice(&AF_NETLINK.to_le_bytes());
        name[4..8].copy_from_slice(&port.to_le_bytes());
        name[8..12].copy_from_slice(&groups.to_le_bytes());
        name
    }
    // The socket closes: what it held is given back.
    pub(crate) fn drop_netlink(&self, state: &HostState) {
        if let Some(n) = self.netlink() {
            if let Ok(mut q) = n.queue.try_borrow_mut() {
                state.release(q.drain(..).map(|w| (w.bytes.len() + w.then.as_ref().map_or(0, |t| t.len())) as u64).sum());
            }
        }
    }
}

// A message of a netlink answer under construction.
struct Builder(Vec<u8>);
impl Builder {
    fn new(kind: u16, flags: u16, seq: u32, portid: u32) -> Builder {
        let mut b = Builder(Vec::with_capacity(256));
        b.0.extend_from_slice(&[0; 4]);
        b.0.extend_from_slice(&kind.to_le_bytes());
        b.0.extend_from_slice(&flags.to_le_bytes());
        b.0.extend_from_slice(&seq.to_le_bytes());
        b.0.extend_from_slice(&portid.to_le_bytes());
        b
    }
    fn bytes(&mut self, v: &[u8]) {
        self.0.extend_from_slice(v);
    }
    fn word(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }
    fn pad(&mut self) {
        while !self.0.len().is_multiple_of(4) {
            self.0.push(0);
        }
    }
    // An attribute: its length counts the header and not the padding after the value.
    fn attribute(&mut self, kind: u16, value: &V) {
        let at = self.0.len();
        self.0.extend_from_slice(&[0, 0]);
        self.0.extend_from_slice(&kind.to_le_bytes());
        match value {
            V::Bytes(b) => self.bytes(b),
            V::Words(w) => w.iter().for_each(|v| self.word(*v)),
            V::Zeros(n) => self.0.resize(self.0.len() + n, 0),
            // The number of counters, and then the counters, which are zero: the layout of IFLA_INET6_STATS and IFLA_INET6_ICMP6STATS.
            V::Counters(count, size) => {
                self.bytes(&count.to_le_bytes());
                self.0.resize(self.0.len() + size.saturating_sub(8), 0);
            }
            V::Nested(list) => list.iter().for_each(|(k, v)| self.attribute(*k, v)),
        }
        let len = (self.0.len() - at) as u16;
        if let Some(w) = self.0.get_mut(at..at + 2) {
            w.copy_from_slice(&len.to_le_bytes());
        }
        self.pad();
    }
    fn finish(mut self) -> Vec<u8> {
        let len = self.0.len() as u32;
        if let Some(w) = self.0.get_mut(..4) {
            w.copy_from_slice(&len.to_le_bytes());
        }
        self.0
    }
}

// The value of an attribute, as the table of an interface lists it.
enum V {
    Bytes(&'static [u8]),
    Words(&'static [u32]),
    Zeros(usize),
    Counters(u64, usize),
    Nested(&'static [(u16, V)]),
}

// The attributes of the loopback interface, in the order a kernel sends them (include/uapi/linux/if_link.h numbers them). The names are the kernel's; a
// number that carries none is an attribute a newer kernel adds.
const IFLA_ADDRESS: u16 = 1;
const IFLA_BROADCAST: u16 = 2;
const IFLA_IFNAME: u16 = 3;
const IFLA_MTU: u16 = 4;
const IFLA_QDISC: u16 = 6;
const IFLA_STATS: u16 = 7;
const IFLA_TXQLEN: u16 = 13;
const IFLA_MAP: u16 = 14;
const IFLA_OPERSTATE: u16 = 16;
const IFLA_LINKMODE: u16 = 17;
const IFLA_STATS64: u16 = 23;
const IFLA_AF_SPEC: u16 = 26;
const IFLA_GROUP: u16 = 27;
const IFLA_PROMISCUITY: u16 = 30;
const IFLA_NUM_TX_QUEUES: u16 = 31;
const IFLA_NUM_RX_QUEUES: u16 = 32;
const IFLA_CARRIER: u16 = 33;
const IFLA_CARRIER_CHANGES: u16 = 35;
const IFLA_PROTO_DOWN: u16 = 39;
const IFLA_GSO_MAX_SEGS: u16 = 40;
const IFLA_GSO_MAX_SIZE: u16 = 41;
const IFLA_XDP: u16 = 43;
const IFLA_CARRIER_UP_COUNT: u16 = 47;
const IFLA_CARRIER_DOWN_COUNT: u16 = 48;
const IFLA_MIN_MTU: u16 = 50;
const IFLA_MAX_MTU: u16 = 51;
const IFLA_GRO_MAX_SIZE: u16 = 58;
const IFLA_TSO_MAX_SIZE: u16 = 59;
const IFLA_TSO_MAX_SEGS: u16 = 60;
const IFLA_ALLMULTI: u16 = 61;
const IFLA_GSO_IPV4_MAX_SIZE: u16 = 63;
const IFLA_GRO_IPV4_MAX_SIZE: u16 = 64;
const NLA_F_NESTED: u16 = 0x8000;
// The loopback interface is of the type ARPHRD_LOOPBACK, and IFF_UP | IFF_LOOPBACK | IFF_RUNNING | IFF_LOWER_UP.
const ARPHRD_LOOPBACK: u16 = 772;
const LOOPBACK_FLAGS: u32 = 0x1_0049;
// The one interface of the layer: the netlink dumps and the ioctl requests that name an interface (SIOCGIFNAME and the others, below) say these and no other.
const LOOPBACK_INDEX: u32 = 1;
const LOOPBACK_NAME: &[u8] = b"lo\0";
const LOOPBACK_MTU: u32 = 65536;
const LOOPBACK_TXQLEN: u32 = 1000;
const LOOPBACK_ADDRESS: [u8; 4] = [127, 0, 0, 1];
const LOOPBACK_PREFIX: u8 = 8;

// IFLA_INET_CONF of the loopback interface (the sysctls of net.ipv4.conf.lo in the order of IPV4_DEVCONF_*), and IFLA_INET6_CONF (DEVCONF_*, net.ipv6.conf.lo):
// the defaults of the pinned kernel.
static INET_CONF: [u32; 33] = [0, 0, 0, 1, 1, 1, 1, 0, 1, 0, 0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 10000, 1000, 0, 0, 0, 0, 1];
static INET6_CONF: [u32; 60] = [
    0,
    64,
    65536,
    1,
    1,
    1,
    1,
    0xffff_ffff,
    4000,
    1000,
    0xffff_ffff,
    0x93a80,
    86400,
    3,
    600,
    16,
    0,
    1,
    1,
    1,
    60000,
    0,
    0,
    0,
    0,
    0,
    0,
    0xffff_ffff,
    0,
    0,
    10000,
    1000,
    1,
    0,
    0,
    1,
    0,
    0,
    1,
    0,
    0,
    0,
    0,
    0x36_ee80,
    0,
    0,
    1,
    0,
    0,
    0,
    0,
    0,
    1024,
    0,
    65535,
    0xffff_ffff,
    1,
    0,
    0,
    0,
];
// IFLA_INET6_CACHEINFO: the longest reassembled datagram, the time stamp of the last change, the time a neighbour stays reachable (milliseconds) and the time
// between two solicitations.
static INET6_CACHEINFO: [u32; 4] = [65535, 0, 30000, 1000];

static AF_SPEC: [(u16, V); 2] = [
    (AF_INET as u16, V::Nested(&[(1, V::Words(&INET_CONF))])),
    (
        AF_INET6 as u16,
        V::Nested(&[
            (1, V::Words(&[0x8000_0000])), // IFLA_INET6_FLAGS: IF_READY
            (5, V::Words(&INET6_CACHEINFO)),
            (2, V::Words(&INET6_CONF)),
            (3, V::Counters(38, 304)), // IFLA_INET6_STATS
            (6, V::Counters(7, 56)),   // IFLA_INET6_ICMP6STATS
            (7, V::Zeros(16)),         // IFLA_INET6_TOKEN
            (8, V::Bytes(&[0])),       // IFLA_INET6_ADDR_GEN_MODE
        ]),
    ),
];

static LINK: &[(u16, V)] = &[
    (IFLA_IFNAME, V::Bytes(LOOPBACK_NAME)),
    (IFLA_TXQLEN, V::Words(&[LOOPBACK_TXQLEN])),
    (IFLA_OPERSTATE, V::Bytes(&[0])), // IF_OPER_UNKNOWN, which a loopback interface keeps
    (IFLA_LINKMODE, V::Bytes(&[0])),
    (67, V::Bytes(&[1])),
    (IFLA_MTU, V::Words(&[LOOPBACK_MTU])),
    (IFLA_MIN_MTU, V::Words(&[0])),
    (IFLA_MAX_MTU, V::Words(&[0])),
    (IFLA_GROUP, V::Words(&[0])),
    (IFLA_PROMISCUITY, V::Words(&[0])),
    (IFLA_ALLMULTI, V::Words(&[0])),
    (IFLA_NUM_TX_QUEUES, V::Words(&[1])),
    (IFLA_GSO_MAX_SEGS, V::Words(&[65535])),
    (IFLA_GSO_MAX_SIZE, V::Words(&[65536])),
    (IFLA_GRO_MAX_SIZE, V::Words(&[65536])),
    (IFLA_GSO_IPV4_MAX_SIZE, V::Words(&[65536])),
    (IFLA_GRO_IPV4_MAX_SIZE, V::Words(&[65536])),
    (IFLA_TSO_MAX_SIZE, V::Words(&[0x7_fff8])),
    (IFLA_TSO_MAX_SEGS, V::Words(&[65535])),
    (66, V::Words(&[0])),
    (IFLA_NUM_RX_QUEUES, V::Words(&[1])),
    (IFLA_CARRIER, V::Bytes(&[1])),
    (IFLA_CARRIER_CHANGES, V::Words(&[0])),
    (IFLA_CARRIER_UP_COUNT, V::Words(&[0])),
    (IFLA_CARRIER_DOWN_COUNT, V::Words(&[0])),
    (68, V::Bytes(&[0, 0])),
    (69, V::Bytes(&[0, 0])),
    (IFLA_PROTO_DOWN, V::Bytes(&[0])),
    (IFLA_ADDRESS, V::Zeros(6)),
    (IFLA_BROADCAST, V::Zeros(6)),
    (IFLA_STATS64, V::Zeros(200)),
    (IFLA_STATS, V::Zeros(96)),
    (IFLA_XDP, V::Nested(&[(2, V::Bytes(&[0]))])), // IFLA_XDP_ATTACHED: XDP_ATTACHED_NONE
    (IFLA_QDISC, V::Bytes(b"noqueue\0")),
    (IFLA_AF_SPEC, V::Nested(&AF_SPEC)),
    (IFLA_MAP, V::Zeros(32)),
    (NLA_F_NESTED | 62, V::Nested(&[])),
    (NLA_F_NESTED | 65, V::Nested(&[])),
];

// IFA_* of include/uapi/linux/if_addr.h.
const IFA_ADDRESS: u16 = 1;
const IFA_LOCAL: u16 = 2;
const IFA_LABEL: u16 = 3;
const IFA_CACHEINFO: u16 = 6;
const IFA_FLAGS: u16 = 8;
const IFA_PROTO: u16 = 11;
const IFA_F_PERMANENT: u32 = 0x80;
const RT_SCOPE_HOST: u8 = 254;
// ifa_prefered and ifa_valid: for ever. The creation and update stamps are zero.
static FOR_EVER: [u32; 4] = [0xffff_ffff, 0xffff_ffff, 0, 0];

// The messages of the dumps, to the socket's port, in answer to the request with the sequence number seq.
fn link_message(seq: u32, portid: u32) -> Vec<u8> {
    let mut b = Builder::new(RTM_NEWLINK, NLM_F_MULTI, seq, portid);
    // struct ifinfomsg: the family, a pad, the type, the index, the flags, and the flags that changed.
    b.bytes(&[0, 0]);
    b.bytes(&ARPHRD_LOOPBACK.to_le_bytes());
    b.word(LOOPBACK_INDEX);
    b.word(LOOPBACK_FLAGS);
    b.word(0);
    for (kind, value) in LINK {
        b.attribute(*kind, value);
    }
    b.finish()
}
fn address_message(family: u8, seq: u32, portid: u32) -> Vec<u8> {
    let mut b = Builder::new(RTM_NEWADDR, NLM_F_MULTI, seq, portid);
    let (prefix, address): (u8, &'static [u8]) =
        if family == AF_INET { (LOOPBACK_PREFIX, &LOOPBACK_ADDRESS) } else { (128, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]) };
    // struct ifaddrmsg: the family, the length of the prefix, the flags, the scope, and the index of the interface.
    b.bytes(&[family, prefix, IFA_F_PERMANENT as u8, RT_SCOPE_HOST]);
    b.word(LOOPBACK_INDEX);
    b.attribute(IFA_ADDRESS, &V::Bytes(address));
    if family == AF_INET {
        b.attribute(IFA_LOCAL, &V::Bytes(address));
        b.attribute(IFA_LABEL, &V::Bytes(LOOPBACK_NAME));
        b.attribute(IFA_FLAGS, &V::Words(&[IFA_F_PERMANENT]));
        b.attribute(IFA_CACHEINFO, &V::Words(&FOR_EVER));
    } else {
        b.attribute(IFA_CACHEINFO, &V::Words(&FOR_EVER));
        b.attribute(IFA_FLAGS, &V::Words(&[IFA_F_PERMANENT]));
        b.attribute(IFA_PROTO, &V::Bytes(&[1])); // IFAPROT_KERNEL_LO
    }
    b.finish()
}
fn done_message(seq: u32, portid: u32) -> Vec<u8> {
    let mut b = Builder::new(NLMSG_DONE, NLM_F_MULTI, seq, portid);
    b.word(0);
    b.finish()
}
// The answer to a request the kernel refuses: the error, and the request it is about.
fn error_message(errno: i32, request: &[u8], seq: u32, portid: u32) -> Vec<u8> {
    let mut b = Builder::new(NLMSG_ERROR, 0, seq, portid);
    b.word((-errno) as u32);
    b.bytes(request);
    b.finish()
}

fn word_at(raw: &[u8], at: usize) -> u32 {
    raw.get(at..at + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes)
}
fn half_at(raw: &[u8], at: usize) -> u16 {
    raw.get(at..at + 2).and_then(|b| b.try_into().ok()).map_or(0, u16::from_le_bytes)
}

impl Proc {
    // socket(AF_NETLINK, type, protocol): a raw or a datagram socket, of the routing protocol. A protocol the kernel has no number for is refused as it does.
    pub(crate) fn netlink_new(&mut self, kind: u64, protocol: u64) -> Result<Rc<Sock>, i64> {
        if kind != SOCK_RAW && kind != SOCK_DGRAM {
            return Err(err(ESOCKTNOSUPPORT));
        }
        let protocol = protocol as i32;
        if !(0..MAX_LINKS).contains(&protocol) {
            return Err(err(ARMU_ERRNO_EPROTONOSUPPORT));
        }
        if protocol != NETLINK_ROUTE {
            return Err(self.limit("socket", NOT_ROUTE, &format!("netlink protocol {}", protocol)));
        }
        if !self.charge(SOCKET_COST) {
            return Err(err(ENOBUFS));
        }
        let s = Sock::new_netlink(kind == SOCK_RAW, self.cred());
        if let Ok(mut global) = self.h.state().netlink.try_borrow_mut() {
            global.live();
            global.socks.push(Rc::downgrade(&s));
        }
        Ok(s)
    }

    // The socket takes a port of the layer's choosing when it has none.
    fn netlink_autobind(&mut self, s: &Rc<Sock>) {
        let Some(n) = s.netlink() else { return };
        if n.portid.get() != 0 {
            return;
        }
        let pid = self.pid as u32;
        if let Ok(mut global) = self.h.state().netlink.try_borrow_mut() {
            n.portid.set(global.free(pid));
        }
    }

    // bind: a port and the groups. A port of 0 is the port the layer chooses, a port that a socket holds is EADDRINUSE, and a socket that is bound keeps its port.
    pub(crate) fn netlink_bind(&mut self, s: &Rc<Sock>, addr: u64, len: u64) -> i64 {
        let Some(n) = s.netlink() else { return err(ARMU_ERRNO_EINVAL) };
        if len > 128 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(raw) = self.mem.read_vec(addr, len) else { return err(ARMU_ERRNO_EFAULT) };
        if raw.len() < 12 || half_at(&raw, 0) != AF_NETLINK {
            return err(ARMU_ERRNO_EINVAL);
        }
        let (pid, groups) = (word_at(&raw, 4), word_at(&raw, 8));
        if n.portid.get() != 0 {
            if pid != n.portid.get() {
                return err(ARMU_ERRNO_EINVAL);
            }
        } else if pid == 0 {
            self.netlink_autobind(s);
        } else {
            let Ok(mut global) = self.h.state().netlink.try_borrow_mut() else { return err(ARMU_ERRNO_EIO) };
            if global.used(pid) {
                return err(EADDRINUSE);
            }
            n.portid.set(pid);
        }
        n.groups.set(groups);
        0
    }

    // connect: the kernel is the only peer a socket can have. AF_UNSPEC leaves the peer; any other port or group is another socket's.
    pub(crate) fn netlink_connect(&mut self, s: &Rc<Sock>, raw: &[u8]) -> i64 {
        if half_at(raw, 0) == 0 {
            return 0;
        }
        if raw.len() < 12 || half_at(raw, 0) != AF_NETLINK {
            return err(ARMU_ERRNO_EINVAL);
        }
        if word_at(raw, 4) != 0 || word_at(raw, 8) != 0 {
            return self.limit("connect", CONNECT_STOP, "");
        }
        self.netlink_autobind(s);
        0
    }

    // sendto, sendmsg, write: the requests in the datagram, which the layer answers where it can. name is the address of the message, none for the kernel.
    pub(crate) fn netlink_send(&mut self, s: &Rc<Sock>, parts: &[(u64, u64)], name: Option<(u64, u64)>, call: &str) -> i64 {
        if let Some((addr, len)) = name {
            if len > 128 {
                return err(ARMU_ERRNO_EINVAL);
            }
            let Some(raw) = self.mem.read_vec(addr, len) else { return err(ARMU_ERRNO_EFAULT) };
            if raw.len() < 12 || half_at(&raw, 0) != AF_NETLINK {
                return err(ARMU_ERRNO_EINVAL);
            }
            // A port nobody holds refuses. A port of a socket of the run would receive the message, which the layer does not deliver.
            let (pid, groups) = (word_at(&raw, 4), word_at(&raw, 8));
            if groups != 0 {
                return self.limit(call, TO_PORT, "");
            }
            if pid != 0 {
                self.netlink_autobind(s);
                let held = self.h.state().netlink.try_borrow_mut().is_ok_and(|mut g| g.used(pid));
                return if held { self.limit(call, TO_PORT, "") } else { err(ECONNREFUSED) };
            }
        }
        let total = parts.iter().fold(0u64, |t, p| t.saturating_add(p.1));
        if total == 0 {
            return err(ENODATA);
        }
        self.netlink_autobind(s);
        if total > SEND_MAX as u64 {
            return err(EMSGSIZE);
        }
        let mut data = Vec::with_capacity(total as usize);
        for &(base, len) in parts {
            if len == 0 {
                continue;
            }
            let Some(part) = self.mem.read_vec(base, len) else { return err(ARMU_ERRNO_EFAULT) };
            data.extend_from_slice(&part);
        }
        let stopped = self.netlink_requests(s, &data, call);
        if stopped != 0 {
            return stopped;
        }
        total as i64
    }

    // The requests in data, one after the other as a kernel reads them: a message that is not a request, a control message, and one too short to name a
    // family are ignored; a dump of links or of addresses is answered; every other request stops the run by name. Non-zero is the answer of the call.
    fn netlink_requests(&mut self, s: &Rc<Sock>, data: &[u8], call: &str) -> i64 {
        let Some(n) = s.netlink() else { return err(ARMU_ERRNO_EINVAL) };
        let port = n.portid.get();
        let mut at = 0usize;
        while data.len().saturating_sub(at) >= 16 {
            let len = word_at(data, at) as usize;
            if len < 16 || len > data.len() - at {
                break;
            }
            let msg = data.get(at..at + len).unwrap_or_default();
            at += (len + 3) & !3;
            let (kind, flags, seq) = (half_at(msg, 4), half_at(msg, 6), word_at(msg, 8));
            if flags & NLM_F_REQUEST == 0 || kind < NLMSG_MIN_TYPE || len < 17 {
                continue;
            }
            if !matches!(kind, RTM_GETLINK | RTM_GETADDR) || flags & NLM_F_DUMP != NLM_F_DUMP {
                return self.limit(call, REQUEST_STOP, &format!("type {} flags 0x{:x}", kind, flags));
            }
            let waiting = n.queue.try_borrow().map_or(0, |q| q.len());
            if waiting >= WAITING_MAX {
                return self.limit(call, WAITING_STOP, "");
            }
            // The kernel serves one dump at a time: a second request is told so.
            let busy = n.queue.try_borrow().is_ok_and(|q| q.iter().any(|w| w.then.is_some()));
            let family = msg.get(16).copied().unwrap_or(0);
            let answer = if busy {
                Waiting { bytes: error_message(EBUSY, msg, seq, port), then: None }
            } else if kind == RTM_GETLINK {
                Waiting { bytes: link_message(seq, port), then: Some(done_message(seq, port)) }
            } else if family == AF_INET6 {
                // The dump of the addresses of one family ends in the same datagram where the family is IPv6, and in the next one where it is not.
                let mut bytes = address_message(AF_INET6, seq, port);
                bytes.extend_from_slice(&done_message(seq, port));
                Waiting { bytes, then: None }
            } else {
                let mut bytes = address_message(AF_INET, seq, port);
                if family != AF_INET {
                    bytes.extend_from_slice(&address_message(AF_INET6, seq, port));
                }
                Waiting { bytes, then: Some(done_message(seq, port)) }
            };
            let cost = (answer.bytes.len() + answer.then.as_ref().map_or(0, |t| t.len())) as u64;
            if !self.charge(cost) {
                return err(ENOBUFS);
            }
            if let Ok(mut q) = n.queue.try_borrow_mut() {
                q.push_back(answer);
            }
        }
        0
    }

    // The datagram a receive takes: the first that waits. Taking the answer of a dump makes the message that ends it, behind the ones that wait.
    pub(crate) fn netlink_take(&mut self, s: &Rc<Sock>) -> Option<Vec<u8>> {
        let n = s.netlink()?;
        let mut q = n.queue.try_borrow_mut().ok()?;
        let first = q.pop_front()?;
        self.h.state().release(first.bytes.len() as u64);
        if let Some(done) = first.then {
            q.push_back(Waiting { bytes: done, then: None });
        }
        Some(first.bytes)
    }

    // setsockopt and getsockopt: the options of the socket level are every socket's, the options of SOL_NETLINK stop by name, and no other level exists.
    pub(crate) fn netlink_level(&mut self, call: &str, level: u64) -> Option<i64> {
        match level {
            1 => None,
            SOL_NETLINK => Some(self.limit(call, OPTION_STOP, "")),
            _ => Some(err(ARMU_ERRNO_ENOPROTOOPT)),
        }
    }
}

// The requests of ioctl that read what the netlink dumps say of an interface, for the interface that is there. The kernel answers them on a descriptor of any
// socket (a file that is not one is ENOTTY), copies the whole struct ifreq (a name of 16 bytes, then a union of 24) in and back, and so leaves what a request does
// not set as the caller put it. A name that is not "lo" and an index that is not 1 are ENODEV. The requests that read an IPv4 address answer on an AF_INET socket only
// (ENOTTY on the others, before the name is looked at). The requests that change an interface stop by name (the table of ioctl lists those it takes).
pub(crate) const SIOCGIFCONF: u64 = 0x8912;
pub(crate) const SIOCGIFNAME: u64 = 0x8910;
pub(crate) const SIOCGIFFLAGS: u64 = 0x8913;
pub(crate) const SIOCGIFADDR: u64 = 0x8915;
pub(crate) const SIOCGIFDSTADDR: u64 = 0x8917;
pub(crate) const SIOCGIFBRDADDR: u64 = 0x8919;
pub(crate) const SIOCGIFNETMASK: u64 = 0x891b;
pub(crate) const SIOCGIFMETRIC: u64 = 0x891d;
pub(crate) const SIOCGIFMTU: u64 = 0x8921;
pub(crate) const SIOCGIFHWADDR: u64 = 0x8927;
pub(crate) const SIOCGIFINDEX: u64 = 0x8933;
pub(crate) const SIOCGIFTXQLEN: u64 = 0x8942;
pub(crate) const SIOCGIFMAP: u64 = 0x8970;
const IFREQ: usize = 40;
const IFNAMSIZ: usize = 16;
const IFF_UP_LOOPBACK_RUNNING: u16 = (LOOPBACK_FLAGS & 0xffff) as u16;

// A struct sockaddr_in as the requests give it: the family, no port, the address, and eight bytes of zeros.
fn sockaddr_in(address: [u8; 4]) -> [u8; 16] {
    let mut a = [0u8; 16];
    a[0] = AF_INET;
    a[4..8].copy_from_slice(&address);
    a
}

impl Proc {
    // ioctl(fd, request, arg) for a request that names an interface. fd is the open file of a descriptor that is not O_PATH.
    pub(crate) fn interface_ioctl(&mut self, socket: Option<Rc<Sock>>, request: u64, arg: u64) -> i64 {
        let Some(socket) = socket else { return err(ENOTTY) };
        if request == SIOCGIFCONF {
            return self.interface_list(arg);
        }
        let inet = socket.family == u16::from(AF_INET);
        if matches!(request, SIOCGIFADDR | SIOCGIFDSTADDR | SIOCGIFBRDADDR | SIOCGIFNETMASK) && !inet {
            return err(ENOTTY);
        }
        let Some(ifr) = crate::abi!(
            self,
            self.mem.read_array::<32>(arg).map(|v| {
                let mut out = [0; IFREQ];
                out[..32].copy_from_slice(&v);
                out
            }),
            self.mem.read_array::<IFREQ>(arg)
        ) else {
            return err(ARMU_ERRNO_EFAULT);
        };
        let union_at = arg.wrapping_add(IFNAMSIZ as u64);
        if request == SIOCGIFNAME {
            // The kernel copies the name with its terminator and leaves the rest of the field as the caller had it.
            let index = u32::from_le_bytes([ifr[16], ifr[17], ifr[18], ifr[19]]);
            if index != LOOPBACK_INDEX {
                return err(ENODEV);
            }
            return if self.put(arg, LOOPBACK_NAME).is_some() { 0 } else { err(ARMU_ERRNO_EFAULT) };
        }
        // The kernel reads at most 15 bytes of the name: the sixteenth is made a terminator.
        let name = ifr[..IFNAMSIZ - 1].split(|&b| b == 0).next().unwrap_or(&[]);
        if name != &LOOPBACK_NAME[..LOOPBACK_NAME.len() - 1] {
            return err(ENODEV);
        }
        let answer: Vec<u8> = match request {
            SIOCGIFINDEX => LOOPBACK_INDEX.to_le_bytes().to_vec(),
            SIOCGIFFLAGS => IFF_UP_LOOPBACK_RUNNING.to_le_bytes().to_vec(),
            SIOCGIFADDR | SIOCGIFDSTADDR => sockaddr_in(LOOPBACK_ADDRESS).to_vec(),
            SIOCGIFBRDADDR => sockaddr_in([0; 4]).to_vec(),
            SIOCGIFNETMASK => sockaddr_in(netmask(LOOPBACK_PREFIX)).to_vec(),
            SIOCGIFMETRIC => 0u32.to_le_bytes().to_vec(),
            SIOCGIFMTU => LOOPBACK_MTU.to_le_bytes().to_vec(),
            // struct sockaddr: the type of the interface, and the six bytes of its hardware address, which are zero.
            SIOCGIFHWADDR => [&ARPHRD_LOOPBACK.to_le_bytes()[..], &[0u8; 6]].concat(),
            SIOCGIFTXQLEN => LOOPBACK_TXQLEN.to_le_bytes().to_vec(),
            // struct ifmap: mem_start and mem_end (8 bytes each), base_addr (2), irq, dma and port (1 each): all zero.
            SIOCGIFMAP => vec![0u8; crate::abi!(self, 13, 21)],
            _ => return err(ENOTTY),
        };
        if self.put(union_at, &answer).is_some() {
            0
        } else {
            err(ARMU_ERRNO_EFAULT)
        }
    }

    // SIOCGIFCONF: the struct ifconf (an int ifc_len, then at 8 the buffer) gets one struct ifreq for the interface that has an IPv4 address, and ifc_len
    // becomes the bytes written. With no buffer ifc_len becomes the bytes it would take. A buffer that is too small for the entry gets none.
    fn interface_list(&mut self, arg: u64) -> i64 {
        let (Some(len), Some(buf)) = (
            self.mem.read_u32(arg),
            crate::abi!(self, self.mem.read_u32(arg.wrapping_add(4)).map(u64::from), self.mem.read_u64(arg.wrapping_add(8))),
        ) else {
            return err(ARMU_ERRNO_EFAULT);
        };
        #[cfg(feature = "aarch32")]
        let size = crate::abi!(self, 32, IFREQ);
        let written = if buf == 0 {
            crate::arm_only!(size, IFREQ) as u32
        } else if (len as i32) >= crate::arm_only!(size, IFREQ) as i32 {
            let mut entry = [0u8; IFREQ];
            entry[..LOOPBACK_NAME.len()].copy_from_slice(LOOPBACK_NAME);
            entry[IFNAMSIZ..IFNAMSIZ + 16].copy_from_slice(&sockaddr_in(LOOPBACK_ADDRESS));
            if self.put(buf, crate::arm_only!(&entry[..size], &entry)).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
            crate::arm_only!(size, IFREQ) as u32
        } else {
            0
        };
        if self.put(arg, &written.to_le_bytes()).is_some() {
            0
        } else {
            err(ARMU_ERRNO_EFAULT)
        }
    }
}

// The mask of a prefix of that many bits, in network order.
fn netmask(prefix: u8) -> [u8; 4] {
    (u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0)).to_be_bytes()
}
