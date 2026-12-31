#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::terminal::line::TOSTOP;

impl End {
    pub(crate) fn read(&self, p: &mut Proc, f: &Rc<File>, Buffer { addr, len }: Buffer) -> Answer {
        if !f.can_read() {
            return Err(Errno::EBADF.into());
        }
        let mut pair = self.pair.borrow_mut();
        if !pair.master && p.th.resumed() {
            return Err(Errno::EIO.into());
        }
        if self.side == Side::Slave && !matches!(&p.th.wait, Wait::TerminalRead(read) if !read.recheck) {
            if let Some(r) = pair.background(p, Access::Read) {
                return r;
            }
        }
        if len == 0 || !pair.master {
            return Ok(0);
        }
        let n = len.min(byte_count(CAP + 1));
        p.grow_down(addr);
        let room = p.mem.reach_to_write(addr, n);
        let n = usize::try_from(if room == 0 { n } else { room }).unwrap_or(CAP + 1);
        let result = if self.side == Side::Master {
            if pair.status != 0 {
                p.put(addr, &[pair.status]).ok_or(Errno::EFAULT)?;
                pair.status = 0;
                return Ok(1);
            }
            pair.read_output(p, f, (addr, n))?
        } else {
            if pair.outside {
                p.h.state().host_wait.set(true);
            }
            let count = pair.read_input(p, f, (addr, n))?;
            if !pair.pending.is_empty() {
                pair.refill(p);
            }
            count
        };
        if matches!(p.after, crate::After::Return) {
            pair.wake_writer(self.side.other());
        }
        Ok(result)
    }

    // The thread's count covers the whole vector, including a partially
    // accepted element. Only the still unwritten suffix is read on retry.
    pub(crate) fn write_parts(&self, p: &mut Proc, f: &File, parts: &[(u64, u64)]) -> Answer {
        if !f.can_write() {
            return Err(Errno::EBADF.into());
        }
        let mut pair = self.pair.borrow_mut();
        if !pair.master {
            return Err(Errno::EIO.into());
        }
        if self.side == Side::Slave && pair.termios.local(TOSTOP) {
            if let Some(r) = pair.background(p, Access::Write) {
                return r;
            }
        }
        if parts.iter().any(|&(_, len)| len != 0) {
            pair.start_output();
        }
        let mut write = Transfer::new(&pair, self.side);
        let result = write.copy(&mut pair, p, parts);
        // A short write still publishes the prefix, including any echoes and signals.
        let done = write.finish(&mut pair, p);
        if result == Err(Errno::EAGAIN) && u64::from(f.status.get()) & O_NONBLOCK == 0 {
            if pair.outside {
                p.h.state().host_wait.set(true);
            }
            p.th.wrote = done;
            return Err(Halt::RETRY);
        }
        if done == 0 {
            result?;
        }
        Ok(done)
    }
}

impl Pair {
    fn read_output(&mut self, p: &mut Proc, f: &Rc<File>, (addr, n): (u64, usize)) -> Answer {
        if self.available() == 0 {
            if self.opened && self.slaves == 0 {
                return Err(Errno::EIO.into());
            }
            if u64::from(f.status.get()) & O_NONBLOCK != 0 {
                return Err(Errno::EAGAIN.into());
            }
            let wait = Wait::TerminalRead(Read { file: f.clone(), settings: None, recheck: false });
            return Err(Halt::Park { wait, until: None });
        }
        let prefix = usize::from(self.packet);
        let len = self.available().min(n.saturating_sub(prefix));
        let mut bytes = Vec::with_capacity(len.saturating_add(prefix));
        if self.packet {
            bytes.push(0);
        }
        bytes.extend(self.output.iter().take(len));
        p.put(addr, &bytes).ok_or(Errno::EFAULT)?;
        self.drain_output(len);
        self.refill(p);
        Ok(byte_count(bytes.len()))
    }
}

struct Transfer {
    side: Side,
    batch: Batch,
    skipped: u64,
    used: u64,
}

impl Transfer {
    fn new(pair: &Pair, side: Side) -> Self {
        Self { side, batch: Batch::new(pair), skipped: 0, used: 0 }
    }

    fn copy(&mut self, pair: &mut Pair, p: &mut Proc, parts: &[(u64, u64)]) -> Result<(), Errno> {
        let mut skip = core::mem::take(&mut p.th.wrote);
        for &(base, size) in parts {
            let mut at = skip.min(size);
            skip = skip.saturating_sub(at);
            self.skipped = self.skipped.saturating_add(at);
            if at < size {
                p.grow_down(base.checked_add(at).ok_or(Errno::EFAULT)?);
            }
            while at < size {
                let addr = base.checked_add(at).ok_or(Errno::EFAULT)?;
                let len = p.mem.reach(addr, size.saturating_sub(at).min(byte_count(CAP)));
                let data = p.mem.read_vec(addr, len).filter(|b| !b.is_empty()).ok_or(Errno::EFAULT)?;
                let used = match self.side {
                    Side::Master => pair.accept(p, &data, &mut self.batch),
                    Side::Slave => data.iter().take_while(|&&c| pair.output_byte(c)).count(),
                };
                self.used = self.used.saturating_add(byte_count(used));
                if used != data.len() {
                    return Err(Errno::EAGAIN);
                }
                at = at.saturating_add(len);
            }
        }
        Ok(())
    }

    fn finish(self, pair: &mut Pair, p: &Proc) -> u64 {
        if pair.output.len() > self.batch.output {
            pair.arrive(Side::Master);
        }
        if self.side == Side::Master && self.used > byte_count(pair.pending.len().saturating_sub(self.batch.queued)) {
            pair.received(p, &self.batch);
        }
        self.skipped.saturating_add(self.used)
    }
}
