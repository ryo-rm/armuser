pub mod control;
pub mod files;
pub mod handles;
pub mod paths;
pub mod procfs;

use crate::args::{uint, Args};
use crate::errno::Errno;
use crate::io::Fd;

#[derive(Clone, Copy)]
pub struct Ioctl {
    pub fd: Fd,
    pub request: u64,
    pub arg: u64,
}

impl Ioctl {
    #[inline]
    pub fn parse([fd, request, arg, ..]: Args) -> Result<Self, Errno> {
        Ok(Self { fd: Fd::parse(fd)?, request: u64::from(uint(request)), arg })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_argument_is_full_width() {
        let high = 1 << 32;
        let call = Ioctl::parse([1, high | 42, high, 0, 0, 0]).unwrap();
        assert_eq!((call.request, call.arg), (42, high));
        assert_eq!(Ioctl::parse([high, 42, 0, 0, 0, 0]).unwrap().fd.get(), 0);
    }
}
