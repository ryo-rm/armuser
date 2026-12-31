use crate::args::{uint, Args, CInt, CUInt};
use crate::errno::Errno;
use crate::io::{Buffer, Fd};
use crate::open::OpenFlags;

pub struct Dup {
    pub from: Fd,
    pub to: Fd,
    pub flags: OpenFlags,
}

impl Dup {
    #[inline]
    pub fn parse([from, to, flags, ..]: Args) -> Result<Self, Errno> {
        let flags = uint(flags);
        if flags & !OpenFlags::CLOEXEC.bits() != 0 || uint(from) == uint(to) {
            return Err(Errno::EINVAL);
        }
        let flags = OpenFlags::from_bits_truncate(flags);
        Ok(Self { from: Fd::parse(from)?, to: Fd::parse(to)?, flags })
    }
}

pub struct CloseRange {
    pub first: u32,
    pub last: u32,
    pub flags: u32,
}

impl CloseRange {
    pub fn parse([first, last, flags, ..]: Args) -> Result<Self, Errno> {
        let first = uint(first);
        let last = uint(last);
        let flags = uint(flags);
        if flags & !6 != 0 || first > last {
            return Err(Errno::EINVAL);
        }
        Ok(Self { first, last, flags })
    }
}

pub struct Advice {
    pub fd: Fd,
    pub hint: Result<(), Errno>,
}

impl Advice {
    pub fn parse([fd, _, len, advice, ..]: Args) -> Result<Self, Errno> {
        let hint = (uint(advice) <= 5 && len.cast_signed() >= 0).then_some(()).ok_or(Errno::EINVAL);
        Ok(Self { fd: Fd::parse(fd)?, hint })
    }
}

pub struct Pipe {
    pub addr: u64,
    pub flags: OpenFlags,
}

impl Pipe {
    pub fn parse([addr, flags, ..]: Args) -> Result<Self, Errno> {
        let flags = uint(flags);
        let known = OpenFlags::NONBLOCK.union(OpenFlags::CLOEXEC).union(OpenFlags::EXCL).union(OpenFlags::DIRECT);
        if flags & !known.bits() != 0 {
            return Err(Errno::EINVAL);
        }
        Ok(Self { addr, flags: OpenFlags::from_bits_truncate(flags) })
    }
}

pub struct Seek {
    pub fd: Fd,
    pub offset: i64,
    pub whence: u32,
}

impl Seek {
    // Whether the descriptor has a position is checked by the file layer.
    #[inline]
    pub fn parse([fd, offset, whence, ..]: Args) -> Result<Self, Errno> {
        Ok(Self { fd: Fd::parse(fd)?, offset: offset.cast_signed(), whence: uint(whence) })
    }
}

pub struct Control {
    pub fd: Fd,
    pub command: u32,
    pub arg: u64,
}

impl Control {
    pub const GETFL: u32 = 3;

    #[inline]
    pub fn parse([fd, command, arg, ..]: Args) -> Result<Self, Errno> {
        Ok(Self { fd: Fd::parse(fd)?, command: uint(command), arg })
    }
}

pub struct Write {
    pub fd: Fd,
    pub src: Buffer,
}

impl Write {
    #[inline]
    pub fn parse(fd: u64, addr: u64, len: u64) -> Result<Self, Errno> {
        Ok(Self { fd: Fd::parse(fd)?, src: Buffer { addr, len } })
    }
}

#[derive(Clone, Copy)]
pub enum Layout {
    Bytes,
    Vectors,
}

pub struct Positioned {
    pub fd: Fd,
    pub addr: u64,
    pub count: u64,
    pub offset: i64,
}

impl Positioned {
    #[inline]
    pub fn parse([fd, addr, count, offset, ..]: Args, layout: Layout) -> Result<Self, Errno> {
        let offset = i64::try_from(offset).map_err(|_| Errno::EINVAL)?;
        let count = match layout {
            Layout::Bytes => count,
            Layout::Vectors => u64::from(uint(count)),
        };
        Ok(Self { fd: Fd::parse(fd)?, addr, count, offset })
    }
}

pub struct Vector {
    pub fd: Fd,
    pub iov: u64,
    pub count: u64,
}

impl Vector {
    #[inline]
    pub fn parse([fd, iov, count, ..]: Args) -> Result<Self, Errno> {
        Ok(Self { fd: Fd::parse(fd)?, iov, count: u64::from(uint(count)) })
    }
}

pub struct VectorAt {
    pub fd: CUInt,
    pub iov: u64,
    pub count: CUInt,
    pub offset: i64,
    pub flags: u32,
}

impl VectorAt {
    // Some flags stop before descriptor lookup. The descriptor table handles those cases together.
    pub fn parse([fd, iov, count, offset, _, flags]: Args) -> Result<Self, Errno> {
        let offset = offset.cast_signed();
        if offset < -1 {
            return Err(Errno::EINVAL);
        }
        Ok(Self { fd: fd.into(), iov, count: count.into(), offset, flags: uint(flags) })
    }
}

pub struct CopyRange {
    pub input: Fd,
    pub from: u64,
    pub output: Fd,
    pub to: u64,
    pub len: u64,
    pub flags: u32,
}

impl CopyRange {
    pub fn parse([input, from, output, to, len, flags]: Args) -> Result<Self, Errno> {
        Ok(Self { input: Fd::parse(input)?, from, output: Fd::parse(output)?, to, len, flags: uint(flags) })
    }
}

pub struct SendFile {
    pub output: CInt,
    pub input: CInt,
    pub offset: u64,
    pub count: u64,
}

impl SendFile {
    // The offset pointer must be read before either descriptor can be rejected.
    pub fn parse([output, input, offset, count, ..]: Args) -> Self {
        Self { output: output.into(), input: input.into(), offset, count }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_checks_equality_and_flags_in_the_low_word() {
        let bad = 1 << 32;
        assert!(matches!(Dup::parse([bad, bad, 0, 0, 0, 0]), Err(Errno::EINVAL)));
        assert!(matches!(Dup::parse([bad, 0, bad, 0, 0, 0]), Err(Errno::EINVAL)));
        assert_eq!(Dup::parse([bad, 1, bad, 0, 0, 0]).unwrap().from.get(), 0);
    }

    #[test]
    fn only_vector_counts_are_words() {
        let args = [0, 0, 1 << 32, 0, 0, 0];
        assert_eq!(Positioned::parse(args, Layout::Bytes).unwrap().count, 1 << 32);
        assert_eq!(Positioned::parse(args, Layout::Vectors).unwrap().count, 0);
    }

    #[test]
    fn only_vector_v2_accepts_the_current_position() {
        let args = [0, 0, 0, u64::MAX, 7, 1 << 32];
        assert!(matches!(Positioned::parse(args, Layout::Bytes), Err(Errno::EINVAL)));
        let request = VectorAt::parse(args).unwrap();
        assert_eq!((request.offset, request.flags), (-1, 0));
    }
}
