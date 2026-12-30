use super::Prot;
use crate::addr::{PageAddr, PageRange, PAGE};
use crate::args::Args;
use crate::errno::Errno;
use crate::io::Fd;

pub const MAP_SHARED: u64 = 1;
pub const MAP_PRIVATE: u64 = 2;
pub const MAP_FIXED: u64 = 0x10;
pub const MAP_FIXED_NOREPLACE: u64 = 0x10_0000;
pub const MAP_ANONYMOUS: u64 = 0x20;
pub const MAP_DENYWRITE: u64 = 0x800;
pub const MAP_GROWSDOWN: u64 = 0x100;
pub const MAP_NORESERVE: u64 = 0x4000;
const MAP_HUGETLB: u64 = 0x4_0000;
const MAP_HUGE_SHIFT: u32 = 26;
const MAP_KNOWN: u64 = 0x3f << 26 | 0x17_f933;
pub const USER_SPACE: u64 = 1 << 52;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Address {
    Hint(u64),
    Replace(PageRange),
    Vacant(PageRange),
}

impl Address {
    #[inline]
    pub fn parse(addr: u64, len: u64, flags: u64, limit: u64) -> Result<Self, Errno> {
        if flags & (MAP_FIXED | MAP_FIXED_NOREPLACE) == 0 {
            return Ok(Self::Hint(addr));
        }
        let lo = PageAddr::new(addr).ok_or(Errno::EINVAL)?;
        let range = PageRange::of_bytes(lo, len).map_err(|_| Errno::ENOMEM)?;
        if range.hi().get() > limit {
            return Err(Errno::ENOMEM);
        }
        Ok(if flags & MAP_FIXED_NOREPLACE == 0 { Self::Replace(range) } else { Self::Vacant(range) })
    }

    pub fn addr(self) -> u64 {
        match self {
            Self::Hint(addr) => addr,
            Self::Replace(range) | Self::Vacant(range) => range.lo().get(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Map {
    pub address: Address,
    pub len: u64,
    pub prot: Prot,
    pub offset: u64,
    pub shared: bool,
    pub grows: bool,
    // Descriptor-specific mappings receive the original byte count and ignored bits.
    pub bytes: u64,
    pub raw_prot: u64,
    pub flags: u64,
}

impl Map {
    #[inline]
    pub fn parse<F>(
        [addr, bytes, raw_prot, flags, fd, offset]: Args,
        limit: u64,
        lookup: impl FnOnce(Fd) -> Option<F>,
    ) -> Result<(Self, Option<F>), Errno> {
        if !offset.is_multiple_of(PAGE) {
            return Err(Errno::EINVAL);
        }
        // A bad descriptor takes precedence over the mapping type and length.
        let file = if flags & MAP_ANONYMOUS == 0 { Some(lookup(Fd::parse(fd)?).ok_or(Errno::EBADF)?) } else { None };
        let shared = match flags & (MAP_PRIVATE | MAP_SHARED) {
            MAP_PRIVATE => false,
            MAP_SHARED => true,
            3 if file.is_none() => return Err(Errno::EINVAL),
            3 if flags & !MAP_KNOWN != 0 => return Err(Errno::EOPNOTSUPP),
            3 => true,
            _ => return Err(Errno::EINVAL),
        };
        let grows = flags & MAP_GROWSDOWN != 0;
        if bytes == 0 || grows && shared {
            return Err(Errno::EINVAL);
        }
        if flags & MAP_HUGETLB != 0 {
            return Err(huge_page_error(addr, bytes, flags));
        }
        let len = map_len(bytes)?;
        let address = Address::parse(addr, len, flags, limit)?;
        let prot = Prot::parse(raw_prot & 7).ok_or(Errno::EINVAL)?;
        Ok((Self { address, len, prot, offset, shared, grows, bytes, raw_prot, flags }, file))
    }
}

#[inline]
pub fn map_len(bytes: u64) -> Result<u64, Errno> {
    if bytes == 0 || bytes > USER_SPACE {
        return Err(Errno::ENOMEM);
    }
    bytes.checked_next_multiple_of(PAGE).ok_or(Errno::ENOMEM)
}

// No huge pages are reserved. MAP_NORESERVE also returns ENOMEM here.
fn huge_page_error(addr: u64, len: u64, flags: u64) -> Errno {
    let size: u64 = match (flags >> MAP_HUGE_SHIFT) & 0x3f {
        0 | 21 => 1 << 21,
        16 => 1 << 16,
        25 => 1 << 25,
        30 => 1 << 30,
        _ => return Errno::EINVAL,
    };
    let fixed = flags & (MAP_FIXED | MAP_FIXED_NOREPLACE) != 0;
    if flags & MAP_ANONYMOUS == 0 || len.checked_add(size.saturating_sub(1)).is_none() || fixed && !addr.is_multiple_of(size) {
        return Errno::EINVAL;
    }
    Errno::ENOMEM
}

#[cfg(test)]
mod tests {
    use super::*;
    const TOP: u64 = 1 << 48;

    #[test]
    fn offset_then_descriptor_then_kind_then_length() {
        let parse = |args| Map::parse(args, TOP, |fd| (fd.get() == 1).then_some(()));
        assert_eq!(parse([0, 0, 0, 0, 2, 1]), Err(Errno::EINVAL));
        assert_eq!(parse([0, 0, 0, 0, 2, 0]), Err(Errno::EBADF));
        assert_eq!(parse([0, 0, 0, 3 | (1 << 60), 1, 0]), Err(Errno::EOPNOTSUPP));
        assert_eq!(parse([0, 0, 0, 3 | MAP_ANONYMOUS, 2, 0]), Err(Errno::EINVAL));
        let (q, _) = parse([1, 1, 11, MAP_PRIVATE | MAP_ANONYMOUS, u64::MAX, 0]).unwrap();
        assert_eq!(q.len, PAGE);
        assert_eq!(q.prot.bits(), 3);
        assert_eq!(q.address, Address::Hint(1));
    }

    #[test]
    fn huge_and_fixed() {
        let flags = MAP_HUGETLB | MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED;
        assert_eq!(Map::parse([PAGE, 1, 0, flags, 0, 0], TOP, |_| None::<()>), Err(Errno::EINVAL));
        assert_eq!(Map::parse([0, 1, 0, flags, 0, 0], TOP, |_| None::<()>), Err(Errno::ENOMEM));
        assert_eq!(Address::parse(TOP, 1, MAP_FIXED, TOP), Err(Errno::ENOMEM));
        assert_eq!(Address::parse(TOP.saturating_add(1), 1, MAP_FIXED_NOREPLACE, TOP), Err(Errno::EINVAL));
    }
}
