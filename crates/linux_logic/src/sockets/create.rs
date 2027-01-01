use super::address::{AF_INET, AF_INET6, AF_NETLINK, AF_UNIX};
use crate::args::{int, Args};
use crate::errno::Errno;
use crate::io::Fd;
use crate::open::OpenFlags;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Local(u8),
    Stream(u16),
    Datagram(u16),
    Netlink(NetlinkType, i32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NetlinkType {
    Datagram,
    Raw,
}

impl Kind {
    fn parse(domain: i32, kind: u32, protocol: i32) -> Result<Self, Errno> {
        let family = u16::try_from(domain).ok().filter(|n| (1..46).contains(n)).ok_or(Errno::EAFNOSUPPORT)?;
        if kind >= 11 {
            return Err(Errno::EINVAL);
        }
        match family {
            AF_UNIX if !matches!(protocol, 0 | 1) => Err(Errno::EPROTONOSUPPORT),
            AF_UNIX => match kind {
                1 => Ok(Self::Local(1)),
                // Linux treats a local raw socket as a datagram socket.
                2 | 3 => Ok(Self::Local(2)),
                5 => Ok(Self::Local(5)),
                _ => Err(Errno::ESOCKTNOSUPPORT),
            },
            AF_NETLINK if !matches!(kind, 2 | 3) => Err(Errno::ESOCKTNOSUPPORT),
            AF_NETLINK if !matches!(protocol, 0 | 4) => Err(Errno::EPROTONOSUPPORT),
            AF_NETLINK => Ok(Self::Netlink(if kind == 3 { NetlinkType::Raw } else { NetlinkType::Datagram }, protocol)),
            17 => Err(Errno::EPERM),
            AF_INET if kind == 10 => Err(Errno::EPERM),
            AF_INET | AF_INET6 if !(0..263).contains(&protocol) => Err(Errno::EINVAL),
            AF_INET | AF_INET6 => match kind {
                1 if matches!(protocol, 0 | 6) => Ok(Self::Stream(family)),
                2 if matches!(protocol, 0 | 17) => Ok(Self::Datagram(family)),
                3 if protocol != 0 => Err(Errno::EPERM),
                1..=3 => Err(Errno::EPROTONOSUPPORT),
                _ => Err(Errno::ESOCKTNOSUPPORT),
            },
            _ => Err(Errno::EAFNOSUPPORT),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Flags(OpenFlags);

impl Flags {
    fn parse(raw: u32) -> Result<Self, Errno> {
        if raw & !OpenFlags::CLOEXEC.union(OpenFlags::NONBLOCK).bits() != 0 {
            return Err(Errno::EINVAL);
        }
        Ok(Self(OpenFlags::from_bits_truncate(raw)))
    }

    pub fn status(self) -> u32 {
        self.0.union(OpenFlags::RDWR).status()
    }

    pub fn cloexec(self) -> bool {
        self.0.contains(OpenFlags::CLOEXEC)
    }
}

pub struct Create {
    pub addr: u64,
    pub kind: Kind,
    pub flags: Flags,
}

impl Create {
    pub fn parse([domain, raw, protocol, addr, ..]: Args, probe: impl FnOnce(u64) -> Result<(), Errno>) -> Result<Self, Errno> {
        let bits = int(raw).cast_unsigned();
        let flags = Flags::parse(bits & !15)?;
        // The descriptor pair is probed after the flags but before the family.
        probe(addr)?;
        let kind = Kind::parse(int(domain), bits & 15, int(protocol))?;
        Ok(Self { kind, flags, addr })
    }
}

pub struct Accept {
    pub fd: Fd,
    pub addr: u64,
    pub length: u64,
    pub flags: Flags,
}

impl Accept {
    pub fn parse([fd, addr, length, flags, ..]: Args) -> Result<Self, Errno> {
        let flags = Flags::parse(int(flags).cast_unsigned())?;
        Ok(Self { fd: descriptor(fd)?, addr, length, flags })
    }
}

pub fn descriptor(raw: u64) -> Result<Fd, Errno> {
    Fd::parse(u64::from(int(raw).cast_unsigned()))
}

pub struct Listen {
    pub fd: Fd,
    pub limit: usize,
}

impl Listen {
    pub fn parse([fd, count, ..]: Args) -> Result<Self, Errno> {
        Ok(Self { fd: descriptor(fd)?, limit: backlog(count) })
    }
}

pub struct SocketName {
    pub fd: Fd,
    pub addr: u64,
    pub length: u64,
}

impl SocketName {
    pub fn parse([fd, addr, length, ..]: Args) -> Result<Self, Errno> {
        Ok(Self { fd: descriptor(fd)?, addr, length })
    }
}

fn backlog(raw: u64) -> usize {
    // A negative backlog exceeds the kernel limit. The queue admits one beyond the backlog.
    usize::try_from(int(raw).cast_unsigned().min(4096)).unwrap_or(4096).saturating_add(1)
}

pub enum Shutdown {
    Read,
    Write,
    Both,
}

impl Shutdown {
    pub fn parse(raw: u64) -> Result<Self, Errno> {
        match int(raw) {
            0 => Ok(Self::Read),
            1 => Ok(Self::Write),
            2 => Ok(Self::Both),
            _ => Err(Errno::EINVAL),
        }
    }

    pub fn bits(&self) -> u8 {
        match self {
            Self::Read => 1,
            Self::Write => 2,
            Self::Both => 3,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_probes_between_flags_and_family() {
        for (raw, error) in [(16, Errno::EINVAL), (11, Errno::EFAULT)] {
            assert!(matches!(Create::parse([0, raw, 0, 0, 0, 0], |_| Err(Errno::EFAULT)), Err(e) if e == error));
        }
        assert_eq!(Kind::parse(0, 11, 0), Err(Errno::EAFNOSUPPORT));
        assert_eq!(Kind::parse(2, 10, -1), Err(Errno::EPERM));
        assert_eq!(Kind::parse(2, 5, -1), Err(Errno::EINVAL));
        assert_eq!(Kind::parse(1, 3, 0), Ok(Kind::Local(2)));
    }

    #[test]
    fn backlog_adds_one_after_capping() {
        assert_eq!(backlog(0), 1);
        assert_eq!(backlog(u64::MAX), 4097);
        assert_eq!(backlog(1 << 32 | 2), 3);
    }
}
