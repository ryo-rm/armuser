#![forbid(unsafe_code)]
use super::*;
use core::cell::Cell;

impl Proc {
    fn new_special(&mut self, special: Special, flags: Flags) -> Answer {
        let mut f = File::new(self.h, -1, 2 | (flags.bits() & O_NONBLOCK));
        f.special = Some(special);
        self.install(Rc::new(f), flags.contains(Flags::CLOEXEC), 0)
    }

    pub(crate) fn eventfd2(&mut self, args: Args) -> Answer {
        let events::Event { initial, flags } = events::Event::parse(args)?;
        Self::check_arg("eventfd2", "flags", u64::from(flags.bits()))?;
        let e = EventFd { count: Cell::new(u64::from(initial)), semaphore: flags.contains(Flags::SEMAPHORE), wakes: Default::default() };
        self.new_special(Special::Event(e), flags)
    }

    pub(crate) fn epoll_create1(&mut self, args: Args) -> Answer {
        let flags = events::create(args)?;
        Self::check_arg("epoll_create1", "flags", u64::from(flags.bits()))?;
        self.new_special(Special::Epoll(Epoll::default()), flags)
    }
}

fn blocked(f: &File) -> Halt {
    if f.status.get() & O_NONBLOCK != 0 {
        Errno::EAGAIN.into()
    } else {
        Halt::RETRY
    }
}

impl EventFd {
    pub(crate) fn read(&self, p: &mut Proc, f: &File, (addr, n): (u64, u64)) -> Answer {
        if n < 8 {
            return Err(Errno::EINVAL.into());
        }
        let held = self.count.get();
        if held == 0 {
            return Err(blocked(f));
        }
        let value = if self.semaphore { 1 } else { held };
        // The read consumes the counter and wakes the writers even on a copy fault.
        self.count.set(held.abs_diff(value));
        let (reads, writes) = self.wakes.get();
        self.wakes.set((reads, writes.wrapping_add(1)));
        p.put(addr, &value.to_le_bytes()).ok_or(Errno::EFAULT)?;
        Ok(8)
    }
    pub(crate) fn write(&self, p: &Proc, f: &File, (addr, n): (u64, u64)) -> Answer {
        // The pinned kernel rejects longer buffers too.
        if n != 8 {
            return Err(Errno::EINVAL.into());
        }
        let value = p.mem.read_u64(addr).ok_or(Errno::EFAULT)?;
        if value == u64::MAX {
            return Err(Errno::EINVAL.into());
        }
        let sum = self.count.get().checked_add(value).filter(|&v| v < u64::MAX).ok_or_else(|| blocked(f))?;
        self.count.set(sum);
        let (reads, writes) = self.wakes.get();
        self.wakes.set((reads.wrapping_add(1), writes));
        Ok(8)
    }
}
