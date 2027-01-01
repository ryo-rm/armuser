#![forbid(unsafe_code)]

use super::*;
use crate::answer::Answer;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{self, byte_count};
use armuser_linux_logic::open::OpenFlags;

#[derive(Clone, Copy)]
enum Inherit {
    Keep,
    Close,
}

impl Inherit {
    fn from_flags(flags: OpenFlags) -> Self {
        if flags.contains(OpenFlags::CLOEXEC) {
            Self::Close
        } else {
            Self::Keep
        }
    }

    fn entry(self, file: Rc<File>) -> Fd {
        Fd { file: Some(file), cloexec: matches!(self, Self::Close) }
    }
}

struct Descriptor<'a> {
    file: &'a Rc<File>,
}

impl Descriptor<'_> {
    fn directory(&self) -> Result<Rc<Place>, i64> {
        let file = self.file;
        if !file.dir {
            return Err(Errno::ENOTDIR.negated());
        }
        let place = file.name.clone().ok_or(Errno::ENOTDIR.negated())?;
        if !matches!(file.special, Some(Special::Proc(_))) && place.state() == State::Named {
            let handle = file.named_handle();
            if handle < 0 {
                return Err(i64::from(handle));
            }
        }
        Ok(place)
    }

    fn data(&self) -> Result<Rc<File>, Errno> {
        if self.file.status.get() & OpenFlags::PATH.bits() != 0 {
            return Err(Errno::EBADF);
        }
        Ok(self.file.clone())
    }
}

impl Proc {
    fn descriptor(&self, number: io::Fd) -> Result<Descriptor<'_>, Errno> {
        let index = usize::try_from(number.get()).map_err(|_| Errno::EBADF)?;
        let file = self.fds.get(index).and_then(|e| e.file.as_ref()).ok_or(Errno::EBADF)?;
        Ok(Descriptor { file })
    }

    pub(super) fn directory_file(&self, fd: io::Fd) -> Result<Rc<Place>, i64> {
        self.descriptor(fd).map_err(Errno::negated)?.directory()
    }

    pub(crate) fn file(&self, fd: u64) -> Option<&Rc<File>> {
        self.fds.get(usize::try_from(fd).ok()?)?.file.as_ref()
    }

    pub(crate) fn data_file(&self, fd: u64) -> Option<Rc<File>> {
        // A retried single-file operation uses its original open description. The descriptor
        // table stays live for installs by accept and by receives carrying SCM_RIGHTS.
        if let Some(entry) = &self.th.send {
            return Some(entry.sender.clone());
        }
        let number = io::Fd::parse(u64::from(u32::try_from(fd).ok()?)).ok()?;
        self.descriptor(number).and_then(|d| d.data()).ok()
    }

    pub(crate) fn io_file(&self, fd: u64) -> Option<Rc<File>> {
        if let Wait::TerminalRead(read) = &self.th.wait {
            return Some(read.file.clone());
        }
        self.data_file(fd)
    }

    pub(crate) fn max_fds(&self) -> usize {
        calls::identity_state::nofile(self).min(MAX_FDS)
    }

    pub(crate) fn install_host_fd(&mut self, fd: i32, source: i32) -> Result<i32, Errno> {
        let at = usize::try_from(fd).map_err(|_| Errno::EBADF)?;
        if at >= self.max_fds() || source < 0 {
            return Err(Errno::EBADF);
        }
        if self.fds.get(at).is_some_and(|entry| entry.file.is_some()) {
            return Err(Errno::EEXIST);
        }
        self.put_fd(at, Fd::inherited(self.h, source, &self.fds))?;
        Ok(0)
    }

    fn vacancy(&self, from: usize) -> Option<usize> {
        (from..self.max_fds()).find(|&fd| self.fds.get(fd).is_none_or(|e| e.file.is_none()))
    }

    pub(crate) fn has_free_fd(&self) -> bool {
        self.vacancy(0).is_some()
    }

    fn put_fd(&mut self, at: usize, entry: Fd) -> Result<u32, Errno> {
        let number = u32::try_from(at).map_err(|_| Errno::EMFILE)?;
        if at >= self.fds.len() {
            self.fds.resize(at.saturating_add(1), Fd::default());
        }
        *self.fds.get_mut(at).ok_or(Errno::EMFILE)? = entry;
        Ok(number)
    }

    fn insert_file(&mut self, file: Rc<File>, inherit: Inherit, from: usize) -> Result<u32, Errno> {
        let at = self.vacancy(from).ok_or(Errno::EMFILE)?;
        self.put_fd(at, inherit.entry(file))
    }

    #[expect(clippy::fn_params_excessive_bools, reason = "each descriptor kind supplies its own close-on-exec bit")]
    pub(crate) fn install(&mut self, f: Rc<File>, cloexec: bool, from: usize) -> Answer {
        let inherit = if cloexec { Inherit::Close } else { Inherit::Keep };
        Ok(u64::from(self.insert_file(f, inherit, from)?))
    }

    pub(super) fn replace_fd(&mut self, from: u64, to: u64, flags: OpenFlags) -> Result<u32, Errno> {
        if to >= byte_count(self.max_fds()) {
            return Err(Errno::EBADF);
        }
        let source = self.descriptor(io::Fd::parse(from)?)?;
        let file = source.file.clone();
        let index = usize::try_from(to).map_err(|_| Errno::EBADF)?;
        if let Some(old) = self.file(to).cloned() {
            self.release_locks(&old);
        }
        let fd = self.put_fd(index, Inherit::from_flags(flags).entry(file))?;
        self.h.state().flight.loosen();
        Ok(fd)
    }

    pub(super) fn close_interval(&mut self, first: u64, last: u64, flags: u64) -> Answer {
        Self::check_arg("close_range", "flags", flags)?;
        for fd in first..last.saturating_add(1).min(byte_count(self.fds.len())) {
            let Some(entry) = usize::try_from(fd).ok().and_then(|i| self.fds.get_mut(i)) else { continue };
            if flags & 4 != 0 {
                entry.cloexec |= entry.file.is_some();
            } else if let Some(file) = entry.file.clone() {
                self.release_locks(&file);
                self.remove_fd(fd);
                self.h.state().flight.loosen();
            }
        }
        Ok(0)
    }

    fn remove_fd(&mut self, fd: u64) {
        if let Some(slot) = usize::try_from(fd).ok().and_then(|i| self.fds.get_mut(i)) {
            *slot = Fd::default();
        }
    }
}

impl Proc {
    pub(super) fn pipe2(&mut self, addr: u64, flags: OpenFlags) -> Answer {
        Self::check_arg("pipe2", "flags", u64::from(flags.bits()))?;
        self.create_ends(addr, flags)?;
        Ok(0)
    }

    fn create_ends(&mut self, addr: u64, flags: OpenFlags) -> Result<(), Errno> {
        if !self.mem.contains(addr, 8) {
            return Err(Errno::EFAULT);
        }
        let pipe = self.new_pipe()?;
        let status = flags.bits() & OpenFlags::NONBLOCK.bits();
        let inherit = Inherit::from_flags(flags);
        let read = Rc::new(File::pipe_end(self.h, &pipe, status));
        let rd = self.insert_file(read, inherit, 0)?;
        let write = Rc::new(File::pipe_end(self.h, &pipe, status | OpenFlags::WRONLY.bits()));
        let wr = self.insert_file(write, inherit, 0).inspect_err(|_| self.remove_fd(u64::from(rd)))?;
        let mut out = [0u8; 8];
        for (part, fd) in out.as_chunks_mut::<4>().0.iter_mut().zip([rd, wr]) {
            *part = fd.to_le_bytes();
        }
        if self.put(addr, &out).is_none() {
            self.remove_fd(u64::from(rd));
            self.remove_fd(u64::from(wr));
            return Err(Errno::EFAULT);
        }
        Ok(())
    }

    fn new_pipe(&mut self) -> Result<Rc<Pipe>, Errno> {
        let charged = byte_count(crate::events::PIPE_CAP);
        if !self.charge(charged) {
            return Err(Errno::ENOMEM);
        }
        Ok(Rc::new(Pipe {
            created_ns: self.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0),
            ino: self.h.state().new_ino(),
            slots: Default::default(),
            tail_room: Cell::new(0),
            buf: RefCell::new(VecDeque::new()),
            readers: Cell::new(0),
            writers: Cell::new(0),
            host: self.h,
            charged,
            wakes: Cell::new((0, 0)),
            level: Cell::new((0, true, true)),
        }))
    }
}
