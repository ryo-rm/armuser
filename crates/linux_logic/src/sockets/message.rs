use super::create::descriptor;
use crate::args::{int, Args};
use crate::errno::Errno;
use crate::io::{Buffer, Fd};

const MAX_MESSAGES: u64 = 1024;

fn low(v: u64) -> u64 {
    u64::from(int(v).cast_unsigned())
}

#[derive(Clone, Copy)]
pub struct ReceiveFrom {
    pub fd: Fd,
    pub parts: [(u64, u64); 1],
    pub flags: u64,
    pub addr: u64,
    pub length: u64,
}

impl ReceiveFrom {
    #[inline]
    pub fn parse([fd, base, len, flags, addr, length]: Args) -> Result<Self, Errno> {
        Ok(Self { fd: descriptor(fd)?, parts: [(base, len)], flags: low(flags), addr, length })
    }

    pub fn args(self) -> Args {
        let [(base, len)] = self.parts;
        [u64::from(self.fd.get()), base, len, self.flags, self.addr, self.length]
    }
}

#[derive(Clone, Copy)]
pub struct Msg {
    pub fd: Fd,
    pub at: u64,
    pub flags: u64,
}

impl Msg {
    pub fn parse([fd, at, flags, ..]: Args) -> Result<Self, Errno> {
        Ok(Self { fd: descriptor(fd)?, at, flags: low(flags) })
    }
    pub fn args(self) -> Args {
        [u64::from(self.fd.get()), self.at, self.flags, 0, 0, 0]
    }
}

#[derive(Clone, Copy)]
pub struct Vector {
    pub fd: Fd,
    base: u64,
    count: u64,
    pub flags: u64,
    pub timeout: u64,
}

impl Vector {
    pub fn parse([fd, base, count, flags, timeout, _]: Args) -> Result<Self, Errno> {
        Ok(Self { fd: descriptor(fd)?, base, count: low(count), flags: low(flags), timeout })
    }
    pub fn args(self) -> Args {
        [u64::from(self.fd.get()), self.base, self.count, self.flags, self.timeout, 0]
    }
    pub fn count(self) -> u64 {
        self.count.min(MAX_MESSAGES)
    }
    pub fn slot(self, index: u64, stride: u64) -> Msg {
        Msg { fd: self.fd, flags: self.flags, at: self.base.saturating_add(index.saturating_mul(stride)) }
    }
}

pub struct Header {
    pub name: Option<(u64, u64)>,
    pub iov: u64,
    pub count: u64,
    pub control: Buffer,
}

impl Header {
    // Both ABIs supply a widened header. The name length remains a signed int.
    pub fn parse(bytes: &[u8; 56]) -> Result<Self, Errno> {
        let [name, len, iov, count, control, room, _]: [[u8; 8]; 7] = bytes.as_chunks::<8>().0.try_into().map_err(|_| Errno::EFAULT)?;
        let (name, len) = (u64::from_le_bytes(name), int(u64::from_le_bytes(len)));
        if name != 0 && len < 0 {
            return Err(Errno::EINVAL);
        }
        let count = u64::from_le_bytes(count);
        if count > MAX_MESSAGES {
            return Err(Errno::EMSGSIZE);
        }
        Ok(Self {
            name: (name != 0 && len != 0).then_some((name, u64::from(len.cast_unsigned()))),
            iov: u64::from_le_bytes(iov),
            count,
            control: Buffer { addr: u64::from_le_bytes(control), len: u64::from_le_bytes(room) },
        })
    }

    pub fn output_name(bytes: &[u8; 16]) -> (u64, u64) {
        let (name, len) = bytes.split_at(8);
        (u64::from_le_bytes(name.try_into().unwrap_or_default()), low(u64::from_le_bytes(len.try_into().unwrap_or_default())))
    }
}

pub fn receive_flags(flags: u64) -> Result<(), Errno> {
    if flags & 1 != 0 {
        return Err(Errno::EOPNOTSUPP);
    }
    if flags & 0x2000 != 0 {
        return Err(Errno::EAGAIN);
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Stream,
    Packet,
    Datagram,
}

impl Transport {
    pub fn send_flags(self, flags: u64) -> Result<(), Errno> {
        if flags & 1 != 0 || self == Self::Datagram && flags & 0x8000 != 0 {
            return Err(Errno::EOPNOTSUPP);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn header_checks_the_name_before_the_vector() {
        let mut bytes = [255; 56];
        assert_eq!(Header::parse(&bytes).err(), Some(Errno::EINVAL));
        bytes[..8].fill(0);
        assert_eq!(Header::parse(&bytes).err(), Some(Errno::EMSGSIZE));
        bytes[24..32].fill(0);
        assert!(Header::parse(&bytes).unwrap().name.is_none());
    }

    #[test]
    fn batch_limits_only_the_slots_it_visits() {
        let v = Vector::parse([1 << 32, 2, 1 << 32 | 1100, 1 << 32 | 2, 7, 0]).unwrap();
        assert_eq!(v.count(), 1024);
        assert_eq!(v.args(), [0, 2, 1100, 2, 7, 0]);
        assert_eq!(v.slot(2, 32).at, 66);
        assert_eq!(v.slot(2, 64).at, 130);
        assert_eq!(v.slot(u64::MAX, 64).at, u64::MAX);
    }

    #[test]
    fn unsupported_flags() {
        assert_eq!(receive_flags(0x2001), Err(Errno::EOPNOTSUPP));
        assert_eq!(Transport::Stream.send_flags(0x8000), Ok(()));
        assert_eq!(Transport::Datagram.send_flags(0x8000), Err(Errno::EOPNOTSUPP));
    }
}
