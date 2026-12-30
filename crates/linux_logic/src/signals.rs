use crate::args::{int, uint, Args};
use crate::errno::Errno;
use core::num::NonZeroU8;

/// A Linux signal number in 1..=64. Zero is a permission probe, never a pending signal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Signo(NonZeroU8);

impl Signo {
    #[inline]
    pub fn new(raw: u64) -> Option<Self> {
        if raw > 64 {
            return None;
        }
        NonZeroU8::new(u8::try_from(raw).ok()?).map(Self)
    }

    #[inline]
    pub fn raw(self) -> u32 {
        u32::from(self.0.get())
    }

    #[inline]
    pub fn number(self) -> u64 {
        u64::from(self.0.get())
    }

    #[inline]
    pub fn index(self) -> usize {
        usize::from(self.0.get())
    }

    #[inline]
    pub fn bit(self) -> u64 {
        1 << self.0.get().abs_diff(1)
    }
}

const UNBLOCKABLE: u64 = (1 << 8) | (1 << 18);

/// SIGKILL and SIGSTOP cannot be blocked or waited for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Mask(u64);

impl Mask {
    #[inline]
    pub fn new(set: u64) -> Self {
        Self(set & !UNBLOCKABLE)
    }

    #[inline]
    pub fn bits(self) -> u64 {
        self.0
    }
}

#[inline]
pub fn check_size(size: u64) -> Result<(), Errno> {
    if size == 8 {
        Ok(())
    } else {
        Err(Errno::EINVAL)
    }
}

pub const ACTION_FLAGS: &[(&str, u64)] = &[
    ("SA_NOCLDSTOP", 1),
    ("SA_NOCLDWAIT", 2),
    ("SA_SIGINFO", 4),
    ("SA_RESTORER", 0x0400_0000),
    ("SA_ONSTACK", 0x0800_0000),
    ("SA_RESTART", 0x1000_0000),
    ("SA_NODEFER", 0x4000_0000),
    ("SA_RESETHAND", 0x8000_0000),
];

pub struct Action {
    pub sig: Signo,
    pub new: u64,
    pub old: u64,
}

impl Action {
    #[inline]
    pub fn parse([sig, new, old, size, ..]: Args) -> Result<Self, Errno> {
        check_size(size)?;
        Ok(Self { sig: Signo::new(u64::from(uint(sig))).ok_or(Errno::EINVAL)?, new, old })
    }

    // Even an uncatchable signal first requires a readable action. Unknown flags are cleared on readback.
    #[inline]
    pub fn checked(&self, mut bytes: [u8; 32]) -> Result<[u8; 32], Errno> {
        if self.sig.bit() & UNBLOCKABLE != 0 {
            return Err(Errno::EINVAL);
        }
        let flags = bytes.as_chunks_mut::<8>().0.get_mut(1).ok_or(Errno::EINVAL)?;
        let known = ACTION_FLAGS.iter().fold(0, |mask, (_, bit)| mask | bit);
        *flags = (u64::from_le_bytes(*flags) & known).to_le_bytes();
        Ok(bytes)
    }
}

#[derive(Clone, Copy)]
enum Change {
    Block,
    Unblock,
    Replace,
}

pub struct MaskChange {
    // A bad operation matters only after reading a non-null set.
    change: Option<Change>,
    pub set: u64,
    pub old: u64,
}

impl MaskChange {
    #[inline]
    pub fn parse([how, set, old, size, ..]: Args) -> Result<Self, Errno> {
        check_size(size)?;
        let change = match int(how) {
            0 => Some(Change::Block),
            1 => Some(Change::Unblock),
            2 => Some(Change::Replace),
            _ => None,
        };
        Ok(Self { change, set, old })
    }

    #[inline]
    pub fn update(&self, current: u64, set: u64) -> Result<Mask, Errno> {
        Ok(Mask::new(match self.change.ok_or(Errno::EINVAL)? {
            Change::Block => current | set,
            Change::Unblock => current & !set,
            Change::Replace => set,
        }))
    }
}

pub struct Pending {
    pub set: u64,
    pub len: usize,
}

impl Pending {
    #[inline]
    pub fn parse([set, size, ..]: Args) -> Result<Self, Errno> {
        if size > 8 {
            return Err(Errno::EINVAL);
        }
        Ok(Self { set, len: usize::try_from(size).map_err(|_| Errno::EINVAL)? })
    }
}

pub struct TimedWait {
    pub set: u64,
    pub info: u64,
    pub timeout: u64,
}

impl TimedWait {
    #[inline]
    pub fn parse([set, info, timeout, size, ..]: Args) -> Result<Self, Errno> {
        check_size(size)?;
        Ok(Self { set, info, timeout })
    }
}

pub mod info;
pub mod outside;
pub mod queue;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Generation {
    Kill,
    Continue,
    Stop,
    Ordinary,
}

impl Signo {
    #[inline]
    pub fn generation(self) -> Generation {
        match self.0.get() {
            9 => Generation::Kill,
            18 => Generation::Continue,
            19..=22 => Generation::Stop,
            _ => Generation::Ordinary,
        }
    }

    // The caller's signals precede shared signals. Within either set take a fault first, then the lowest number.
    #[inline]
    pub fn first(among: u64) -> Option<Self> {
        const SYNCHRONOUS: u64 = 1 << 3 | 1 << 4 | 1 << 6 | 1 << 7 | 1 << 10 | 1 << 30;
        let faults = among & SYNCHRONOUS;
        let first = if faults != 0 { faults } else { among };
        let selected = core::num::NonZeroU64::new(first)?;
        let bit = u8::try_from(selected.trailing_zeros()).ok()?;
        NonZeroU8::new(bit.checked_add(1)?).map(Self)
    }
}

crate::flags::flags! { SignalFlags: u32 { NONBLOCK=0o4000, CLOEXEC=0o2000000 } }

pub enum Descriptor {
    New,
    Existing(crate::io::Fd),
}

pub struct SignalFile {
    pub set: u64,
    pub flags: Result<SignalFlags, Errno>,
    pub fd: Result<Descriptor, Errno>,
}

impl SignalFile {
    // Size, readable mask, flags and descriptor are checked in that order.
    #[inline]
    pub fn parse([fd, set, size, flags, ..]: Args) -> Result<Self, Errno> {
        check_size(size)?;
        let fd = if int(fd) == -1 { Ok(Descriptor::New) } else { crate::io::Fd::parse(fd).map(Descriptor::Existing) };
        Ok(Self { set, flags: SignalFlags::parse(u64::from(uint(flags))).ok_or(Errno::EINVAL), fd })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_narrows_the_signal_but_not_the_mask_size() {
        assert_eq!(Action::parse([0x1_0000_0001, 0, 0, 8, 0, 0]).unwrap().sig.raw(), 1);
        for sig in [0, 65, 0x1_0000_0001, u64::MAX] {
            assert!(Signo::new(sig).is_none());
        }
        assert_eq!(Signo::new(64).unwrap().bit(), 1 << 63);
        assert_eq!(check_size(0x1_0000_0008), Err(Errno::EINVAL));
        assert!(Pending::parse([0, 0, 0, 0, 0, 0]).is_ok());
        assert!(Pending::parse([0, 9, 0, 0, 0, 0]).is_err());
    }

    #[test]
    fn each_operation_excludes_kill_and_stop() {
        for (how, expected) in [(0, 7), (1, 2), (2, 5)] {
            let q = MaskChange::parse([how, 1, 0, 8, 0, 0]).unwrap();
            assert_eq!(q.update(3 | UNBLOCKABLE, 5 | UNBLOCKABLE).unwrap().bits(), expected);
        }
    }
}
