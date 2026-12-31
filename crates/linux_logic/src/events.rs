use crate::args::{int, uint, Args};
use crate::errno::Errno;
use crate::flags::flags;

flags! { Flags:u32 { SEMAPHORE=1, NONBLOCK=0o4000, CLOEXEC=0o2000000 } }

pub struct Event {
    pub initial: u32,
    pub flags: Flags,
}
impl Event {
    pub fn parse([init, flags, ..]: Args) -> Result<Self, Errno> {
        let flags = Flags::parse(u64::from(uint(flags))).ok_or(Errno::EINVAL)?;
        Ok(Self { initial: uint(init), flags })
    }
}

pub fn create([flags, ..]: Args) -> Result<Flags, Errno> {
    let f = Flags::parse(u64::from(uint(flags))).ok_or(Errno::EINVAL)?;
    if f.bits() & !Flags::CLOEXEC.bits() != 0 {
        return Err(Errno::EINVAL);
    }
    Ok(f)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Operation {
    Add,
    Delete,
    Modify,
}

pub const EXCLUSIVE: u32 = 1 << 28;
pub const EDGE: u32 = 1 << 31;
const WAKEUP: u32 = 1 << 29;
const WITH_EXCLUSIVE: u32 = 1 | 4 | 8 | 16 | WAKEUP | EDGE | EXCLUSIVE;

pub struct Control {
    pub epfd: i32,
    pub fd: i32,
    pub event: Option<u64>,
    // Linux reads the event and checks both descriptors before reporting an invalid operation.
    pub operation: Result<Operation, Errno>,
}
impl Control {
    pub fn parse([epfd, op, fd, event, ..]: Args) -> Self {
        let operation = match int(op) {
            1 => Ok(Operation::Add),
            2 => Ok(Operation::Delete),
            3 => Ok(Operation::Modify),
            _ => Err(Errno::EINVAL),
        };
        Self { epfd: int(epfd), fd: int(fd), event: (operation != Ok(Operation::Delete)).then_some(event), operation }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Interest {
    pub events: u32,
    pub data: u64,
}
impl Interest {
    pub fn read(raw: [u8; 16]) -> Self {
        let (events, rest) = raw.split_at(4);
        let data = rest.last_chunk::<8>().copied().unwrap_or_default();
        Self { events: u32::from_le_bytes(events.try_into().unwrap_or_default()), data: u64::from_le_bytes(data) }
    }
    pub fn validate(self, op: Operation) -> Result<(), Errno> {
        if self.events & EXCLUSIVE != 0 && (op == Operation::Modify || self.events & !WITH_EXCLUSIVE != 0) {
            return Err(Errno::EINVAL);
        }
        Ok(())
    }
}

pub const EVENT_SIZE: u64 = 16;
pub enum Timeout {
    Milliseconds(i32),
    Timespec(u64),
}
pub struct Wait {
    pub epfd: i32,
    pub events: u64,
    pub timeout: Timeout,
    pub mask: u64,
    pub mask_size: u64,
    // The timeout and signal mask take precedence over an invalid event count.
    pub bytes: Result<u64, Errno>,
}
impl Wait {
    // Prefetch uses the full low word even when the handler will reject the count.
    pub fn buffer([_, events, max, ..]: Args) -> (u64, u64) {
        (events, u64::from(uint(max)).saturating_mul(EVENT_SIZE))
    }

    pub fn millis(args: Args) -> Self {
        Self::parse(args, |t| Timeout::Milliseconds(int(t)))
    }
    pub fn timespec(args: Args) -> Self {
        Self::parse(args, Timeout::Timespec)
    }
    fn parse(args @ [epfd, _, _, timeout, mask, mask_size]: Args, read: impl FnOnce(u64) -> Timeout) -> Self {
        let (events, length) = Self::buffer(args);
        let bytes = (length != 0 && i32::try_from(length).is_ok()).then_some(length).ok_or(Errno::EINVAL);
        Self { epfd: int(epfd), events, bytes, timeout: read(timeout), mask, mask_size }
    }
}

pub struct Select {
    pub count: usize,
    pub sets: [u64; 3],
    pub timeout: u64,
    pub mask: u64,
}
impl Select {
    pub fn parse([n, r, w, x, timeout, mask]: Args) -> Result<Self, Errno> {
        let count = usize::try_from(int(n)).map_err(|_| Errno::EINVAL)?.min(1024);
        Ok(Self { count, sets: [r, w, x], timeout, mask })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ints_keep_their_low_words_and_addresses_keep_both() {
        let hi = 1 << 42;
        let q = Control::parse([hi | 7, hi | 2, hi | 8, hi, 0, 0]);
        assert_eq!((q.epfd, q.fd, q.event, q.operation), (7, 8, None, Ok(Operation::Delete)));
        let q = Wait::timespec([hi | 7, hi, hi | 2, hi, hi, hi]);
        assert_eq!((q.epfd, q.events, q.bytes, q.mask, q.mask_size), (7, hi, Ok(32), hi, hi));
        assert!(matches!(q.timeout,Timeout::Timespec(t) if t==hi));
        assert_eq!(Event::parse([hi | 4, hi | 1, 0, 0, 0, 0]).unwrap().initial, 4);
        assert_eq!(create([hi | 1, 0, 0, 0, 0, 0]), Err(Errno::EINVAL));
    }
    #[test]
    fn prefetch_and_wait_use_the_same_low_word() {
        let args = [1 << 32, u64::MAX, 1 << 32 | 64, 1 << 36, 0, 8];
        let q = Wait::timespec(args);
        assert_eq!(q.epfd, 0);
        assert_eq!(q.bytes, Ok(1024));
        assert!(matches!(q.timeout, Timeout::Timespec(t) if t == 1 << 36));
        assert_eq!(q.events, u64::MAX);
        assert_eq!(Wait::buffer(args), (u64::MAX, 1024));
    }

    #[test]
    fn max_events_is_bounded_in_bytes() {
        for n in [0, 1 << 27, u64::MAX] {
            assert_eq!(Wait::millis([0, 0, n, 0, 0, 0]).bytes, Err(Errno::EINVAL));
        }
        assert_eq!(Wait::millis([0, 0, (1 << 27) - 1, 0, 0, 0]).bytes, Ok(0x7fff_fff0));
    }
}
