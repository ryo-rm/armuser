use crate::args::{int, uint, Args};
use crate::errno::Errno;
use crate::io::{Buffer, Fd};

#[derive(Clone, Copy)]
pub struct At {
    pub dir: i64,
    pub path: u64,
}

impl At {
    // A directory argument is ignored on absolute paths. The walk checks it on relative paths.
    #[inline]
    pub fn new(dir: u64, path: u64) -> Self {
        Self { dir: i64::from(int(dir)), path }
    }
}

pub struct Pair {
    pub from: At,
    pub to: At,
    pub flags: u64,
}

impl Pair {
    pub fn rename([a, b, c, d, flags, ..]: Args) -> Result<Self, Errno> {
        let flags = u64::from(uint(flags));
        if flags & !7 != 0 || flags & 2 != 0 && flags & 5 != 0 {
            return Err(Errno::EINVAL);
        }
        Ok(Self { from: At::new(a, b), to: At::new(c, d), flags })
    }
    pub fn link([a, b, c, d, flags, ..]: Args) -> Result<Self, Errno> {
        let flags = u64::from(uint(flags));
        if flags & !(0x400 | 0x1000) != 0 {
            return Err(Errno::EINVAL);
        }
        Ok(Self { from: At::new(a, b), to: At::new(c, d), flags })
    }
}

pub enum AttributeAt {
    File,
    Link,
    Descriptor,
}

pub enum AttributeTarget {
    Path { addr: u64, follow: bool },
    Descriptor(Fd),
}

impl AttributeAt {
    pub fn target(self, raw: u64) -> Result<AttributeTarget, Errno> {
        match self {
            Self::Descriptor => Fd::parse(raw).map(AttributeTarget::Descriptor),
            Self::File | Self::Link => Ok(AttributeTarget::Path { addr: raw, follow: matches!(self, Self::File) }),
        }
    }
}

pub struct SetAttribute {
    pub name: u64,
    pub value: Result<Buffer, Errno>,
    pub target: Result<AttributeTarget, Errno>,
}

impl SetAttribute {
    // The kernel checks flags, copies the name and value, then looks up the target.
    pub fn parse(at: AttributeAt, [raw, name, addr, len, flags, ..]: Args) -> Result<Self, Errno> {
        if int(flags) & !3 != 0 {
            return Err(Errno::EINVAL);
        }
        let value = (len <= 65536).then_some(Buffer { addr, len }).ok_or(Errno::E2BIG);
        Ok(Self { name, value, target: at.target(raw) })
    }
}

pub struct Owner {
    pub uid: u32,
    pub gid: u32,
}

impl Owner {
    pub fn new(uid: u64, gid: u64) -> Self {
        Self { uid: uint(uid), gid: uint(gid) }
    }
}

pub struct ChangeOwner {
    pub at: At,
    pub owner: Owner,
    pub flags: u64,
}

impl ChangeOwner {
    pub fn parse([dir, path, uid, gid, flags, ..]: Args) -> Result<Self, Errno> {
        let flags = u64::from(uint(flags));
        if flags & !(0x100 | 0x1000) != 0 {
            return Err(Errno::EINVAL);
        }
        Ok(Self { at: At::new(dir, path), owner: Owner::new(uid, gid), flags })
    }
}

pub struct ReadLink {
    pub at: At,
    pub dst: Buffer,
}

impl ReadLink {
    pub fn parse([dir, path, addr, len, ..]: Args) -> Result<Self, Errno> {
        let len = u64::try_from(int(len)).map_err(|_| Errno::EINVAL)?;
        if len == 0 {
            return Err(Errno::EINVAL);
        }
        Ok(Self { at: At::new(dir, path), dst: Buffer { addr, len } })
    }
}

pub struct Access {
    pub at: At,
    pub mode: u64,
    pub flags: u64,
}

impl Access {
    pub fn parse([dir, path, mode, flags, ..]: Args) -> Result<Self, Errno> {
        let mode = u64::from(uint(mode));
        let flags = u64::from(uint(flags));
        if mode & !7 != 0 {
            return Err(Errno::EINVAL);
        }
        Ok(Self { at: At::new(dir, path), mode, flags })
    }
}

pub struct Statx {
    pub at: At,
    pub flags: u64,
    pub mask: u64,
    pub buf: u64,
}

impl Statx {
    pub fn parse([dir, path, flags, mask, buf, ..]: Args) -> Result<Self, Errno> {
        let flags = u64::from(uint(flags));
        let mask = u64::from(uint(mask));
        let sync = 0x6000;
        if flags & !(0x100 | 0x800 | 0x1000 | sync) != 0 || flags & sync == sync || mask & 0x8000_0000 != 0 {
            return Err(Errno::EINVAL);
        }
        Ok(Self { at: At::new(dir, path), flags, mask, buf })
    }
}

pub struct Directory {
    pub fd: Fd,
    pub addr: u64,
    pub count: u32,
}

impl Directory {
    #[inline]
    pub fn parse([fd, addr, count, ..]: Args) -> Result<Self, Errno> {
        Ok(Self { fd: Fd::parse(fd)?, addr, count: uint(count) })
    }
}

pub fn length(raw: u64) -> Result<i64, Errno> {
    i64::try_from(raw).map_err(|_| Errno::EINVAL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_length_is_a_positive_int() {
        for len in [0, 1 << 32, 0x8000_0000, u64::MAX] {
            assert!(matches!(ReadLink::parse([0, 0, 0, len, 0, 0]), Err(Errno::EINVAL)));
        }
        assert_eq!(ReadLink::parse([0, 0, 0, (1 << 32) | 1, 0, 0]).unwrap().dst.len, 1);
    }

    #[test]
    fn rename_and_link_take_word_flags() {
        let args = [u64::MAX, 1, 2, 3, 1 << 32, 0];
        let q = Pair::rename(args).unwrap();
        assert_eq!((q.from.dir, q.flags), (-1, 0));
        assert_eq!(Pair::link(args).unwrap().flags, 0);
        assert!(matches!(Pair::rename([0, 0, 0, 0, 3, 0]), Err(Errno::EINVAL)));
    }
}
