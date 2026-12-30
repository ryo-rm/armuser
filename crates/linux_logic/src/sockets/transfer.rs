use super::create::descriptor;
use crate::args::{int, Args};
use crate::errno::Errno;
use crate::io::{Fd, Mode};
use crate::open::OpenFlags;

pub type Parts<'a> = &'a [(u64, u64)];

#[inline]
pub fn total(parts: Parts<'_>) -> u64 {
    parts.iter().fold(0u64, |n, p| n.saturating_add(p.1))
}

// A replay starts at the first byte beyond the prefix already transferred.
#[inline]
pub fn remaining(parts: Parts<'_>, mut skip: u64) -> impl Iterator<Item = (u64, u64)> + '_ {
    parts.iter().filter_map(move |&(base, len)| {
        let offset = skip.min(len);
        skip = skip.saturating_sub(offset);
        (offset < len).then(|| (base.saturating_add(offset), len.saturating_sub(offset)))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Pipe,
    Suppress,
}

#[derive(Clone, Copy)]
pub struct SendMode {
    pub wait: Mode,
    pub signal: Signal,
}

impl SendMode {
    #[inline]
    pub fn new(status: u32, flags: u64) -> Self {
        let wait = if status & OpenFlags::NONBLOCK.bits() != 0 || flags & 0x40 != 0 { Mode::Nonblocking } else { Mode::Blocking };
        let signal = if flags & 0x4000 != 0 { Signal::Suppress } else { Signal::Pipe };
        Self { wait, signal }
    }
}

pub struct SendTo {
    pub fd: Fd,
    pub parts: [(u64, u64); 1],
    pub flags: u64,
    pub name: Option<(u64, u64)>,
}

impl SendTo {
    #[inline]
    pub fn parse([fd, buf, count, flags, addr, len]: Args) -> Result<Self, Errno> {
        let len = u64::from(int(len).cast_unsigned());
        Ok(Self {
            fd: descriptor(fd)?,
            parts: [(buf, count)],
            flags: u64::from(int(flags).cast_unsigned()),
            name: (addr != 0 && len != 0).then_some((addr, len)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prefix_can_split_a_vector() {
        let parts = [(8, 1), (10, 0), (11, 3), (14, 1)];
        assert_eq!(total(&parts), 5);
        assert!(remaining(&parts, 2).eq([(12, 2), (14, 1)]));
        assert_eq!(remaining(&parts, 5).next(), None);
        assert_eq!(remaining(&[(u64::MAX, 2)], 1).next(), Some((u64::MAX, 1)));
    }

    #[test]
    fn sendto_reads_word_arguments_once() {
        let q = SendTo::parse([1 << 32 | 3, 7, 1 << 34, 1 << 32, 9, 1 << 32]).unwrap();
        assert_eq!(q.fd.get(), 3);
        assert_eq!(q.parts, [(7, 1 << 34)]);
        assert_eq!(q.flags, 0);
        assert!(q.name.is_none());
    }
}
