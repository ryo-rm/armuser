use super::dequeue;
use crate::answer::{Answer, Halt};
use crate::events::POLLIN;
use crate::syscall::calls::hooks::Kind;
use crate::{File, Proc, Special, Wait};
use alloc::rc::Rc;
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{Buffer, Mode};
use armuser_linux_logic::signals::{check_size, Descriptor, Mask, SignalFile, SignalFlags};
use core::cell::Cell;

const RECORD: u64 = 128;

pub(crate) struct SignalFd {
    pub(crate) mask: Cell<u64>,
}

impl SignalFd {
    // Each signal is consumed before its record is written, including the one that faults.
    fn records(&self, p: &mut Proc, dst: Buffer, mode: Mode) -> Answer {
        if dst.len < RECORD {
            return Err(Errno::EINVAL.into());
        }
        let mut done = 0u64;
        while let Some(end) = done.checked_add(RECORD).filter(|&end| end <= dst.len) {
            let Some((sig, instance)) = dequeue(p, self.mask.get()) else { break };
            let record = instance.fd_info(sig, p.uid);
            if dst.addr.checked_add(done).and_then(|addr| p.put(addr, &record)).is_none() {
                return if done == 0 { Err(Errno::EFAULT.into()) } else { Ok(done) };
            }
            done = end;
        }
        if done != 0 {
            return Ok(done);
        }
        match mode {
            Mode::Nonblocking => Err(Errno::EAGAIN.into()),
            Mode::Blocking => {
                // wait_for resets timer_wait, so register the mask after parking.
                p.wait_for(Wait::Retry, None);
                p.th.timer_wait.signals = self.mask.get();
                Ok(0)
            }
        }
    }
}

impl Kind for SignalFd {
    fn read(&self, p: &mut Proc, f: &File, buf: Buffer) -> Answer {
        let mode = if f.status.get() & SignalFlags::NONBLOCK.bits() != 0 { Mode::Nonblocking } else { Mode::Blocking };
        self.records(p, buf, mode)
    }

    fn wakes(&self, _f: &File, posted: u64) -> (u64, u64) {
        (posted, 0)
    }

    fn poll(&self, _f: &File, events: u16, pending: u64) -> u16 {
        if pending & self.mask.get() != 0 {
            events & POLLIN
        } else {
            0
        }
    }

    fn seek(&self, _p: &mut Proc, _f: &File, _offset: i64, _whence: u64) -> Answer {
        Ok(0)
    }
}

impl Proc {
    pub(crate) fn signalfd4(&mut self, args: Args) -> Answer {
        let q = SignalFile::parse(args)?;
        let mask = Mask::new(self.mem.read_u64(q.set).ok_or(Errno::EFAULT)?).bits();
        let flags = q.flags?;
        Self::check_arg("signalfd4", "flags", u64::from(flags.bits()))?;
        match q.fd? {
            Descriptor::New => {
                let mut f = File::new(self.h, -1, 2 | (flags.bits() & SignalFlags::NONBLOCK.bits()));
                f.special = Some(Special::Signal(SignalFd { mask: Cell::new(mask) }));
                self.install(Rc::new(f), flags.contains(SignalFlags::CLOEXEC), 0)
            }
            Descriptor::Existing(fd) => {
                let number = u64::from(fd.get());
                let file = self.file(number).ok_or(Errno::EBADF)?;
                let Some(Special::Signal(s)) = &file.special else { return Err(Errno::EINVAL.into()) };
                s.mask.set(mask);
                Ok(number)
            }
        }
    }

    pub(crate) fn wait_sigmask(&mut self, set: u64, size: u64) -> Result<(), Errno> {
        if set == 0 {
            return Ok(());
        }
        self.replace_sigmask(set, size)
    }

    // The replay must keep the original mask saved by the first attempt.
    fn replace_sigmask(&mut self, set: u64, size: u64) -> Result<(), Errno> {
        if self.th.resumed() {
            return Ok(());
        }
        check_size(size)?;
        let mask = Mask::new(self.mem.read_u64(set).ok_or(Errno::EFAULT)?);
        self.th.sigevents.suspended = Some(self.th.sigmask);
        self.th.sigmask = mask.bits();
        Ok(())
    }

    pub(crate) fn rt_sigsuspend(&mut self, [set, size, ..]: Args) -> Answer {
        self.replace_sigmask(set, size)?;
        Err(Halt::Park { wait: Wait::Poll, until: None })
    }
}

#[derive(Default)]
pub(crate) struct PerThread {
    pub(super) suspended: Option<u64>,
}

impl PerThread {
    pub(crate) fn mask_outside_wait(&self, sigmask: u64) -> u64 {
        self.suspended.unwrap_or(sigmask)
    }
}

pub(crate) fn frame_mask(p: &mut Proc) -> Option<u64> {
    p.th.sigevents.suspended.take()
}

pub(crate) fn unblocked_by_wait_mask(p: &Proc) -> bool {
    p.th.sigevents.suspended.is_some() && (p.th.pending | p.pending) & !p.th.sigmask != 0
}
