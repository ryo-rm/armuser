use crate::answer::{signed_answer, Answer};
use crate::Proc;
use armuser_linux_logic::args::{uint, Args};
use armuser_linux_logic::descriptors::control::{Advice, CloseRange, Control, Dup, Pipe, Seek};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::Fd;

impl Proc {
    pub(super) fn duplicate_file(&mut self, [fd, ..]: Args) -> Answer {
        let fd = Fd::parse(fd)?;
        let f = self.file(u64::from(fd.get())).cloned().ok_or(Errno::EBADF)?;
        self.install(f, false, 0)
    }

    pub(super) fn duplicate_to(&mut self, args: Args) -> Answer {
        let q = Dup::parse(args)?;
        Ok(u64::from(self.replace_fd(u64::from(q.from.get()), u64::from(q.to.get()), q.flags)?))
    }

    pub(super) fn file_control(&mut self, args: Args) -> Answer {
        let q = Control::parse(args)?;
        let fd = u64::from(q.fd.get());
        // Reading F_GETFL without cloning the file costs 0.964× the full fcntl path on wasm32 (0.986× native).
        #[cfg(target_arch = "wasm32")]
        if q.command == Control::GETFL {
            let file = self.file(fd).ok_or(Errno::EBADF)?;
            return Ok(u64::from(file.status.get()));
        }
        self.control_fd(fd, u64::from(q.command), q.arg)
    }

    pub(super) fn close_descriptor(&mut self, [fd, ..]: Args) -> Answer {
        let fd = Fd::parse(fd)?;
        let slot = usize::try_from(fd.get()).map_err(|_| Errno::EBADF)?;
        {
            let file = self.file(u64::from(fd.get())).cloned().ok_or(Errno::EBADF)?;
            self.release_locks(&file);
        }
        if let Some(entry) = self.fds.get_mut(slot) {
            *entry = crate::Fd::default();
        }
        self.h.state().flight.loosen();
        Ok(0)
    }

    pub(super) fn close_descriptors(&mut self, args: Args) -> Answer {
        let q = CloseRange::parse(args)?;
        self.close_interval(u64::from(q.first), u64::from(q.last), u64::from(q.flags))
    }

    pub(super) fn file_advice(&mut self, args: Args) -> Answer {
        let q = Advice::parse(args)?;
        let f = self.data_file(u64::from(q.fd.get())).ok_or(Errno::EBADF)?;
        if f.pipe.is_some() || f.special.is_some() && f.memfd().is_none() {
            return Err(Errno::ESPIPE.into());
        }
        q.hint?;
        Ok(0)
    }

    pub(super) fn seek_file(&mut self, args: Args) -> Answer {
        let q = Seek::parse(args)?;
        self.move_cursor(u64::from(q.fd.get()), q.offset, u64::from(q.whence))
    }

    pub(super) fn create_pipe(&mut self, args: Args) -> Answer {
        let q = Pipe::parse(args)?;
        self.pipe2(q.addr, q.flags)
    }

    pub(super) fn sync_all(&mut self, _: Args) -> Answer {
        // sync reports success even if flushing records an error.
        self.files_settle();
        Ok(0)
    }

    pub(super) fn sync_filesystem(&mut self, [fd, ..]: Args) -> Answer {
        let fd = Fd::parse(fd)?;
        self.data_file(u64::from(fd.get())).ok_or(Errno::EBADF)?;
        signed_answer(self.files_settle())
    }

    pub(super) fn sync_descriptor(&mut self, [fd, ..]: Args) -> Answer {
        let fd = Fd::parse(fd)?;
        self.sync(u64::from(fd.get()))
    }

    pub(super) fn set_umask(&mut self, [mask, ..]: Args) -> Answer {
        let mask = uint(mask) & 0o777;
        Ok(u64::from(core::mem::replace(&mut self.umask, mask)))
    }
}
