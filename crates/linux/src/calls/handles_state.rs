// The state of the handles: pidfd_open, pidfd_send_signal, pidfd_getfd, memfd_create and flock (rows in processes.rs).
// The shared code holds one value of each type below and calls the hooks (hooks.rs describes the seam).
//
// A pidfd names a process by its number, which the run never gives to another process, and is ready for reading from the exit of the process. A memfd
// is a file the layer keeps: its pages exist only where something was written, and each one is charged to the budget of hooks.rs. A lock of flock is
// held by an open file and conflicts with the locks of the other open files of the same inode.
use super::hooks::{Hooks, Kind};
use crate::events::POLLIN;
use crate::host::*;
use crate::syscall::{err, O_PATH};
use crate::thread::Wait;
use crate::{page_up, After, ArmuLinux, File, Proc, Special, CALLS_PER_TURN};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};

const ESRCH: i32 = 3;
const EOPNOTSUPP: i32 = 95;
const POLLRDNORM: u16 = 0x40;
const PIDFS_MAGIC: u64 = 0x5049_4446;
const TMPFS_MAGIC: u64 = 0x0102_1994;
const S_IFREG: u32 = 0o100000;
const O_LARGEFILE: u32 = 0o400000;
const O_NONBLOCK: u64 = 0o4000;
const O_APPEND: u64 = 0o2000;
const PIDFD_NONBLOCK: u64 = O_NONBLOCK;
const MAP_SHARED: u64 = 1;
const MAP_ANONYMOUS: u64 = 0x20;
// One read or write moves at most this many bytes, as for every other file.
const IO_MAX: u64 = 1 << 30;
// The pages of a memfd are filled and copied in pieces of this size, so that a call never holds more than a piece of guest data outside guest memory.
const PIECE: usize = 1 << 16;
const PAGE_BYTES: usize = 4096;
const LOCK_SH: u64 = 1;
const LOCK_EX: u64 = 2;
const LOCK_NB: u64 = 4;
const LOCK_UN: u64 = 8;
// LOCK_MAND: the kernel ignores it and answers 0 before it looks at anything else (the recording shows it).
const LOCK_MAND: u64 = 32;
const MFD_CLOEXEC: u64 = 1;
const MFD_HUGETLB: u64 = 4;
const MFD_NOEXEC_SEAL: u64 = 8;
const MFD_EXEC: u64 = 0x10;
// The longest name, not counting the NUL (the kernel puts "memfd:" before it in a name of at most 255 bytes).
const MFD_NAME_MAX: u64 = 249;

// What every process shares: HostState::handles, reached as p.h.state().handles or f.host.state().handles. It must own no File (a Weak names one):
// it is dropped after the processes, and the hooks of a file dropped then would find it half gone.
#[derive(Default)]
pub(crate) struct Global {
    // The pidfds that are open, by the number of the process they name: the exit of the process makes them ready. A closed one leaves at the next open.
    pids: Vec<(i64, Weak<PidState>)>,
    // The locks held by open files, at most one for each: the number is bounded by the open files, which the descriptor tables bound.
    locks: Vec<Lock>,
    // The inode number of the last memfd.
    next_ino: u64,
}

// A process a pidfd names, as the pidfd and the table of the run see it.
pub(crate) struct PidState {
    pid: i64,
    exited: Cell<bool>,
}

// A pidfd: the state of the open file (Special::Pid), shared by dup and fork.
pub(crate) struct PidFd {
    state: Rc<PidState>,
}
impl Kind for PidFd {
    // Ready for reading once the process has exited, whether or not its parent has waited for it. (A kernel adds POLLHUP when it has been waited for
    // too: the layer is not told of the wait, so it does not.)
    fn poll(&self, _f: &File, events: u16, _pending: u64) -> u16 {
        if self.state.exited.get() {
            events & (POLLIN | POLLRDNORM)
        } else {
            0
        }
    }
    // An anonymous file of pidfs: no type bits, the mode 0700, one link.
    fn stat(&self, p: &Proc, _f: &File) -> Option<ArmuHostStat> {
        let now = p.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0);
        Some(ArmuHostStat {
            ino: self.state.pid as u64,
            mode: 0o700,
            nlink: 1,
            atime_ns: now,
            mtime_ns: now,
            ctime_ns: now,
            ..ArmuHostStat::default()
        })
    }
    fn fs_magic(&self) -> u64 {
        PIDFS_MAGIC
    }
    fn at(&self, _p: &mut Proc, _f: &File, _is_write: bool, _addr: u64, _n: u64, _offset: i64) -> i64 {
        err(ARMU_ERRNO_EINVAL)
    }
    fn truncate(&self, _p: &mut Proc, _f: &File, _length: i64) -> i64 {
        err(EOPNOTSUPP)
    }
}

// The bytes of a memfd: a size, and the pages that something wrote. A page that is not there reads as zeros and costs nothing, so that a file made
// large by ftruncate is not charged until it is written.
#[derive(Default)]
struct Data {
    size: u64,
    pages: BTreeMap<u64, Box<[u8; PAGE_BYTES]>>,
    mtime: i64,
}
impl Data {
    // Copies the bytes at pos into out; pos + out.len() is within the size.
    fn read_at(&self, pos: u64, out: &mut [u8]) {
        let mut done = 0usize;
        while done < out.len() {
            let at = pos.saturating_add(done as u64);
            let (idx, off) = (at / PAGE_BYTES as u64, (at % PAGE_BYTES as u64) as usize);
            let take = (PAGE_BYTES - off).min(out.len() - done);
            if let Some(dst) = out.get_mut(done..done + take) {
                match self.pages.get(&idx).and_then(|pg| pg.get(off..off + take)) {
                    Some(src) => dst.copy_from_slice(src),
                    None => dst.fill(0),
                }
            }
            done += take;
        }
    }
    // Writes the bytes at pos, taking a page of the budget for each page that is new. Returns how many bytes were written: fewer when the budget ran out.
    fn write_at(&mut self, p: &Proc, pos: u64, bytes: &[u8]) -> usize {
        let mut done = 0usize;
        while done < bytes.len() {
            let at = pos.saturating_add(done as u64);
            let (idx, off) = (at / PAGE_BYTES as u64, (at % PAGE_BYTES as u64) as usize);
            let take = (PAGE_BYTES - off).min(bytes.len() - done);
            if let std::collections::btree_map::Entry::Vacant(e) = self.pages.entry(idx) {
                if !p.charge(PAGE_BYTES as u64) {
                    break;
                }
                e.insert(Box::new([0; PAGE_BYTES]));
            }
            if let (Some(dst), Some(src)) = (self.pages.get_mut(&idx).and_then(|pg| pg.get_mut(off..off + take)), bytes.get(done..done + take)) {
                dst.copy_from_slice(src);
            }
            done += take;
        }
        if done > 0 {
            self.size = self.size.max(pos.saturating_add(done as u64));
        }
        done
    }
    // Sets the size: the pages past it go back to the budget, and the part of the last page past it is zeros again.
    fn set_size(&mut self, h: &Host, length: u64) {
        let keep = length.div_ceil(PAGE_BYTES as u64);
        let gone: Vec<u64> = self.pages.range(keep..).map(|(i, _)| *i).collect();
        for idx in &gone {
            self.pages.remove(idx);
        }
        h.state().release(gone.len() as u64 * PAGE_BYTES as u64);
        let tail = (length % PAGE_BYTES as u64) as usize;
        if tail != 0 {
            if let Some(page) = self.pages.get_mut(&(length / PAGE_BYTES as u64)).and_then(|pg| pg.get_mut(tail..)) {
                page.fill(0);
            }
        }
        self.size = length;
    }
}

// A file in the memory of the layer: the state of the open file (Special::Mem). Its pages are charged to the budget (Proc::charge in hooks.rs).
pub(crate) struct MemFd {
    data: RefCell<Data>,
    ino: u64,
    ctime: i64,
    // Set for a file the layer answers in place of a kernel's (procfs.rs): a regular file nobody can write, of the size and the owner a kernel reports.
    answer: Option<Answer>,
}
// What stat says of such a file, and which file system it is of.
#[derive(Clone, Copy)]
pub(crate) struct Answer {
    pub size: u64,
    pub uid: u32,
    pub gid: u32,
    pub magic: u64,
    // What a write fails with: the file has no write operation, and which errno a kernel gives depends on the file (the recording of /proc/stat says EIO).
    pub write_errno: i32,
    // What mmap fails with: no operation of the file maps it, and the errno depends on the file (the recording says EIO for /proc/stat, ENODEV for
    // /proc/PID/status and for the attributes of sysfs).
    pub map_errno: i32,
}
impl MemFd {
    // The whole of read, and of pread64 at pos: a count, or the negated errno.
    fn read_from(&self, p: &mut Proc, addr: u64, n: u64, pos: i64) -> i64 {
        if n == 0 {
            return 0;
        }
        // The kernel refuses a transfer whose end is not a file offset, before it looks at the buffer.
        if (pos as i128) + (n as i128) > i64::MAX as i128 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let data = self.data.borrow();
        let pos = pos as u64;
        if pos >= data.size {
            return 0;
        }
        let n = p.mem.reach(addr, n.min(IO_MAX).min(data.size - pos));
        if n == 0 {
            return err(ARMU_ERRNO_EFAULT);
        }
        let mut done = 0u64;
        let mut piece = vec![0u8; PIECE.min(n as usize)];
        while done < n {
            let take = (n - done).min(PIECE as u64) as usize;
            let Some(buf) = piece.get_mut(..take) else { break };
            data.read_at(pos + done, buf);
            if p.put(addr + done, buf).is_none() {
                return if done == 0 { err(ARMU_ERRNO_EFAULT) } else { done as i64 };
            }
            done += take as u64;
        }
        done as i64
    }

    // Where a write goes: at pos, or at the end of a file opened to append (pwrite64 too, as Linux does).
    fn write_at(&self, f: &File, pos: i64) -> i64 {
        if f.status.get() as u64 & O_APPEND != 0 {
            i64::try_from(self.data.borrow().size).unwrap_or(i64::MAX)
        } else {
            pos
        }
    }

    // The whole of write, and of pwrite64 at pos.
    fn write_to(&self, p: &mut Proc, addr: u64, n: u64, pos: i64) -> i64 {
        // A kernel opens such a file for writing and fails the write: the file has no write operation.
        if let Some(a) = &self.answer {
            return err(a.write_errno);
        }
        if n == 0 {
            return 0;
        }
        if (pos as i128) + (n as i128) > i64::MAX as i128 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let n = p.mem.reach(addr, n.min(IO_MAX));
        if n == 0 {
            return err(ARMU_ERRNO_EFAULT);
        }
        let mut data = self.data.borrow_mut();
        let mut done = 0u64;
        while done < n {
            let take = (n - done).min(PIECE as u64);
            let Some(bytes) = p.mem.read_vec(addr + done, take) else { return if done == 0 { err(ARMU_ERRNO_EFAULT) } else { done as i64 } };
            let wrote = data.write_at(p, pos as u64 + done, &bytes) as u64;
            done += wrote;
            if wrote < take {
                // The budget is out: what was written stays, and a call that wrote nothing says the file system is full.
                if done == 0 {
                    return err(ARMU_ERRNO_ENOSPC);
                }
                break;
            }
        }
        data.mtime = p.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0);
        done as i64
    }
}
impl Kind for MemFd {
    fn read(&self, p: &mut Proc, f: &File, addr: u64, n: u64) -> i64 {
        let r = self.read_from(p, addr, n, f.pos.get());
        if r > 0 {
            f.pos.set(f.pos.get() + r);
        }
        r
    }
    fn write(&self, p: &mut Proc, f: &File, addr: u64, n: u64) -> i64 {
        let at = self.write_at(f, f.pos.get());
        let r = self.write_to(p, addr, n, at);
        if r > 0 {
            f.pos.set(at + r);
        }
        r
    }
    fn at(&self, p: &mut Proc, f: &File, is_write: bool, addr: u64, n: u64, offset: i64) -> i64 {
        if is_write {
            self.write_to(p, addr, n, self.write_at(f, offset))
        } else {
            self.read_from(p, addr, n, offset)
        }
    }
    // A regular file of tmpfs, with no name: mode 0777, no links.
    fn stat(&self, p: &Proc, _f: &File) -> Option<ArmuHostStat> {
        let data = self.data.borrow();
        let changed = data.mtime.max(self.ctime);
        if let Some(a) = &self.answer {
            return Some(ArmuHostStat {
                ino: self.ino,
                size: a.size,
                atime_ns: self.ctime,
                mtime_ns: self.ctime,
                ctime_ns: self.ctime,
                mode: S_IFREG | 0o444,
                nlink: 1,
                uid: a.uid,
                gid: a.gid,
                rdev: 0,
                file_identity: 0,
                reserved: [0; 3],
            });
        }
        Some(ArmuHostStat {
            ino: self.ino,
            size: data.size,
            atime_ns: self.ctime,
            mtime_ns: changed,
            ctime_ns: changed,
            mode: S_IFREG | 0o777,
            nlink: 0,
            uid: p.uid,
            gid: p.gid,
            rdev: 0,
            file_identity: 0,
            reserved: [0; 3],
        })
    }
    fn fs_magic(&self) -> u64 {
        self.answer.map_or(TMPFS_MAGIC, |a| a.magic)
    }
    // A memory file keeps holes of its own, and the layer does not tell them: SEEK_DATA and SEEK_HOLE stop.
    fn seek(&self, p: &mut Proc, f: &File, offset: i64, whence: u64) -> i64 {
        let to = match whence {
            0 => Some(offset),
            1 => f.pos.get().checked_add(offset),
            2 => (self.data.borrow().size as i64).checked_add(offset),
            _ => return p.limit("lseek", "SEEK_DATA or SEEK_HOLE of a memory file", ""),
        };
        match to {
            Some(at) if at >= 0 => {
                f.pos.set(at);
                at
            }
            _ => err(ARMU_ERRNO_EINVAL),
        }
    }
    fn truncate(&self, p: &mut Proc, _f: &File, length: i64) -> i64 {
        if self.answer.is_some() {
            return err(ARMU_ERRNO_EINVAL);
        }
        let mut data = self.data.borrow_mut();
        data.set_size(&p.h, length as u64);
        data.mtime = p.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0);
        0
    }
    // A private mapping is a copy of the pages as they are now, as a mapping of a host file is. A shared one would have to follow the file both
    // ways, whatever its protection: the file is written through its descriptors, and unlike a host file the layer does not stop those writes
    // (mm.rs, write_stales), so the reason is the memory file's own.
    fn mmap(&self, p: &mut Proc, _f: &Rc<File>, addr: u64, len: u64, prot: u64, flags: u64, offset: u64) -> i64 {
        if let Some(a) = &self.answer {
            return err(a.map_errno);
        }
        if flags & MAP_SHARED != 0 {
            return p.limit("mmap", "a shared mapping of a memory file", "");
        }
        let span = page_up(len);
        if offset.checked_add(span).is_none_or(|e| e > i64::MAX as u64) {
            return err(ARMU_ERRNO_EOVERFLOW);
        }
        if p.filed.len() >= crate::guest::MAX_AREAS {
            return err(ARMU_ERRNO_ENOMEM);
        }
        let at = p.map(addr, len, prot, flags | MAP_ANONYMOUS, 0, 0, true);
        if at < 0 || p.stopped.is_some() {
            return at;
        }
        let at = at as u64;
        let data = self.data.borrow();
        for (idx, page) in data.pages.range(offset / PAGE_BYTES as u64..(offset + span) / PAGE_BYTES as u64) {
            if p.put(at + (idx * PAGE_BYTES as u64 - offset), &page[..]).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
        }
        p.filed.push((at, at + span));
        at as i64
    }
    // The last descriptor is closed: the pages go back to the budget.
    fn close(&self, f: &File) {
        if let Ok(data) = self.data.try_borrow() {
            f.host.state().release(data.pages.len() as u64 * PAGE_BYTES as u64);
        }
    }
}

// What a lock names: the inode its open file has.
#[derive(PartialEq)]
enum Key {
    // A file of the host: its inode number (the path when the host reports none).
    Host(u64, Vec<u8>),
    // A pipe, which both its ends share.
    Pipe(usize),
    // Any other file is an inode of its own, and the open file is the only one that has it.
    Own(usize),
}
struct Lock {
    owner: usize, // the address of the open file, while it lives
    key: Key,
    exclusive: bool,
}
fn key_of(f: &File) -> Key {
    if f.special.is_some() {
        Key::Own(f as *const File as usize)
    } else if let Some(pipe) = &f.pipe {
        Key::Pipe(Rc::as_ptr(pipe) as usize)
    } else if f.reopen {
        Key::Host(f.ino, if f.ino == 0 { f.path.clone() } else { Vec::new() })
    } else {
        Key::Own(f as *const File as usize)
    }
}

pub(crate) struct Group;
impl Hooks for Group {
    fn exit(p: &mut Proc, _wstatus: i32) {
        // The pidfds of the process are ready from now on.
        if let Ok(g) = p.h.state().handles.try_borrow() {
            for (pid, state) in g.pids.iter() {
                if *pid == p.pid {
                    if let Some(s) = state.upgrade() {
                        s.exited.set(true);
                    }
                }
            }
        }
    }
    fn kernel(k: &mut ArmuLinux, name: &str, a: [u64; 6]) -> Option<(i64, After)> {
        let r = match name {
            "pidfd_open" => pidfd_open(k, a),
            "pidfd_send_signal" => pidfd_send_signal(k, a),
            "pidfd_getfd" => pidfd_getfd(k, a),
            _ => return None,
        };
        Some((r, After::Return))
    }
}

fn pidfd_open(k: &mut ArmuLinux, a: [u64; 6]) -> i64 {
    let (pid, flags) = (a[0] as i32 as i64, a[1] as u32 as u64);
    if pid <= 0 || flags & !(PIDFD_NONBLOCK | 0x80) != 0 {
        return err(ARMU_ERRNO_EINVAL);
    }
    let Some(me) = k.procs.get_mut(k.cur) else { return err(ESRCH) };
    if !me.takes("pidfd_open", "flags", flags) {
        return 0;
    }
    // A process that exited and was not waited for is still a process to open; a thread that is not the leader of its process is not.
    let live = k.procs.iter().any(|p| p.pid == pid);
    let exited = !live && k.zombies.iter().any(|z| z.pid == pid);
    if !live && !exited {
        return err(if k.procs.iter().any(|p| p.each_thread().any(|t| t.tid == pid)) { ARMU_ERRNO_ENOENT } else { ESRCH });
    }
    let Some(me) = k.procs.get_mut(k.cur) else { return err(ESRCH) };
    let state = Rc::new(PidState { pid, exited: Cell::new(exited) });
    {
        let mut g = me.h.state().handles.borrow_mut();
        g.pids.retain(|(_, w)| w.strong_count() > 0);
        g.pids.push((pid, Rc::downgrade(&state)));
    }
    let mut f = File::new(me.h, -1, 2 | flags as u32);
    f.special = Some(Special::Pid(PidFd { state }));
    // A pidfd is close-on-exec whatever the flags say.
    me.install(Rc::new(f), true, 0)
}

// The process that a descriptor of p names as a pidfd, or the errno to return.
fn pidfd_of(p: &Proc, fd: i64) -> Result<Rc<PidState>, i64> {
    match p.file(fd as u64).and_then(|f| f.special.as_ref()) {
        Some(Special::Pid(pf)) => Ok(pf.state.clone()),
        _ => Err(err(ARMU_ERRNO_EBADF)),
    }
}

fn pidfd_send_signal(k: &mut ArmuLinux, a: [u64; 6]) -> i64 {
    let (fd, sig, info, flags) = (a[0] as i32 as i64, a[1] as i32 as i64, a[2], a[3] as u32 as u64);
    // The flags that name a scope are exclusive, and a flag that is not defined is refused before the descriptor is looked at.
    if flags & !7 != 0 || (flags & 7).count_ones() > 1 {
        return err(ARMU_ERRNO_EINVAL);
    }
    let me = k.procs.get(k.cur).map_or(0, |p| p.pid);
    let Some(caller) = k.procs.get_mut(k.cur) else { return err(ESRCH) };
    let state = match pidfd_of(caller, fd) {
        Ok(s) => s,
        Err(e) => return e,
    };
    if !(0..=64).contains(&sig) {
        return err(ARMU_ERRNO_EINVAL);
    }
    if !caller.takes("pidfd_send_signal", "flags", flags) {
        return 0;
    }
    if info != 0 {
        return caller.limit("pidfd_send_signal", "with a siginfo", "");
    }
    let pid = state.pid;
    let Some(i) = k.procs.iter().position(|p| p.pid == pid) else {
        // A child that exited and was not waited for still takes signals, without effect.
        return if k.zombies.iter().any(|z| z.pid == pid) { 0 } else { err(ESRCH) };
    };
    let Some(sender) = k.procs.get(k.cur) else { return err(ESRCH) };
    let uid = crate::syscall::calls::identity_state::creds(sender)[0].real;
    if !k.procs.get(i).is_some_and(|t| crate::syscall::calls::identity_state::may_signal(sender, t)) {
        return err(ARMU_ERRNO_EPERM);
    }
    if sig == 0 {
        return 0;
    }
    let Some(target) = k.procs.get_mut(i) else { return err(ESRCH) };
    if flags & 1 != 0 {
        // PIDFD_SIGNAL_THREAD: the thread that has the number of the process, which is its first.
        if !target.each_thread().any(|t| t.tid == pid) {
            return err(ESRCH);
        }
        super::sigevents_state::post(target, pid, sig as u64, super::sigevents_state::Instance::user(0, me as u32, uid));
    // SI_USER
    } else {
        target.post_user(sig as u64, 0, me as u32, uid); // SI_USER
    }
    // The turn of the sender ends, so that the other process acts on the signal first (as kill does).
    if i != k.cur {
        k.calls = CALLS_PER_TURN;
    }
    0
}

fn pidfd_getfd(k: &mut ArmuLinux, a: [u64; 6]) -> i64 {
    let (fd, target_fd, flags) = (a[0] as i32 as i64, a[1] as i32 as i64, a[2] as u32);
    if flags != 0 {
        return err(ARMU_ERRNO_EINVAL);
    }
    let Some(caller) = k.procs.get(k.cur) else { return err(ESRCH) };
    let state = match pidfd_of(caller, fd) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let pid = state.pid;
    // A process that exited has no files to take, whether or not it was waited for (the recording says ESRCH for both).
    let Some(target) = k.procs.iter().find(|p| p.pid == pid) else { return err(ESRCH) };
    // As the kernel asks of a process that reads the descriptors of another (ptrace_may_access with the real ids of the caller): the privilege, or the
    // real user of the caller is the real, effective and saved user of the target, and the same for the group.
    use crate::syscall::calls::identity_state::{creds, privileged, Cred};
    let allowed = k.procs.get(k.cur).is_some_and(|caller| {
        let (c, t) = (creds(caller), creds(target));
        let same = |c: Cred, t: Cred| t.real == c.real && t.eff == c.real && t.saved == c.real;
        privileged(caller) || caller.pid == pid || (same(c[0], t[0]) && same(c[1], t[1]))
    });
    if !allowed {
        return err(ARMU_ERRNO_EPERM);
    }
    let Some(file) = target.file(target_fd as u64).cloned() else { return err(ARMU_ERRNO_EBADF) };
    let Some(caller) = k.procs.get_mut(k.cur) else { return err(ESRCH) };
    caller.install(file, true, 0)
}

// memfd_create: the order of the kernel is the flags, then the name.
pub(crate) fn memfd_create(p: &mut Proc, name: u64, flags: u64) -> i64 {
    let flags = flags as u32 as u64;
    if (flags & MFD_HUGETLB == 0 && flags & !0x1f != 0) || (flags & MFD_EXEC != 0 && flags & MFD_NOEXEC_SEAL != 0) {
        return err(ARMU_ERRNO_EINVAL);
    }
    if let Err(e) = p.string_max(name, MFD_NAME_MAX + 1, ARMU_ERRNO_EINVAL) {
        return e;
    }
    if !p.takes("memfd_create", "flags", flags) {
        return 0;
    }
    let ino = {
        let mut g = p.h.state().handles.borrow_mut();
        g.next_ino = g.next_ino.saturating_add(1);
        g.next_ino
    };
    let now = p.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0);
    let mut f = File::new(p.h, -1, 2 | O_LARGEFILE);
    f.special = Some(Special::Mem(MemFd { data: RefCell::new(Data::default()), ino, ctime: now, answer: None }));
    p.install(Rc::new(f), flags & MFD_CLOEXEC != 0, 0)
}

impl File {
    // Whether the open file is one the layer answers in place of a kernel's.
    pub(crate) fn is_answer(&self) -> bool {
        matches!(&self.special, Some(Special::Mem(m)) if m.answer.is_some())
    }
}

// A descriptor of an open file of the layer's own: the bytes of `text`, read from the start, whose stat is `answer`. `flags` are those of openat: the access
// mode, O_NONBLOCK and O_CLOEXEC are kept. The pages are charged to the budget as a memfd's are, and the bytes are a copy: the file does not follow what it
// describes after it is opened, as a read of a kernel's file does not once it has been made.
pub(crate) fn open_answer(p: &mut Proc, text: &[u8], answer: Answer, flags: u64) -> i64 {
    let ino = {
        let mut g = p.h.state().handles.borrow_mut();
        g.next_ino = g.next_ino.saturating_add(1);
        g.next_ino
    };
    let now = p.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0);
    let mut data = Data::default();
    if data.write_at(p, 0, text) < text.len() {
        p.h.state().release(data.pages.len() as u64 * PAGE_BYTES as u64);
        return err(ARMU_ERRNO_ENOMEM);
    }
    let mut f = File::new(p.h, -1, ((flags & (0o3 | O_NONBLOCK)) as u32) | crate::abi!(p, flags as u32 & O_LARGEFILE, O_LARGEFILE));
    f.special = Some(Special::Mem(MemFd { data: RefCell::new(data), ino, ctime: now, answer: Some(answer) }));
    p.install(Rc::new(f), flags & 0o2000000 != 0, 0)
}

// flock. The lock belongs to the open file, not to a descriptor or a process, so a duplicate and a child share it and the last close of the file
// releases it. Changing the kind of a lock takes the old one away first and then looks for a conflict, as a kernel does: a refused change leaves
// no lock at all.
pub(crate) fn flock(p: &mut Proc, fd: u64, op: u64) -> i64 {
    let (fd, op) = (fd as u32 as u64, op as u32 as u64);
    if op & LOCK_MAND != 0 {
        return 0;
    }
    let cmd = op & !LOCK_NB;
    if !matches!(cmd, LOCK_SH | LOCK_EX | LOCK_UN) {
        return err(ARMU_ERRNO_EINVAL);
    }
    let Some(f) = p.file(fd).filter(|f| f.status.get() as u64 & O_PATH == 0).cloned() else { return err(ARMU_ERRNO_EBADF) };
    let me = Rc::as_ptr(&f) as usize;
    let key = key_of(&f);
    let wait = {
        let mut g = p.h.state().handles.borrow_mut();
        let locks = &mut g.locks;
        let mine = locks.iter().position(|l| l.owner == me);
        if cmd == LOCK_UN {
            if let Some(i) = mine {
                locks.remove(i);
            }
            return 0;
        }
        let exclusive = cmd == LOCK_EX;
        match mine {
            Some(i) if locks.get(i).is_some_and(|l| l.exclusive == exclusive) => return 0,
            Some(i) => {
                locks.remove(i);
            }
            None => {}
        }
        if locks.iter().any(|l| l.key == key && (exclusive || l.exclusive)) {
            if op & LOCK_NB != 0 {
                return err(ARMU_ERRNO_EAGAIN);
            }
            true
        } else {
            locks.push(Lock { owner: me, key, exclusive });
            false
        }
    };
    // The call runs again at every turn until the lock is free, so that an unlock is never missed.
    if wait {
        p.wait_for(Wait::Retry, None)
    } else {
        0
    }
}

// The last descriptor of an open file of any kind is closed in every process, and the file is dropped next: what is held on the open file (a lock of
// flock) ends. The address of f names the open file while it lives. No process is at hand; f.host.state() is.
pub(crate) fn file_closed(f: &File) {
    if let Ok(mut g) = f.host.state().handles.try_borrow_mut() {
        let me = f as *const File as usize;
        g.locks.retain(|l| l.owner != me);
    }
}
