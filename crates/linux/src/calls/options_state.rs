// The socket options that a kernel takes and that change nothing a guest can see inside one machine: the layer keeps the value and reads it back, or
// answers the errno the kernel answers (the Raspberry Pi 5's kernel recorded them: tests/e2e/a32/syscalls/sockets.c). An option whose value a guest could see
// act (a filter, a timestamp or packet information in the ancillary data of a receive, UDP_CORK, multicast groups) is kept
// only at its default, and any other value is ENOPROTOOPT. SO_REUSEPORT is kept and read back, but shares no port: a second bind of it is EADDRINUSE. The options with a state of their own (SO_LINGER, the buffer sizes, TCP_NODELAY) are
// in sockets.rs.
use super::sockets_state::Sock;
use crate::events::Parked;
use crate::syscall::*;
use crate::Proc;
use std::rc::Rc;

const SOL_SOCKET: u64 = 1;
const IPPROTO_IP: u64 = 0;
const IPPROTO_TCP: u64 = 6;
const IPPROTO_IPV6: u64 = 41;
const IPPROTO_UDP: u64 = 17;
const EPERM: i32 = 1;
const EDOM: i32 = 33;
const EACCES: i32 = 13;
const ENODEV: i32 = 19;
const ENOENT: i32 = 2;
const ENOTCONN: i32 = 107;
const EOPNOTSUPP: i32 = 95;
const ENOPROTOOPT: i32 = 92;
const SO_RCVTIMEO: u64 = 20;
const SO_SNDTIMEO: u64 = 21;
const SO_BINDTODEVICE: u64 = 25;
const SO_PEERNAME: u64 = 28;
const SO_SNDBUFFORCE: u64 = 32;
const SO_RCVBUFFORCE: u64 = 33;
const TCP_CONGESTION: u64 = 13;
const SO_RCVTIMEO_NEW: u64 = 66;
const SO_SNDTIMEO_NEW: u64 = 67;
const NANOS: i64 = 1_000_000_000;

const FIN_TIMEOUT_S: i32 = 60;
const LINGER2_MAX_S: i32 = 120;

// What a kernel does with a value.
#[derive(Clone, Copy)]
enum How {
    // Kept as the guest set it and read back; before that the default. Bool: any value but 0 is 1. Range: a value outside it is EINVAL, and -1
    // (where the range starts below it) is the default.
    Keep,
    Bool,
    Range(i32, i32, i32),
    Linger,
    Clamp,
    // The set succeeds and the get tells the value.
    Ignored(i32),
    // The get tells the value and the set is refused with the errno.
    Fixed(i32, i32),
    // Both are refused with the errnos.
    Refused(i32, i32),
    // Only the default (0) is kept; any other value is ENOPROTOOPT.
    DefaultOnly,
}
use How::*;

struct Rule {
    level: u64,
    option: u64,
    how: How,
    // The errno of a set that a process without privilege gets for a value that is not 0, or 0 where there is none.
    unprivileged: i32,
    // The default of a Bool or a Keep, as a get tells before any set.
    default: i32,
}
const fn rule(level: u64, option: u64, how: How, unprivileged: i32, default: i32) -> Rule {
    Rule { level, option, how, unprivileged, default }
}

const RULES: &[Rule] = &[
    rule(SOL_SOCKET, 1, Bool, EACCES, 0),                           // SO_DEBUG
    rule(SOL_SOCKET, 5, Bool, 0, 0),                                // SO_DONTROUTE
    rule(SOL_SOCKET, 6, Bool, 0, 0),                                // SO_BROADCAST
    rule(SOL_SOCKET, 10, Bool, 0, 0),                               // SO_OOBINLINE
    rule(SOL_SOCKET, 11, Bool, 0, 0),                               // SO_NO_CHECK
    rule(SOL_SOCKET, 12, Range(0, 6, 0), 0, 0),                     // SO_PRIORITY: a value above 6 is the privileged one's
    rule(SOL_SOCKET, 14, Ignored(0), 0, 0),                         // SO_BSDCOMPAT
    rule(SOL_SOCKET, 15, Bool, 0, 0),                               // SO_REUSEPORT: kept alone, no port is shared
    rule(SOL_SOCKET, 19, Fixed(1, ENOPROTOOPT), 0, 0),              // SO_SNDLOWAT
    rule(SOL_SOCKET, 22, Refused(ENOPROTOOPT, ENOPROTOOPT), 0, 0),  // SO_SECURITY_AUTHENTICATION
    rule(SOL_SOCKET, 23, Refused(ENOPROTOOPT, ENOPROTOOPT), 0, 0),  // SO_SECURITY_ENCRYPTION_TRANSPORT
    rule(SOL_SOCKET, 24, Refused(ENOPROTOOPT, ENOPROTOOPT), 0, 0),  // SO_SECURITY_ENCRYPTION_NETWORK
    rule(SOL_SOCKET, 29, DefaultOnly, 0, 0),                        // SO_TIMESTAMP
    rule(SOL_SOCKET, 31, Refused(ENOPROTOOPT, ENOPROTOOPT), 0, 0),  // SO_PEERSEC
    rule(SOL_SOCKET, 36, Keep, EPERM, 0),                           // SO_MARK
    rule(SOL_SOCKET, 40, Bool, 0, 0),                               // SO_RXQ_OVFL
    rule(SOL_SOCKET, 44, Bool, 0, 0),                               // SO_LOCK_FILTER
    rule(SOL_SOCKET, 45, Bool, 0, 0),                               // SO_SELECT_ERR_QUEUE
    rule(SOL_SOCKET, 43, Bool, 0, 0),                               // SO_NOFCS
    rule(SOL_SOCKET, 46, Keep, 0, 0),                               // SO_BUSY_POLL
    rule(SOL_SOCKET, 49, Keep, 0, -1),                              // SO_INCOMING_CPU
    rule(SOL_SOCKET, 60, Bool, 0, 0),                               // SO_ZEROCOPY
    rule(IPPROTO_IP, 1, Range(0, 255, 0), 0, 0),                    // IP_TOS
    rule(IPPROTO_IP, 2, Range(1, 255, 64), 0, 64),                  // IP_TTL
    rule(IPPROTO_IP, 3, Fixed(0, ENOPROTOOPT), 0, 0),               // IP_HDRINCL
    rule(IPPROTO_IP, 6, DefaultOnly, 0, 0),                         // IP_RECVOPTS
    rule(IPPROTO_IP, 8, DefaultOnly, 0, 0),                         // IP_PKTINFO
    rule(IPPROTO_IP, 10, Range(0, 5, 1), 0, 1),                     // IP_MTU_DISCOVER
    rule(IPPROTO_IP, 12, DefaultOnly, 0, 0),                        // IP_RECVTTL
    rule(IPPROTO_IP, 13, DefaultOnly, 0, 0),                        // IP_RECVTOS
    rule(IPPROTO_IP, 14, Refused(ENOPROTOOPT, ENOTCONN), 0, 0),     // IP_MTU: the get is for a connected socket
    rule(IPPROTO_IP, 15, Bool, 0, 0),                               // IP_FREEBIND
    rule(IPPROTO_IP, 19, Bool, EPERM, 0),                           // IP_TRANSPARENT
    rule(IPPROTO_IP, 24, Bool, 0, 0),                               // IP_BIND_ADDRESS_NO_PORT
    rule(IPPROTO_IP, 33, Range(0, 255, 1), 0, 1),                   // IP_MULTICAST_TTL
    rule(IPPROTO_IP, 34, Bool, 0, 1),                               // IP_MULTICAST_LOOP
    rule(IPPROTO_IPV6, 16, Range(0, 255, 64), 0, 64),               // IPV6_UNICAST_HOPS
    rule(IPPROTO_IPV6, 18, Range(0, 255, 1), 0, 1),                 // IPV6_MULTICAST_HOPS
    rule(IPPROTO_IPV6, 19, Bool, 0, 1),                             // IPV6_MULTICAST_LOOP
    rule(IPPROTO_IPV6, 23, Range(0, 5, 1), 0, 1),                   // IPV6_MTU_DISCOVER
    rule(IPPROTO_IPV6, 24, Refused(ENOPROTOOPT, ENOTCONN), 0, 0),   // IPV6_MTU
    rule(IPPROTO_IPV6, 49, DefaultOnly, 0, 0),                      // IPV6_RECVPKTINFO
    rule(IPPROTO_IPV6, 67, Range(0, 255, 0), 0, 0),                 // IPV6_TCLASS
    rule(IPPROTO_TCP, 2, Range(88, 65535, 536), 0, 536),            // TCP_MAXSEG
    rule(IPPROTO_TCP, 7, Range(1, 255, 6), 0, 6),                   // TCP_SYNCNT
    rule(IPPROTO_TCP, 8, Linger, 0, FIN_TIMEOUT_S),                 // TCP_LINGER2
    rule(IPPROTO_TCP, 9, Keep, 0, 0),                               // TCP_DEFER_ACCEPT
    rule(IPPROTO_TCP, 10, Clamp, 0, 0),                             // TCP_WINDOW_CLAMP
    rule(IPPROTO_TCP, 12, Bool, 0, 1),                              // TCP_QUICKACK
    rule(IPPROTO_TCP, 14, Refused(ENOPROTOOPT, ENOPROTOOPT), 0, 0), // TCP_MD5SIG
    rule(IPPROTO_TCP, 16, Bool, 0, 0),                              // TCP_THIN_LINEAR_TIMEOUTS
    rule(IPPROTO_TCP, 17, Ignored(0), 0, 0),                        // TCP_THIN_DUPACK
    rule(IPPROTO_TCP, 18, Range(0, i32::MAX, 0), 0, 0),             // TCP_USER_TIMEOUT
    rule(IPPROTO_TCP, 19, DefaultOnly, EPERM, 0),                   // TCP_REPAIR
    rule(IPPROTO_TCP, 23, Range(0, i32::MAX, 0), 0, 0),             // TCP_FASTOPEN
    rule(IPPROTO_TCP, 25, Keep, 0, 0),                              // TCP_NOTSENT_LOWAT
    rule(IPPROTO_TCP, 31, Refused(ENOENT, ENOENT), 0, 0),           // TCP_ULP
    rule(IPPROTO_UDP, 1, DefaultOnly, 0, 0),                        // UDP_CORK
    rule(IPPROTO_UDP, 101, Bool, 0, 0),                             // UDP_NO_CHECK6_TX
    rule(IPPROTO_UDP, 102, Bool, 0, 0),                             // UDP_NO_CHECK6_RX
    rule(IPPROTO_UDP, 103, DefaultOnly, 0, 0),                      // UDP_SEGMENT
    rule(IPPROTO_UDP, 104, DefaultOnly, 0, 0),                      // UDP_GRO
];

// Whether the layer has a rule for the option, which then answers every set and get of it.
pub(crate) fn has_rule(level: u64, option: u64) -> bool {
    RULES.iter().any(|r| (r.level, r.option) == (level, option))
}

impl Sock {
    fn kept_value(&self, level: u64, option: u64, default: i32) -> i32 {
        self.with(|st| st.kept.iter().find(|k| (k.0 as u64, k.1 as u64) == (level, option)).map_or(default, |k| k.2))
    }
    fn keep_value(&self, level: u64, option: u64, v: i32) {
        self.with(|st| {
            match st.kept.iter_mut().find(|k| (k.0 as u64, k.1 as u64) == (level, option)) {
                Some(k) => k.2 = v,
                None => st.kept.push((level as u16, option as u16, v)),
            };
        });
    }
    // How long a send or a receive of the socket may wait, in nanoseconds: None is for ever.
    fn timeout(&self, send: bool) -> Option<i64> {
        self.with(|st| st.timeouts[send as usize])
    }
}

impl Proc {
    // setsockopt of an option this file knows: Some is the answer of the call.
    pub(crate) fn kept_option(&mut self, s: &Rc<Sock>, level: u64, option: u64, value: u64, len: u64) -> Option<i64> {
        if level == SOL_SOCKET {
            match option {
                SO_RCVTIMEO | SO_SNDTIMEO | SO_RCVTIMEO_NEW | SO_SNDTIMEO_NEW => return Some(self.set_timeout(s, option, value, len)),
                SO_BINDTODEVICE => return Some(self.set_device(s, value, len)),
                SO_PEERNAME => return Some(err(ENOPROTOOPT)),
                SO_SNDBUFFORCE | SO_RCVBUFFORCE => return Some(self.force_buffer(s, option, value, len)),
                16 | 34 => return Some(self.pass_option(s, option, value, len)),
                18 => return Some(self.low_water(s, value, len)),
                26 => return Some(err(ENOPROTOOPT)),
                27 => return Some(err(ENOENT)),
                _ => {}
            }
        }
        if (level, option) == (IPPROTO_TCP, TCP_CONGESTION) {
            return Some(self.set_congestion(s, value, len));
        }
        let rule = RULES.iter().find(|r| (r.level, r.option) == (level, option))?;
        if let Refused(set, _) | Fixed(_, set) = rule.how {
            return Some(err(set));
        }
        if (len as i32) < 4 {
            return Some(err(ARMU_ERRNO_EINVAL));
        }
        let Some(raw) = self.mem.read_u32(value).map(|v| v as i32) else { return Some(err(ARMU_ERRNO_EFAULT)) };
        // SO_DEBUG and TCP_REPAIR are for CAP_NET_ADMIN, the other rows also for CAP_NET_RAW.
        let narrow = (level, option) == (SOL_SOCKET, 1) || (level, option) == (IPPROTO_TCP, 19);
        if rule.unprivileged != 0 && raw != 0 && !(self.net_admin() || !narrow && self.net_raw()) {
            return Some(err(rule.unprivileged));
        }
        let kept = match rule.how {
            Ignored(_) => return Some(0),
            DefaultOnly => {
                if raw != 0 {
                    return Some(err(ENOPROTOOPT));
                }
                0
            }
            Bool => (raw != 0) as i32,
            Keep => raw,
            Linger => match raw {
                ..0 => -1,
                0 => FIN_TIMEOUT_S,
                _ => raw.min(LINGER2_MAX_S),
            },
            Clamp if raw != 0 => raw.max(super::sockets::MIN_RCVBUF / 2),
            Clamp => {
                if !s.closed_state() {
                    return Some(err(ARMU_ERRNO_EINVAL));
                }
                0
            }
            Range(low, high, default) => {
                // -1 is the default of a value whose range starts at 0 or 1.
                if raw == -1 && low >= 0 {
                    default
                } else if !(low..=high).contains(&raw) {
                    // The priority above 6 belongs to a process with privilege.
                    return Some(err(if (level, option) == (SOL_SOCKET, 12) && !self.net_admin() && !self.net_raw() {
                        EPERM
                    } else {
                        ARMU_ERRNO_EINVAL
                    }));
                } else {
                    raw
                }
            }
            Refused(..) | Fixed(..) => 0,
        };
        s.keep_value(level, option, kept);
        Some(0)
    }

    // getsockopt of an option this file knows: Some is the answer of the call.
    pub(crate) fn kept_answer(&mut self, s: &Rc<Sock>, level: u64, option: u64, value: u64, length: u64) -> Option<i64> {
        let answer: Result<Vec<u8>, i32> = if level == SOL_SOCKET && matches!(option, SO_RCVTIMEO | SO_SNDTIMEO | SO_RCVTIMEO_NEW | SO_SNDTIMEO_NEW) {
            Ok(self.timeout_value(s, option))
        } else if (level, option) == (SOL_SOCKET, SO_BINDTODEVICE) {
            Ok(s.with(|st| st.device.clone()))
        } else if (level, option) == (SOL_SOCKET, SO_PEERNAME) {
            if s.has_peer() {
                Ok(s.with(|st| st.remote.encode(s.family)))
            } else {
                Err(ENOTCONN)
            }
        } else if level == SOL_SOCKET && matches!(option, SO_SNDBUFFORCE | SO_RCVBUFFORCE | 27) {
            Err(ENOPROTOOPT)
        } else if level == SOL_SOCKET && option == 18 {
            Ok(s.kept_value(SOL_SOCKET, 18, 1).to_le_bytes().to_vec())
        } else if level == SOL_SOCKET && matches!(option, 16 | 34) && !s.local() {
            Err(EOPNOTSUPP)
        } else if level == SOL_SOCKET && option == 16 {
            Ok(s.with(|st| st.passcred as i32).to_le_bytes().to_vec())
        } else if (level, option) == (IPPROTO_TCP, TCP_CONGESTION) {
            let mut name = s.with(|st| if st.congestion.is_empty() { b"cubic".to_vec() } else { st.congestion.clone() });
            name.resize(16, 0);
            Ok(name)
        } else if (level, option) == (IPPROTO_TCP, 31) {
            Ok(Vec::new())
        } else if (level, option) == (IPPROTO_IP, 14) {
            Err(ENOTCONN)
        } else {
            let rule = RULES.iter().find(|r| (r.level, r.option) == (level, option))?;
            match rule.how {
                Refused(_, get) => Err(get),
                Ignored(v) | Fixed(v, _) => Ok(v.to_le_bytes().to_vec()),
                _ => Ok(s.kept_value(level, option, rule.default).to_le_bytes().to_vec()),
            }
        };
        Some(self.give_option(answer, value, length))
    }

    fn give_option(&mut self, answer: Result<Vec<u8>, i32>, value: u64, length: u64) -> i64 {
        let Some(len) = self.mem.read_u32(length) else { return err(ARMU_ERRNO_EFAULT) };
        if (len as i32) < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let answer = match answer {
            Ok(answer) => answer,
            Err(e) => return err(e),
        };
        let n = (len as usize).min(answer.len());
        if self.put(value, answer.get(..n).unwrap_or_default()).is_none() || self.put(length, &(n as u32).to_le_bytes()).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        0
    }

    fn timeval_word(&self, option: u64) -> usize {
        if matches!(option, SO_RCVTIMEO_NEW | SO_SNDTIMEO_NEW) {
            8
        } else {
            crate::abi!(self, 4, 8)
        }
    }

    fn set_timeout(&mut self, s: &Rc<Sock>, option: u64, value: u64, len: u64) -> i64 {
        let word = self.timeval_word(option);
        if (len as i32) < 2 * word as i32 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(raw) = self.mem.read_vec(value, 2 * word as u64) else { return err(ARMU_ERRNO_EFAULT) };
        let signed = |b: &[u8]| {
            let negative = b.last().is_some_and(|&top| top >= 0x80);
            let mut wide = [if negative { 0xff } else { 0 }; 8];
            wide.iter_mut().zip(b).for_each(|(to, from)| *to = *from);
            i64::from_le_bytes(wide)
        };
        let (seconds, micro) = (signed(raw.get(..word).unwrap_or_default()), signed(raw.get(word..).unwrap_or_default()));
        if !(0..1_000_000).contains(&micro) {
            return err(EDOM);
        }
        let span = match (seconds, micro) {
            (0, 0) => None,
            (..0, _) => Some(0),
            _ => Some(seconds.saturating_mul(NANOS).saturating_add(micro * 1000)),
        };
        s.with(|st| st.timeouts[matches!(option, SO_SNDTIMEO | SO_SNDTIMEO_NEW) as usize] = span);
        0
    }

    fn timeout_value(&self, s: &Sock, option: u64) -> Vec<u8> {
        let span = s.timeout(matches!(option, SO_SNDTIMEO | SO_SNDTIMEO_NEW)).unwrap_or(0);
        let word = self.timeval_word(option);
        [span / NANOS, span % NANOS / 1000].iter().flat_map(|v| v.to_le_bytes().into_iter().take(word)).collect()
    }

    // SO_BINDTODEVICE: the only device the run has is lo, which every datagram of the run uses anyway.
    fn set_device(&mut self, s: &Rc<Sock>, value: u64, len: u64) -> i64 {
        let n = (len as u32).min(16) as u64;
        let Some(raw) = self.mem.read_vec(value, n) else { return err(ARMU_ERRNO_EFAULT) };
        let name: Vec<u8> = raw.iter().copied().take_while(|&c| c != 0).collect();
        if !name.is_empty() && name != b"lo" {
            return err(ENODEV);
        }
        s.with(|st| st.device = if name.is_empty() { Vec::new() } else { b"lo\0".to_vec() });
        0
    }

    fn net_admin(&self) -> bool {
        identity_state::capable(self, identity_state::CAP_NET_ADMIN)
    }
    fn net_raw(&self) -> bool {
        identity_state::capable(self, identity_state::CAP_NET_RAW)
    }

    // SO_SNDBUFFORCE and SO_RCVBUFFORCE: the sizes of SO_SNDBUF and SO_RCVBUF without the largest the system allows, for a process with privilege.
    fn force_buffer(&mut self, s: &Rc<Sock>, option: u64, value: u64, len: u64) -> i64 {
        if !self.net_admin() {
            return err(EPERM);
        }
        if (len as i32) < 4 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(v) = self.mem.read_u32(value).map(|v| v as i32) else { return err(ARMU_ERRNO_EFAULT) };
        let size = v.saturating_mul(2);
        s.with(|st| if option == SO_SNDBUFFORCE { st.bufs[0] = size.max(4608) } else { st.bufs[1] = size.max(9216) });
        0
    }

    // SO_PASSCRED and SO_PASSSEC: a socket of an internet family refuses them. SO_PASSSEC adds nothing: the run has no security labels.
    fn pass_option(&mut self, s: &Rc<Sock>, option: u64, value: u64, len: u64) -> i64 {
        if !s.local() {
            return err(EOPNOTSUPP);
        }
        if (len as i32) < 4 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(v) = self.mem.read_u32(value) else { return err(ARMU_ERRNO_EFAULT) };
        if option == 16 {
            s.with(|st| st.passcred = v != 0);
        }
        0
    }

    // SO_RCVLOWAT: a stream waits for that many bytes; a datagram socket ignores it.
    fn low_water(&mut self, s: &Rc<Sock>, value: u64, len: u64) -> i64 {
        if (len as i32) < 4 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(v) = self.mem.read_u32(value).map(|v| v as i32) else { return err(ARMU_ERRNO_EFAULT) };
        if v > 1 && s.datagram.is_none() && !(s.kind == super::sockets_state::SOCK_DGRAM) {
            return err(ENOPROTOOPT);
        }
        s.keep_value(SOL_SOCKET, 18, v.max(1));
        0
    }

    // TCP_CONGESTION: the algorithms every kernel has.
    fn set_congestion(&mut self, s: &Rc<Sock>, value: u64, len: u64) -> i64 {
        let n = (len as u32).min(16) as u64;
        let Some(raw) = self.mem.read_vec(value, n) else { return err(ARMU_ERRNO_EFAULT) };
        let name: Vec<u8> = raw.iter().copied().take_while(|&c| c != 0).collect();
        if name != b"cubic" && name != b"reno" {
            return err(ENOENT);
        }
        s.with(|st| st.congestion = name);
        0
    }

    // EAGAIN once the socket's timeout for the direction has passed; accept counts as a receive, connect as a send.
    pub(crate) fn socket_wait(&mut self, s: &Sock, send: bool) -> i64 {
        let until = if self.th.resumed { self.th.deadline } else { s.timeout(send).map(|span| self.deadline(span)) };
        let Some(until) = until else { return self.wait_for(crate::thread::Wait::Retry, None) };
        match self.park(Some(until)) {
            Parked::Waiting => 0,
            Parked::Expired => err(ARMU_ERRNO_EAGAIN),
        }
    }
}
