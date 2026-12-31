#![forbid(unsafe_code)]

use super::*;
use crate::{ArmuLinux, Fd};
use armuser_linux_logic::terminal::dimensions;
use core::mem::MaybeUninit;

#[derive(Default, Clone, Copy)]
pub(super) enum Startup {
    #[default]
    Unavailable,
    Ready,
    Used,
}

pub(crate) struct Master(Rc<RefCell<Pair>>);

impl Global {
    pub(crate) fn program_loaded(&mut self) {
        self.startup = Startup::Ready;
    }

    pub(crate) fn stepping(&mut self) {
        self.startup = Startup::Unavailable;
    }

    fn master(&self) -> Option<Master> {
        self.pairs.get(&self.stdio?).cloned().map(Master)
    }
}

impl ArmuLinux {
    pub(crate) fn pty_foreground(&self) -> bool {
        let Some(master) = self.state.terminals.borrow().master() else { return false };
        let pair = master.0.borrow();
        let Some(session) = &pair.session else { return false };
        self.procs.iter().any(|p| session.can_wake(p))
    }

    pub(crate) fn open_stdio(&mut self, rows: u32, columns: u32) -> Result<i32, Errno> {
        match self.state.terminals.borrow().startup {
            Startup::Unavailable => return Err(Errno::EPERM),
            Startup::Used => return Err(Errno::EEXIST),
            Startup::Ready => {}
        }
        let size = dimensions(rows, columns)?;
        let p = self.procs.first_mut().ok_or(Errno::EPERM)?;
        if p.host_terminal()? {
            self.set_message("pty_master_open_stdio: host_devices already serves /dev/tty");
            return Err(Errno::EINVAL);
        }
        let pair = p.new_pair(Errno::ENOMEM)?;
        let n = {
            let mut state = pair.borrow_mut();
            state.outside = true;
            state.locked = false;
            state.size[..4].copy_from_slice(&size);
            state.attach(p);
            state.index
        };
        let file = p.terminal_file(pair, Node { n, ..Node::of(What::Slave) }, 2);
        {
            let mut table = self.state.terminals.borrow_mut();
            table.stdio = Some(n);
            table.startup = Startup::Used;
        }
        // Publish all three before any host close callback.
        let streams = vec![Fd { file: Some(file), cloexec: false }; 3];
        drop(core::mem::replace(&mut p.fds, streams));
        Ok(0)
    }

    pub(crate) fn pty_master(&self, handle: i32) -> Result<Master, Errno> {
        if handle != 0 {
            return Err(Errno::EBADF);
        }
        self.state.terminals.borrow().master().ok_or(Errno::EBADF)
    }
}

impl Master {
    pub(crate) fn poll(&self, run: &ArmuLinux, events: u32) -> i32 {
        let pair = self.0.borrow();
        let ended = run.result != 0;
        let mut ready = 0;
        if pair.available() != 0 {
            ready |= events & u32::from(POLLIN);
        }
        if !ended && pair.writable() {
            ready |= events & u32::from(POLLOUT);
        }
        if ended || pair.slaves == 0 {
            ready |= u32::from(POLLHUP);
        }
        ready.cast_signed()
    }

    pub(crate) fn write(&self, run: &mut ArmuLinux, bytes: &[u8]) -> Result<i32, Errno> {
        if run.result != 0 {
            return Err(Errno::EIO);
        }
        let mut pair = self.0.borrow_mut();
        if !pair.writable() {
            return Err(Errno::EAGAIN);
        }
        run.state.notified.set(true);
        let mut used = 0;
        run.lending(|p| {
            pair.start_output();
            let mut batch = Batch::new(&pair);
            used = pair.accept(p, bytes, &mut batch);
            if used > pair.pending.len().saturating_sub(batch.queued) {
                pair.received(p, &batch);
            }
            0
        });
        Ok(i32::try_from(used).unwrap_or(i32::MAX))
    }

    pub(crate) fn read(&self, run: &mut ArmuLinux, bytes: &mut [MaybeUninit<u8>]) -> Result<i32, Errno> {
        let mut pair = self.0.borrow_mut();
        let ended = run.result != 0;
        let len = pair.available().min(bytes.len());
        if len == 0 {
            return Err(if ended || pair.slaves == 0 { Errno::EIO } else { Errno::EAGAIN });
        }
        for (dst, src) in bytes.iter_mut().zip(&pair.output).take(len) {
            dst.write(*src);
        }
        pair.drain_output(len);
        if !ended {
            // A full pending queue can prevent the next write from releasing deferred echo.
            pair.start_output();
            run.lending(|p| {
                pair.refill(p);
                0
            });
            pair.wake_writer(Side::Slave);
            run.state.notified.set(true);
        }
        Ok(i32::try_from(len).unwrap_or(i32::MAX))
    }

    pub(crate) fn resize(&self, run: &mut ArmuLinux, rows: u32, columns: u32) -> Result<i32, Errno> {
        if run.result != 0 {
            return Err(Errno::EIO);
        }
        let mut pair = self.0.borrow_mut();
        let mut size = pair.size;
        size[..4].copy_from_slice(&dimensions(rows, columns)?);
        if size != pair.size {
            run.lending(|p| {
                pair.resize(p, size);
                0
            });
            run.state.notified.set(true);
        }
        Ok(0)
    }

    pub(crate) fn close(self, run: &mut ArmuLinux) -> i32 {
        run.state.terminals.borrow_mut().stdio = None;
        let mut pair = self.0.borrow_mut();
        if run.result == 0 {
            run.lending(|p| {
                pair.disconnect(Some(p));
                0
            });
        } else {
            pair.disconnect(None);
        }
        pair.master = false;
        pair.input.clear();
        pair.pending.clear();
        pair.output.clear();
        pair.release_end(&run.state);
        run.state.notified.set(true);
        0
    }
}
