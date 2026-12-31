use super::*;
use crate::place::Place;
use crate::syscall::calls::handles_state::MemFd;
use crate::syscall::{Tail, O_ACCMODE, O_DIRECTORY, O_LARGEFILE};
use armuser_linux_logic::args::int;
use armuser_linux_logic::descriptors::procfs::{DIR, LNK};
use armuser_linux_logic::open::OpenFlags;

impl Proc {
    pub(crate) fn open_virtual(&mut self, mut path: Vec<u8>, tail: Tail, flags: OpenFlags) -> Result<Opened, Halt> {
        for _ in 0..40 {
            let Some(node) = self.node_at(&path) else {
                if flags.contains(OpenFlags::CREAT) && self.devpts_child(&path) {
                    return Err(Errno::EACCES.into());
                }
                if self.is_missing(&path) {
                    if flags.contains(OpenFlags::CREAT) {
                        self.may_create(&path, false).map_err(Halt::from_error)?;
                    }
                    return Err(Errno::ENOENT.into());
                }
                return Ok(Opened::Host(path));
            };
            if node.kind() != LNK {
                self.check_node(node, tail, flags)?;
                return self.install_node(node, path, flags).map(Opened::Done);
            }
            if flags.exclusive() {
                return Err(Errno::EEXIST.into());
            }
            if flags.contains(OpenFlags::NOFOLLOW) && tail == Tail::Name {
                if directory(flags) {
                    return Err(Errno::ENOTDIR.into());
                }
                if !flags.contains(OpenFlags::PATH) {
                    return Err(Errno::ELOOP.into());
                }
                return self.install_node(node, path, flags).map(Opened::Done);
            }
            match self.link(node)? {
                Link::Path(to) => path = self.link_path(&path, &to),
                Link::Object(_, f) => return self.reopen(f, flags).map(Opened::Done),
                Link::Gone(_) => return Err(Errno::ENOENT.into()),
            }
        }
        Err(Errno::ELOOP.into())
    }

    fn check_node(&self, node: Node, tail: Tail, flags: OpenFlags) -> Result<(), Errno> {
        let dir = node.kind() == DIR;
        if tail != Tail::Name && !dir {
            return Err(Errno::ENOTDIR);
        }
        let write = flags.writes() || flags.contains(OpenFlags::TRUNC);
        let read = node.what != What::Slave || access(flags) != OpenFlags::WRONLY.bits();
        if flags.exclusive() {
            Err(Errno::EEXIST)
        } else if dir && (write || flags.contains(OpenFlags::CREAT)) {
            Err(Errno::EISDIR)
        } else if !dir && directory(flags) {
            Err(Errno::ENOTDIR)
        } else if !flags.contains(OpenFlags::PATH) {
            // The socket table has no write operation, even for a caller that can override its mode.
            if node.what == What::Text(Field::Unix) && flags.writes() {
                return Err(Errno::EACCES);
            }
            let want = (u32::from(write) << 1) | (u32::from(read) << 2);
            self.file_access(&self.node_stat(node), want, flags)
        } else {
            Ok(())
        }
    }

    pub(crate) fn install_node(&mut self, node: Node, path: Vec<u8>, flags: OpenFlags) -> Answer {
        let large = int(O_LARGEFILE).cast_unsigned();
        let status = status(flags, crate::abi!(self, flags.bits() & large, large));
        if matches!(node.what, What::Ptmx | What::PtsPtmx | What::Slave | What::Tty) && !flags.contains(OpenFlags::PATH) {
            return self.open_terminal(node, status, flags);
        }
        let mut f = File::new(self.h, -1, status);
        f.dir = node.kind() == DIR;
        let place = Place::new(self.h, path, false, node.kind() == LNK);
        // Resolve self while the opening process is still current.
        let _ = self.settle_name(&place);
        self.track_node(node, &place);
        f.name = Some(place);
        f.special = Some(Special::Proc(ProcFile::new(node)));
        self.install(Rc::new(f), flags.contains(OpenFlags::CLOEXEC), 0)
    }

    fn reopen(&mut self, f: Rc<File>, flags: OpenFlags) -> Answer {
        if directory(flags) {
            return Err(Errno::ENOTDIR.into());
        }
        let path = flags.contains(OpenFlags::PATH);
        if f.link && !path {
            return Err(Errno::ELOOP.into());
        }
        let file = match (&f.pipe, &f.special) {
            (Some(pipe), _) if path => Rc::new(File::pipe_end(self.h, pipe, OpenFlags::PATH.bits())),
            (Some(pipe), _) if access(flags) != OpenFlags::RDWR.bits() => {
                let status = access(flags) | (flags.bits() & OpenFlags::NONBLOCK.bits());
                Rc::new(File::pipe_end(self.h, pipe, status))
            }
            (None, Some(Special::Terminal(_))) => return Err(Errno::EIO.into()),
            (None, Some(Special::Mem(memfd))) => self.reopen_memory(&f, memfd, flags)?,
            (Some(_), _) | (None, None) => f,
            (
                None,
                Some(
                    Special::Event(_)
                    | Special::Epoll(_)
                    | Special::Timer(_)
                    | Special::Signal(_)
                    | Special::Pid(_)
                    | Special::Proc(_)
                    | Special::Queue(_)
                    | Special::Socket(_),
                ),
            ) => return Err(Errno::ENXIO.into()),
        };
        self.install(file, flags.contains(OpenFlags::CLOEXEC), 0)
    }

    fn reopen_memory(&mut self, f: &File, memfd: &MemFd, flags: OpenFlags) -> Result<Rc<File>, Errno> {
        let mut again = File::new(self.h, -1, status(flags, OpenFlags::LARGEFILE.bits()));
        again.ino = f.ino;
        again.special = Some(Special::Mem(memfd.share()));
        let again = Rc::new(again);
        // Truncation survives failure to install the new descriptor.
        if flags.contains(OpenFlags::TRUNC) && !flags.contains(OpenFlags::PATH) {
            memfd.clear(self)?;
        }
        Ok(again)
    }
}

fn status(flags: OpenFlags, large: u32) -> u32 {
    if flags.contains(OpenFlags::PATH) {
        OpenFlags::PATH.bits()
    } else {
        access(flags) | (flags.bits() & (OpenFlags::APPEND.bits() | OpenFlags::NONBLOCK.bits())) | large
    }
}

fn access(flags: OpenFlags) -> u32 {
    flags.bits() & int(O_ACCMODE).cast_unsigned()
}

fn directory(flags: OpenFlags) -> bool {
    u64::from(flags.bits()) & O_DIRECTORY != 0
}
