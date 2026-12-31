pub const SIOCGIFCONF: u64 = 0x8912;
pub const SIOCGIFNAME: u64 = 0x8910;
pub const SIOCGIFFLAGS: u64 = 0x8913;
pub const SIOCGIFADDR: u64 = 0x8915;
pub const SIOCGIFDSTADDR: u64 = 0x8917;
pub const SIOCGIFBRDADDR: u64 = 0x8919;
pub const SIOCGIFNETMASK: u64 = 0x891b;
pub const SIOCGIFMETRIC: u64 = 0x891d;
pub const SIOCGIFMTU: u64 = 0x8921;
pub const SIOCGIFHWADDR: u64 = 0x8927;
pub const SIOCGIFINDEX: u64 = 0x8933;
pub const SIOCGIFTXQLEN: u64 = 0x8942;
pub const SIOCGIFMAP: u64 = 0x8970;
use super::dump::{ARPHRD_LOOPBACK, LOOPBACK_ADDRESS, LOOPBACK_FLAGS, LOOPBACK_INDEX, LOOPBACK_MTU, LOOPBACK_NAME, LOOPBACK_PREFIX, LOOPBACK_TXQLEN};
use super::AF_INET;
use crate::errno::Errno;
use alloc::vec;
use alloc::vec::Vec;

pub const SET_FLAGS: u64 = 0x8914;
const ETHTOOL: u64 = 0x8946;

#[derive(Clone, Copy)]
pub enum Layout {
    Arm,
    Wide,
}

impl Layout {
    pub fn size(self) -> u32 {
        match self {
            Self::Arm => 32,
            Self::Wide => 40,
        }
    }
    pub fn entry(self) -> Vec<u8> {
        let mut bytes = LOOPBACK_NAME.to_vec();
        bytes.resize(16, 0);
        bytes.extend_from_slice(&sockaddr_in(LOOPBACK_ADDRESS));
        bytes.resize(usize::try_from(self.size()).unwrap_or(40), 0);
        bytes
    }
}

pub enum Request {
    List,
    Name,
    ByName(u64),
}
pub enum Reply {
    Name,
    Timestamp(u64),
    Value(Vec<u8>),
}

impl Request {
    pub fn parse(family: u16, code: u64) -> Result<Self, Errno> {
        match code {
            SIOCGIFCONF => Ok(Self::List),
            SIOCGIFNAME => Ok(Self::Name),
            SIOCGIFADDR | SIOCGIFDSTADDR | SIOCGIFBRDADDR | SIOCGIFNETMASK if family != u16::from(AF_INET) => Err(Errno::ENOTTY),
            other => Ok(Self::ByName(other)),
        }
    }

    pub fn answer(&self, raw: &[u8], layout: Layout) -> Result<Reply, Errno> {
        let data = raw.get(16..).ok_or(Errno::EFAULT)?;
        let code = match *self {
            Self::List => return Err(Errno::EINVAL),
            Self::Name => {
                let index = u32::from_le_bytes(*data.first_chunk().ok_or(Errno::EFAULT)?);
                if index != LOOPBACK_INDEX {
                    return Err(Errno::ENODEV);
                }
                return Ok(Reply::Name);
            }
            Self::ByName(code) => code,
        };
        if !raw.starts_with(LOOPBACK_NAME) {
            return Err(Errno::ENODEV);
        }
        if code == ETHTOOL {
            let ptr = match layout {
                Layout::Arm => u64::from(u32::from_le_bytes(*data.first_chunk().ok_or(Errno::EFAULT)?)),
                Layout::Wide => u64::from_le_bytes(*data.first_chunk().ok_or(Errno::EFAULT)?),
            };
            return Ok(Reply::Timestamp(ptr));
        }
        value(code, layout).map(Reply::Value)
    }
}

fn value(code: u64, layout: Layout) -> Result<Vec<u8>, Errno> {
    Ok(match code {
        SET_FLAGS => return Err(Errno::EPERM),
        SIOCGIFINDEX => LOOPBACK_INDEX.to_le_bytes().to_vec(),
        SIOCGIFFLAGS => LOOPBACK_FLAGS.to_le_bytes().first_chunk::<2>().ok_or(Errno::EINVAL)?.to_vec(),
        SIOCGIFADDR | SIOCGIFDSTADDR => sockaddr_in(LOOPBACK_ADDRESS),
        SIOCGIFBRDADDR => sockaddr_in([0; 4]),
        SIOCGIFNETMASK => sockaddr_in(u32::MAX.checked_shl(32u32.saturating_sub(u32::from(LOOPBACK_PREFIX))).unwrap_or(0).to_be_bytes()),
        SIOCGIFMETRIC => 0u32.to_le_bytes().to_vec(),
        SIOCGIFMTU => LOOPBACK_MTU.to_le_bytes().to_vec(),
        SIOCGIFHWADDR => [ARPHRD_LOOPBACK.to_le_bytes().as_slice(), &[0u8; 6]].concat(),
        SIOCGIFTXQLEN => LOOPBACK_TXQLEN.to_le_bytes().to_vec(),
        SIOCGIFMAP => vec![
            0;
            match layout {
                Layout::Arm => 13,
                Layout::Wide => 21,
            }
        ],
        _ => return Err(Errno::ENOTTY),
    })
}

pub fn name() -> &'static [u8] {
    LOOPBACK_NAME
}

fn sockaddr_in(address: [u8; 4]) -> Vec<u8> {
    let mut bytes = vec![AF_INET, 0, 0, 0];
    bytes.extend_from_slice(&address);
    bytes.resize(16, 0);
    bytes
}

pub fn timestamp(command: u32) -> Result<[u8; 44], Errno> {
    if command != 0x41 {
        return Err(Errno::EOPNOTSUPP);
    }
    let mut ts = [0; 44];
    ts[0] = 0x41;
    ts[4] = 26;
    ts.get_mut(8..12).ok_or(Errno::EINVAL)?.fill(0xff);
    Ok(ts)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_ipv4_query_checks_the_family_before_the_name() {
        assert!(matches!(Request::parse(10, SIOCGIFADDR), Err(Errno::ENOTTY)));
        let q = Request::parse(2, SIOCGIFADDR).unwrap();
        for layout in [Layout::Arm, Layout::Wide] {
            let data = layout.entry();
            assert!(matches!(q.answer(&data,layout),Ok(Reply::Value(bytes)) if bytes==data[16..32]));
            assert!(matches!(q.answer(&[0; 40], layout), Err(Errno::ENODEV)));
        }
    }
}
