use crate::args::{uint, Args};
use crate::errno::Errno;
use crate::flags::flags;

flags! { CloneFlags: u64 {
    VM = 0x100, FS = 0x200, FILES = 0x400, SIGHAND = 0x800, PIDFD = 0x1000, VFORK = 0x4000,
    THREAD = 0x10000, SYSVSEM = 0x40000, SETTLS = 0x80000, PARENT_SETTID = 0x10_0000,
    CHILD_CLEARTID = 0x20_0000, DETACHED = 0x40_0000, CHILD_SETTID = 0x100_0000, CLEAR_SIGHAND = 1 << 32,
} }

const CSIGNAL: u64 = 0xff;
const PARENT: u64 = 0x8000;
const NEWNS: u64 = 0x20000;

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Error(Errno),
    Unknown(u64),
    Process(u64),
    Thread(u64),
    SetTid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Creation {
    Fork,
    Vfork,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handlers {
    Inherit,
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notification {
    None,
    Sigchld,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Child {
    pub stack: u64,
    pub set_tid: Option<u64>,
    pub clear_tid: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fork {
    pub child: Child,
    pub creation: Creation,
    pub handlers: Handlers,
    pub notification: Notification,
    pub pidfd: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewThread {
    pub child: Child,
    pub parent_tid: Option<u64>,
    pub tls: Option<u64>,
}

/// Only a process can request a pidfd or reset handlers. A thread shares all five resources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spawn {
    Process(Fork),
    Thread(NewThread),
}

impl Spawn {
    #[inline]
    pub fn legacy([raw, stack, parent, tls, child, _]: Args) -> Result<Self, Refusal> {
        Self::parse([u64::from(uint(raw)), stack, parent, tls, child, parent])
    }

    pub fn size(size: u64) -> Result<u64, Errno> {
        match size {
            0..64 => Err(Errno::EINVAL),
            64..=4096 => Ok(size),
            _ => Err(Errno::E2BIG),
        }
    }

    pub fn clone3(bytes: &[u8]) -> Result<Self, Refusal> {
        if bytes.iter().skip(88).any(|&b| b != 0) {
            return Err(Refusal::Error(Errno::E2BIG));
        }
        let mut words = [0; 11];
        for (word, bytes) in words.iter_mut().zip(bytes.as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*bytes);
        }
        let [flags, pidfd, child, parent, signal, stack, size, tls, set_tid, count, _] = words;
        if flags >> 34 != 0
            || flags & (CSIGNAL | CloneFlags::DETACHED.bits()) != 0
            || signal > CSIGNAL
            || (stack == 0) != (size == 0)
            || flags & (CloneFlags::THREAD.bits() | PARENT) != 0 && signal != 0
        {
            return Err(Refusal::Error(Errno::EINVAL));
        }
        if count != 0 || set_tid != 0 {
            return Err(Refusal::SetTid);
        }
        let top = stack.checked_add(size).ok_or(Refusal::Error(Errno::EINVAL))?;
        Self::parse([flags | signal, top, parent, tls, child, pidfd])
    }

    fn parse([raw, stack, parent, tls, tid, fd]: Args) -> Result<Self, Refusal> {
        let bits = raw & !CSIGNAL;
        let known = CloneFlags::from_bits_truncate(bits);
        let thread = known.contains(CloneFlags::THREAD);
        let clear = known.contains(CloneFlags::CLEAR_SIGHAND);
        let pidfd = known.contains(CloneFlags::PIDFD).then_some(fd);
        let parent_tid = known.contains(CloneFlags::PARENT_SETTID).then_some(parent);
        if pidfd.is_some() && (thread || known.contains(CloneFlags::DETACHED) || pidfd == parent_tid)
            || clear && (thread || known.contains(CloneFlags::SIGHAND))
            || thread && !known.contains(CloneFlags::SIGHAND)
            || known.contains(CloneFlags::SIGHAND) && !known.contains(CloneFlags::VM)
            || known.contains(CloneFlags::FS) && bits & NEWNS != 0
        {
            return Err(Refusal::Error(Errno::EINVAL));
        }
        if known.bits() != bits {
            return Err(Refusal::Unknown(bits & !CloneFlags::CLEAR_SIGHAND.bits()));
        }
        let child = Child {
            stack,
            set_tid: known.contains(CloneFlags::CHILD_SETTID).then_some(tid),
            clear_tid: known.contains(CloneFlags::CHILD_CLEARTID).then_some(tid),
        };
        if thread {
            let shares = CloneFlags::FS.union(CloneFlags::FILES);
            if !known.contains(shares) || known.contains(CloneFlags::VFORK) {
                return Err(Refusal::Thread(raw));
            }
            let tls = known.contains(CloneFlags::SETTLS).then_some(tls);
            return Ok(Self::Thread(NewThread { child, parent_tid, tls }));
        }
        Self::process(raw, known, child, pidfd)
    }

    fn process(raw: u64, known: CloneFlags, child: Child, pidfd: Option<u64>) -> Result<Self, Refusal> {
        let optional = CloneFlags::PIDFD.union(CloneFlags::CHILD_SETTID).union(CloneFlags::CHILD_CLEARTID).union(CloneFlags::CLEAR_SIGHAND);
        let creation = match known.bits() & !optional.bits() {
            0 => Creation::Fork,
            flags if flags == CloneFlags::VM.union(CloneFlags::VFORK).bits() => Creation::Vfork,
            _ => return Err(Refusal::Process(raw)),
        };
        let notification = match raw & CSIGNAL {
            0 => Notification::None,
            17 => Notification::Sigchld,
            _ => return Err(Refusal::Process(raw)),
        };
        let handlers = if known.contains(CloneFlags::CLEAR_SIGHAND) { Handlers::Reset } else { Handlers::Inherit };
        Ok(Self::Process(Fork { child, creation, handlers, notification, pidfd }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_aliases_the_pidfd_word_and_ignores_high_bits() {
        let parse = |flags| Spawn::legacy([flags, 0, 4, 5, 6, 7]);
        assert_eq!(parse(0x101011), Err(Refusal::Error(Errno::EINVAL)));
        assert_eq!(parse(0x401011), Err(Refusal::Error(Errno::EINVAL)));
        assert_eq!(parse((1 << 32) | 17), parse(17));
        assert!(matches!(parse(0x4111), Ok(Spawn::Process(Fork { creation: Creation::Vfork, .. }))));
        assert!(matches!(parse(0x110f00), Ok(Spawn::Thread(NewThread { parent_tid: Some(4), .. }))));
    }

    #[test]
    fn invalid_thread_precedes_unimplemented_flags() {
        let parse = |flags| Spawn::legacy([flags, 0, 0, 0, 0, 0]);
        assert_eq!(parse(0x30000), Err(Refusal::Error(Errno::EINVAL)));
        assert_eq!(parse(0x30900), Err(Refusal::Unknown(0x30900)));
        assert_eq!(parse(0x10900), Err(Refusal::Thread(0x10900)));
        assert_eq!(parse(0x11f00), Err(Refusal::Error(Errno::EINVAL)));
    }

    #[test]
    fn clone3_validates_tail_before_flags_and_set_tid_before_sharing() {
        let mut bytes = [0; 89];
        bytes[88] = 1;
        bytes[0] = 1;
        assert_eq!(Spawn::clone3(&bytes), Err(Refusal::Error(Errno::E2BIG)));
        bytes[88] = 0;
        bytes[64] = 1;
        assert_eq!(Spawn::clone3(&bytes), Err(Refusal::Error(Errno::EINVAL)));
        bytes[..8].copy_from_slice(&0x1_0000_0800u64.to_le_bytes());
        assert_eq!(Spawn::clone3(&bytes), Err(Refusal::SetTid));
        bytes[64] = 0;
        assert_eq!(Spawn::clone3(&bytes), Err(Refusal::Error(Errno::EINVAL)));
    }
}
