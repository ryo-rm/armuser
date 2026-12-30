use super::options::{Key, Transport, Width, IPPROTO_IP, IPPROTO_IPV6, IPPROTO_TCP, IPPROTO_UDP, MIN_RCVBUF, SOL_SOCKET};
use crate::errno::Errno;

const FIN_TIMEOUT_S: i32 = 60;
const LINGER2_MAX_S: i32 = 120;

#[derive(Clone, Copy)]
enum How {
    Keep,
    Bool,
    Range(i32, i32, i32),
    Linger,
    Clamp,
    Ignored(i32),
    Fixed(i32, Errno),
    Refused(Errno, Errno),
    DefaultOnly,
}
use How::*;

pub struct Rule {
    pub key: Key,
    how: How,
    unprivileged: Option<Errno>,
    default: i32,
}

const fn rule(key: Key, how: How, unprivileged: Option<Errno>, default: i32) -> Rule {
    Rule { key, how, unprivileged, default }
}

const RULES: &[Rule] = &[
    rule((SOL_SOCKET, 1), Bool, Some(Errno::EACCES), 0),                               // SO_DEBUG
    rule((SOL_SOCKET, 5), Bool, None, 0),                                              // SO_DONTROUTE
    rule((SOL_SOCKET, 6), Bool, None, 0),                                              // SO_BROADCAST
    rule((SOL_SOCKET, 10), Bool, None, 0),                                             // SO_OOBINLINE
    rule((SOL_SOCKET, 11), Bool, None, 0),                                             // SO_NO_CHECK
    rule((SOL_SOCKET, 12), Range(0, 6, 0), None, 0),                                   // SO_PRIORITY: a value above 6 is the privileged one's
    rule((SOL_SOCKET, 14), Ignored(0), None, 0),                                       // SO_BSDCOMPAT
    rule((SOL_SOCKET, 15), Bool, None, 0),                                             // SO_REUSEPORT: kept alone, no port is shared
    rule((SOL_SOCKET, 19), Fixed(1, Errno::ENOPROTOOPT), None, 0),                     // SO_SNDLOWAT
    rule((SOL_SOCKET, 22), Refused(Errno::ENOPROTOOPT, Errno::ENOPROTOOPT), None, 0),  // SO_SECURITY_AUTHENTICATION
    rule((SOL_SOCKET, 23), Refused(Errno::ENOPROTOOPT, Errno::ENOPROTOOPT), None, 0),  // SO_SECURITY_ENCRYPTION_TRANSPORT
    rule((SOL_SOCKET, 24), Refused(Errno::ENOPROTOOPT, Errno::ENOPROTOOPT), None, 0),  // SO_SECURITY_ENCRYPTION_NETWORK
    rule((SOL_SOCKET, 29), DefaultOnly, None, 0),                                      // SO_TIMESTAMP
    rule((SOL_SOCKET, 31), Refused(Errno::ENOPROTOOPT, Errno::ENOPROTOOPT), None, 0),  // SO_PEERSEC
    rule((SOL_SOCKET, 36), Keep, Some(Errno::EPERM), 0),                               // SO_MARK
    rule((SOL_SOCKET, 40), Bool, None, 0),                                             // SO_RXQ_OVFL
    rule((SOL_SOCKET, 44), Bool, None, 0),                                             // SO_LOCK_FILTER
    rule((SOL_SOCKET, 45), Bool, None, 0),                                             // SO_SELECT_ERR_QUEUE
    rule((SOL_SOCKET, 43), Bool, None, 0),                                             // SO_NOFCS
    rule((SOL_SOCKET, 46), Keep, None, 0),                                             // SO_BUSY_POLL
    rule((SOL_SOCKET, 49), Keep, None, -1),                                            // SO_INCOMING_CPU
    rule((SOL_SOCKET, 60), Bool, None, 0),                                             // SO_ZEROCOPY
    rule((IPPROTO_IP, 1), Range(0, 255, 0), None, 0),                                  // IP_TOS
    rule((IPPROTO_IP, 2), Range(1, 255, 64), None, 64),                                // IP_TTL
    rule((IPPROTO_IP, 3), Fixed(0, Errno::ENOPROTOOPT), None, 0),                      // IP_HDRINCL
    rule((IPPROTO_IP, 6), Bool, None, 0),                                              // IP_RECVOPTS
    rule((IPPROTO_IP, 7), Bool, None, 0),                                              // IP_RETOPTS
    rule((IPPROTO_IP, 8), Bool, None, 0),                                              // IP_PKTINFO
    rule((IPPROTO_IP, 10), Range(0, 5, 1), None, 1),                                   // IP_MTU_DISCOVER
    rule((IPPROTO_IP, 11), Bool, None, 0),                                             // IP_RECVERR
    rule((IPPROTO_IP, 12), Bool, None, 0),                                             // IP_RECVTTL
    rule((IPPROTO_IP, 13), Bool, None, 0),                                             // IP_RECVTOS
    rule((IPPROTO_IP, 14), Refused(Errno::ENOPROTOOPT, Errno::ENOTCONN), None, 0),     // IP_MTU: the get is for a connected socket
    rule((IPPROTO_IP, 15), Bool, None, 0),                                             // IP_FREEBIND
    rule((IPPROTO_IP, 18), Bool, None, 0),                                             // IP_PASSSEC
    rule((IPPROTO_IP, 19), Bool, Some(Errno::EPERM), 0),                               // IP_TRANSPARENT
    rule((IPPROTO_IP, 20), Bool, None, 0),                                             // IP_RECVORIGDSTADDR
    rule((IPPROTO_IP, 23), Bool, None, 0),                                             // IP_CHECKSUM
    rule((IPPROTO_IP, 24), Bool, None, 0),                                             // IP_BIND_ADDRESS_NO_PORT
    rule((IPPROTO_IP, 25), Bool, None, 0),                                             // IP_RECVFRAGSIZE
    rule((IPPROTO_IP, 26), Bool, None, 0),                                             // IP_RECVERR_RFC4884
    rule((IPPROTO_IP, 33), Range(0, 255, 1), None, 1),                                 // IP_MULTICAST_TTL
    rule((IPPROTO_IP, 34), Bool, None, 1),                                             // IP_MULTICAST_LOOP
    rule((IPPROTO_IP, 49), Range(0, 1, 1), None, 1),                                   // IP_MULTICAST_ALL
    rule((IPPROTO_IPV6, 16), Range(0, 255, 64), None, 64),                             // IPV6_UNICAST_HOPS
    rule((IPPROTO_IPV6, 18), Range(0, 255, 1), None, 1),                               // IPV6_MULTICAST_HOPS
    rule((IPPROTO_IPV6, 19), Range(0, 1, 1), None, 1),                                 // IPV6_MULTICAST_LOOP
    rule((IPPROTO_IPV6, 23), Range(0, 5, 1), None, 1),                                 // IPV6_MTU_DISCOVER
    rule((IPPROTO_IPV6, 24), Refused(Errno::ENOPROTOOPT, Errno::ENOTCONN), None, 0),   // IPV6_MTU
    rule((IPPROTO_IPV6, 25), Bool, None, 0),                                           // IPV6_RECVERR
    rule((IPPROTO_IPV6, 51), Bool, None, 0),                                           // IPV6_RECVHOPLIMIT
    rule((IPPROTO_IPV6, 49), Bool, None, 0),                                           // IPV6_RECVPKTINFO
    rule((IPPROTO_IPV6, 66), Bool, None, 0),                                           // IPV6_RECVTCLASS
    rule((IPPROTO_IPV6, 74), Bool, None, 0),                                           // IPV6_RECVORIGDSTADDR
    rule((IPPROTO_IPV6, 67), Range(0, 255, 0), None, 0),                               // IPV6_TCLASS
    rule((IPPROTO_TCP, 2), Range(88, 65535, 536), None, 536),                          // TCP_MAXSEG
    rule((IPPROTO_TCP, 7), Range(1, 255, 6), None, 6),                                 // TCP_SYNCNT
    rule((IPPROTO_TCP, 8), Linger, None, FIN_TIMEOUT_S),                               // TCP_LINGER2
    rule((IPPROTO_TCP, 9), Keep, None, 0),                                             // TCP_DEFER_ACCEPT
    rule((IPPROTO_TCP, 10), Clamp, None, 0),                                           // TCP_WINDOW_CLAMP
    rule((IPPROTO_TCP, 12), Bool, None, 1),                                            // TCP_QUICKACK
    rule((IPPROTO_TCP, 14), Refused(Errno::ENOPROTOOPT, Errno::ENOPROTOOPT), None, 0), // TCP_MD5SIG
    rule((IPPROTO_TCP, 16), Bool, None, 0),                                            // TCP_THIN_LINEAR_TIMEOUTS
    rule((IPPROTO_TCP, 17), Ignored(0), None, 0),                                      // TCP_THIN_DUPACK
    rule((IPPROTO_TCP, 18), Range(0, i32::MAX, 0), None, 0),                           // TCP_USER_TIMEOUT
    rule((IPPROTO_TCP, 19), DefaultOnly, Some(Errno::EPERM), 0),                       // TCP_REPAIR
    rule((IPPROTO_TCP, 23), Range(0, i32::MAX, 0), None, 0),                           // TCP_FASTOPEN
    rule((IPPROTO_TCP, 25), Keep, None, 0),                                            // TCP_NOTSENT_LOWAT
    rule((IPPROTO_TCP, 31), Refused(Errno::ENOENT, Errno::ENOENT), None, 0),           // TCP_ULP
    rule((IPPROTO_UDP, 1), DefaultOnly, None, 0),                                      // UDP_CORK
    rule((IPPROTO_UDP, 101), Bool, None, 0),                                           // UDP_NO_CHECK6_TX
    rule((IPPROTO_UDP, 102), Bool, None, 0),                                           // UDP_NO_CHECK6_RX
    rule((IPPROTO_UDP, 103), DefaultOnly, None, 0),                                    // UDP_SEGMENT
    rule((IPPROTO_UDP, 104), DefaultOnly, None, 0),                                    // UDP_GRO
];

pub fn lookup(key: Key) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.key == key)
}

// Priority and incoming CPU describe this connection. Defer accept and fast open belong to the listener.
pub fn inherited(level: u16, option: u16) -> bool {
    !matches!((level, option), (1, 12 | 49) | (6, 9 | 23))
}

fn ip_width(option: u16, len: i32, transport: Transport) -> Option<Width> {
    if transport == Transport::Stream && matches!(option, 25 | 33) {
        return None;
    }
    match len {
        4.. => Some(Width::Word),
        1..=3 => Some(Width::Byte),
        0 if !matches!(option, 2 | 15 | 19 | 33 | 34 | 49) => Some(Width::Zero),
        _ => None,
    }
}

pub enum Capability {
    Admin,
    AdminOrRaw,
}

impl Rule {
    pub fn width(&self, len: i32, transport: Transport) -> Result<Width, Errno> {
        if let Refused(set, _) | Fixed(_, set) = self.how {
            return Err(set);
        }
        match self.key {
            (IPPROTO_IP, option) => ip_width(option, len, transport).ok_or(Errno::EINVAL),
            _ if len >= 4 => Ok(Width::Word),
            _ => Err(Errno::EINVAL),
        }
    }

    pub fn get(&self, kept: impl FnOnce(i32) -> i32) -> Result<i32, Errno> {
        match self.how {
            Refused(_, get) => Err(get),
            Ignored(v) | Fixed(v, _) => Ok(v),
            Keep | Bool | Range(..) | Linger | Clamp | DefaultOnly => Ok(kept(self.default)),
        }
    }

    pub fn set(&self, raw: i32, transport: Transport, capable: impl Fn(Capability) -> bool) -> Result<Option<i32>, Errno> {
        if let Some(errno) = self.unprivileged.filter(|_| raw != 0) {
            let cap = match self.key {
                (SOL_SOCKET, 1) | (IPPROTO_TCP, 19) => Capability::Admin,
                _ => Capability::AdminOrRaw,
            };
            if !capable(cap) {
                return Err(errno);
            }
        }
        if self.key == (IPPROTO_IPV6, 18) && transport == Transport::Stream {
            return Err(Errno::ENOPROTOOPT);
        }
        let kept = match self.how {
            Ignored(_) => return Ok(None),
            DefaultOnly if raw != 0 => return Err(Errno::ENOPROTOOPT),
            DefaultOnly => 0,
            Bool => i32::from(raw != 0),
            Keep if self.key == (IPPROTO_TCP, 9) => raw.max(0),
            Keep => raw,
            Range(..) if self.key == (IPPROTO_IP, 1) => raw & if transport == Transport::Stream { 252 } else { 255 },
            Linger => match raw {
                ..0 => -1,
                0 => FIN_TIMEOUT_S,
                _ => raw.min(LINGER2_MAX_S),
            },
            Clamp if raw != 0 => raw.max(MIN_RCVBUF / 2),
            Clamp => 0,
            Range(..) => self.ranged(raw, transport, capable)?,
            Refused(e, _) | Fixed(_, e) => return Err(e),
        };
        Ok(Some(kept))
    }

    fn ranged(&self, raw: i32, transport: Transport, capable: impl Fn(Capability) -> bool) -> Result<i32, Errno> {
        let Range(low, high, default) = self.how else { return Err(Errno::EINVAL) };
        if raw == -1 && matches!(self.key, (IPPROTO_IP, 2 | 33) | (IPPROTO_IPV6, 16 | 18 | 67)) {
            return Ok(default);
        }
        if !(low..=high).contains(&raw) {
            if self.key == (SOL_SOCKET, 12) && !capable(Capability::AdminOrRaw) {
                return Err(Errno::EPERM);
            }
            return Err(Errno::EINVAL);
        }
        // A stream reserves the two ECN bits.
        Ok(if self.key == (IPPROTO_IPV6, 67) && transport == Transport::Stream { raw & !3 } else { raw })
    }
}

#[test]
fn scalar_options_follow_the_kernel_matrix() -> Result<(), &'static str> {
    let matrix = include_str!("../../../../tests/e2e/linux/expected/optsweep.txt");
    let mut rows: usize = 0;
    for line in matrix.lines().take_while(|line| !line.starts_with("exit ")) {
        let row: alloc::vec::Vec<i32> = line.split_whitespace().map(|s| s.parse().unwrap()).collect();
        let [family, kind, level, option, empty, _, byte, _, full, _, rest @ ..] = row.as_slice() else { return Err(line) };
        rows = rows.saturating_add(1);
        let pair = (u16::try_from(*level).unwrap(), u16::try_from(*option).unwrap());
        if pair.0 == IPPROTO_IP && *byte == 0 {
            // IP_OPTIONS needs packet headers and IP_MINTTL needs a receive filter.
            assert!(lookup(pair).is_some() || matches!(pair.1, 4 | 21), "{line}");
        }
        let Some(rule) = lookup(pair) else { continue };
        if *family == 1 || matches!(rule.how, Refused(..) | Fixed(..) | DefaultOnly) {
            continue;
        }
        if pair.0 == IPPROTO_IP {
            for (len, result) in [(0, empty), (1, byte), (4, full)] {
                assert_eq!(ip_width(pair.1, len, if *kind == 1 { Transport::Stream } else { Transport::Datagram }).is_some(), *result == 0, "{line}");
            }
        }
        // MAXSEG is negotiated, so a comparison of the two values cannot tell whether the limit was inherited.
        if let [changed @ (0 | 1)] = rest {
            if pair != (IPPROTO_TCP, 2) {
                assert_eq!(inherited(pair.0, pair.1), *changed == 0, "{line}");
            }
        }
    }
    assert_eq!(rows, (2 * 2 * 5 + 3) * 81);
    Ok(())
}
