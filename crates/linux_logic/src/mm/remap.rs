use crate::addr::{PageAddr, PageRange, PAGE};
use crate::args::Args;
use crate::errno::Errno;

pub const MREMAP_MAYMOVE: u64 = 1;
pub const MREMAP_FIXED: u64 = 2;
pub const MREMAP_DONTUNMAP: u64 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    InPlace,
    Anywhere { hint: u64 },
    At(PageRange),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Unmap,
    Keep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Remap {
    pub range: PageRange,
    pub new_len: u64,
    pub place: Place,
    pub source: Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Duplicate(PageRange),
    Resize(Remap),
}

impl Remap {
    #[inline]
    pub fn parse([addr, old, new, flags, target, _]: Args, limit: u64) -> Result<Request, Errno> {
        let start = PageAddr::new(addr).ok_or(Errno::EINVAL)?;
        if old > limit || new == 0 || new > limit {
            return Err(Errno::EINVAL);
        }
        let old = old.checked_next_multiple_of(PAGE).ok_or(Errno::EINVAL)?;
        let new_len = new.checked_next_multiple_of(PAGE).ok_or(Errno::EINVAL)?;
        let source = if flags & MREMAP_DONTUNMAP == 0 {
            Source::Unmap
        } else if old == new_len {
            Source::Keep
        } else {
            return Err(Errno::EINVAL);
        };
        const MOVE_KEEP: u64 = MREMAP_MAYMOVE | MREMAP_DONTUNMAP;
        const FIXED: u64 = MREMAP_MAYMOVE | MREMAP_FIXED;
        const FIXED_KEEP: u64 = FIXED | MREMAP_DONTUNMAP;
        let place = match flags {
            0 => Place::InPlace,
            MREMAP_MAYMOVE | MOVE_KEEP => Place::Anywhere { hint: target },
            FIXED | FIXED_KEEP => {
                let at = PageAddr::new(target).ok_or(Errno::EINVAL)?;
                let dest = PageRange::of_bytes(at, new_len).map_err(|_| Errno::EINVAL)?;
                if dest.hi().get() > limit || (target < addr.saturating_add(old) && addr < dest.hi().get()) {
                    return Err(Errno::EINVAL);
                }
                Place::At(dest)
            }
            _ => return Err(Errno::EINVAL),
        };
        let range = PageRange::of_bytes(start, old.max(PAGE)).map_err(|_| Errno::EFAULT)?;
        if range.hi().get() > limit {
            return Err(Errno::EFAULT);
        }
        if old == 0 {
            return Ok(Request::Duplicate(range));
        }
        Ok(Request::Resize(Self { range, new_len, place, source }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TOP: u64 = 1 << 48;

    #[test]
    fn fixed_target_checks_precede_source_faults() {
        for flags in [2, 4, 6, 8, 1 << 32] {
            assert_eq!(Remap::parse([TOP, PAGE, PAGE, flags, 0, 0], TOP), Err(Errno::EINVAL));
        }
        for target in [1, TOP, u64::MAX] {
            assert_eq!(Remap::parse([TOP, 1, 1, 3, target, 0], TOP), Err(Errno::EINVAL));
        }
        assert_eq!(Remap::parse([TOP, 1, 1, 3, 0, 0], TOP), Err(Errno::EFAULT));
        assert_eq!(Remap::parse([PAGE, 1, 1, 3, PAGE, 0], TOP), Err(Errno::EINVAL));
    }

    #[test]
    fn keep_compares_rounded_lengths() {
        assert_eq!(Remap::parse([0, 1, PAGE + 1, 5, 0, 0], TOP), Err(Errno::EINVAL));
        let parsed = Remap::parse([0, 1, PAGE, 5, 42, 0], TOP);
        assert!(matches!(parsed, Ok(Request::Resize(Remap { place: Place::Anywhere { hint: 42 }, source: Source::Keep, .. }))));
        assert!(matches!(Remap::parse([0, 0, 1, 1, 0, 0], TOP), Ok(Request::Duplicate(_))));
    }
}
