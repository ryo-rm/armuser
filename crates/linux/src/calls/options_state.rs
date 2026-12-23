// The socket options that a kernel takes and that change nothing a guest can see inside one machine: the layer keeps the value and reads it back, or
// answers the errno the kernel answers (the Raspberry Pi 5's kernel recorded them: tests/e2e/a32/syscalls/sockets.c). An option whose value a guest could see
// act (a filter, a timestamp or packet information in the ancillary data of a receive, a timeout of a wait that blocks, UDP_CORK, multicast groups, SO_REUSEPORT) is kept
// only at its default, and any other value stops the run by name. The options with a state of their own (SO_LINGER, the buffer sizes, TCP_NODELAY) are
// in sockets.rs.
use super::sockets_state::Sock;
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
pub(crate) const FILTER: &str = "of a socket filter";
pub(crate) const ANCILLARY: &str = "of an option that adds ancillary data or a timestamp to what a receive returns";
pub(crate) const PACKET_OPTION: &str = "of an option that changes how datagrams or packets are sent or received";
pub(crate) const TIMEOUT_WAIT: &str = "that waits on a socket with a timeout";
pub(crate) const LOW_WATER: &str = "of SO_RCVLOWAT above 1 on a stream";

// What a kernel does with a value.
#[derive(Clone, Copy)]
enum How {
    // Kept as the guest set it and read back; before that the default. Bool: any value but 0 is 1. Range: a value outside it is EINVAL, and -1
    // (where the range starts below it) is the default.
    Keep,
    Bool,
    Range(i32, i32, i32),
    // The set succeeds and the get tells the value.
    Ignored(i32),
    // The get tells the value and the set is refused with the errno.
    Fixed(i32, i32),
    // Both are refused with the errnos.
    Refused(i32, i32),
    // Only the default (0) is kept; any other value stops by name.
    DefaultOnly(&'static str),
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
    rule(SOL_SOCKET, 15, DefaultOnly(PACKET_OPTION), 0, 0),         // SO_REUSEPORT: a second bind of the port would share it
    rule(SOL_SOCKET, 19, Fixed(1, ENOPROTOOPT), 0, 0),              // SO_SNDLOWAT
    rule(SOL_SOCKET, 22, Refused(ENOPROTOOPT, ENOPROTOOPT), 0, 0),  // SO_SECURITY_AUTHENTICATION
    rule(SOL_SOCKET, 23, Refused(ENOPROTOOPT, ENOPROTOOPT), 0, 0),  // SO_SECURITY_ENCRYPTION_TRANSPORT
    rule(SOL_SOCKET, 24, Refused(ENOPROTOOPT, ENOPROTOOPT), 0, 0),  // SO_SECURITY_ENCRYPTION_NETWORK
    rule(SOL_SOCKET, 29, DefaultOnly(ANCILLARY), 0, 0),             // SO_TIMESTAMP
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
    rule(IPPROTO_IP, 6, DefaultOnly(ANCILLARY), 0, 0),              // IP_RECVOPTS
    rule(IPPROTO_IP, 8, DefaultOnly(ANCILLARY), 0, 0),              // IP_PKTINFO
    rule(IPPROTO_IP, 10, Range(0, 5, 1), 0, 1),                     // IP_MTU_DISCOVER
    rule(IPPROTO_IP, 12, DefaultOnly(ANCILLARY), 0, 0),             // IP_RECVTTL
    rule(IPPROTO_IP, 13, DefaultOnly(ANCILLARY), 0, 0),             // IP_RECVTOS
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
    rule(IPPROTO_IPV6, 49, DefaultOnly(ANCILLARY), 0, 0),           // IPV6_RECVPKTINFO
    rule(IPPROTO_IPV6, 67, Range(0, 255, 0), 0, 0),                 // IPV6_TCLASS
    rule(IPPROTO_TCP, 2, Range(88, 65535, 536), 0, 536),            // TCP_MAXSEG
    rule(IPPROTO_TCP, 7, Range(1, 255, 6), 0, 6),                   // TCP_SYNCNT
    rule(IPPROTO_TCP, 8, Keep, 0, 60),                              // TCP_LINGER2
    rule(IPPROTO_TCP, 9, Keep, 0, 0),                               // TCP_DEFER_ACCEPT
    rule(IPPROTO_TCP, 10, Keep, 0, 0),                              // TCP_WINDOW_CLAMP
    rule(IPPROTO_TCP, 12, Bool, 0, 1),                              // TCP_QUICKACK
    rule(IPPROTO_TCP, 14, Refused(ENOPROTOOPT, ENOPROTOOPT), 0, 0), // TCP_MD5SIG
    rule(IPPROTO_TCP, 16, Bool, 0, 0),                              // TCP_THIN_LINEAR_TIMEOUTS
    rule(IPPROTO_TCP, 17, Ignored(0), 0, 0),                        // TCP_THIN_DUPACK
    rule(IPPROTO_TCP, 18, Range(0, i32::MAX, 0), 0, 0),             // TCP_USER_TIMEOUT
    rule(IPPROTO_TCP, 19, DefaultOnly(PACKET_OPTION), EPERM, 0),    // TCP_REPAIR
    rule(IPPROTO_TCP, 23, Range(0, i32::MAX, 0), 0, 0),             // TCP_FASTOPEN
    rule(IPPROTO_TCP, 25, Keep, 0, 0),                              // TCP_NOTSENT_LOWAT
    rule(IPPROTO_TCP, 31, Refused(ENOENT, ENOENT), 0, 0),           // TCP_ULP
    rule(IPPROTO_UDP, 1, DefaultOnly(PACKET_OPTION), 0, 0),         // UDP_CORK
    rule(IPPROTO_UDP, 101, Bool, 0, 0),                             // UDP_NO_CHECK6_TX
    rule(IPPROTO_UDP, 102, Bool, 0, 0),                             // UDP_NO_CHECK6_RX
    rule(IPPROTO_UDP, 103, DefaultOnly(PACKET_OPTION), 0, 0),       // UDP_SEGMENT
    rule(IPPROTO_UDP, 104, DefaultOnly(PACKET_OPTION), 0, 0),       // UDP_GRO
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
    // Whether a receive or a send of the socket has a timeout that is not 0 (which is none).
    pub(crate) fn has_timeout(&self) -> bool {
        self.with(|st| st.timeouts.iter().any(|t| t.iter().any(|&b| b != 0)))
    }
}

impl Proc {
    // setsockopt of an option this file knows: Some is the answer of the call.
    pub(crate) fn kept_option(&mut self, s: &Rc<Sock>, level: u64, option: u64, value: u64, len: u64) -> Option<i64> {
        if level == SOL_SOCKET {
            match option {
                SO_RCVTIMEO | SO_SNDTIMEO => return Some(self.set_timeout(s, option, value, len)),
                SO_BINDTODEVICE => return Some(self.set_device(s, value, len)),
                SO_PEERNAME => return Some(err(ENOPROTOOPT)),
                SO_SNDBUFFORCE | SO_RCVBUFFORCE => return Some(self.force_buffer(s, option, value, len)),
                16 | 34 => return Some(self.pass_option(s, option, value, len)),
                18 => return Some(self.low_water(s, value, len)),
                26 => return Some(self.limit("setsockopt", FILTER, "")),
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
        if rule.unprivileged != 0 && raw != 0 && self.uid != 0 {
            return Some(err(rule.unprivileged));
        }
        let kept = match rule.how {
            Ignored(_) => return Some(0),
            DefaultOnly(why) => {
                if raw != 0 {
                    return Some(self.limit("setsockopt", why, ""));
                }
                0
            }
            Bool => (raw != 0) as i32,
            Keep => raw,
            Range(low, high, default) => {
                // -1 is the default of a value whose range starts at 0 or 1.
                if raw == -1 && low >= 0 {
                    default
                } else if !(low..=high).contains(&raw) {
                    // The priority above 6 belongs to a process with privilege.
                    return Some(err(if (level, option) == (SOL_SOCKET, 12) && self.uid != 0 { EPERM } else { ARMU_ERRNO_EINVAL }));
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
        let answer: Result<Vec<u8>, i32> = if level == SOL_SOCKET && matches!(option, SO_RCVTIMEO | SO_SNDTIMEO) {
            Ok(s.with(|st| st.timeouts[(option == SO_SNDTIMEO) as usize].clone()))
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
        } else if (level, option) == (IPPROTO_TCP, TCP_CONGESTION) {
            Ok(s.with(|st| if st.congestion.is_empty() { b"cubic".to_vec() } else { st.congestion.clone() }))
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

    // The timeout of a receive or a send: the two words of a timeval, 64 or 32 bits each as the guest's ABI has them. A wait on a socket that has one stops.
    fn set_timeout(&mut self, s: &Rc<Sock>, option: u64, value: u64, len: u64) -> i64 {
        let size = crate::abi!(self, 8, 16);
        if (len as i32) < size {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(raw) = self.mem.read_vec(value, size as u64) else { return err(ARMU_ERRNO_EFAULT) };
        let micro = raw.get(raw.len() / 2..).unwrap_or_default();
        // The microseconds are a signed word of the guest's width.
        let micro = if micro.len() == 4 {
            u32::from_le_bytes(micro.try_into().unwrap_or([0; 4])) as i32 as i64
        } else {
            i64::from_le_bytes(micro.try_into().unwrap_or([0; 8]))
        };
        if !(0..1_000_000).contains(&micro) {
            return err(EDOM);
        }
        s.with(|st| st.timeouts[(option == SO_SNDTIMEO) as usize] = raw);
        0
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

    // SO_SNDBUFFORCE and SO_RCVBUFFORCE: the sizes of SO_SNDBUF and SO_RCVBUF without the largest the system allows, for a process with privilege.
    fn force_buffer(&mut self, s: &Rc<Sock>, option: u64, value: u64, len: u64) -> i64 {
        if self.uid != 0 {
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

    // SO_PASSCRED and SO_PASSSEC: a socket of an internet family refuses them; a socket of the local family would add ancillary data to a receive.
    fn pass_option(&mut self, s: &Rc<Sock>, option: u64, value: u64, len: u64) -> i64 {
        if !s.local() {
            return err(EOPNOTSUPP);
        }
        if (len as i32) < 4 {
            return err(ARMU_ERRNO_EINVAL);
        }
        match self.mem.read_u32(value) {
            None => err(ARMU_ERRNO_EFAULT),
            Some(0) => 0,
            Some(_) if option == 34 => 0,
            Some(_) => self.limit("setsockopt", ANCILLARY, ""),
        }
    }

    // SO_RCVLOWAT: a stream waits for that many bytes; a datagram socket ignores it.
    fn low_water(&mut self, s: &Rc<Sock>, value: u64, len: u64) -> i64 {
        if (len as i32) < 4 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(v) = self.mem.read_u32(value).map(|v| v as i32) else { return err(ARMU_ERRNO_EFAULT) };
        if v > 1 && s.datagram.is_none() {
            return self.limit("setsockopt", LOW_WATER, "");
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

    // The wait of a call on a socket that has a timeout: the layer has no deadline for it, so the run stops where a kernel would end the call.
    pub(crate) fn socket_wait(&mut self, s: &Sock, call: &str) -> i64 {
        if s.has_timeout() {
            return self.limit(call, TIMEOUT_WAIT, "");
        }
        self.wait_for(crate::thread::Wait::Retry, None)
    }
}
