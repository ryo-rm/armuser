#![forbid(unsafe_code)]
// The state of the queues: the POSIX message queues (mq_*) (rows in ipc.rs).
// The shared code holds one value of each type below and calls the hooks (hooks.rs describes the seam).
//
// A queue lives in the table of names (Global) and in every open file that names it (MqFd); an unlinked queue lives while a file is open. Its messages are
// charged to the budget (Proc::charge): the bytes of the message and OVERHEAD, so that a queue of empty messages is bounded too, and the queue itself
// costs its name and OVERHEAD. The charge is given back as a message leaves and when the last file of an unlinked queue closes.
// Waiting runs the call again at every turn of the thread (Proc::queue_wait), so a message or a slot that appears is never missed.
mod calls;
pub(crate) use calls::{mq_getsetattr, mq_notify, mq_open, mq_timedreceive, mq_timedsend, mq_unlink};

use super::hooks::{Hooks, Kind};
use super::identity_state;
use crate::answer::{Answer, Halt};
use crate::events::{POLLIN, POLLOUT};
use crate::host::{HostState, ARMU_HOST_CLOCK_REALTIME};
use crate::thread::Until;
use crate::ARMU_STOP_UNIMPLEMENTED;
use crate::{File, Proc, Special};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::rc::{Rc, Weak};
use armuser_linux_logic::args::{int, uint, Args};
use armuser_linux_logic::descriptors::handles::Transfer;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{byte_count, Buffer};
use armuser_linux_logic::queues::{Notification, MODE, NONBLOCK};
use core::cell::RefCell;

const SI_MESGQ: i32 = -3;
// What a queue and a message cost beyond their bytes.
const OVERHEAD: u64 = 64;
// The size of the file that a descriptor reads and seeks in: a constant of the kernel, as the recording shows (SEEK_END of any queue).
const FILE_SIZE: i64 = 80;
const MQUEUE_MAGIC: u64 = 0x1980_0202;

struct Notify {
    pid: i64,
    file: usize, // the open file that registered it: only its close removes the registration
    event: Notification,
}

#[derive(Default)]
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
    quota: core::cell::Cell<u64>, // the sum of Queue::quota of the queues that exist (a Cell, so that a close can give back while the table is read)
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
            Some(n) => match &n.event {
                Notification::Silent => (1, 0, n.pid),
                Notification::Signal { signal, .. } => (0, signal.map_or(0, |s| s.number()), n.pid),
                Notification::Thread { .. } => (2, 0, n.pid),
            },
            None => (0, 0, 0),
        };
        format!("QSIZE:{:<10} NOTIFY:{:<5} SIGNO:{:<5} NOTIFY_PID:{:<6}\n", self.qsize, notify, signo, pid).into_bytes()
    }
}

impl Kind for MqFd {
    fn read(&self, p: &mut Proc, f: &File, Buffer { addr, len: n }: Buffer) -> Answer {
        if f.status.get() & MODE == 1 {
            return Err(Errno::EBADF.into());
        }
        let text = self.q.borrow().the_text();
        let pos = status_offset(f.pos.get(), byte_count(usize::MAX));
        let take = text.len().saturating_sub(pos).min(usize::try_from(n).unwrap_or(usize::MAX));
        if take == 0 {
            return Ok(0);
        }
        let end = pos.saturating_add(take);
        if text.get(pos..end).and_then(|part| p.put(addr, part)).is_none() {
            return Err(Errno::EFAULT.into());
        }
        f.pos.set(byte_count(end).cast_signed());
        Ok(byte_count(take))
    }
    fn poll(&self, _f: &File, events: u16, _pending: u64) -> u16 {
        let Ok(q) = self.q.try_borrow() else { return 0 };
        (if q.msgs.is_empty() { 0 } else { events & (POLLIN | crate::events::POLLRDNORM) })
            | (if byte_count(q.msgs.len()) < q.maxmsg { events & (POLLOUT | crate::events::POLLWRNORM) } else { 0 })
    }
    fn wakes(&self, _f: &File, _posted: u64) -> (u64, u64) {
        self.q.try_borrow().map_or((0, 0), |q| q.wakes)
    }
    fn fs_magic(&self) -> u64 {
        MQUEUE_MAGIC
    }
    // The file is the text of read, 80 bytes long for every queue.
    fn seek(&self, p: &mut Proc, f: &File, offset: i64, whence: u64) -> Answer {
        let at = match whence {
            0 => offset,
            1 => f.pos.get().saturating_add(offset),
            2 => FILE_SIZE.saturating_add(offset),
            // SEEK_DATA and SEEK_HOLE of a queue: the layer tells no holes of a file it makes up.
            _ => {
                p.stop(ARMU_STOP_UNIMPLEMENTED, &format!("unimplemented lseek of a message queue with whence {} and offset {}", whence, offset));
                return Ok(0);
            }
        };
        if at < 0 {
            return Err(Errno::EINVAL.into());
        }
        f.pos.set(at);
        Ok(at.cast_unsigned())
    }
    fn at(&self, p: &mut Proc, f: &File, is_write: bool, Transfer { buf, pos: offset }: Transfer) -> Answer {
        if is_write {
            return Err(Errno::EINVAL.into());
        }
        let saved = f.pos.get();
        f.pos.set(offset);
        let r = self.read(p, f, buf);
        f.pos.set(saved);
        r
    }
    // The last descriptor of the open file is closed everywhere. The registration of a notification goes with the descriptor that made it, which only
    // the last close shows here.
    fn close(&self, f: &File) {
        let Ok(mut q) = self.q.try_borrow_mut() else { return };
        q.opens = q.opens.saturating_sub(1);
        if q.notify.as_ref().is_some_and(|n| n.file == core::ptr::from_ref(f).addr()) {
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
        forget(p, Scope::Process);
    }
    fn exit(p: &mut Proc, _wstatus: i32) {
        forget(p, Scope::Process);
    }
    fn thread_exit(p: &mut Proc) {
        forget(p, Scope::Thread);
    }
}

// A process that ends or execs holds no registration and waits for no message; a thread that ends waits for none.
enum Scope {
    Process,
    Thread,
}
fn forget(p: &mut Proc, scope: Scope) {
    let (pid, tid) = (p.pid, p.th.tid);
    let Ok(g) = p.h.state().queues.try_borrow() else { return };
    for q in g.live.iter().filter_map(Weak::upgrade) {
        let Ok(mut q) = q.try_borrow_mut() else { continue };
        q.receivers.retain(|r| if matches!(scope, Scope::Thread) { r.1 != tid } else { r.0 != pid });
        if matches!(scope, Scope::Process) && q.notify.as_ref().is_some_and(|n| n.pid == pid) {
            q.notify = None;
        }
    }
}

// The synthetic status file indexes its text with a host-sized offset, including on wasm32.
fn status_offset(pos: i64, mask: u64) -> usize {
    usize::try_from(pos.max(0).cast_unsigned() & mask).unwrap_or(usize::MAX)
}

fn queue_of(p: &Proc, fd: i32) -> Result<(Rc<File>, Shared), Errno> {
    let f = p.file(u64::from(fd.cast_unsigned())).ok_or(Errno::EBADF)?;
    let Some(Special::Queue(k)) = &f.special else { return Err(Errno::EBADF) };
    Ok((f.clone(), k.q.clone()))
}

impl Proc {
    fn queue_wait(&mut self, until: Option<Until>) -> Answer {
        match self.poll_halt(crate::Wait::Poll, until) {
            Some(h) => Err(h),
            None => Err(Errno::ETIMEDOUT.into()),
        }
    }
}
#[cfg(test)]
mod tests;
