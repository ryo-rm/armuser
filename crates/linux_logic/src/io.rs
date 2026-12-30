use crate::errno::Errno;
pub use crate::integer::length as byte_count;

/// A nonnegative Linux descriptor number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Fd(u32);

impl Fd {
    #[inline]
    pub fn parse(raw: u64) -> Result<Self, Errno> {
        u32::try_from(crate::args::int(raw)).map(Self).map_err(|_| Errno::EBADF)
    }

    #[inline]
    pub fn get(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Copy)]
pub struct Buffer {
    pub addr: u64,
    pub len: u64,
}

pub struct Read {
    pub fd: Fd,
    pub dst: Buffer,
}

impl Read {
    // Access mode takes precedence over even the ABI address limit.
    #[inline]
    pub fn parse(fd: u64, addr: u64, len: u64) -> Result<Self, Errno> {
        Ok(Self { fd: Fd::parse(fd)?, dst: Buffer { addr, len } })
    }
}

/// Whether a call may wait.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Blocking,
    Nonblocking,
}
