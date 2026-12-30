use crate::args::{int, uint, Args};
use crate::errno::Errno;
use crate::flags::flags;
use crate::signals::Signo;

const NS: i64 = 1_000_000_000;

/// A saturated alarm is still armed for gettime and restore, but cannot wake a waiter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Deadline {
    At(i64),
    #[default]
    Never,
}

impl Deadline {
    #[inline]
    pub fn new(at: i64) -> Self {
        match at {
            i64::MAX => Self::Never,
            _ => Self::At(at),
        }
    }

    #[inline]
    pub fn time(self) -> Option<i64> {
        match self {
            Self::At(at) => Some(at),
            Self::Never => None,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub enum Alarm {
    #[default]
    Off,
    Armed {
        at: i64,
        interval: i64,
        wall: Option<i64>,
    },
}

impl Alarm {
    #[inline]
    pub fn deadline(self) -> Deadline {
        match self {
            Self::Off => Deadline::Never,
            Self::Armed { at, .. } => Deadline::new(at),
        }
    }

    #[inline]
    pub fn wall(self) -> Option<i64> {
        match self {
            Self::Off => None,
            Self::Armed { wall, .. } => wall,
        }
    }

    pub fn rebase(&mut self, wall: i64, mono: i64) {
        if let Self::Armed { at, wall: Some(w), .. } = self {
            *at = mono.saturating_add(w.saturating_sub(wall));
        }
    }

    // Advance past every missed period in one observation. A negative clock reading is an error.
    #[inline]
    pub fn settle(&mut self, now: i64) -> u64 {
        let Self::Armed { at, interval, wall } = *self else { return 0 };
        if now < 0 || at == i64::MAX || at > now {
            return 0;
        }
        if interval <= 0 {
            *self = Self::Off;
            return 1;
        }
        let n = now.saturating_sub(at).checked_div(interval).unwrap_or(0).saturating_add(1);
        let advance = n.saturating_mul(interval);
        *self = Self::Armed { at: at.saturating_add(advance), interval, wall: wall.map(|w| w.saturating_add(advance)) };
        n.cast_unsigned()
    }

    pub fn spec(self, now: i64) -> [u8; 32] {
        let mut out = [0; 32];
        if let Self::Armed { at, interval, .. } = self {
            let left = at.saturating_sub(now).max(0);
            let words = [interval / NS, interval % NS, left / NS, left % NS];
            for (slot, word) in out.as_chunks_mut::<8>().0.iter_mut().zip(words) {
                *slot = word.to_le_bytes();
            }
        }
        out
    }
}

pub struct Setting {
    interval: i64,
    value: i64,
}

impl Setting {
    pub fn parse([s, ns, sec, nsec]: [i64; 4]) -> Result<Self, Errno> {
        let time = |s: i64, ns: i64| {
            if s < 0 || !(0..NS).contains(&ns) {
                return Err(Errno::EINVAL);
            }
            Ok(s.saturating_mul(NS).saturating_add(ns))
        };
        Ok(Self { interval: time(s, ns)?, value: time(sec, nsec)? })
    }

    pub fn arm<E>(self, mode: Basis, now: i64, wall: impl FnOnce() -> Result<i64, E>) -> Result<Alarm, E> {
        if self.value == 0 {
            return Ok(Alarm::Off);
        }
        let (at, wall) = match mode {
            Basis::Relative => (now.saturating_add(self.value), None),
            Basis::Realtime => (now.saturating_add(self.value.saturating_sub(wall()?)), Some(self.value)),
            Basis::Monotonic(start) => (self.value.saturating_add(start), None),
        };
        Ok(Alarm::Armed { at, interval: self.interval, wall })
    }
}

pub enum Basis {
    Relative,
    Realtime,
    Monotonic(i64),
}

flags! { CreateFlags: u32 { NONBLOCK = 0o4000, CLOEXEC = 0o2000000, } }
flags! { SetFlags: u32 { ABSOLUTE = 1, CANCEL = 2, } }

pub struct CreateFd {
    pub clock: i32,
    pub flags: CreateFlags,
}

impl CreateFd {
    pub fn parse([clock, flags, ..]: Args) -> Result<Self, Errno> {
        let clock = int(clock);
        let flags = CreateFlags::parse(u64::from(uint(flags))).ok_or(Errno::EINVAL)?;
        if !matches!(clock, 0 | 1 | 7 | 8 | 9) {
            return Err(Errno::EINVAL);
        }
        Ok(Self { clock, flags })
    }
}

pub struct Set {
    pub id: i32,
    pub flags: Result<SetFlags, Errno>,
    pub new: u64,
    pub old: u64,
}

impl Set {
    // The kernel reads the whole setting before it rejects a timerfd flag.
    pub fn descriptor([fd, flags, new, old, ..]: Args) -> Self {
        Self { id: int(fd), flags: SetFlags::parse(u64::from(uint(flags))).ok_or(Errno::EINVAL), new, old }
    }

    pub fn posix([id, flags, new, old, ..]: Args) -> Result<Self, Errno> {
        if new == 0 {
            return Err(Errno::EINVAL);
        }
        Ok(Self { id: int(id), flags: Ok(SetFlags::from_bits_truncate(uint(flags))), new, old })
    }
}

impl SetFlags {
    pub fn basis(self, clock: i32, start: i64) -> Basis {
        if !self.contains(Self::ABSOLUTE) {
            Basis::Relative
        } else if matches!(clock, 0 | 8 | 11) {
            Basis::Realtime
        } else {
            Basis::Monotonic(start)
        }
    }
}

#[derive(Clone, Copy)]
pub enum Notify {
    None,
    Signal { sig: Signo, value: u64, tid: Option<i64> },
}

impl Notify {
    pub fn parse(raw: &[u8; 64]) -> Result<Self, Errno> {
        let (value, rest) = raw.split_at(8);
        let [signo, notify, tid, ..] = rest.as_chunks::<4>().0 else { return Err(Errno::EINVAL) };
        match i32::from_le_bytes(*notify) {
            1 => Ok(Self::None),
            kind @ (0 | 2 | 4) => {
                let sig = Signo::new(u64::from(u32::from_le_bytes(*signo))).ok_or(Errno::EINVAL)?;
                let value = u64::from_le_bytes(value.try_into().map_err(|_| Errno::EINVAL)?);
                let tid = (kind == 4).then(|| i64::from(i32::from_le_bytes(*tid)));
                Ok(Self::Signal { sig, value, tid })
            }
            _ => Err(Errno::EINVAL),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missed_periods_advance_both_clocks_once() {
        let mut a = Alarm::Armed { at: 4, interval: 3, wall: Some(14) };
        assert_eq!(a.settle(10), 3);
        assert_eq!(a.settle(10), 0);
        assert_eq!(a.wall(), Some(23));
        a.rebase(20, 70);
        assert_eq!(a.deadline(), Deadline::At(73));
    }

    #[test]
    fn saturation_does_not_disarm_a_realtime_alarm() {
        let mut a = Alarm::Armed { at: i64::MAX, interval: 0, wall: Some(10) };
        assert_eq!(a.deadline(), Deadline::Never);
        assert_eq!(a.settle(i64::MAX), 0);
        a.rebase(10, 5);
        assert_eq!(a.settle(5), 1);
        assert_eq!(a.wall(), None);
        assert_eq!(a.spec(5), [0; 32]);
    }

    #[test]
    fn bad_fractions_and_negative_seconds_are_rejected_even_on_disarm() {
        for words in [[0, NS, 0, 0], [-1, 0, 0, 0], [0, 0, 0, -1], [0, 0, -1, 0]] {
            assert!(matches!(Setting::parse(words), Err(Errno::EINVAL)));
        }
    }

    #[test]
    fn descriptor_flags_and_clock_are_ints() {
        let high = 1 << 49;
        let request = CreateFd::parse([high | 7, high, 0, 0, 0, 0]).unwrap();
        assert_eq!(request.clock, 7);
        assert_eq!(request.flags.bits(), 0);
        assert!(CreateFd::parse([0, 1, 0, 0, 0, 0]).is_err());
    }
}
