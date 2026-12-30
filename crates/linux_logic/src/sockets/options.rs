use super::{scalar, Direction};
use crate::args::{int, Args};
use crate::errno::Errno;
use crate::io::Fd;

pub const SOL_SOCKET: u16 = 1;
pub const IPPROTO_IP: u16 = 0;
pub const IPPROTO_TCP: u16 = 6;
pub const IPPROTO_UDP: u16 = 17;
pub const IPPROTO_IPV6: u16 = 41;
pub const MIN_RCVBUF: i32 = 2304;
pub type Key = (u16, u16);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Stream,
    Datagram,
}

#[derive(Clone, Copy)]
pub enum Protocol {
    Local,
    Netlink,
    Internet { ipv6: bool, transport: Transport },
}

impl Protocol {
    pub fn transport(self) -> Transport {
        match self {
            Self::Internet { transport, .. } => transport,
            Self::Local => Transport::Stream,
            Self::Netlink => Transport::Datagram,
        }
    }
}

#[derive(Clone, Copy)]
pub enum Operation {
    Get,
    Set,
}

pub struct Request {
    pub fd: Fd,
    level: u32,
    number: u32,
    pub value: u64,
    pub length: u64,
}

impl Request {
    #[inline]
    pub fn parse([fd, level, number, value, length, _]: Args) -> Result<Self, Errno> {
        Ok(Self {
            fd: Fd::parse(u64::from(int(fd).cast_unsigned()))?,
            level: int(level).cast_unsigned(),
            number: int(number).cast_unsigned(),
            value,
            length,
        })
    }

    // A descriptor and then its protocol take precedence over the option number and buffer.
    pub fn resolve(&self, op: Operation, protocol: Protocol) -> Result<Setting, Errno> {
        let unknown = match op {
            Operation::Get => Errno::EOPNOTSUPP,
            Operation::Set => Errno::ENOPROTOOPT,
        };
        let invalid = Errno::ENOPROTOOPT;
        let level = match (self.level, protocol) {
            (1, _) => SOL_SOCKET,
            (_, Protocol::Netlink) => return Err(invalid),
            (_, Protocol::Local) => return Err(Errno::EOPNOTSUPP),
            (6, Protocol::Internet { transport: Transport::Stream, .. }) => IPPROTO_TCP,
            (17, Protocol::Internet { transport: Transport::Datagram, .. }) => IPPROTO_UDP,
            (41, Protocol::Internet { ipv6: true, .. }) => IPPROTO_IPV6,
            (0, _) => IPPROTO_IP,
            _ => return Err(unknown),
        };
        let key = (level, u16::try_from(self.number).map_err(|_| invalid)?);
        if let Some(rule) = scalar::lookup(key) {
            return Ok(Setting::Scalar(rule));
        }
        match key {
            (SOL_SOCKET, n) => socket_setting(n, op, protocol),
            (IPPROTO_TCP, n) => tcp_setting(n),
            (IPPROTO_IP, 35) if matches!(op, Operation::Set) => Ok(Setting::JoinV4),
            (IPPROTO_IPV6, 20 | 21) if matches!(op, Operation::Set) => Ok(Setting::JoinV6),
            (IPPROTO_IPV6, 26) => Ok(Setting::Integer(Word::V6Only)),
            _ => Err(invalid),
        }
    }
}

pub enum Width {
    Zero,
    Byte,
    Word,
}

#[derive(Clone, Copy)]
pub enum Layout {
    Native,
    Wide,
}

#[derive(Clone, Copy)]
pub enum KeepAlive {
    Idle,
    Interval,
    Count,
}

pub enum Word {
    PassCred,
    PassSec,
    LowWater,
    PeekOffset,
    Reuse,
    Alive,
    Buffer(Direction),
    NoDelay,
    Cork,
    FastOpen,
    Keep(KeepAlive),
    V6Only,
}

pub enum Setting {
    Integer(Word),
    Scalar(&'static scalar::Rule),
    Timeout(Direction, Layout),
    Device,
    PeerName,
    Force(Direction),
    Detach,
    Congestion,
    JoinV4,
    JoinV6,
    Linger,
    Type,
    Error,
    Domain,
    ProtocolNumber,
    Accepting,
    PeerCred,
    Info,
}

fn socket_setting(n: u16, op: Operation, protocol: Protocol) -> Result<Setting, Errno> {
    use Direction::*;
    use Setting::*;
    let get = matches!(op, Operation::Get);
    Ok(match n {
        2 => Integer(Word::Reuse),
        3 if get => Type,
        4 if get => Error,
        7 => Integer(Word::Buffer(Send)),
        8 => Integer(Word::Buffer(Receive)),
        9 => Integer(Word::Alive),
        13 => Linger,
        16 => Integer(Word::PassCred),
        17 if get => PeerCred,
        18 => Integer(Word::LowWater),
        20 => Timeout(Receive, Layout::Native),
        21 => Timeout(Send, Layout::Native),
        25 => Device,
        27 => Detach,
        28 => PeerName,
        30 if get => Accepting,
        32 => Force(Send),
        33 => Force(Receive),
        34 => Integer(Word::PassSec),
        38 if get => ProtocolNumber,
        39 if get => Domain,
        42 if !matches!(protocol, Protocol::Netlink) => Integer(Word::PeekOffset),
        66 => Timeout(Receive, Layout::Wide),
        67 => Timeout(Send, Layout::Wide),
        _ => return Err(Errno::ENOPROTOOPT),
    })
}

fn tcp_setting(n: u16) -> Result<Setting, Errno> {
    use Setting::*;
    Ok(match n {
        1 => Integer(Word::NoDelay),
        3 => Integer(Word::Cork),
        4 => Integer(Word::Keep(KeepAlive::Idle)),
        5 => Integer(Word::Keep(KeepAlive::Interval)),
        6 => Integer(Word::Keep(KeepAlive::Count)),
        11 => Info,
        13 => Congestion,
        30 => Integer(Word::FastOpen),
        _ => return Err(Errno::ENOPROTOOPT),
    })
}

pub fn timeout(seconds: i64, micro: i64) -> Result<Option<i64>, Errno> {
    if !(0..1_000_000).contains(&micro) {
        return Err(Errno::EDOM);
    }
    Ok(match (seconds, micro) {
        (0, 0) => None,
        (..0, _) => Some(0),
        _ => Some(seconds.saturating_mul(1_000_000_000).saturating_add(micro.saturating_mul(1000))),
    })
}

pub fn low_water(raw: i32, tcp_limit: Option<i32>) -> Result<i32, Errno> {
    let low = if raw < 0 { i32::MAX } else { raw.max(1) };
    let Some(limit) = tcp_limit else { return Ok(low) };
    let low = low.min(limit / 2);
    if low > 4_194_304 {
        return Err(Errno::ENOPROTOOPT);
    }
    Ok(low)
}

pub fn buffer_size(raw: i32, direction: Direction) -> i32 {
    let size = raw.cast_unsigned().min(4_194_304).cast_signed().saturating_mul(2);
    size.max(match direction {
        Direction::Send => 4608,
        Direction::Receive => MIN_RCVBUF,
    })
}
