use crate::args::{int, Args};
use crate::errno::Errno;
use crate::io::Fd;
use alloc::vec::Vec;

pub const AF_UNIX: u16 = 1;
pub const AF_INET: u16 = 2;
pub const AF_INET6: u16 = 10;
pub const AF_NETLINK: u16 = 16;

#[derive(Clone, Copy)]
pub struct Address {
    pub fd: Fd,
    pub addr: u64,
    pub len: u64,
}

impl Address {
    pub fn parse([fd, addr, len, ..]: Args) -> Result<Self, Errno> {
        Ok(Self { fd: Fd::parse(u64::from(int(fd).cast_unsigned()))?, addr, len: u64::from(int(len).cast_unsigned()) })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Local<'a> {
    Abstract(&'a [u8]),
    Path(&'a [u8]),
}

impl<'a> Local<'a> {
    // Only bind accepts a family with no name, to request an automatic name.
    pub fn bind(raw: &'a [u8]) -> Result<Option<Self>, Errno> {
        if raw.len() > 110 || !raw.starts_with(&AF_UNIX.to_le_bytes()) {
            return Err(Errno::EINVAL);
        }
        Ok(match raw.get(2..).ok_or(Errno::EINVAL)? {
            [] => None,
            [0, name @ ..] => Some(Self::Abstract(name)),
            path => Some(Self::Path(path.split(|&b| b == 0).next().ok_or(Errno::EINVAL)?)),
        })
    }

    pub fn parse(raw: &'a [u8]) -> Result<Self, Errno> {
        Self::bind(raw)?.ok_or(Errno::EINVAL)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NetlinkAddr {
    pub pid: u32,
    pub groups: u32,
}

impl NetlinkAddr {
    pub const KERNEL: Self = Self { pid: 0, groups: 0 };
    pub fn parse(raw: &[u8]) -> Result<Self, Errno> {
        let &[a, b, _, _, p, q, r, s, w, x, y, z, ..] = raw else { return Err(Errno::EINVAL) };
        if u16::from_le_bytes([a, b]) != AF_NETLINK {
            return Err(Errno::EINVAL);
        }
        Ok(Self { pid: u32::from_le_bytes([p, q, r, s]), groups: u32::from_le_bytes([w, x, y, z]) })
    }

    pub fn encode(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(12);
        out.extend_from_slice(&u32::from(AF_NETLINK).to_le_bytes());
        out.extend_from_slice(&self.pid.to_le_bytes());
        out.extend_from_slice(&self.groups.to_le_bytes());
        out
    }
}

/// IPv4 uses the IPv4-mapped representation so that either family can report it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Inet {
    pub ip: [u8; 16],
    pub port: u16,
}

impl Inet {
    pub fn parse(family: u16, raw: &[u8]) -> Result<Self, Errno> {
        if raw.len() < if family == AF_INET { 16 } else { 24 } {
            return Err(Errno::EINVAL);
        }
        let found = family_of(raw)?;
        if found != family && !(found == 0 && family == AF_INET && raw.get(4..8) == Some(&[0; 4])) {
            return Err(Errno::EAFNOSUPPORT);
        }
        Self::read(family, raw)
    }

    // An IPv6 datagram socket accepts IPv4 destinations, but requires its own family for bind.
    pub fn datagram(family: u16, raw: &[u8]) -> Result<Self, Errno> {
        if raw.len() < 16 {
            return Err(Errno::EINVAL);
        }
        match family_of(raw)? {
            AF_INET => Self::read(AF_INET, raw),
            AF_INET6 if family == AF_INET6 => Self::read(AF_INET6, raw),
            _ => Err(Errno::EAFNOSUPPORT),
        }
    }

    fn read(family: u16, raw: &[u8]) -> Result<Self, Errno> {
        let port = u16::from_be_bytes(raw.get(2..4).and_then(|v| v.try_into().ok()).ok_or(Errno::EINVAL)?);
        let ip = if family == AF_INET {
            let mut ip = ANY4;
            ip.get_mut(12..).ok_or(Errno::EINVAL)?.copy_from_slice(raw.get(4..8).ok_or(Errno::EINVAL)?);
            ip
        } else {
            raw.get(8..24).and_then(|v| v.try_into().ok()).ok_or(Errno::EINVAL)?
        };
        Ok(Self { ip, port })
    }

    pub fn from_host(name: [u8; 18]) -> Self {
        let (ip, port) = name.split_at(16);
        Self { ip: ip.try_into().unwrap_or_default(), port: u16::from_be_bytes(port.try_into().unwrap_or_default()) }
    }

    pub fn host_name(self) -> [u8; 18] {
        let mut name = [0; 18];
        let (ip, port) = name.split_at_mut(16);
        ip.copy_from_slice(&self.ip);
        port.copy_from_slice(&self.port.to_be_bytes());
        name
    }
}

impl From<Inet> for Addr {
    fn from(v: Inet) -> Self {
        Self::Inet(v.ip, v.port)
    }
}

fn family_of(raw: &[u8]) -> Result<u16, Errno> {
    let &[a, b, ..] = raw else { return Err(Errno::EINVAL) };
    Ok(u16::from_le_bytes([a, b]))
}
pub const LOOPBACK4: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 127, 0, 0, 1];
pub const LOOPBACK6: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
pub const ANY4: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0, 0, 0, 0];
pub const ANY6: [u8; 16] = [0; 16];

// The name of a socket. An address of the internet families is kept as 16 bytes, one of 4 bytes in the form ::ffff:a.b.c.d, so that a socket of either
// family can show the address of the other.
#[derive(Clone, PartialEq, Default)]
pub enum Addr {
    #[default]
    None,
    // The path as bind was given it, without the NUL: a relative one stays relative.
    Path(Vec<u8>),
    // The bytes after the leading NUL.
    Abstract(Vec<u8>),
    Inet([u8; 16], u16),
}

pub fn is_v4(ip: &[u8; 16]) -> bool {
    ip.get(..12) == ANY4.get(..12)
}

impl Addr {
    pub fn is_v4(&self) -> bool {
        matches!(self, Addr::Inet(ip, _) if is_v4(ip))
    }
    // Whether the address is a loopback address: one of the run that is not the wildcard address.
    pub fn is_loopback(&self) -> bool {
        matches!(self, Addr::Inet(ip, _) if *ip != ANY4 && *ip != ANY6) && !self.outside()
    }
    // The wildcard address of a family.
    pub fn any(family: u16) -> [u8; 16] {
        if family == AF_INET {
            ANY4
        } else {
            ANY6
        }
    }
    // Whether the address is outside the run: neither a loopback address (127.0.0.0/8, ::1) nor the wildcard address. A connect to such an address
    // is the host's to make, a bind to one stops by name, and nothing else in the layer asks.
    pub fn outside(&self) -> bool {
        match self {
            Addr::Inet(ip, _) if is_v4(ip) => !matches!(ip.get(12), Some(0 | 127)) || (ip.get(12) == Some(&0) && *ip != ANY4),
            Addr::Inet(ip, _) => *ip != LOOPBACK6 && *ip != ANY6,
            Addr::None | Addr::Abstract(_) | Addr::Path(_) => false,
        }
    }
    // The sockaddr a socket of the family shows for the address.
    pub fn encode(&self, family: u16) -> Vec<u8> {
        let mut out = family.to_le_bytes().to_vec();
        match (self, family) {
            (Addr::Path(p), _) => {
                out.extend_from_slice(p);
                out.push(0);
            }
            (Addr::Abstract(n), _) => {
                out.push(0);
                out.extend_from_slice(n);
            }
            (Addr::None, AF_UNIX) => {}
            (_, AF_INET) => {
                let (ip, port) = self.parts(family);
                out.extend_from_slice(&port.to_be_bytes());
                out.extend_from_slice(ip.get(12..).unwrap_or_default());
                out.extend_from_slice(&[0; 8]);
            }
            _ => {
                let (ip, port) = self.parts(family);
                out.extend_from_slice(&port.to_be_bytes());
                out.extend_from_slice(&[0; 4]); // the flow label
                out.extend_from_slice(&ip);
                out.extend_from_slice(&[0; 4]); // the scope
            }
        }
        out
    }
    // The address and the port; a socket that has none shows the wildcard address of its family and the port 0.
    pub fn parts(&self, family: u16) -> ([u8; 16], u16) {
        match self {
            Addr::Inet(ip, port) => (*ip, *port),
            Addr::None | Addr::Abstract(_) | Addr::Path(_) => (Addr::any(family), 0),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub enum Stack {
    #[default]
    Dual,
    V6Only,
}

pub fn overlap(a: &[u8; 16], a_only: Stack, b: &[u8; 16], b_only: Stack) -> bool {
    let covers = |wild: &[u8; 16], only: Stack, other: &[u8; 16]| match *wild {
        ANY4 => is_v4(other),
        ANY6 => !is_v4(other) || matches!(only, Stack::Dual),
        _ => false,
    };
    a == b || covers(a, a_only, b) || covers(b, b_only, a)
}

// The ephemeral port range of the recorded kernel, searched from the last assignment.
pub fn free_port(last: u16, used: impl Fn(u16) -> bool) -> Option<u16> {
    const FIRST: u16 = 32768;
    const LAST: u16 = 60999;
    let start = if (FIRST..LAST).contains(&last) { last.saturating_add(1) } else { FIRST };
    (start..=LAST).chain(FIRST..start).find(|&port| !used(port))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ephemeral_ports_wrap_and_skip_occupied_ports() {
        assert_eq!(free_port(60999, |p| p == 32768), Some(32769));
        assert_eq!(free_port(32769, |p| p != 32769), Some(32769));
        assert_eq!(free_port(0, |_| true), None);
    }

    #[test]
    fn automatic_abstract_and_path_names_are_distinct() {
        assert_eq!(Local::bind(&[1, 0]), Ok(None));
        assert_eq!(Local::parse(&[1, 0]), Err(Errno::EINVAL));
        assert_eq!(Local::parse(&[1, 0, 0, 65, 0, 66]), Ok(Local::Abstract(&[65, 0, 66])));
        assert_eq!(Local::parse(&[1, 0, 65, 0, 66]), Ok(Local::Path(&[65])));
        assert_eq!(Local::parse(&[2, 0, 0]), Err(Errno::EINVAL));
        let mut long = [0; 111];
        long[0] = 1;
        assert_eq!(Local::bind(&long), Err(Errno::EINVAL));
    }

    #[test]
    fn length_and_family_precedence_depends_on_the_operation() {
        let raw = Addr::Inet(LOOPBACK4, 0x1234).encode(AF_INET);
        assert_eq!(Inet::parse(AF_INET6, &raw), Err(Errno::EINVAL));
        assert_eq!(Inet::datagram(AF_INET6, &raw), Ok(Inet { ip: LOOPBACK4, port: 0x1234 }));
        assert_eq!(Inet::datagram(AF_INET, &[0; 15]), Err(Errno::EINVAL));
        assert_eq!(Inet::datagram(AF_INET, &[0; 16]), Err(Errno::EAFNOSUPPORT));
        assert_eq!(Inet::parse(AF_INET, &[0; 16]), Ok(Inet { ip: ANY4, port: 0 }));
        let v6 = Inet { ip: LOOPBACK6, port: 80 };
        assert_eq!(Inet::parse(AF_INET6, &Addr::from(v6).encode(AF_INET6)), Ok(v6));
    }

    #[test]
    fn netlink_requires_both_words() {
        let name = NetlinkAddr { pid: 123, groups: 0x10001 };
        let bytes = name.encode();
        assert_eq!(NetlinkAddr::parse(&bytes[..11]), Err(Errno::EINVAL));
        assert_eq!(NetlinkAddr::parse(&bytes), Ok(name));
    }
}
