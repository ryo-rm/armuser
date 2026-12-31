use crate::args::int;
use crate::errno::Errno;
use crate::io::Fd;

pub const PATH_MAX: u64 = 4096;
pub const AT_FDCWD: i32 = -100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Directory {
    Root,
    Working,
    Descriptor(Fd),
}

/// A nonempty name, without its terminating NUL. Absolute paths ignore dirfd.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Path<'a> {
    bytes: &'a [u8],
    directory: Directory,
}

impl<'a> Path<'a> {
    pub fn parse(dirfd: u64, bytes: &'a [u8]) -> Result<Self, Errno> {
        if bytes.len() >= usize::try_from(PATH_MAX).unwrap_or(usize::MAX) {
            return Err(Errno::ENAMETOOLONG);
        }
        if bytes.contains(&0) {
            return Err(Errno::EINVAL);
        }
        let directory = match bytes.first() {
            None => return Err(Errno::ENOENT),
            Some(b'/') => Directory::Root,
            Some(_) if int(dirfd) == AT_FDCWD => Directory::Working,
            Some(_) => Directory::Descriptor(Fd::parse(dirfd)?),
        };
        Ok(Self { bytes, directory })
    }

    pub fn directory(self) -> Directory {
        self.directory
    }
    pub fn bytes(self) -> &'a [u8] {
        self.bytes
    }

    pub fn goes_up(self) -> bool {
        self.bytes.split(|&c| c == b'/').find(|p| !p.is_empty() && *p != b".") == Some(b"..")
    }
}
// How a guest path ends (path_resolution(7)): in a name, in a slash after a name (which asks for a directory), in "." or "..", or at the root.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tail {
    Name,
    Slash,
    Dot,
    DotDot,
    Root,
}
pub fn tail_of(rel: &[u8]) -> Tail {
    let kept = rel.iter().rposition(|&c| c != b'/').map_or(0, |i| i.saturating_add(1));
    let Some(trimmed) = rel.get(..kept) else { return Tail::Name };
    if trimmed.is_empty() {
        return Tail::Root;
    }
    match trimmed.rsplit(|&c| c == b'/').next() {
        Some(b".") => Tail::Dot,
        Some(b"..") => Tail::DotDot,
        _ if kept < rel.len() => Tail::Slash,
        _ => Tail::Name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_name_before_directory() {
        assert_eq!(Path::parse(u64::MAX, b""), Err(Errno::ENOENT));
        assert_eq!(Path::parse(u64::MAX, &[1; 4096]), Err(Errno::ENAMETOOLONG));
        assert_eq!(Path::parse(0, b"a\0b"), Err(Errno::EINVAL));
        assert_eq!(Path::parse(u64::MAX, b"/a").unwrap().directory(), Directory::Root);
        assert_eq!(Path::parse(u64::MAX, b"a"), Err(Errno::EBADF));
        assert_eq!(Path::parse(1 << 32, b"a").unwrap().directory(), Directory::Descriptor(Fd::parse(0).unwrap()));
        assert_eq!(Path::parse(0xffff_ff9c, b"./../a").unwrap().directory(), Directory::Working);
    }

    #[test]
    fn final_dot_takes_precedence_over_trailing_slashes() {
        assert_eq!(tail_of(b"//"), Tail::Root);
        assert_eq!(tail_of(b"a/."), Tail::Dot);
        assert_eq!(tail_of(b"a/..//"), Tail::DotDot);
        assert_eq!(tail_of(b"a//"), Tail::Slash);
        assert_eq!(tail_of(b"a"), Tail::Name);
    }
}
