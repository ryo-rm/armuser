use crate::args::{int, uint, Args};
use crate::errno::Errno;
use crate::signals::Signo;

pub const MODE: u32 = 3;
pub const NONBLOCK: u32 = 0o4000;
const CREATE: u32 = 0o100;
const EXCLUSIVE: u32 = 0o200;

pub struct Open {
    pub name: u64,
    pub flags: u32,
    pub attr: Option<u64>,
}

impl Open {
    pub fn parse([name, flags, _, at, ..]: Args) -> Self {
        let flags = uint(flags);
        Self { name, flags, attr: (flags & CREATE != 0 && at != 0).then_some(at) }
    }
    pub fn creating(&self) -> bool {
        self.flags & CREATE != 0
    }
    pub fn exclusive(&self) -> bool {
        self.creating() && self.flags & EXCLUSIVE != 0
    }
    pub fn status(&self) -> u32 {
        self.flags & (MODE | NONBLOCK)
    }
    pub fn invalid_mode(&self) -> bool {
        self.flags & MODE == MODE
    }
}

pub fn check_name(name: &[u8]) -> Result<(), Errno> {
    if name.is_empty() {
        return Err(Errno::ENOENT);
    }
    if name.len() > 255 {
        return Err(Errno::ENAMETOOLONG);
    }
    if name.contains(&b'/') || name == b"." || name == b".." {
        return Err(Errno::EACCES);
    }
    Ok(())
}

pub struct Capacity {
    pub messages: u64,
    pub size: u64,
}
impl Capacity {
    // Defaults and hard limits for a caller allowed to exceed the soft limits.
    pub fn parse(attr: Option<Attributes>) -> Result<Self, Errno> {
        let (messages, size) = attr.map_or((10, 8192), |a| (a.messages, a.size));
        if !(1..=65536).contains(&messages) || !(1..=16 << 20).contains(&size) {
            return Err(Errno::EINVAL);
        }
        Ok(Self { messages, size })
    }
    pub fn quota(&self) -> u64 {
        self.messages.saturating_mul(self.size.saturating_add(8))
    }
}

pub struct Attributes {
    pub flags: u64,
    pub messages: u64,
    pub size: u64,
    pub count: u64,
}
impl Attributes {
    pub fn read(raw: [u8; 64]) -> Self {
        let [a, b, c, d, ..] = raw.as_chunks::<8>().0 else { return Self { flags: 0, messages: 0, size: 0, count: 0 } };
        let [flags, messages, size, count] = [*a, *b, *c, *d].map(u64::from_le_bytes);
        Self { flags, messages, size, count }
    }
    pub fn bytes(self) -> [u8; 64] {
        let mut bytes = [0; 64];
        for (slot, value) in bytes.as_chunks_mut::<8>().0.iter_mut().zip([self.flags, self.messages, self.size, self.count]) {
            *slot = value.to_le_bytes();
        }
        bytes
    }
    pub fn apply(self, before: u32) -> Result<u32, Errno> {
        if self.flags & !u64::from(NONBLOCK) != 0 {
            return Err(Errno::EINVAL);
        }
        Ok((before & !NONBLOCK) | uint(self.flags))
    }
}

pub fn timeout(raw: [u8; 16]) -> Result<i64, Errno> {
    let (seconds, nanos) = raw.split_at(8);
    let ns = |bytes: &[u8]| i64::from_le_bytes(bytes.try_into().unwrap_or_default());
    let (sec, nsec) = (ns(seconds), ns(nanos));
    if sec < 0 || !(0..1_000_000_000).contains(&nsec) {
        return Err(Errno::EINVAL);
    }
    Ok(sec.saturating_mul(1_000_000_000).saturating_add(nsec))
}

pub struct Transfer<T> {
    pub fd: i32,
    pub data: u64,
    pub len: u64,
    pub priority: T,
    pub timeout: u64,
}
impl Transfer<u64> {
    pub fn receive([fd, data, len, priority, timeout, _]: Args) -> Self {
        Self { fd: int(fd), data, len, priority, timeout }
    }
}
impl Transfer<Result<u32, Errno>> {
    pub fn send([fd, data, len, prio, timeout, _]: Args) -> Self {
        let raw = uint(prio);
        let priority = (raw < 32768).then_some(raw).ok_or(Errno::EINVAL);
        Self { fd: int(fd), data, len, priority, timeout }
    }
}

pub enum Notification {
    Silent,
    Signal { signal: Option<Signo>, value: u64 },
    Thread { cookie: u64 },
}
impl Notification {
    pub fn parse(raw: [u8; 64]) -> Result<Self, Errno> {
        let (value, rest) = raw.split_at(8);
        let value = u64::from_le_bytes(value.try_into().unwrap_or_default());
        let [signo, kind, ..] = rest.as_chunks::<4>().0 else { return Err(Errno::EINVAL) };
        let signo = u64::from(u32::from_le_bytes(*signo));
        match i32::from_le_bytes(*kind) {
            0 if signo <= 64 => Ok(Self::Signal { signal: Signo::new(signo), value }),
            1 => Ok(Self::Silent),
            2 => Ok(Self::Thread { cookie: value }),
            _ => Err(Errno::EINVAL),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn priority_is_unsigned_and_lengths_are_full_width() {
        let hi = 1 << 44;
        let q = Transfer::send([hi | 3, hi, hi, hi | 7, hi, 0]);
        assert_eq!((q.fd, q.data, q.len, q.priority, q.timeout), (3, hi, hi, Ok(7), hi));
        assert_eq!(Transfer::send([0, 0, 0, 32768, 0, 0]).priority, Err(Errno::EINVAL));
    }
    #[test]
    fn name_length_precedes_slash_and_limits_are_inclusive() {
        assert_eq!(check_name(&[b'/'; 256]), Err(Errno::ENAMETOOLONG));
        let attr = Attributes { flags: 0, messages: 65536, size: 16 << 20, count: 0 };
        let bytes = attr.bytes();
        let cap = Capacity::parse(Some(Attributes::read(bytes))).unwrap();
        assert_eq!(cap.quota(), 65536 * ((16u64 << 20) + 8));
    }
}
