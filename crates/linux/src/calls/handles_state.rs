// The state of the handles: pidfd_open, pidfd_send_signal, pidfd_getfd, memfd_create and flock (rows in processes.rs).
// The shared code holds one value of each type below and calls the hooks (hooks.rs describes the seam).
//
// A pidfd names a process by its number, which the run never gives to another process, and is ready for reading from the exit of the process. A memfd
// is a file the layer keeps: its pages exist only where something was written, and each one is charged to the budget of hooks.rs. A lock of flock is
// held by an open file and conflicts with the locks of the other open files of the same inode.
use super::hooks::{Hooks, Kind};
use crate::events::POLLIN;
use crate::host::*;
use crate::report::PROT_WRITE;
use crate::shared::{inside, Object, ObjectAt};
use crate::syscall::{err, O_PATH};
use crate::thread::Wait;
use crate::{page_up, After, ArmuLinux, File, Proc, Special, CALLS_PER_TURN};
use std::cell::Cell;
use std::rc::{Rc, Weak};

const ESRCH: i32 = 3;
const EOPNOTSUPP: i32 = 95;
pub(crate) const FALLOC_KEEP_SIZE: u64 = 1;
pub(crate) const FALLOC_PUNCH_HOLE: u64 = 2;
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
const MFD_ALLOW_SEALING: u64 = 2;
const MFD_HUGETLB: u64 = 4;
const MFD_NOEXEC_SEAL: u64 = 8;
const MFD_EXEC: u64 = 0x10;
// The longest name, not counting the NUL (the kernel puts "memfd:" before it in a name of at most 255 bytes).
const MFD_NAME_MAX: u64 = 249;
const MFD_HUGE_MASK: u64 = 0x3f << 26;
const ENOSYS: i32 = 38;
const EBUSY: i32 = 16;
const F_ADD_SEALS: u64 = 1033;
const F_SEAL_SEAL: u32 = 1;
const F_SEAL_SHRINK: u32 = 2;
const F_SEAL_GROW: u32 = 4;
const F_SEAL_WRITE: u32 = 8;
const F_SEAL_FUTURE_WRITE: u32 = 0x10;
// The seals under which no call changes a byte of the file.
pub(crate) const F_SEALS_AGAINST_WRITING: u32 = F_SEAL_WRITE | F_SEAL_FUTURE_WRITE;
const F_SEAL_EXEC: u32 = 0x20;
const F_ALL_SEALS: u32 = 0x3f;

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

struct Data {
    object: Rc<Object>,
    mtime: Cell<i64>,
    mode: Cell<u32>,
}

impl File {
    pub(crate) fn memfd(&self) -> Option<&MemFd> {
        match &self.special {
            Some(Special::Mem(m)) => Some(m),
            _ => None,
        }
    }
}

pub(crate) struct MemFd {
    data: Rc<Data>,
    ino: u64,
    ctime: i64,
    name: Vec<u8>, // the name memfd_create was given
}
impl MemFd {
    pub(crate) fn name(&self) -> &[u8] {
        &self.name
    }
    // The same file, for another open of it.
    pub(crate) fn share(&self) -> MemFd {
        MemFd { data: self.data.clone(), ino: self.ino, ctime: self.ctime, name: self.name.clone() }
    }
    // 0, or -EPERM where a seal keeps the file from shrinking.
    pub(crate) fn clear(&self, p: &mut Proc) -> i64 {
        self.set_size(p, 0)
    }
    fn set_size(&self, p: &mut Proc, length: u64) -> i64 {
        let (size, seals) = (self.data.object.size(), self.data.object.seals.get());
        if (length < size && seals & F_SEAL_SHRINK != 0) || (length > size && seals & F_SEAL_GROW != 0) {
            return err(ARMU_ERRNO_EPERM);
        }
        p.resize_object(&self.data.object, length);
        self.changed(p);
        0
    }
    fn changed(&self, p: &mut Proc) {
        p.shared_bytes_changed(&self.data.object);
        self.data.mtime.set(p.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0));
    }
    pub(crate) fn size(&self) -> u64 {
        self.data.object.size()
    }
    // fallocate of the range [offset, end), as tmpfs answers it.
    pub(crate) fn allocate(&self, p: &mut Proc, mode: u64, offset: u64, end: u64) -> i64 {
        if mode & !(FALLOC_KEEP_SIZE | FALLOC_PUNCH_HOLE) != 0 {
            return err(EOPNOTSUPP);
        }
        let (object, seals) = (&self.data.object, self.data.object.seals.get());
        if mode & FALLOC_PUNCH_HOLE != 0 {
            if seals & F_SEALS_AGAINST_WRITING != 0 {
                return err(ARMU_ERRNO_EPERM);
            }
            object.zero(offset, end);
            self.changed(p);
            return 0;
        }
        if seals & F_SEAL_GROW != 0 && end > object.size() {
            return err(ARMU_ERRNO_EPERM);
        }
        if mode & FALLOC_KEEP_SIZE == 0 && end > object.size() {
            return self.set_size(p, end);
        }
        0
    }
    // fchmod: the seal on execution keeps the bits of execution as they are.
    pub(crate) fn chmod(&self, mode: u64) -> i64 {
        let mode = mode as u32 & 0o7777;
        if self.data.object.seals.get() & F_SEAL_EXEC != 0 && (self.data.mode.get() ^ mode) & 0o111 != 0 {
            return err(ARMU_ERRNO_EPERM);
        }
        self.data.mode.set(mode);
        0
    }
    // fchown: the file keeps the owner of the process. A change of owner clears the set-id bits, as for any file.
    pub(crate) fn chown(&self, p: &mut Proc, uid: u32, gid: u32) -> i64 {
        if (uid != ARMU_HOST_ID_KEEP && uid != p.uid) || (gid != ARMU_HOST_ID_KEEP && gid != p.gid) {
            return p.limit("fchown", "that gives a memfd another owner", "");
        }
        let mode = self.data.mode.get();
        let group = if mode & 0o010 != 0 { 0o2000 } else { 0 };
        self.data.mode.set(mode & !0o4000 & !group);
        0
    }
    // The whole of read, and of pread64 at pos: a count, or the negated errno.
    fn read_from(&self, p: &mut Proc, f: &File, addr: u64, n: u64, pos: i64) -> i64 {
        if f.writes() {
            return err(ARMU_ERRNO_EBADF);
        }
        if n == 0 {
            return 0;
        }
        // The kernel refuses a transfer whose end is not a file offset, before it looks at the buffer.
        if (pos as i128) + (n as i128) > i64::MAX as i128 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let (object, pos) = (&self.data.object, pos as u64);
        if pos >= object.size() {
            return 0;
        }
        let n = p.mem.reach_to_write(addr, n.min(IO_MAX).min(object.size() - pos));
        if n == 0 {
            return err(ARMU_ERRNO_EFAULT);
        }
        let mut done = 0u64;
        let mut piece = vec![0u8; PIECE.min(n as usize)];
        while done < n {
            let take = (n - done).min(PIECE as u64) as usize;
            let Some(buf) = piece.get_mut(..take) else { break };
            object.copy_out(pos + done, buf);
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
            i64::try_from(self.data.object.size()).unwrap_or(i64::MAX)
        } else {
            pos
        }
    }

    // The whole of write, and of pwrite64 at pos.
    fn write_to(&self, p: &mut Proc, f: &File, addr: u64, n: u64, pos: i64) -> i64 {
        if f.status.get() & 3 == 0 {
            return err(ARMU_ERRNO_EBADF);
        }
        if n == 0 {
            return 0;
        }
        if (pos as i128) + (n as i128) > i64::MAX as i128 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let (object, seals) = (&self.data.object, self.data.object.seals.get());
        if seals & F_SEALS_AGAINST_WRITING != 0 {
            return err(ARMU_ERRNO_EPERM);
        }
        let mut n = n.min(IO_MAX);
        // A kernel writes page by page of the file: a file that may not grow takes the pages of the write that end inside it.
        if seals & F_SEAL_GROW != 0 && n > 0 {
            n = inside(object.size(), pos as u64, n);
            if n == 0 {
                return err(ARMU_ERRNO_EPERM);
            }
        }
        let n = p.mem.reach(addr, n);
        if n == 0 {
            return err(ARMU_ERRNO_EFAULT);
        }
        let size = object.size();
        let mut done = 0u64;
        while done < n {
            let take = (n - done).min(PIECE as u64);
            let Some(bytes) = p.mem.read_vec(addr + done, take) else { return if done == 0 { err(ARMU_ERRNO_EFAULT) } else { done as i64 } };
            let wrote = object.copy_in(pos as u64 + done, &bytes) as u64;
            done += wrote;
            if wrote > 0 {
                object.extend_to(pos as u64 + done);
            }
            if wrote < take {
                // The budget is out: what was written stays, and a call that wrote nothing says the file system is full.
                if done == 0 {
                    return err(ARMU_ERRNO_ENOSPC);
                }
                break;
            }
        }
        p.uncover(object, size);
        p.shared_bytes_changed(object);
        self.data.mtime.set(p.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0));
        done as i64
    }
}
impl Kind for MemFd {
    fn read(&self, p: &mut Proc, f: &File, addr: u64, n: u64) -> i64 {
        let r = self.read_from(p, f, addr, n, f.pos.get());
        if r > 0 {
            f.pos.set(f.pos.get() + r);
        }
        r
    }
    fn write(&self, p: &mut Proc, f: &File, addr: u64, n: u64) -> i64 {
        let at = self.write_at(f, f.pos.get());
        let r = self.write_to(p, f, addr, n, at);
        if r > 0 {
            f.pos.set(at + r);
        }
        r
    }
    fn at(&self, p: &mut Proc, f: &File, is_write: bool, addr: u64, n: u64, offset: i64) -> i64 {
        if is_write {
            self.write_to(p, f, addr, n, self.write_at(f, offset))
        } else {
            self.read_from(p, f, addr, n, offset)
        }
    }
    // A regular file of tmpfs, with no name: mode 0777, no links.
    fn stat(&self, p: &Proc, _f: &File) -> Option<ArmuHostStat> {
        let changed = self.data.mtime.get().max(self.ctime);
        Some(ArmuHostStat {
            ino: self.ino,
            size: self.data.object.size(),
            atime_ns: self.ctime,
            mtime_ns: changed,
            ctime_ns: changed,
            mode: S_IFREG | self.data.mode.get(),
            nlink: 0,
            uid: p.uid,
            gid: p.gid,
            rdev: 0,
            file_identity: 0,
            reserved: [0; 3],
        })
    }
    fn fs_magic(&self) -> u64 {
        TMPFS_MAGIC
    }
    // A memory file keeps holes of its own, and the layer does not tell them: SEEK_DATA and SEEK_HOLE stop.
    fn seek(&self, p: &mut Proc, f: &File, offset: i64, whence: u64) -> i64 {
        let to = match whence {
            0 => Some(offset),
            1 => f.pos.get().checked_add(offset),
            2 => (self.data.object.size() as i64).checked_add(offset),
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
    fn truncate(&self, p: &mut Proc, f: &File, length: i64) -> i64 {
        if f.status.get() & 3 == 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        self.set_size(p, length as u64)
    }
    fn mmap(&self, p: &mut Proc, f: &Rc<File>, addr: u64, len: u64, prot: u64, flags: u64, offset: u64) -> i64 {
        if f.writes() {
            return err(ARMU_ERRNO_EACCES);
        }
        if flags & MAP_SHARED != 0 {
            let writable = f.status.get() & 3 == 2;
            if prot & PROT_WRITE as u64 != 0 && !writable {
                return err(ARMU_ERRNO_EACCES);
            }
            if offset.checked_add(page_up(len)).is_none_or(|e| e > i64::MAX as u64) {
                return err(ARMU_ERRNO_EOVERFLOW);
            }
            let sealed = self.data.object.seals.get() & F_SEALS_AGAINST_WRITING != 0;
            if sealed && prot & PROT_WRITE as u64 != 0 {
                return err(ARMU_ERRNO_EPERM);
            }
            let at = ObjectAt { object: self.data.object.clone(), offset };
            return p.map_object(addr, len, prot, flags, at, sealed || !writable, "of a memory file");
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
        let (object, page_bytes) = (&self.data.object, PAGE_BYTES as u64);
        let mut page = vec![0u8; PAGE_BYTES];
        for index in object.residents(offset / page_bytes, (offset + span) / page_bytes) {
            object.copy_out(index * page_bytes, &mut page);
            if p.put_for_embedder(at + (index * page_bytes - offset), &page).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
        }
        // As a private mapping of any file there (mm.rs): an access to a page wholly past the end is SIGBUS.
        let held = page_up(object.size()).saturating_sub(offset);
        if held < span {
            if at >= p.mem.lazy_lo() {
                p.mem.guard_beyond(at + held, at + span);
            }
            p.vm.set_past_end(at, at + span, object, offset);
        }
        p.filed.push((at, at + span));
        at as i64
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
    if let Some(Special::Mem(m)) = &f.special {
        Key::Own(Rc::as_ptr(&m.data) as usize)
    } else if f.special.is_some() {
        Key::Own(f as *const File as usize)
    } else if let Some(pipe) = &f.pipe {
        Key::Pipe(Rc::as_ptr(pipe) as usize)
    } else if f.reopen {
        Key::Host(f.ino, if f.ino == 0 { f.path() } else { Vec::new() })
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
    // PIDFD_THREAD, of a newer kernel than the one reported.
    if flags & !PIDFD_NONBLOCK != 0 {
        return err(ARMU_ERRNO_EINVAL);
    }
    // A process that exited and was not waited for is still a process to open; a thread that is not the leader of its process is not.
    let live = k.procs.iter().any(|p| p.pid == pid);
    let exited = !live && k.zombies.iter().any(|z| z.pid == pid);
    if !live && !exited {
        return err(if k.procs.iter().any(|p| p.each_thread().any(|t| t.tid == pid)) { ARMU_ERRNO_ENOENT } else { ESRCH });
    }
    let Some(me) = k.procs.get_mut(k.cur) else { return err(ESRCH) };
    open_pidfd(me, pid, exited, flags)
}

// Installs in me the descriptor that names process pid, and returns it or the errno.
pub(crate) fn open_pidfd(me: &mut Proc, pid: i64, exited: bool, flags: u64) -> i64 {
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

pub(crate) fn pid_of(p: &Proc, fd: i64) -> Result<i64, i64> {
    pidfd_of(p, fd).map(|state| state.pid)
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
    // PIDFD_SIGNAL_PROCESS_GROUP, of a newer kernel than the one reported.
    if flags & 4 != 0 {
        return err(ARMU_ERRNO_EINVAL);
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
    use crate::syscall::calls::identity_state::{capable, creds, Cred, CAP_SYS_PTRACE};
    let allowed = k.procs.get(k.cur).is_some_and(|caller| {
        let (c, t) = (creds(caller), creds(target));
        let same = |c: Cred, t: Cred| t.real == c.real && t.eff == c.real && t.saved == c.real;
        capable(caller, CAP_SYS_PTRACE) || caller.pid == pid || (same(c[0], t[0]) && same(c[1], t[1]))
    });
    if !allowed {
        return err(ARMU_ERRNO_EPERM);
    }
    let Some(file) = target.file(target_fd as u64).cloned() else { return err(ARMU_ERRNO_EBADF) };
    let Some(caller) = k.procs.get_mut(k.cur) else { return err(ESRCH) };
    caller.install(file, true, 0)
}

// memfd_create: the order of the kernel is the flags, then the name, then the file.
pub(crate) fn memfd_create(p: &mut Proc, name: u64, flags: u64) -> i64 {
    let flags = flags as u32 as u64;
    let huge = flags & MFD_HUGETLB != 0;
    let known = MFD_CLOEXEC | MFD_ALLOW_SEALING | MFD_HUGETLB | MFD_NOEXEC_SEAL | MFD_EXEC | if huge { MFD_HUGE_MASK } else { 0 };
    if flags & !known != 0 || (flags & MFD_EXEC != 0 && flags & MFD_NOEXEC_SEAL != 0) {
        return err(ARMU_ERRNO_EINVAL);
    }
    let name = match p.string_max(name, MFD_NAME_MAX + 1, ARMU_ERRNO_EINVAL) {
        Ok(n) => n,
        Err(e) => return e,
    };
    // A kernel built without huge pages.
    if huge {
        return err(ENOSYS);
    }
    let ino = {
        let mut g = p.h.state().handles.borrow_mut();
        g.next_ino = g.next_ino.saturating_add(1);
        g.next_ino
    };
    let now = p.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0);
    let noexec = flags & MFD_NOEXEC_SEAL != 0;
    let seals = if noexec {
        F_SEAL_EXEC
    } else if flags & MFD_ALLOW_SEALING != 0 {
        0
    } else {
        F_SEAL_SEAL
    };
    let shown = [b"/memfd:".as_slice(), &name, b" (deleted)"].concat();
    let object = Object::named(p.h, p.size, 0, ino, shown);
    object.seals.set(seals);
    let data = Data { object, mtime: Cell::new(0), mode: Cell::new(if noexec { 0o666 } else { 0o777 }) };
    let mut f = File::new(p.h, -1, 2 | O_LARGEFILE);
    f.special = Some(Special::Mem(MemFd { data: Rc::new(data), ino, ctime: now, name }));
    p.install(Rc::new(f), flags & MFD_CLOEXEC != 0, 0)
}

// The seals of a file: those of a memory file, the seal against seals of any other regular file of a tmpfs, and none (EINVAL) of the rest.
fn held_seals(p: &mut Proc, f: &File) -> Result<u32, i64> {
    if let Some(m) = f.memfd() {
        return Ok(m.data.object.seals.get());
    }
    if f.plain() && p.statfs_of(f).is_ok_and(|s| s.kind == TMPFS_MAGIC) {
        return Ok(F_SEAL_SEAL);
    }
    Err(err(ARMU_ERRNO_EINVAL))
}

pub(crate) fn seals(p: &mut Proc, f: &File, cmd: u64, arg: u64) -> i64 {
    if cmd != F_ADD_SEALS {
        return held_seals(p, f).map_or_else(|e| e, i64::from);
    }
    // The order of a kernel: the descriptor can write, the file has seals, the seals exist, more may be added.
    if !matches!(f.status.get() & 3, 1 | 2) {
        return err(ARMU_ERRNO_EPERM);
    }
    let held = match held_seals(p, f) {
        Ok(held) => held,
        Err(e) => return e,
    };
    let mut add = arg as u32;
    if add & !F_ALL_SEALS != 0 {
        return err(ARMU_ERRNO_EINVAL);
    }
    // A file that is no memory file holds the seal against seals.
    let Some(memfd) = f.memfd().filter(|_| held & F_SEAL_SEAL == 0) else { return err(ARMU_ERRNO_EPERM) };
    let data = &memfd.data;
    // The seal on execution of a file that may be executed keeps its bytes too.
    if add & F_SEAL_EXEC != 0 && data.mode.get() & 0o111 != 0 {
        add |= F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE | F_SEAL_FUTURE_WRITE;
    }
    if add & F_SEAL_WRITE != 0 && held & F_SEAL_WRITE == 0 && p.may_map_writably(&data.object) {
        return err(EBUSY);
    }
    #[cfg(armuser_sched_trace)]
    if add & !held & F_SEAL_WRITE != 0 {
        data.object.record_seal();
    }
    data.object.seals.set(held | add);
    0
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
