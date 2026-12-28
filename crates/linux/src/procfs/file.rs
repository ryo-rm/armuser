// The open files of the tree: opening one, and what read, lseek, getdents64 and a write do on it. The text of a file is made at its first read and made
// again by a read from the start, and is charged to the budget of host memory while the file is open.
use super::{Link, Node, What, PROC_SUPER_MAGIC, SYSFS_MAGIC};
use crate::host::*;
use crate::place::Place;
use crate::syscall::calls::hooks::Kind;
use crate::syscall::{err, Tail, IO_MAX, O_ACCMODE, O_APPEND, O_CREAT, O_DIRECTORY, O_EXCL, O_LARGEFILE, O_NOFOLLOW, O_NONBLOCK, O_PATH, O_TRUNC};
use crate::{File, Proc, Special};
use std::cell::RefCell;
use std::rc::Rc;

const ENXIO: i32 = 6;
const ENODEV: i32 = 19;
const O_CLOEXEC: u64 = 0o2000000;

pub(crate) struct ProcFile {
    pub node: Node,
    text: RefCell<Option<Vec<u8>>>,
    // The entries of a directory as its listing began, until a seek to the start.
    list: RefCell<Option<Vec<(Vec<u8>, Node)>>>,
}

// How openat of a path ends: answered, or left to the host under a path.
pub(crate) enum Opened {
    Done(i64),
    Host(Vec<u8>),
}

impl Proc {
    // openat of a normalized path: the files of the tree, and the links of the layer's that lead to the host's.
    pub(crate) fn open_virtual(&mut self, mut path: Vec<u8>, tail: Tail, flags: u64) -> Opened {
        for _ in 0..40 {
            let Some(node) = self.node_at(&path) else {
                // A name of the layer's own that is not there; a name of the host's is the host's to create.
                return if self.is_missing(&path) { Opened::Done(err(ARMU_ERRNO_ENOENT)) } else { Opened::Host(path) };
            };
            let kind = node.kind();
            let exclusive = flags & (O_CREAT | O_EXCL) == O_CREAT | O_EXCL;
            if kind == 0o120000 {
                if exclusive {
                    return Opened::Done(err(ARMU_ERRNO_EEXIST));
                }
                if flags & O_NOFOLLOW != 0 && tail == Tail::Name {
                    if flags & O_PATH != 0 {
                        return Opened::Done(self.open_node(node, path, flags));
                    }
                    return Opened::Done(err(ARMU_ERRNO_ELOOP));
                }
                match self.link(node) {
                    Ok(Link::Path(to)) => {
                        path = self.link_path(&path, &to);
                        continue;
                    }
                    Ok(Link::Object(_, f)) => return Opened::Done(self.reopen(f, flags)),
                    Ok(Link::Gone(_)) => return Opened::Done(err(ARMU_ERRNO_ENOENT)),
                    Err(e) => return Opened::Done(e),
                }
            }
            if tail != Tail::Name && kind != 0o040000 {
                return Opened::Done(err(ARMU_ERRNO_ENOTDIR));
            }
            let write = flags & (O_ACCMODE | O_TRUNC) != 0;
            // Whether the open asks for an access the mode of the file does not give: a kernel asks no access of an open with O_PATH.
            let denied = flags & O_PATH == 0
                && (write && (node.sysfs() || !self.permits_fs(&self.node_stat(node), 2)) || !self.permits_fs(&self.node_stat(node), 4));
            let refusal = if exclusive {
                ARMU_ERRNO_EEXIST
            } else if kind == 0o040000 && (write || flags & O_CREAT != 0) {
                ARMU_ERRNO_EISDIR
            } else if kind != 0o040000 && flags & O_DIRECTORY != 0 {
                ARMU_ERRNO_ENOTDIR
            } else if denied {
                ARMU_ERRNO_EACCES
            } else {
                return Opened::Done(self.open_node(node, path, flags));
            };
            return Opened::Done(err(refusal));
        }
        Opened::Done(err(ARMU_ERRNO_ELOOP))
    }

    fn open_node(&mut self, node: Node, path: Vec<u8>, flags: u64) -> i64 {
        let status = if flags & O_PATH != 0 {
            O_PATH as u32
        } else {
            ((flags & (O_ACCMODE | O_APPEND | O_NONBLOCK)) | crate::abi!(self, flags & O_LARGEFILE, O_LARGEFILE)) as u32
        };
        let mut f = File::new(self.h, -1, status);
        f.dir = node.kind() == 0o040000;
        let place = Place::new(self.h, path, false, node.kind() == 0o120000);
        // The path of a file of the tree may go through "self": settled now, it stays the process that opened it.
        let _ = self.settle_name(&place);
        f.name = Some(place);
        f.special = Some(Special::Proc(ProcFile { node, text: RefCell::new(None), list: RefCell::new(None) }));
        self.install(Rc::new(f), flags & O_CLOEXEC != 0, 0)
    }

    // An open of the link of a descriptor whose file has no path: a new end of a pipe, a new open file of a memory file, the file itself for a stream.
    fn reopen(&mut self, f: Rc<File>, flags: u64) -> i64 {
        if flags & O_DIRECTORY != 0 {
            return err(ARMU_ERRNO_ENOTDIR);
        }
        // A kernel does not open the symbolic link that such a descriptor is.
        if f.link && flags & O_PATH == 0 {
            return err(ARMU_ERRNO_ELOOP);
        }
        let file = match (&f.pipe, &f.special) {
            (Some(pipe), _) if flags & O_PATH != 0 => Rc::new(File::pipe_end(self.h, pipe, O_PATH as u32)),
            (Some(pipe), _) if flags & O_ACCMODE != 2 => Rc::new(File::pipe_end(self.h, pipe, (flags & (O_ACCMODE | O_NONBLOCK)) as u32)),
            (None, Some(Special::Mem(memfd))) => {
                let status = if flags & O_PATH != 0 {
                    O_PATH as u32
                } else {
                    (flags & (O_ACCMODE | O_APPEND | O_NONBLOCK)) as u32 | crate::syscall::O_LARGEFILE as u32
                };
                let mut again = File::new(self.h, -1, status);
                again.ino = f.ino;
                again.special = Some(Special::Mem(memfd.share()));
                let again = Rc::new(again);
                if flags & O_TRUNC != 0 && flags & O_PATH == 0 {
                    let r = memfd.clear(self);
                    if r != 0 {
                        return r;
                    }
                }
                again
            }
            (Some(_), _) | (None, None) => f,
            _ => return err(ENXIO),
        };
        self.install(file, flags & O_CLOEXEC != 0, 0)
    }
}

impl ProcFile {
    fn magic(&self) -> u64 {
        if self.node.sysfs() {
            SYSFS_MAGIC
        } else {
            PROC_SUPER_MAGIC
        }
    }

    fn make(&self, p: &Proc) -> Result<Vec<u8>, i64> {
        use What::*;
        match self.node.what {
            Auxv | Cgroup | Cmdline | Comm | Environ | FdInfo | GidMap | Limits | Maps | Smaps | Mountinfo | Mounts | PidStat | Statm | Status
            | UidMap => p.process_text(self.node),
            _ => p.system_text(self.node),
        }
    }

    // A read of n bytes at pos to addr: a count, or the negated errno.
    fn read_from(&self, p: &mut Proc, f: &File, addr: u64, n: u64, pos: i64) -> i64 {
        if n == 0 {
            return 0;
        }
        if (pos as i128) + (n as i128) > i64::MAX as i128 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if pos == 0 || self.text.borrow().is_none() {
            let text = match self.make(p) {
                Ok(t) => t,
                Err(e) => return e,
            };
            let more = (text.len() as u64).saturating_sub(f.charged.get());
            if !p.charge(more) {
                return err(ARMU_ERRNO_ENOMEM);
            }
            f.charged.set(f.charged.get() + more);
            *self.text.borrow_mut() = Some(text);
        }
        let text = self.text.borrow();
        let rest = text.as_deref().and_then(|t| t.get(usize::try_from(pos).ok()?..)).unwrap_or_default();
        if rest.is_empty() {
            return 0;
        }
        let n = p.mem.reach_to_write(addr, n.min(IO_MAX).min(rest.len() as u64));
        match rest.get(..n as usize) {
            Some(bytes) if n != 0 && p.put(addr, bytes).is_some() => n as i64,
            _ => err(ARMU_ERRNO_EFAULT),
        }
    }

    // The next records of a directory: ".", "..", then its files. Err is EINVAL for a buffer that takes no record.
    pub(crate) fn dirents(&self, p: &Proc, f: &File, out: &mut [u8], pos: &mut usize, old: bool) -> i64 {
        let kept = self.list.borrow_mut().take();
        let list = match kept {
            Some(list) => list,
            None => {
                let list = p.children(self.node);
                let bytes: usize = list.iter().map(|(name, _)| std::mem::size_of::<(Vec<u8>, Node)>() + name.len()).sum();
                let more = (bytes as u64).saturating_sub(f.charged.get());
                if !p.charge(more) {
                    return err(ARMU_ERRNO_ENOMEM);
                }
                f.charged.set(f.charged.get() + more);
                list
            }
        };
        let mut full = false;
        while f.dots.get() < 2 {
            let name: &[u8] = if f.dots.get() == 0 { b"." } else { b".." };
            if !crate::syscall::record(f, out, pos, old, p.ino_of(self.node), 4, name) {
                full = true;
                break;
            }
            f.dots.set(f.dots.get() + 1);
        }
        for (name, node) in list.iter().skip(f.entries.get() as usize).take_while(|_| !full) {
            let kind = (node.kind() >> 12) as u8;
            if !crate::syscall::record(f, out, pos, old, p.ino_of(*node), kind, name) {
                full = true;
                break;
            }
            f.entries.set(f.entries.get() + 1);
        }
        *self.list.borrow_mut() = Some(list);
        if full && *pos == 0 {
            err(ARMU_ERRNO_EINVAL)
        } else {
            *pos as i64
        }
    }

    // write: only the name of a thread of the caller is written.
    fn write_to(&self, p: &mut Proc, addr: u64, n: u64) -> i64 {
        if self.node.what != What::Comm {
            // What a kernel answers depends on the file: the recording says EINVAL for status and EIO for stat.
            return err(match self.node.what {
                What::Status => ARMU_ERRNO_EINVAL,
                _ => ARMU_ERRNO_EIO,
            });
        }
        if self.node.pid != p.pid {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(bytes) = p.mem.read_vec(addr, n.min(15)) else { return err(ARMU_ERRNO_EFAULT) };
        let tid = if self.node.tid != 0 { self.node.tid } else { p.pid };
        let Some(t) = p.each_thread_mut().find(|t| t.tid == tid) else { return err(3) };
        t.comm = [0; 16];
        for (d, s) in t.comm.iter_mut().zip(&bytes) {
            *d = *s;
        }
        n.min(IO_MAX) as i64
    }
}

impl Kind for ProcFile {
    fn read(&self, p: &mut Proc, f: &File, addr: u64, n: u64) -> i64 {
        let r = self.read_from(p, f, addr, n, f.pos.get());
        if r > 0 {
            f.pos.set(f.pos.get() + r);
        }
        r
    }
    fn write(&self, p: &mut Proc, f: &File, addr: u64, n: u64) -> i64 {
        let r = self.write_to(p, addr, n);
        if r > 0 {
            f.pos.set(f.pos.get().saturating_add(r));
        }
        r
    }
    fn at(&self, p: &mut Proc, f: &File, is_write: bool, addr: u64, n: u64, offset: i64) -> i64 {
        if is_write {
            self.write_to(p, addr, n)
        } else {
            self.read_from(p, f, addr, n, offset)
        }
    }
    fn stat(&self, p: &Proc, _f: &File) -> Option<ArmuHostStat> {
        Some(p.node_stat(self.node))
    }
    fn fs_magic(&self) -> u64 {
        self.magic()
    }
    fn seek(&self, p: &mut Proc, f: &File, offset: i64, whence: u64) -> i64 {
        // A directory is positioned by the number of records before it. A file of /proc has no end to seek from; one of sysfs has the size it reports.
        let from = match whence {
            0 => Some(0),
            1 if f.dir => i64::try_from(f.cookie.get()).ok(),
            1 => Some(f.pos.get()),
            2 if self.node.sysfs() && !f.dir => Some(p.node_stat(self.node).size as i64),
            _ => None,
        };
        let Some(to) = from.and_then(|b| b.checked_add(offset)).filter(|&to| to >= 0) else { return err(ARMU_ERRNO_EINVAL) };
        if f.dir {
            f.dots.set(to.min(2) as u32);
            f.entries.set((to as u64).saturating_sub(2));
            f.cookie.set(to as u64);
            if to == 0 {
                *self.list.borrow_mut() = None;
            }
        } else {
            f.pos.set(to);
        }
        to
    }
    fn mmap(&self, _p: &mut Proc, _f: &Rc<File>, _addr: u64, _len: u64, _prot: u64, _flags: u64, _offset: u64) -> i64 {
        // No operation of these files maps them: a kernel says EIO for the files at the top of /proc, ENODEV for the others (the recording).
        err(if self.node.pid == 0 && !self.node.sysfs() { ARMU_ERRNO_EIO } else { ENODEV })
    }
}
