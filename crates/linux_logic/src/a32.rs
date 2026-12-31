//! ARM EABI registers in the argument order used by the shared request parsers.
use crate::addr::PAGE;
use crate::args::{int, uint, Args};
use crate::errno::Errno;

// Each tuple gives the destination offset, source offset and field width.
macro_rules! fields {
    ($input:expr, $size:literal, $(($to:literal, $from:literal, $width:literal)),+ $(,)?) => {{
        let mut out = [0; $size];
        $(Field::<$to, $width>::write(&mut out, Field::<$from, $width>::read($input));)+
        out
    }};
}

pub mod ipc;
pub mod layout;
mod table;
pub mod time;
pub mod wire;
use table::{Order, Row, Width, CALLS};

pub const USER_TOP: u64 = 0xffff_0000;
const CWD: u64 = (-100_i64).cast_unsigned();

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layout {
    Common,
    Dup2,
    Poll,
    Time32,
    Time64,
    Iovec,
    Mremap,
    Stat64,
    Statfs64,
    SignalAction,
    Rlimit,
    Llseek,
    Seek,
    Flock,
    Cacheflush,
    SetTls,
    Id16,
    Unknown,
}

/// Retain the operation and any error until after prefetch, including across a retry.
#[derive(Clone, Copy)]
pub struct Eabi {
    source: Option<&'static Row>,
    pub layout: Layout,
    pub error: Option<Errno>,
}

impl Eabi {
    #[inline]
    pub fn name(self) -> Option<&'static str> {
        self.source.map(|r| r.operation)
    }

    #[inline]
    pub fn decode(nr: u32, regs: &[u32; 16]) -> (Self, Args) {
        let source = CALLS.binary_search_by_key(&nr, |r| r.nr).ok().and_then(|i| CALLS.get(i));
        let mut args = [0; 6];
        let Some(row) = source else {
            return (Self { source, layout: Layout::Unknown, error: None }, args);
        };
        for ((arg, &word), width) in args.iter_mut().zip(regs).zip(row.widths) {
            let raw = u64::from(word);
            *arg = match width {
                Width::Id => id16(raw),
                Width::Signed => i64::from(int(raw)).cast_unsigned(),
                Width::Unsigned => u64::from(uint(raw)),
                Width::Pointer | Width::Size | Width::Long => raw,
                Width::Offset | Width::SignedLong => i64::from(word.cast_signed()).cast_unsigned(),
            };
        }
        let mut abi = Self { source, layout: row.layout, error: None };
        abi.error = abi.arrange(row.order, &mut args).err();
        match nr {
            // Open file description locks require fcntl64.
            55 if (36..=38).contains(&args[1]) => abi.error = Some(Errno::EINVAL),
            // Direct IPC control commands include IPC_64.
            300 => args[2] &= !0x100,
            304 | 308 => args[1] &= !0x100,
            _ => {}
        }
        (abi, args)
    }

    #[inline]
    fn arrange(&mut self, order: Order, args: &mut Args) -> Result<(), Errno> {
        let [a, b, c, d, e, f] = *args;
        *args = match order {
            Order::Words => return Ok(()),
            Order::Fork => [17, 0, 0, 0, 0, 0],
            Order::Vfork => [0x4111, 0, 0, 0, 0, 0],
            Order::EpollCreate => {
                *args = [0; 6];
                return (int(a) > 0).then_some(()).ok_or(Errno::EINVAL);
            }
            Order::Munmap => return fits(a, b).then_some(()).ok_or(Errno::EINVAL),
            Order::Mmap2 => {
                args[5] = f << 12;
                return mmap2(a, b, d, f);
            }
            Order::Statfs => {
                *args = [a, c, 0, 0, 0, 0];
                return matches!(b, 84 | 88).then_some(()).ok_or(Errno::EINVAL);
            }
            Order::Fcntl64 => {
                self.fcntl(args);
                return Ok(());
            }
            Order::Llseek => [a, pair(c, b), e, d, 0, 0],
            // preadv and pwritev take two words. EABI 64-bit scalars start on an even register.
            Order::VectorOffset => [a, b, c, pair(d, e), 0, f],
            Order::AlignedOffset => [a, b, c, pair(e, f), 0, 0],
            Order::Length => [a, pair(c, d), 0, 0, 0, 0],
            Order::ReadAhead => [a, pair(c, d), e, 0, 0, 0],
            Order::Advice => [a, pair(c, d), pair(e, f), b, 0, 0],
            Order::Allocate => [a, b, pair(c, d), pair(e, f), 0, 0],
            Order::Path(path) => path.arrange(*args),
        };
        Ok(())
    }

    fn fcntl(&mut self, args: &mut Args) {
        match uint(args[1]) {
            12..=14 => args[1] = args[1].abs_diff(7),
            36..=38 => {}
            _ => self.layout = Layout::Flock,
        }
    }
}

fn pair(lo: u64, hi: u64) -> u64 {
    lo | hi << 32
}

fn fits(addr: u64, len: u64) -> bool {
    len.checked_next_multiple_of(PAGE).and_then(|bytes| addr.checked_add(bytes)).is_some_and(|end| end <= USER_TOP)
}

fn mmap2(addr: u64, len: u64, flags: u64, pages: u64) -> Result<(), Errno> {
    if flags & 0x20 == 0 && pages.saturating_add(len.div_ceil(PAGE)) > u64::from(u32::MAX) {
        return Err(Errno::EOVERFLOW);
    }
    if flags & (0x10 | 0x100000) != 0 && !fits(addr, len) {
        return Err(Errno::ENOMEM);
    }
    Ok(())
}

impl table::Path {
    fn arrange(self, [a, b, c, d, e, _]: Args) -> Args {
        match self {
            Self::Cwd => [CWD, a, b, c, d, e],
            Self::Link => [CWD, a, CWD, b, 0, 0],
            Self::Symlink => [a, CWD, b, 0, 0, 0],
            Self::Rmdir => [CWD, a, 0x200, 0, 0, 0],
            Self::Lstat => [CWD, a, b, 0x100, 0, 0],
            Self::Lchown => [CWD, a, b, c, 0x100, 0],
        }
    }
}

// The all-ones identifier leaves the field unchanged in either width.
fn id16(id: u64) -> u64 {
    match id & 0xffff {
        0xffff => u64::from(u32::MAX),
        id => id,
    }
}

pub struct Flush {
    pub start: u64,
    pub len: u64,
}

impl Flush {
    #[inline]
    pub fn parse([start, end, flags, ..]: Args) -> Result<Self, Errno> {
        if uint(flags) != 0 {
            return Err(Errno::EINVAL);
        }
        Ok(Self { start, len: end.checked_sub(start).ok_or(Errno::EINVAL)? })
    }
}

pub fn user_buffer(addr: u64, n: u64) -> bool {
    n == 0 || addr.checked_add(n).is_some_and(|end| end <= 1 << 32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::descriptors::control::Seek;
    use crate::signals::Action;

    #[test]
    fn sorted_table_matches_eabi_numbers() {
        let facts = include_str!("../../../tests/unit/linux/arm-eabi-numbers.txt").lines().filter(|s| !s.starts_with('#'));
        assert_eq!(facts.count(), CALLS.len());
        assert!(CALLS.is_sorted_by_key(|row| row.nr));
        assert!(CALLS.iter().all(|row| row.widths.len() <= 6));
    }

    #[test]
    fn shared_requests_keep_pointers_and_offsets() {
        let mut r = [0; 16];
        r[..5].copy_from_slice(&[1, 0x8000_0000, 7, u32::MAX, 2]);
        let q = Seek::parse(Eabi::decode(140, &r).1).unwrap();
        assert_eq!((q.offset, q.whence), (i64::MIN + 7, 2));
        r[3] = 8;
        let q = Action::parse(Eabi::decode(174, &r).1).unwrap();
        assert_eq!((q.sig.raw(), q.new, q.old), (1, 0x8000_0000, 7));
    }

    #[test]
    fn mmap_page_overflow_precedes_the_fixed_address_limit() {
        let mut r = [0; 16];
        r[..6].copy_from_slice(&[0xffff_0000, 1, 0, 0x10, 3, u32::MAX]);
        let (abi, args) = Eabi::decode(192, &r);
        assert_eq!(abi.error, Some(Errno::EOVERFLOW));
        assert_eq!(args[5], 0x0fff_ffff_f000);
        r[3] |= 0x20;
        assert_eq!(Eabi::decode(192, &r).0.error, Some(Errno::ENOMEM));
        assert_eq!(Eabi::decode(91, &r).0.error, Some(Errno::EINVAL));
    }

    #[test]
    fn invalid_sizes_retain_prefetch_addresses() {
        let mut r = [0; 16];
        r[..3].copy_from_slice(&[9, 85, 0xffff_0000]);
        let (abi, args) = Eabi::decode(266, &r);
        assert_eq!(args, [9, 0xffff_0000, 0, 0, 0, 0]);
        assert_eq!(abi.error, Some(Errno::EINVAL));
        r[0] = u32::MAX;
        assert_eq!(Eabi::decode(250, &r).0.error, Some(Errno::EINVAL));
    }
}
