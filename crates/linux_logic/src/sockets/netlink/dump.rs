use super::*;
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
            V::Zeros(n) => self.0.resize(self.0.len().saturating_add(*n), 0),
            // The number of counters, and then the counters, which are zero: the layout of IFLA_INET6_STATS and IFLA_INET6_ICMP6STATS.
            V::Counters(count, size) => {
                self.bytes(&count.to_le_bytes());
                self.0.resize(self.0.len().saturating_add(size.saturating_sub(8)), 0);
            }
            V::Nested(list) => list.iter().for_each(|(k, v)| self.attribute(*k, v)),
        }
        let len = u16::try_from(self.0.len().saturating_sub(at)).unwrap_or_default();
        if let Some(w) = self.0.get_mut(at..at.saturating_add(2)) {
            w.copy_from_slice(&len.to_le_bytes());
        }
        self.pad();
    }
    fn finish(mut self) -> Vec<u8> {
        let len = u32::try_from(self.0.len()).unwrap_or_default();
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
pub(super) const ARPHRD_LOOPBACK: u16 = 772;
pub(super) const LOOPBACK_FLAGS: u32 = 0x1_0049;
// The one interface of the layer: the netlink dumps and the ioctl requests that name an interface (SIOCGIFNAME and the others, below) say these and no other.
pub(super) const LOOPBACK_INDEX: u32 = 1;
pub(super) const LOOPBACK_NAME: &[u8] = b"lo\0";
pub(super) const LOOPBACK_MTU: u32 = 65536;
pub(super) const LOOPBACK_TXQLEN: u32 = 1000;
pub(super) const LOOPBACK_ADDRESS: [u8; 4] = [127, 0, 0, 1];
pub(super) const LOOPBACK_PREFIX: u8 = 8;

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
    (crate::sockets::address::AF_INET, V::Nested(&[(1, V::Words(&INET_CONF))])),
    (
        crate::sockets::address::AF_INET6,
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
pub(super) fn link_message(seq: u32, portid: u32) -> Vec<u8> {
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
pub(super) fn address_message(family: u8, seq: u32, portid: u32) -> Vec<u8> {
    let mut b = Builder::new(RTM_NEWADDR, NLM_F_MULTI, seq, portid);
    let (prefix, address): (u8, &'static [u8]) =
        if family == AF_INET { (LOOPBACK_PREFIX, &LOOPBACK_ADDRESS) } else { (128, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]) };
    // struct ifaddrmsg: the family, the length of the prefix, the flags, the scope, and the index of the interface.
    b.bytes(&[family, prefix, IFA_F_PERMANENT.to_le_bytes()[0], RT_SCOPE_HOST]);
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
impl UnixDump {
    pub fn message(self, row: UnixDiag<'_>) -> Vec<u8> {
        let UnixDiag { kind, state, inode, name } = row;
        if self.states & 1u32.checked_shl(u32::from(state)).unwrap_or(0) == 0 {
            return Vec::new();
        }
        let mut b = Builder::new(SOCK_DIAG_BY_FAMILY, NLM_F_MULTI, self.seq, self.port);
        b.bytes(&[AF_UNIX, kind, state, 0]);
        b.word(inode);
        b.bytes(&[0; 8]); // No socket cookie in the records.
        if self.names && !name.is_empty() {
            b.bytes(&u16::try_from(name.len().saturating_add(4)).unwrap_or_default().to_le_bytes());
            b.bytes(&[0, 0]); // UNIX_DIAG_NAME
            b.bytes(name);
            b.pad();
        }
        b.finish()
    }
}

pub(super) fn done_message(seq: u32, portid: u32) -> Vec<u8> {
    let mut b = Builder::new(NLMSG_DONE, NLM_F_MULTI, seq, portid);
    b.word(0);
    b.finish()
}
// The answer to a request the kernel refuses: the error, and the request it is about.
pub(super) fn error_message(errno: Errno, request: &[u8], seq: u32, portid: u32) -> Vec<u8> {
    let mut b = Builder::new(NLMSG_ERROR, 0, seq, portid);
    b.word(errno.get().saturating_neg().cast_unsigned());
    b.bytes(request);
    b.finish()
}
