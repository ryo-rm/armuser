// The state of the queues: the POSIX message queues (mq_*) and the calls that remove extended attributes (rows in ipc.rs).
// The shared code holds one value of each type below and calls the hooks (hooks.rs describes the seam).
//
// A queue lives in the table of names (Global) and in every open file that names it (MqFd); an unlinked queue lives while a file is open. Its messages are
// charged to the budget (Proc::charge): the bytes of the message and OVERHEAD, so that a queue of empty messages is bounded too, and the queue itself
// costs its name and OVERHEAD. The charge is given back as a message leaves and when the last file of an unlinked queue closes.
// Waiting runs the call again at every turn of the thread (Proc::park), so a message or a slot that appears is never missed.
use super::hooks::{Hooks, Kind};
use crate::events::{Parked, POLLIN, POLLOUT};
use crate::ARMU_STOP_UNIMPLEMENTED;

use super::identity_state;
use crate::syscall::*;
use crate::{File, Proc, Special};
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::rc::{Rc, Weak};

const O_ACCMODE: u64 = 3;
const O_CREAT: u64 = 0o100;
const O_EXCL: u64 = 0o200;
const O_NONBLOCK: u64 = 0o4000;
const EBUSY: i32 = 16;
const EMSGSIZE: i32 = 90;
const ETIMEDOUT: i32 = 110;
const SI_MESGQ: i32 = -3;
const SIGEV_SIGNAL: i32 = 0;
const SIGEV_NONE: i32 = 1;
const SIGEV_THREAD: i32 = 2;
const MQ_PRIO_MAX: u64 = 32768;
// The limits of a kernel for the user that may exceed the soft ones (mq_overview(7)).
const HARD_MSGMAX: i64 = 65536;
const HARD_MSGSIZEMAX: i64 = 16 << 20;
const NAME_MAX: usize = 255;
// What a queue and a message cost beyond their bytes.
const OVERHEAD: u64 = 64;
// The size of the file that a descriptor reads and seeks in: a constant of the kernel, as the recording shows (SEEK_END of any queue).
const FILE_SIZE: i64 = 80;
const MQUEUE_MAGIC: u64 = 0x1980_0202;

struct Notify {
    pid: i64,
    file: usize, // the open file that registered it: only its close removes the registration
    kind: i32,   // SIGEV_SIGNAL or SIGEV_NONE
    signo: i32,
    value: u64,
}

struct Queue {
    maxmsg: u64,
    msgsize: u64,
    msgs: VecDeque<(u32, Vec<u8>)>, // the highest priority first, the oldest first within one
    qsize: u64,
    charged: u64, // what the queue holds of the budget
    quota: u64,   // what it counts against RLIMIT_MSGQUEUE: maxmsg * (pointer size + msgsize), until it is freed
    opens: usize, // the open files that name it
    linked: bool,
    notify: Option<Notify>,
    // The threads blocked in mq_timedreceive: a message that arrives for one of them does not notify. A thread that a signal ended while it waited cannot
    // be told from one that waits, so its entry stays until it calls again or ends.
    receivers: Vec<(i64, i64)>,
    // The messages that arrived and the messages that left so far: the wake-ups of the readers and of the writers (events::wakes).
    wakes: (u64, u64),
}
type Shared = Rc<RefCell<Queue>>;

// What every process shares (the queues by name): HostState::queues, reached as p.h.state().queues or f.host.state().queues. It owns no File: it is
// dropped after the processes.
#[derive(Default)]
pub(crate) struct Global {
    names: BTreeMap<Vec<u8>, Shared>,
    live: Vec<Weak<RefCell<Queue>>>, // every queue that is linked or open, for the exit of a process
    quota: std::cell::Cell<u64>, // the sum of Queue::quota of the queues that exist (a Cell, so that a close can give back while the table is read)
}

// A descriptor of a message queue: the state of the open file (Special::Queue). The bytes of the messages are charged to the budget (Proc::charge in hooks.rs).
pub(crate) struct MqFd {
    q: Shared,
}

impl Queue {
    // Gives the whole charge back: the last file of an unlinked queue is closed.
    fn free(&mut self, p_state: &HostState) {
        p_state.release(self.charged);
        self.charged = 0;
        if let Ok(g) = p_state.queues.try_borrow() {
            g.quota.set(g.quota.get().saturating_sub(self.quota));
        }
        self.quota = 0;
        self.msgs.clear();
        self.qsize = 0;
    }
    fn the_text(&self) -> Vec<u8> {
        let (notify, signo, pid) = match &self.notify {
            Some(n) => (n.kind, if n.kind == SIGEV_SIGNAL { n.signo } else { 0 }, n.pid),
            None => (0, 0, 0),
        };
        format!("QSIZE:{:<10} NOTIFY:{:<5} SIGNO:{:<5} NOTIFY_PID:{:<6}\n", self.qsize, notify, signo, pid).into_bytes()
    }
}

impl Kind for MqFd {
    fn read(&self, p: &mut Proc, f: &File, addr: u64, n: u64) -> i64 {
        if f.status.get() as u64 & O_ACCMODE == 1 {
            return err(ARMU_ERRNO_EBADF);
        }
        let text = self.q.borrow().the_text();
        let pos = f.pos.get().max(0) as usize;
        let take = (text.len().saturating_sub(pos) as u64).min(n) as usize;
        if take == 0 {
            return 0;
        }
        if p.put(addr, &text[pos..pos + take]).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        f.pos.set((pos + take) as i64);
        take as i64
    }
    fn poll(&self, _f: &File, events: u16, _pending: u64) -> u16 {
        let Ok(q) = self.q.try_borrow() else { return 0 };
        (if q.msgs.is_empty() { 0 } else { events & POLLIN }) | (if (q.msgs.len() as u64) < q.maxmsg { events & POLLOUT } else { 0 })
    }
    fn wakes(&self, _f: &File, _posted: u64) -> (u64, u64) {
        self.q.try_borrow().map_or((0, 0), |q| q.wakes)
    }
    fn fs_magic(&self) -> u64 {
        MQUEUE_MAGIC
    }
    // The file is the text of read, 80 bytes long for every queue.
    fn seek(&self, p: &mut Proc, f: &File, offset: i64, whence: u64) -> i64 {
        let at = match whence {
            0 => offset,
            1 => f.pos.get().saturating_add(offset),
            2 => FILE_SIZE.saturating_add(offset),
            // SEEK_DATA and SEEK_HOLE of a queue: the layer tells no holes of a file it makes up.
            _ => {
                return p
                    .stop(ARMU_STOP_UNIMPLEMENTED, &format!("unimplemented lseek of a message queue with whence {} and offset {}", whence, offset))
            }
        };
        if at < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        f.pos.set(at);
        at
    }
    fn at(&self, p: &mut Proc, f: &File, is_write: bool, addr: u64, n: u64, offset: i64) -> i64 {
        if is_write {
            return err(ARMU_ERRNO_EINVAL);
        }
        let saved = f.pos.get();
        f.pos.set(offset);
        let r = self.read(p, f, addr, n);
        f.pos.set(saved);
        r
    }
    // The last descriptor of the open file is closed everywhere. The registration of a notification goes with the descriptor that made it, which only
    // the last close shows here.
    fn close(&self, f: &File) {
        let Ok(mut q) = self.q.try_borrow_mut() else { return };
        q.opens = q.opens.saturating_sub(1);
        if q.notify.as_ref().is_some_and(|n| n.file == f as *const File as usize) {
            q.notify = None;
        }
        if q.opens == 0 && !q.linked {
            q.free(f.host.state());
        }
    }
}

pub(crate) struct Group;
impl Hooks for Group {
    fn exec(p: &mut Proc) {
        forget(p, false);
    }
    fn exit(p: &mut Proc, _wstatus: i32) {
        forget(p, false);
    }
    fn thread_exit(p: &mut Proc) {
        forget(p, true);
    }
}

// A process that ends or execs holds no registration and waits for no message; a thread that ends waits for none.
fn forget(p: &mut Proc, thread_only: bool) {
    let (pid, tid) = (p.pid, p.th.tid);
    let Ok(g) = p.h.state().queues.try_borrow() else { return };
    for q in g.live.iter().filter_map(Weak::upgrade) {
        let Ok(mut q) = q.try_borrow_mut() else { continue };
        q.receivers.retain(|r| if thread_only { r.1 != tid } else { r.0 != pid });
        if !thread_only && q.notify.as_ref().is_some_and(|n| n.pid == pid) {
            q.notify = None;
        }
    }
}

// The queue of a descriptor and its open file; None for a descriptor that is not a message queue (EBADF).
fn queue_of(p: &Proc, fd: u64) -> Option<(Rc<File>, Shared)> {
    let f = p.file(fd)?.clone();
    let q = match &f.special {
        Some(Special::Queue(k)) => k.q.clone(),
        _ => return None,
    };
    Some((f, q))
}

// The name of a queue as the system calls take it: no slash, so that the kernel's lookup of a name in the root of its file system is all there is to it.
fn check_name(name: &[u8]) -> Result<(), i64> {
    if name.is_empty() {
        return Err(err(ARMU_ERRNO_ENOENT));
    }
    if name.len() > NAME_MAX {
        return Err(err(ARMU_ERRNO_ENAMETOOLONG));
    }
    if name.contains(&b'/') || name == b"." || name == b".." {
        return Err(err(ARMU_ERRNO_EACCES));
    }
    Ok(())
}

// struct mq_attr: eight longs, of which the first four count.
fn attr_bytes(flags: u64, maxmsg: u64, msgsize: u64, curmsgs: u64) -> Vec<u8> {
    let mut b = vec![0u8; 64];
    for (i, v) in [flags, maxmsg, msgsize, curmsgs].iter().enumerate() {
        b[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
    }
    b
}

// The absolute time of a call, in nanoseconds on the realtime clock, and whether the timespec is valid (a call checks that after the priority). Err is the
// answer of the call.
fn abs_timeout(p: &Proc, addr: u64) -> Result<Option<(bool, i64)>, i64> {
    if addr == 0 {
        return Ok(None);
    }
    let Some(b) = crate::abi!(p, p.arm_time_bytes(addr), p.mem.read_array::<16>(addr)) else { return Err(err(ARMU_ERRNO_EFAULT)) };
    let (sec, nsec) = (i64::from_le_bytes(b[..8].try_into().unwrap_or([0; 8])), i64::from_le_bytes(b[8..].try_into().unwrap_or([0; 8])));
    Ok(Some((sec >= 0 && (0..1_000_000_000).contains(&nsec), sec.saturating_mul(1_000_000_000).saturating_add(nsec))))
}

pub(crate) fn mq_open(p: &mut Proc, a: [u64; 6]) -> i64 {
    let oflag = a[1] as u32 as u64;
    if !p.takes("mq_open", "oflag", oflag) {
        return 0;
    }
    // The permissions of a queue are not modelled: root has them all.
    if !identity_state::capable(p, identity_state::CAP_DAC_OVERRIDE) {
        return p.limit("mq_open", "as a user other than root", "");
    }
    let name = match p.string(a[0]) {
        Ok(n) => n,
        Err(e) => return e,
    };
    let creating = oflag & O_CREAT != 0;
    let attr = if creating && a[3] != 0 {
        match crate::abi!(p, p.arm_mq_attr(a[3]), p.mem.read_array::<64>(a[3])) {
            Some(b) => Some((i64::from_le_bytes(b[8..16].try_into().unwrap_or([0; 8])), i64::from_le_bytes(b[16..24].try_into().unwrap_or([0; 8])))),
            None => return err(ARMU_ERRNO_EFAULT),
        }
    } else {
        None
    };
    if let Err(e) = check_name(&name) {
        return e;
    }
    let existing = p.h.state().queues.borrow().names.get(&name).cloned();
    let q = match existing {
        Some(q) => {
            if creating && oflag & O_EXCL != 0 {
                return err(ARMU_ERRNO_EEXIST);
            }
            if oflag & O_ACCMODE == 3 {
                return err(ARMU_ERRNO_EINVAL);
            }
            q
        }
        None => {
            if !creating {
                return err(ARMU_ERRNO_ENOENT);
            }
            if oflag & O_ACCMODE == 3 {
                return p.limit("mq_open", "of access mode 3 that creates a queue", "");
            }
            // The defaults are the kernel's msg_max and msgsize_max; a user that may exceed them is bound by the hard limits (the recorded user is root).
            let (maxmsg, msgsize) = attr.unwrap_or((10, 8192));
            if maxmsg <= 0 || msgsize <= 0 || maxmsg > HARD_MSGMAX || msgsize > HARD_MSGSIZEMAX {
                return err(ARMU_ERRNO_EINVAL);
            }
            // The limit on the bytes of the queues of a user (getrlimit(2)): its answer for a queue past it is not recorded, so the run stops.
            let quota = (maxmsg as u64).saturating_mul(8 + msgsize as u64);
            let used = p.h.state().queues.try_borrow().map_or(0, |g| g.quota.get());
            if used.saturating_add(quota) > identity_state::limit(p, identity_state::RLIMIT_MSGQUEUE).0 {
                return p.limit("mq_open", "of a queue past RLIMIT_MSGQUEUE", "");
            }
            let cost = name.len() as u64 + OVERHEAD;
            if !p.charge(cost) {
                return err(ARMU_ERRNO_ENOMEM);
            }
            let q = Rc::new(RefCell::new(Queue {
                maxmsg: maxmsg as u64,
                msgsize: msgsize as u64,
                msgs: VecDeque::new(),
                qsize: 0,
                charged: cost,
                quota,
                opens: 0,
                linked: true,
                notify: None,
                receivers: Vec::new(),
                wakes: (0, 0),
            }));
            let mut g = p.h.state().queues.borrow_mut();
            g.quota.set(g.quota.get().saturating_add(quota));
            g.live.retain(|w| w.strong_count() > 0);
            g.live.push(Rc::downgrade(&q));
            g.names.insert(name, q.clone());
            q
        }
    };
    q.borrow_mut().opens += 1;
    let mut f = File::new(p.h, -1, (oflag & (O_ACCMODE | O_NONBLOCK)) as u32);
    f.special = Some(Special::Queue(MqFd { q }));
    // The kernel makes every descriptor of a queue close-on-exec, whatever the flags say.
    p.install(Rc::new(f), true, 0)
}

pub(crate) fn mq_unlink(p: &mut Proc, a: [u64; 6]) -> i64 {
    if !identity_state::capable(p, identity_state::CAP_DAC_OVERRIDE) {
        return p.limit("mq_unlink", "as a user other than root", "");
    }
    let name = match p.string(a[0]) {
        Ok(n) => n,
        Err(e) => return e,
    };
    if let Err(e) = check_name(&name) {
        return e;
    }
    let removed = p.h.state().queues.borrow_mut().names.remove(&name);
    let Some(q) = removed else { return err(ARMU_ERRNO_ENOENT) };
    let mut q = q.borrow_mut();
    q.linked = false;
    if q.opens == 0 {
        q.free(p.h.state());
    }
    0
}

pub(crate) fn mq_timedsend(p: &mut Proc, a: [u64; 6]) -> i64 {
    let (fd, msg, len, prio, ts) = (a[0], a[1], a[2], a[3] as u32 as u64, a[4]);
    // The order of the kernel: the time is read, the priority checked, the time checked, then the descriptor.
    let timeout = match abs_timeout(p, ts) {
        Ok(t) => t,
        Err(e) => return e,
    };
    if prio >= MQ_PRIO_MAX || timeout.is_some_and(|t| !t.0) {
        return err(ARMU_ERRNO_EINVAL);
    }
    let Some((f, q)) = queue_of(p, fd) else { return err(ARMU_ERRNO_EBADF) };
    if f.status.get() as u64 & O_ACCMODE == 0 {
        return err(ARMU_ERRNO_EBADF);
    }
    if len > q.borrow().msgsize {
        return err(EMSGSIZE);
    }
    let until = timeout.map(|(_, ns)| p.deadline(ns.saturating_sub(p.h.clock(ARMU_HOST_CLOCK_REALTIME))));
    let full = {
        let q = q.borrow();
        q.msgs.len() as u64 >= q.maxmsg
    };
    if full {
        if f.status.get() as u64 & O_NONBLOCK != 0 {
            return err(ARMU_ERRNO_EAGAIN);
        }
        return match p.park(until) {
            // The timeout is an absolute time of real time: a restore moves the deadline to that time on the new host's clock (lib.rs, after_restore).
            Parked::Waiting => {
                p.th.wall = timeout.map(|(_, ns)| ns);
                0
            }
            Parked::Expired => err(ETIMEDOUT),
        };
    }
    let cost = len + OVERHEAD;
    if !p.charge(cost) {
        return err(ARMU_ERRNO_ENOMEM);
    }
    let Some(data) = p.mem.read_vec(msg, len) else {
        p.h.state().release(cost);
        return err(ARMU_ERRNO_EFAULT);
    };
    let mut q = q.borrow_mut();
    let was_empty = q.msgs.is_empty();
    let at = q.msgs.iter().position(|m| u64::from(m.0) < prio).unwrap_or(q.msgs.len());
    q.msgs.insert(at, (prio as u32, data));
    q.wakes.0 = q.wakes.0.wrapping_add(1);
    q.qsize += len;
    q.charged += cost;
    // The first message of an empty queue sends the notification, once, unless a thread is blocked to receive it.
    if was_empty && q.receivers.is_empty() {
        if let Some(n) = q.notify.take() {
            if n.kind == SIGEV_SIGNAL && n.signo != 0 {
                if n.pid != p.pid {
                    return p.limit("mq_timedsend", "of a message that notifies another process", "");
                }
                let mut tail = [0u8; 16];
                tail[..4].copy_from_slice(&(p.pid as i32).to_le_bytes());
                tail[4..8].copy_from_slice(&p.uid.to_le_bytes());
                tail[8..].copy_from_slice(&n.value.to_le_bytes());
                p.post_tail(n.signo as u64, SI_MESGQ, tail);
            }
        }
    }
    0
}

pub(crate) fn mq_timedreceive(p: &mut Proc, a: [u64; 6]) -> i64 {
    let (fd, buf, len, prio_at, ts) = (a[0], a[1], a[2], a[3], a[4]);
    let timeout = match abs_timeout(p, ts) {
        Ok(t) => t,
        Err(e) => return e,
    };
    if timeout.is_some_and(|t| !t.0) {
        return err(ARMU_ERRNO_EINVAL);
    }
    let Some((f, q)) = queue_of(p, fd) else { return err(ARMU_ERRNO_EBADF) };
    if f.status.get() as u64 & O_ACCMODE == 1 {
        return err(ARMU_ERRNO_EBADF);
    }
    if len < q.borrow().msgsize {
        return err(EMSGSIZE);
    }
    let me = (p.pid, p.th.tid);
    let taken = {
        let mut q = q.borrow_mut();
        let m = q.msgs.pop_front();
        if let Some(m) = &m {
            q.wakes.1 = q.wakes.1.wrapping_add(1);
            q.qsize -= m.1.len() as u64;
            let cost = m.1.len() as u64 + OVERHEAD;
            q.charged = q.charged.saturating_sub(cost);
            p.h.state().release(cost);
        }
        m
    };
    let Some((prio, data)) = taken else {
        if f.status.get() as u64 & O_NONBLOCK != 0 {
            return err(ARMU_ERRNO_EAGAIN);
        }
        let until = timeout.map(|(_, ns)| p.deadline(ns.saturating_sub(p.h.clock(ARMU_HOST_CLOCK_REALTIME))));
        let mut q = q.borrow_mut();
        if !q.receivers.contains(&me) {
            q.receivers.push(me);
        }
        return match p.park(until) {
            // The timeout is an absolute time of real time: a restore moves the deadline to that time on the new host's clock (lib.rs, after_restore).
            Parked::Waiting => {
                p.th.wall = timeout.map(|(_, ns)| ns);
                0
            }
            Parked::Expired => {
                q.receivers.retain(|r| *r != me);
                err(ETIMEDOUT)
            }
        };
    };
    q.borrow_mut().receivers.retain(|r| *r != me);
    // The message is out of the queue before it is copied: a bad address loses it, as in Linux.
    if p.put(buf, &data).is_none() || (prio_at != 0 && p.put(prio_at, &prio.to_le_bytes()).is_none()) {
        return err(ARMU_ERRNO_EFAULT);
    }
    data.len() as i64
}

pub(crate) fn mq_getsetattr(p: &mut Proc, a: [u64; 6]) -> i64 {
    let (fd, new, old) = (a[0], a[1], a[2]);
    let new_flags = if new != 0 {
        match crate::abi!(p, p.arm_mq_attr(new), p.mem.read_array::<64>(new)) {
            Some(b) => Some(u64::from_le_bytes(b[..8].try_into().unwrap_or([0; 8]))),
            None => return err(ARMU_ERRNO_EFAULT),
        }
    } else {
        None
    };
    let Some((f, q)) = queue_of(p, fd) else { return err(ARMU_ERRNO_EBADF) };
    let before = f.status.get();
    let report = {
        let q = q.borrow();
        attr_bytes(u64::from(before) & O_NONBLOCK, q.maxmsg, q.msgsize, q.msgs.len() as u64)
    };
    if let Some(flags) = new_flags {
        // mq_getattr(3): only O_NONBLOCK may be set in the new flags.
        if flags & !O_NONBLOCK != 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        f.status.set(if flags & O_NONBLOCK != 0 { before | O_NONBLOCK as u32 } else { before & !(O_NONBLOCK as u32) });
    }
    if old != 0 && crate::abi!(p, p.put_arm_longs::<32>(old, &report), p.put(old, &report)).is_none() {
        return err(ARMU_ERRNO_EFAULT);
    }
    0
}

pub(crate) fn mq_notify(p: &mut Proc, a: [u64; 6]) -> i64 {
    let (fd, sev) = (a[0], a[1]);
    let mut notify = None;
    if sev != 0 {
        let Some(b) = crate::abi!(p, p.arm_sigevent(sev), p.mem.read_array::<64>(sev)) else { return err(ARMU_ERRNO_EFAULT) };
        let value = u64::from_le_bytes(b[..8].try_into().unwrap_or([0; 8]));
        let signo = i32::from_le_bytes(b[8..12].try_into().unwrap_or([0; 4]));
        let kind = i32::from_le_bytes(b[12..16].try_into().unwrap_or([0; 4]));
        if !matches!(kind, SIGEV_NONE | SIGEV_SIGNAL | SIGEV_THREAD) || (kind == SIGEV_SIGNAL && !(0..=64).contains(&signo)) {
            return err(ARMU_ERRNO_EINVAL);
        }
        if kind == SIGEV_THREAD {
            // The kernel copies a cookie of 32 bytes from the value, which the C library points at its own, and sends it to a netlink socket.
            if p.mem.read_array::<32>(value).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
            return p.limit("mq_notify", "with SIGEV_THREAD", "");
        }
        notify = Some(Notify { pid: p.pid, file: 0, kind, signo, value });
    }
    let Some((f, q)) = queue_of(p, fd) else { return err(ARMU_ERRNO_EBADF) };
    let mut q = q.borrow_mut();
    let notify = notify.map(|n| Notify { file: Rc::as_ptr(&f) as usize, ..n });
    match notify {
        None => {
            if q.notify.as_ref().is_some_and(|n| n.pid == p.pid) {
                q.notify = None;
            }
        }
        Some(n) => {
            if q.notify.is_some() {
                return err(EBUSY);
            }
            q.notify = Some(n);
        }
    }
    0
}

// removexattr, lremovexattr and fremovexattr. A file of the host has no attributes (the getters find none), so a name in a namespace the kernel has is
// not there to remove; the rest is what the kernel answers first, in its order. The attributes of the user namespace belong to regular files and
// directories only (EPERM for any other file), a directory that is sticky is for its owner or the privileged, and the file has to be writable by the
// file-system ids (EACCES); the trusted and security namespaces are for the privileged (EPERM). The tests/e2e/linux/identity.c rows are the kernel's.
pub(crate) fn removexattr(p: &mut Proc, path_addr: u64, fd: Option<u64>, name_addr: u64, follow: bool) -> i64 {
    let found = match fd {
        Some(fd) => match p.file(fd).filter(|f| f.status.get() as u64 & 0o10000000 == 0) {
            Some(f) => {
                let mut s = ArmuHostStat::default();
                let known = f.handle() >= 0 && p.h.fstat(f.handle(), &mut s) >= 0;
                (f.pipe.is_none() && !f.chr && f.special.is_none(), known.then_some(s))
            }
            None => return err(ARMU_ERRNO_EBADF),
        },
        None => {
            let path = match p.resolve_following(-100, path_addr, follow) {
                Ok(path) => path,
                Err(e) => return e,
            };
            let mut s = ArmuHostStat::default();
            let r = p.h.stat(&path, if follow { 0 } else { ARMU_HOST_AT_SYMLINK_NOFOLLOW }, &mut s);
            if r < 0 {
                return r as i64;
            }
            (matches!(s.mode & 0o170000, 0o100000 | 0o040000), Some(s))
        }
    };
    let (plain, stat) = found;
    let name = match p.string(name_addr) {
        Ok(n) => n,
        Err(e) => return e,
    };
    if name.is_empty() || name.len() > NAME_MAX {
        return err(ARMU_ERRNO_ERANGE);
    }
    let namespace = |ns: &[u8]| name.starts_with(ns);
    if namespace(b"user.") {
        if !plain {
            return err(ARMU_ERRNO_EPERM);
        }
        if let Some(s) = stat {
            let me = crate::syscall::calls::identity_state::creds(p)[0].fs;
            // A sticky directory is for its owner (or the privileged) to change, as the entries of one are.
            if s.mode & 0o170000 == 0o040000 && s.mode & 0o1000 != 0 && s.uid != me && !identity_state::capable(p, identity_state::CAP_FOWNER) {
                return err(ARMU_ERRNO_EPERM);
            }
            if !p.permits_fs(&s, 2) {
                return err(ARMU_ERRNO_EACCES);
            }
        }
        err(ARMU_ERRNO_ENODATA)
    } else if namespace(b"trusted.") || namespace(b"security.") {
        // Neither is there for a process without the privilege to touch: the kernel asks for CAP_SYS_ADMIN, which the effective root has.
        if !identity_state::capable(p, identity_state::CAP_SYS_ADMIN) {
            return err(ARMU_ERRNO_EPERM);
        }
        err(ARMU_ERRNO_ENODATA)
    } else {
        err(ARMU_ERRNO_EOPNOTSUPP)
    }
}
