// System V and POSIX inter-process communication: message queues, semaphores and shared memory. The calls that set extended attributes and kernel AIO
// have their rows here too, beside the state they and the POSIX queues keep (queues_state.rs).
// The rows of the call table (table.rs) that belong to this group, one each, and the handlers of the System V calls. The objects live in a table of their own
// per host state (below), shared by every process of the run, as the kernel's IPC namespace is.
use super::queues_state;
use crate::events::Parked;
use crate::syscall::*;
use crate::{page_up, Proc, PAGE};
use std::collections::{BTreeMap, VecDeque};

const IPC_CREAT: u64 = 0o1000;
const IPC_EXCL: u64 = 0o2000;
const IPC_NOWAIT: u64 = 0o4000;
const MSG_NOERROR: u64 = 0o10000;
const MSG_EXCEPT: u64 = 0o20000;
const SHM_RDONLY: u64 = 0o10000;
const SHM_RND: u64 = 0o20000;
const SHM_DEST: u32 = 0o1000; // in the mode of a segment that is removed and still attached

pub(crate) const SEGMENTS_OVER: &str = "when a process ends holding copies of segments larger than the memory of the guest";
const NOT_MINE: i64 = i64::MIN; // inside a table: the call must stop, which the table cannot do
const TWICE: i64 = i64::MIN + 1;
const ARMU_E2BIG: i32 = 7;
const ENOMSG: i32 = 42;
const EIDRM: i32 = 43;

// The limits of a kernel with its defaults (/proc/sys/kernel and the System V headers). The ids are index + seq * 32768.
const IDS_PER_SEQ: u32 = 1 << 15;
const MAX_SEQ: u32 = 65535;
const MSGMAX: u64 = 8192;
const MSGMNB: u64 = 16384;
const MSGMNI: usize = 32000;
const SEMMSL: i64 = 32000;
const SEMMNI: usize = 32000;
const SEMOPM: u64 = 500;
const SEMVMX: i64 = 32767;
const SHMMNI: usize = 4096;
const SHMMAX: u64 = u64::MAX - (1 << 24);

#[derive(Clone, Copy)]
struct Perm {
    key: i32,
    uid: u32,
    gid: u32,
    cuid: u32,
    cgid: u32,
    mode: u32,
    seq: u32,
}

// The process that makes a call: what the permission checks and the stamps need, copied so that the table can be held while they are used.
#[derive(Clone, Copy)]
struct Who {
    uid: u32,
    gid: u32,
    pid: i64,
    now: i64,
    resumed: bool,
}

impl Perm {
    // The check of ipcperms: the owner's bits, else the group's, else the others', and root has them all. want is 4 to read and 2 to write.
    fn allows(&self, who: &Who, want: u32) -> bool {
        if who.uid == 0 {
            return true;
        }
        let bits = if who.uid == self.uid || who.uid == self.cuid {
            self.mode >> 6
        } else if who.gid == self.gid || who.gid == self.cgid {
            self.mode >> 3
        } else {
            self.mode
        };
        bits & want == want
    }
    // Who may change or remove the object.
    fn owned_by(&self, who: &Who) -> bool {
        who.uid == 0 || who.uid == self.uid || who.uid == self.cuid
    }
    fn put(&self, b: &mut [u8]) {
        b[0..4].copy_from_slice(&self.key.to_le_bytes());
        b[4..8].copy_from_slice(&self.uid.to_le_bytes());
        b[8..12].copy_from_slice(&self.gid.to_le_bytes());
        b[12..16].copy_from_slice(&self.cuid.to_le_bytes());
        b[16..20].copy_from_slice(&self.cgid.to_le_bytes());
        b[20..24].copy_from_slice(&self.mode.to_le_bytes());
        b[24..26].copy_from_slice(&(self.seq as u16).to_le_bytes());
    }
    // IPC_SET: the owner, the group and the nine permission bits come from the structure, the rest of the mode stays.
    fn set_from(&mut self, b: &[u8]) {
        let word = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        self.uid = word(4);
        self.gid = word(8);
        self.mode = (self.mode & !0o777) | (word(20) & 0o777);
    }
}

struct Queue {
    perm: Perm,
    msgs: VecDeque<(i64, Vec<u8>)>,
    cbytes: u64,
    qbytes: u64,
    stime: i64,
    rtime: i64,
    ctime: i64,
    lspid: i32,
    lrpid: i32,
}
struct Set {
    perm: Perm,
    vals: Vec<u16>,
    pids: Vec<i32>,
    otime: i64,
    ctime: i64,
}
struct Segment {
    perm: Perm,
    size: u64,
    data: Vec<u8>,             // what the segment holds while it is detached; empty is all zeros
    attached: Vec<(i64, u64)>, // the process and the address of each attach
    cpid: i32,
    lpid: i32,
    atime: i64,
    dtime: i64,
    ctime: i64,
}

trait Object {
    fn perm(&self) -> &Perm;
}
impl Object for Queue {
    fn perm(&self) -> &Perm {
        &self.perm
    }
}
impl Object for Set {
    fn perm(&self) -> &Perm {
        &self.perm
    }
}
impl Object for Segment {
    fn perm(&self) -> &Perm {
        &self.perm
    }
}

// One kind of object with the ids of one namespace: indexes handed out in turn, and a sequence number that counts up when they start again from 0,
// so that the id of a removed object is not the id of the next one.
struct Table<T> {
    objs: BTreeMap<u32, T>,
    seq: u32,
    next: u32,
    cap: usize,
}
impl<T: Object> Table<T> {
    fn new(cap: usize) -> Table<T> {
        Table { objs: BTreeMap::new(), seq: 0, next: 0, cap }
    }
    fn id_of(&self, idx: u32) -> i32 {
        ((self.objs.get(&idx).map_or(0, |o| o.perm().seq)) * IDS_PER_SEQ + idx) as i32
    }
    // The index of the object an id names, or None for an id that no object has (a removed one included).
    fn index(&self, id: i32) -> Option<u32> {
        let id = u32::try_from(id).ok()?;
        let (idx, seq) = (id % IDS_PER_SEQ, id / IDS_PER_SEQ);
        self.objs.get(&idx).filter(|o| o.perm().seq == seq).map(|_| idx)
    }
    fn get(&mut self, id: i32) -> Option<&mut T> {
        let idx = self.index(id)?;
        self.objs.get_mut(&idx)
    }
    fn find_key(&self, key: i32) -> Option<i32> {
        self.objs.iter().find(|(_, o)| o.perm().key == key).map(|(&i, _)| self.id_of(i))
    }
    fn remove(&mut self, id: i32) {
        if let Some(idx) = self.index(id) {
            self.objs.remove(&idx);
        }
    }
    // Makes the object: build gets the permissions it starts with. Err is the errno.
    fn create(&mut self, key: i32, flg: u64, who: &Who, build: impl FnOnce(Perm) -> T) -> Result<i32, i64> {
        if self.objs.len() >= self.cap {
            return Err(err(ARMU_ERRNO_ENOSPC));
        }
        // The next index after the last one made that is free; past the last index the numbering starts again from 0 under the next sequence number.
        let mut idx = self.next;
        while idx < IDS_PER_SEQ && self.objs.contains_key(&idx) {
            idx += 1;
        }
        if idx >= IDS_PER_SEQ {
            self.seq = if self.seq >= MAX_SEQ { 0 } else { self.seq + 1 };
            idx = 0;
            while self.objs.contains_key(&idx) {
                idx += 1;
            }
        }
        self.next = idx + 1;
        let perm = Perm { key, uid: who.uid, gid: who.gid, cuid: who.uid, cgid: who.gid, mode: (flg & 0o777) as u32, seq: self.seq };
        self.objs.insert(idx, build(perm));
        Ok(self.id_of(idx))
    }
    // msgget, semget and shmget: the id of the object of a key, made when the flags say so. check sees an object that exists.
    fn get_or_create(&mut self, key: i32, flg: u64, who: &Who, check: impl FnOnce(&T) -> i64, build: impl FnOnce(Perm) -> T) -> i64 {
        if key != 0 {
            if let Some(id) = self.find_key(key) {
                if flg & IPC_CREAT != 0 && flg & IPC_EXCL != 0 {
                    return err(ARMU_ERRNO_EEXIST);
                }
                let Some(o) = self.get(id) else { return err(ARMU_ERRNO_EINVAL) };
                let want = (((flg >> 6) | (flg >> 3) | flg) & 7) as u32;
                if !o.perm().allows(who, want) {
                    return err(ARMU_ERRNO_EACCES);
                }
                let r = check(o);
                return if r < 0 { r } else { i64::from(id) };
            }
            if flg & IPC_CREAT == 0 {
                return err(ARMU_ERRNO_ENOENT);
            }
        }
        match self.create(key, flg, who, build) {
            Ok(id) => i64::from(id),
            Err(e) => e,
        }
    }
}

// One namespace per host state, which is one per run (host.rs): the processes of a run share it, two runs do not, and a snapshot of the memory of the
// layer carries it with the rest of the state.
#[derive(Default)]
pub(crate) struct Ipc {
    queues: Option<Table<Queue>>,
    sets: Option<Table<Set>>,
    segments: Option<Table<Segment>>,
    // The threads that wait in semop: a count of them is what a reader of GETNCNT or GETZCNT asks for, and an entry of a thread that a signal ended
    // cannot be told from a live one, so a count with any entry stops the run.
    waiters: Vec<(i64, i64, i32, u16)>,
}

impl Ipc {
    // Whether the namespace stays within cap when the segment id holds data.
    fn fits(&mut self, id: i32, data: &[u8], cap: u64) -> bool {
        let old = self.segments.as_mut().and_then(|t| t.get(id)).map_or(0, |s| s.data.len() as u64);
        let new = if data.iter().all(|&b| b == 0) { 0 } else { data.len() as u64 };
        (self.held() - old).saturating_add(new) <= cap
    }
    // The end of an attach: the bytes go back into the segment, and a removed segment that nobody holds is destroyed.
    fn detach(&mut self, id: i32, at: (i64, u64), data: Vec<u8>, who: &Who) {
        let Some(t) = self.segments.as_mut() else { return };
        let Some(s) = t.get(id) else { return };
        s.attached.retain(|&x| x != at);
        s.data = if data.iter().all(|&b| b == 0) { Vec::new() } else { data };
        s.lpid = who.pid as i32;
        s.dtime = who.now;
        if s.attached.is_empty() && s.perm.mode & SHM_DEST != 0 {
            t.remove(id);
        }
    }
    // The host memory the objects hold: the semaphore arrays, the queued message bytes and the copies of segments. A call that would grow it past the
    // memory of the guest, less what the other groups charged to the same budget (hooks.rs), is refused, so that a guest cannot make the layer allocate
    // without bound.
    pub(crate) fn held(&self) -> u64 {
        let sets: u64 = self.sets.as_ref().map_or(0, |t| t.objs.values().map(|s| s.vals.len() as u64 * 6).sum());
        let queues: u64 = self.queues.as_ref().map_or(0, |t| t.objs.values().map(|q| q.cbytes).sum());
        let segments: u64 = self.segments.as_ref().map_or(0, |t| t.objs.values().map(|s| s.data.len() as u64).sum());
        sets + queues + segments
    }
}

// What a handler did inside the table: an answer, or a wait.
enum Out {
    Done(i64),
    Block,
}

impl Proc {
    fn who(&self) -> Who {
        Who {
            uid: self.uid,
            gid: self.gid,
            pid: self.pid,
            now: self.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0) / 1_000_000_000,
            resumed: self.th.resumed,
        }
    }
    fn with_ipc_ref<R>(&self, f: impl FnOnce(&Ipc) -> R) -> R {
        f(&self.h.state().ipc.borrow())
    }
    // How many semaphores the set of an id holds, for the naming of the array a call reads or writes (fetch.rs); 0 for an id with no set.
    pub(crate) fn semaphores_of(&self, id: i32) -> u64 {
        self.with_ipc_ref(|ipc| ipc.sets.as_ref().and_then(|t| t.index(id).and_then(|i| t.objs.get(&i))).map_or(0, |s| s.vals.len() as u64))
    }
    fn with_ipc<R>(&self, f: impl FnOnce(&mut Ipc) -> R) -> R {
        f(&mut self.h.state().ipc.borrow_mut())
    }
    // The answer of a call that found its object gone: a waiting call that was woken by the removal, or a call with a stale id.
    fn gone(who: &Who) -> i64 {
        err(if who.resumed { EIDRM } else { ARMU_ERRNO_EINVAL })
    }
    fn settle(&mut self, out: Out) -> i64 {
        match out {
            Out::Done(r) => r,
            Out::Block => {
                self.park(None);
                0
            }
        }
    }
    pub(crate) fn msgget(&mut self, a: [u64; 6]) -> i64 {
        let (key, flg) = (a[0] as i32, a[1] as u32 as u64);
        if !self.takes("msgget", "flags", flg) {
            return 0;
        }
        let who = self.who();
        self.with_ipc(|ipc| {
            let t = ipc.queues.get_or_insert_with(|| Table::new(MSGMNI));
            t.get_or_create(
                key,
                flg,
                &who,
                |_| 0,
                |perm| Queue { perm, msgs: VecDeque::new(), cbytes: 0, qbytes: MSGMNB, stime: 0, rtime: 0, ctime: who.now, lspid: 0, lrpid: 0 },
            )
        })
    }
    pub(crate) fn msgsnd(&mut self, a: [u64; 6]) -> i64 {
        let (id, msgp, size, flg) = (a[0] as i32, a[1], a[2], a[3] as u32 as u64);
        if !self.takes("msgsnd", "flags", flg) {
            return 0;
        }
        if size > MSGMAX || id < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(ty) = crate::abi!(self, self.arm_msg_type(msgp), self.mem.read_u64(msgp).map(|t| t as i64)) else {
            return err(ARMU_ERRNO_EFAULT);
        };
        if ty < 1 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let Some(text) = msgp.checked_add(crate::abi!(self, 4, 8)).and_then(|at| self.mem.read_vec(at, size)) else { return err(ARMU_ERRNO_EFAULT) };
        let who = self.who();
        let cap = self.ipc_cap();
        let out = self.with_ipc(|ipc| {
            let held = ipc.held();
            let Some(q) = ipc.queues.as_mut().and_then(|t| t.get(id)) else { return Out::Done(Self::gone(&who)) };
            if !q.perm.allows(&who, 2) {
                return Out::Done(err(ARMU_ERRNO_EACCES));
            }
            if size + q.cbytes > q.qbytes || 1 + q.msgs.len() as u64 > q.qbytes {
                return if flg & IPC_NOWAIT != 0 { Out::Done(err(ARMU_ERRNO_EAGAIN)) } else { Out::Block };
            }
            if held.saturating_add(size) > cap {
                return Out::Done(err(ARMU_ERRNO_ENOMEM));
            }
            q.cbytes += size;
            q.msgs.push_back((ty, text));
            q.lspid = who.pid as i32;
            q.stime = who.now;
            Out::Done(0)
        });
        self.settle(out)
    }

    pub(crate) fn msgrcv(&mut self, a: [u64; 6]) -> i64 {
        let (id, msgp, size, want, flg) = (a[0] as i32, a[1], a[2], a[3] as i64, a[4] as u32 as u64);
        if !self.takes("msgrcv", "flags", flg) {
            return 0;
        }
        if id < 0 || (size as i64) < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let who = self.who();
        let got = self.with_ipc(|ipc| {
            let Some(q) = ipc.queues.as_mut().and_then(|t| t.get(id)) else { return Err(Out::Done(Self::gone(&who))) };
            if !q.perm.allows(&who, 4) {
                return Err(Out::Done(err(ARMU_ERRNO_EACCES)));
            }
            // The first message of the type asked for: any; exactly this type, or any other one with MSG_EXCEPT; the lowest type up to the magnitude.
            let at = if want == 0 {
                (!q.msgs.is_empty()).then_some(0)
            } else if want > 0 {
                q.msgs.iter().position(|m| (m.0 == want) != (flg & MSG_EXCEPT != 0))
            } else {
                let top = want.unsigned_abs();
                let lowest = q.msgs.iter().filter(|m| m.0 as u64 <= top).map(|m| m.0).min();
                lowest.and_then(|l| q.msgs.iter().position(|m| m.0 == l))
            };
            let Some(at) = at else {
                return Err(if flg & IPC_NOWAIT != 0 { Out::Done(err(ENOMSG)) } else { Out::Block });
            };
            if q.msgs.get(at).is_some_and(|m| m.1.len() as u64 > size) && flg & MSG_NOERROR == 0 {
                return Err(Out::Done(err(ARMU_E2BIG)));
            }
            let msg = q.msgs.remove(at).ok_or(Out::Done(err(ARMU_ERRNO_EINVAL)))?;
            q.cbytes -= msg.1.len() as u64;
            q.lrpid = who.pid as i32;
            q.rtime = who.now;
            Ok(msg)
        });
        let (ty, mut text) = match got {
            Ok(m) => m,
            Err(out) => return self.settle(out),
        };
        // The message is out of the queue before it is copied: a bad address loses it, as in Linux.
        text.truncate(size.min(text.len() as u64) as usize);
        let mut buf = ty.to_le_bytes()[..crate::abi!(self, 4, 8)].to_vec();
        buf.extend_from_slice(&text);
        if self.put(msgp, &buf).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        text.len() as i64
    }

    pub(crate) fn msgctl(&mut self, a: [u64; 6]) -> i64 {
        let (id, cmd, buf) = (a[0] as i32, a[1] as i32, a[2]);
        match cmd {
            0..=2 => {}
            3 | 11..=13 => {
                self.takes("msgctl", "cmd", cmd as u64);
                return 0;
            }
            _ => return err(ARMU_ERRNO_EINVAL),
        }
        if id < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let who = self.who();
        let incoming = if cmd == 1 {
            match crate::abi!(self, crate::a32::ipc::Control::Queue.input(self, buf), self.mem.read_vec(buf, 120)) {
                Some(b) => b,
                None => return err(ARMU_ERRNO_EFAULT),
            }
        } else {
            Vec::new()
        };
        let out = self.with_ipc(|ipc| {
            let Some(t) = ipc.queues.as_mut() else { return Err(err(ARMU_ERRNO_EINVAL)) };
            let Some(q) = t.get(id) else { return Err(err(ARMU_ERRNO_EINVAL)) };
            match cmd {
                2 => {
                    if !q.perm.allows(&who, 4) {
                        return Err(err(ARMU_ERRNO_EACCES));
                    }
                    let mut b = vec![0u8; 120];
                    q.perm.put(&mut b);
                    for (at, v) in [(48, q.stime), (56, q.rtime), (64, q.ctime)] {
                        b[at..at + 8].copy_from_slice(&v.to_le_bytes());
                    }
                    for (at, v) in [(72, q.cbytes), (80, q.msgs.len() as u64), (88, q.qbytes)] {
                        b[at..at + 8].copy_from_slice(&v.to_le_bytes());
                    }
                    b[96..100].copy_from_slice(&q.lspid.to_le_bytes());
                    b[100..104].copy_from_slice(&q.lrpid.to_le_bytes());
                    Ok(Some(b))
                }
                1 => {
                    let qbytes = u64::from_le_bytes([
                        incoming[88],
                        incoming[89],
                        incoming[90],
                        incoming[91],
                        incoming[92],
                        incoming[93],
                        incoming[94],
                        incoming[95],
                    ]);
                    // Raising the size of a queue past the system's is a privilege (CAP_SYS_RESOURCE, which root has).
                    if !q.perm.owned_by(&who) || (qbytes > MSGMNB && who.uid != 0) {
                        return Err(err(ARMU_ERRNO_EPERM));
                    }
                    q.perm.set_from(&incoming);
                    q.qbytes = qbytes;
                    q.ctime = who.now;
                    Ok(None)
                }
                _ => {
                    if !q.perm.owned_by(&who) {
                        return Err(err(ARMU_ERRNO_EPERM));
                    }
                    t.remove(id);
                    Ok(None)
                }
            }
        });
        match out {
            Err(e) => e,
            Ok(Some(b)) => crate::abi!(self, crate::a32::ipc::Control::Queue.output(self, buf, &b), self.put_or_fault(buf, &b)),
            Ok(None) => 0,
        }
    }

    pub(crate) fn put_or_fault(&mut self, addr: u64, b: &[u8]) -> i64 {
        if self.put(addr, b).is_some() {
            0
        } else {
            err(ARMU_ERRNO_EFAULT)
        }
    }

    pub(crate) fn semget(&mut self, a: [u64; 6]) -> i64 {
        let (key, nsems, flg) = (a[0] as i32, a[1] as i32 as i64, a[2] as u32 as u64);
        if !self.takes("semget", "flags", flg) {
            return 0;
        }
        if !(0..=SEMMSL).contains(&nsems) {
            return err(ARMU_ERRNO_EINVAL);
        }
        let who = self.who();
        let cap = self.ipc_cap();
        self.with_ipc(|ipc| {
            let held = ipc.held();
            let t = ipc.sets.get_or_insert_with(|| Table::new(SEMMNI));
            let check = |s: &Set| if nsems > s.vals.len() as i64 { err(ARMU_ERRNO_EINVAL) } else { 0 };
            // Only a new set needs a count: a lookup of one that is there may leave it as 0.
            let fresh = key == 0 || t.find_key(key).is_none();
            if fresh && nsems == 0 && (key == 0 || flg & IPC_CREAT != 0) {
                return err(ARMU_ERRNO_EINVAL);
            }
            if fresh && (key == 0 || flg & IPC_CREAT != 0) && held.saturating_add(nsems as u64 * 6) > cap {
                return err(ARMU_ERRNO_ENOSPC);
            }
            t.get_or_create(key, flg, &who, check, |perm| Set {
                perm,
                vals: vec![0; nsems as usize],
                pids: vec![0; nsems as usize],
                otime: 0,
                ctime: who.now,
            })
        })
    }

    pub(crate) fn semctl(&mut self, a: [u64; 6]) -> i64 {
        let (id, semnum, cmd, arg) = (a[0] as i32, a[1] as i32, a[2] as i32, a[3]);
        match cmd {
            0..=2 | 11..=17 => {}
            3 | 18..=20 => {
                self.takes("semctl", "cmd", cmd as u64);
                return 0;
            }
            _ => return err(ARMU_ERRNO_EINVAL),
        }
        if id < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let who = self.who();
        if cmd == 16 && !(0..=SEMVMX).contains(&i64::from(arg as i32)) {
            return err(ARMU_ERRNO_ERANGE);
        }
        // The cmds that read a structure or an array of the guest do it before they look at the set, but need its size.
        let nsems = match self.with_ipc(|ipc| ipc.sets.as_mut().and_then(|t| t.get(id)).map(|s| s.vals.len())) {
            Some(n) => n,
            None => return err(ARMU_ERRNO_EINVAL),
        };
        let incoming = match cmd {
            1 => crate::abi!(self, crate::a32::ipc::Control::Semaphore.input(self, arg), self.mem.read_vec(arg, 88)),
            17 => self.mem.read_vec(arg, nsems as u64 * 2),
            _ => Some(Vec::new()),
        };
        let Some(incoming) = incoming else { return err(ARMU_ERRNO_EFAULT) };
        if cmd == 17 && incoming.chunks(2).any(|c| i64::from(u16::from_le_bytes([c[0], c[1]])) > SEMVMX) {
            return err(ARMU_ERRNO_ERANGE);
        }
        let numbered = matches!(cmd, 11 | 12 | 14 | 15 | 16);
        if numbered && (semnum < 0 || semnum as usize >= nsems) {
            return err(ARMU_ERRNO_EINVAL);
        }
        let out = self.with_ipc(|ipc| {
            let waiting = ipc.waiters.iter().any(|w| w.2 == id && (!numbered || w.3 == semnum as u16));
            let Some(t) = ipc.sets.as_mut() else { return Err(err(ARMU_ERRNO_EINVAL)) };
            let Some(s) = t.get(id) else { return Err(err(ARMU_ERRNO_EINVAL)) };
            let want = if matches!(cmd, 0 | 1) {
                0
            } else if matches!(cmd, 16 | 17) {
                2
            } else {
                4
            };
            if want != 0 && !s.perm.allows(&who, want) {
                return Err(err(ARMU_ERRNO_EACCES));
            }
            let n = semnum as usize;
            match cmd {
                0 => {
                    if !s.perm.owned_by(&who) {
                        return Err(err(ARMU_ERRNO_EPERM));
                    }
                    t.remove(id);
                    Ok((0, None))
                }
                1 => {
                    if !s.perm.owned_by(&who) {
                        return Err(err(ARMU_ERRNO_EPERM));
                    }
                    s.perm.set_from(&incoming);
                    s.ctime = who.now;
                    Ok((0, None))
                }
                2 => {
                    let mut b = vec![0u8; 88];
                    s.perm.put(&mut b);
                    b[48..56].copy_from_slice(&s.otime.to_le_bytes());
                    b[56..64].copy_from_slice(&s.ctime.to_le_bytes());
                    b[64..72].copy_from_slice(&(s.vals.len() as u64).to_le_bytes());
                    Ok((0, Some(b)))
                }
                11 => Ok((i64::from(s.pids[n]), None)),
                12 => Ok((i64::from(s.vals[n]), None)),
                13 => Ok((0, Some(s.vals.iter().flat_map(|v| v.to_le_bytes()).collect()))),
                14 | 15 if waiting => Err(i64::MIN),
                14 | 15 => Ok((0, None)),
                16 => {
                    s.vals[n] = (arg as i32) as u16;
                    s.pids[n] = who.pid as i32;
                    s.ctime = who.now;
                    Ok((0, None))
                }
                _ => {
                    for (i, c) in incoming.chunks(2).enumerate() {
                        s.vals[i] = u16::from_le_bytes([c[0], c[1]]);
                        s.pids[i] = who.pid as i32;
                    }
                    s.ctime = who.now;
                    Ok((0, None))
                }
            }
        });
        match out {
            Err(i64::MIN) => self.limit("semctl", "GETNCNT or GETZCNT while a process waits", ""),
            Err(e) => e,
            Ok((r, None)) => r,
            Ok((_, Some(b))) => crate::abi!(self, self.arm_sem_output(cmd, arg, &b), self.put_or_fault(arg, &b)),
        }
    }

    pub(crate) fn semop(&mut self, a: [u64; 6]) -> i64 {
        self.semaphore_operations("semop", a[0] as i32, a[1], a[2], 0)
    }
    pub(crate) fn semtimedop(&mut self, a: [u64; 6]) -> i64 {
        self.semaphore_operations("semtimedop", a[0] as i32, a[1], a[2], a[3])
    }

    // semop and semtimedop: the operations all go or none does. A call that cannot go waits, until another process changes the set, the set goes
    // (EIDRM), a signal comes (EINTR) or the time given runs out (EAGAIN).
    fn semaphore_operations(&mut self, call: &str, id: i32, sops: u64, count: u64, timeout: u64) -> i64 {
        if count == 0 || id < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if count > SEMOPM {
            return err(ARMU_E2BIG);
        }
        let Some(raw) = self.mem.read_vec(sops, count * 6) else { return err(ARMU_ERRNO_EFAULT) };
        let ops: Vec<(u16, i16, u16)> =
            raw.chunks(6).map(|c| (u16::from_le_bytes([c[0], c[1]]), i16::from_le_bytes([c[2], c[3]]), u16::from_le_bytes([c[4], c[5]]))).collect();
        for op in &ops {
            if !self.takes(call, "flags", u64::from(op.2)) {
                return 0;
            }
        }
        let until = if timeout != 0 {
            match self.timespec(timeout) {
                Ok(ns) => Some(self.deadline(ns)),
                Err(e) => return e,
            }
        } else {
            None
        };
        let (who, tid) = (self.who(), self.th.tid);
        let out = self.with_ipc(|ipc| {
            if !who.resumed {
                ipc.waiters.retain(|w| (w.0, w.1) != (who.pid, tid));
            }
            let Some(s) = ipc.sets.as_mut().and_then(|t| t.get(id)) else {
                ipc.waiters.retain(|w| (w.0, w.1) != (who.pid, tid));
                return Out::Done(Self::gone(&who));
            };
            if ops.iter().any(|o| o.0 as usize >= s.vals.len()) {
                return Out::Done(err(crate::host::ARMU_ERRNO_EFBIG));
            }
            let alters = ops.iter().any(|o| o.1 != 0);
            if !s.perm.allows(&who, if alters { 2 } else { 4 }) {
                return Out::Done(err(ARMU_ERRNO_EACCES));
            }
            let mut vals: Vec<i64> = s.vals.iter().map(|&v| i64::from(v)).collect();
            for (k, o) in ops.iter().enumerate() {
                let v = &mut vals[o.0 as usize];
                let blocked = if o.1 == 0 {
                    *v != 0
                } else {
                    *v += i64::from(o.1);
                    if *v > SEMVMX {
                        return Out::Done(err(ARMU_ERRNO_ERANGE));
                    }
                    *v < 0
                };
                if blocked {
                    if o.2 as u64 & IPC_NOWAIT != 0 {
                        return Out::Done(err(ARMU_ERRNO_EAGAIN));
                    }
                    if !who.resumed {
                        ipc.waiters.push((who.pid, tid, id, ops[k].0));
                    }
                    return Out::Block;
                }
            }
            for (i, v) in vals.iter().enumerate() {
                s.vals[i] = *v as u16;
            }
            for o in &ops {
                s.pids[o.0 as usize] = who.pid as i32;
            }
            s.otime = who.now;
            ipc.waiters.retain(|w| (w.0, w.1) != (who.pid, tid));
            Out::Done(0)
        });
        match out {
            Out::Done(r) => r,
            Out::Block => match self.park(until) {
                Parked::Waiting => 0,
                Parked::Expired => {
                    self.with_ipc(|ipc| ipc.waiters.retain(|w| (w.0, w.1) != (who.pid, tid)));
                    err(ARMU_ERRNO_EAGAIN)
                }
            },
        }
    }

    pub(crate) fn shmget(&mut self, a: [u64; 6]) -> i64 {
        let (key, size, flg) = (a[0] as i32, a[1], a[2] as u32 as u64);
        if !self.takes("shmget", "flags", flg) {
            return 0;
        }
        let who = self.who();
        self.with_ipc(|ipc| {
            let t = ipc.segments.get_or_insert_with(|| Table::new(SHMMNI));
            let check = |s: &Segment| if size > s.size { err(ARMU_ERRNO_EINVAL) } else { 0 };
            if (key == 0 || (t.find_key(key).is_none() && flg & IPC_CREAT != 0)) && !(1..=SHMMAX).contains(&size) {
                return err(ARMU_ERRNO_EINVAL);
            }
            t.get_or_create(key, flg, &who, check, |perm| Segment {
                perm,
                size,
                data: Vec::new(),
                attached: Vec::new(),
                cpid: who.pid as i32,
                lpid: 0,
                atime: 0,
                dtime: 0,
                ctime: who.now,
            })
        })
    }

    // A segment is memory that two processes see as one. The memories of the layer's processes are separate, so a segment is a copy that goes into the
    // address space at shmat and back at shmdt, which is right for what one process does with it and for the processes that take turns with a detach
    // between. A process that attaches a segment another one made, or one that holds it twice, would see a copy that does not follow: the run stops.
    pub(crate) fn shmat(&mut self, a: [u64; 6]) -> i64 {
        let (id, mut addr, flg) = (a[0] as i32, a[1], a[2] as u32 as u64);
        if !self.takes("shmat", "flags", flg) {
            return 0;
        }
        if addr % PAGE != 0 {
            if flg & SHM_RND == 0 {
                return err(ARMU_ERRNO_EINVAL);
            }
            addr &= !(PAGE - 1);
        }
        if id < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if addr != 0 {
            return self.limit("shmat", "at an address", "");
        }
        let who = self.who();
        let read_only = flg & SHM_RDONLY != 0;
        let found = self.with_ipc(|ipc| {
            let Some(s) = ipc.segments.as_mut().and_then(|t| t.get(id)) else { return Err(err(ARMU_ERRNO_EINVAL)) };
            if !s.perm.allows(&who, if read_only { 4 } else { 6 }) {
                return Err(err(ARMU_ERRNO_EACCES));
            }
            if s.cpid as i64 != who.pid {
                return Err(NOT_MINE);
            }
            if !s.attached.is_empty() {
                return Err(TWICE);
            }
            Ok((s.size, s.data.clone()))
        });
        let (size, data) = match found {
            Ok(f) => f,
            Err(NOT_MINE) => return self.limit("shmat", "of a segment made by another process", ""),
            Err(TWICE) => return self.limit("shmat", "of a segment that is attached already", ""),
            Err(e) => return e,
        };
        let len = page_up(size);
        let at = self.sys_mmap(0, len, if read_only { 1 } else { 3 }, 0x21, u64::MAX, 0);
        if at <= 0 {
            return if at == 0 { 0 } else { err(ARMU_ERRNO_ENOMEM) };
        }
        let at = at as u64;
        if self.put(at, &data).is_none() {
            self.sys_munmap(at, len);
            return err(ARMU_ERRNO_ENOMEM);
        }
        self.with_ipc(|ipc| {
            if let Some(s) = ipc.segments.as_mut().and_then(|t| t.get(id)) {
                s.attached.push((who.pid, at));
                s.lpid = who.pid as i32;
                s.atime = who.now;
            }
        });
        at as i64
    }

    pub(crate) fn shmdt(&mut self, addr: u64) -> i64 {
        let who = self.who();
        let found = self.with_ipc(|ipc| {
            let t = ipc.segments.as_mut()?;
            t.objs.iter().find(|(_, s)| s.attached.contains(&(who.pid, addr))).map(|(&i, s)| (t.id_of(i), s.size))
        });
        let Some((id, size)) = found.filter(|_| addr != 0) else { return err(ARMU_ERRNO_EINVAL) };
        let len = page_up(size);
        // What the process wrote goes back into the segment. A memory the guest unmapped itself has nothing to give back.
        let data = self.mem.read_vec(addr, size).unwrap_or_default();
        // A copy that would take the namespace past the memory of the guest is refused before the segment goes: the process keeps what it wrote.
        if !self.with_ipc(|ipc| ipc.fits(id, &data, self.ipc_cap())) {
            return err(ARMU_ERRNO_ENOMEM);
        }
        let r = self.sys_munmap(addr, len);
        if r != 0 {
            return r;
        }
        self.with_ipc(|ipc| ipc.detach(id, (who.pid, addr), data, &who));
        0
    }

    // A process that ends or runs another program holds its segments no longer, and a kernel keeps what it wrote in them. Returns false when a copy
    // does not fit the budget of the namespace: the caller stops the run, because the bytes have nowhere to go.
    pub(crate) fn detach_all(&mut self) -> bool {
        let who = self.who();
        let mine = self.with_ipc(|ipc| {
            ipc.waiters.retain(|w| w.0 != who.pid);
            let Some(t) = ipc.segments.as_ref() else { return Vec::new() };
            t.objs.iter().flat_map(|(&i, s)| s.attached.iter().filter(|a| a.0 == who.pid).map(move |&a| (t.id_of(i), a, s.size))).collect::<Vec<_>>()
        });
        let mut fits = true;
        for (id, at, size) in mine {
            let data = self.mem.read_vec(at.1, size).unwrap_or_default();
            let ok = self.with_ipc(|ipc| ipc.fits(id, &data, self.ipc_cap()));
            fits &= ok;
            self.with_ipc(|ipc| ipc.detach(id, at, if ok { data } else { Vec::new() }, &who));
        }
        fits
    }

    // Whether a process holds a segment: a fork would have to share it, which copies of memory cannot do.
    pub(crate) fn holds_segment(&self) -> bool {
        self.with_ipc_ref(|ipc| ipc.segments.as_ref().is_some_and(|t| t.objs.values().any(|s| s.attached.iter().any(|a| a.0 == self.pid))))
    }

    pub(crate) fn shmctl(&mut self, a: [u64; 6]) -> i64 {
        let (id, cmd, buf) = (a[0] as i32, a[1] as i32, a[2]);
        match cmd {
            0..=2 => {}
            3 | 11..=15 => {
                self.takes("shmctl", "cmd", cmd as u64);
                return 0;
            }
            _ => return err(ARMU_ERRNO_EINVAL),
        }
        if id < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let who = self.who();
        let incoming = if cmd == 1 {
            match crate::abi!(self, crate::a32::ipc::Control::Segment.input(self, buf), self.mem.read_vec(buf, 112)) {
                Some(b) => b,
                None => return err(ARMU_ERRNO_EFAULT),
            }
        } else {
            Vec::new()
        };
        let out = self.with_ipc(|ipc| {
            let Some(t) = ipc.segments.as_mut() else { return Err(err(ARMU_ERRNO_EINVAL)) };
            let Some(s) = t.get(id) else { return Err(err(ARMU_ERRNO_EINVAL)) };
            match cmd {
                2 => {
                    if !s.perm.allows(&who, 4) {
                        return Err(err(ARMU_ERRNO_EACCES));
                    }
                    let mut b = vec![0u8; 112];
                    s.perm.put(&mut b);
                    b[48..56].copy_from_slice(&s.size.to_le_bytes());
                    for (at, v) in [(56, s.atime), (64, s.dtime), (72, s.ctime)] {
                        b[at..at + 8].copy_from_slice(&v.to_le_bytes());
                    }
                    b[80..84].copy_from_slice(&s.cpid.to_le_bytes());
                    b[84..88].copy_from_slice(&s.lpid.to_le_bytes());
                    b[88..96].copy_from_slice(&(s.attached.len() as u64).to_le_bytes());
                    Ok(Some(b))
                }
                1 => {
                    if !s.perm.owned_by(&who) {
                        return Err(err(ARMU_ERRNO_EPERM));
                    }
                    s.perm.set_from(&incoming);
                    s.ctime = who.now;
                    Ok(None)
                }
                _ => {
                    if !s.perm.owned_by(&who) {
                        return Err(err(ARMU_ERRNO_EPERM));
                    }
                    // A segment that is attached stays until the last detach, with no key that finds it.
                    if s.attached.is_empty() {
                        t.remove(id);
                    } else {
                        s.perm.key = 0;
                        s.perm.mode |= SHM_DEST;
                    }
                    Ok(None)
                }
            }
        });
        match out {
            Err(e) => e,
            Ok(Some(b)) => crate::abi!(self, crate::a32::ipc::Control::Segment.output(self, buf, &b), self.put_or_fault(buf, &b)),
            Ok(None) => 0,
        }
    }
}

const KEY_FLAGS: &[(&str, u64)] = &[("IPC_CREAT", IPC_CREAT), ("IPC_EXCL", IPC_EXCL), ("the permission bits", 0o777)];

pub(crate) const ROWS: &[Call] = &[
    call(
        "mq_open",
        "",
        &[bits(
            "oflag",
            8,
            &[("O_WRONLY", 1), ("O_RDWR", 2), ("O_CREAT", 0o100), ("O_EXCL", 0o200), ("O_NONBLOCK", 0o4000), ("O_CLOEXEC", 0o2000000)],
            &[],
        )],
        &["as a user other than root", "of access mode 3 that creates a queue", "of a queue past RLIMIT_MSGQUEUE"],
        queues_state::mq_open,
    ),
    call("mq_unlink", "", &[], &["as a user other than root"], queues_state::mq_unlink),
    call("mq_timedsend", "clock", &[], &["of a message that notifies another process"], queues_state::mq_timedsend),
    call("mq_timedreceive", "clock", &[], &[], queues_state::mq_timedreceive),
    call("mq_notify", "", &[], &["with SIGEV_THREAD"], queues_state::mq_notify),
    call("mq_getsetattr", "", &[], &[], queues_state::mq_getsetattr),
    // No file takes an extended attribute, as on a file system without them.
    call("setxattr", "stat", &[], &[], |p, a| p.setxattr(a[0], None)),
    call("lsetxattr", "stat", &[], &[], |p, a| p.setxattr(a[0], None)),
    call("fsetxattr", "", &[], &[], |p, a| p.setxattr(0, Some(a[0]))),
    call("removexattr", "stat", &[], &[], |p, a| queues_state::removexattr(p, a[0], None, a[1], true)),
    call("lremovexattr", "stat", &[], &[], |p, a| queues_state::removexattr(p, a[0], None, a[1], false)),
    call("fremovexattr", "", &[], &[], |p, a| queues_state::removexattr(p, 0, Some(a[0]), a[1], true)),
    todo("io_setup", ARMU_ERRNO_ENOSYS),
    todo("io_destroy", ARMU_ERRNO_ENOSYS),
    todo("io_submit", ARMU_ERRNO_ENOSYS),
    todo("io_cancel", ARMU_ERRNO_ENOSYS),
    todo("io_getevents", ARMU_ERRNO_ENOSYS),
    todo("io_pgetevents", ARMU_ERRNO_ENOSYS),
    call("msgget", "clock", &[bits("flags", 8, KEY_FLAGS, &[])], &[], |p, a| p.msgget(a)),
    call(
        "msgctl",
        "clock",
        &[value(
            "cmd",
            10,
            &[("IPC_RMID", 0), ("IPC_SET", 1), ("IPC_STAT", 2)],
            &[("IPC_INFO", 3), ("MSG_STAT", 11), ("MSG_INFO", 12), ("MSG_STAT_ANY", 13)],
        )],
        &[],
        |p, a| p.msgctl(a),
    ),
    call(
        "msgrcv",
        "clock",
        &[bits("flags", 8, &[("IPC_NOWAIT", IPC_NOWAIT), ("MSG_NOERROR", MSG_NOERROR), ("MSG_EXCEPT", MSG_EXCEPT)], &[("MSG_COPY", 0o40000)])],
        &[],
        |p, a| p.msgrcv(a),
    ),
    call("msgsnd", "clock", &[bits("flags", 8, &[("IPC_NOWAIT", IPC_NOWAIT)], &[])], &[], |p, a| p.msgsnd(a)),
    call("semget", "clock", &[bits("flags", 8, KEY_FLAGS, &[])], &[], |p, a| p.semget(a)),
    call(
        "semctl",
        "clock",
        &[value(
            "cmd",
            10,
            &[
                ("IPC_RMID", 0),
                ("IPC_SET", 1),
                ("IPC_STAT", 2),
                ("GETPID", 11),
                ("GETVAL", 12),
                ("GETALL", 13),
                ("GETNCNT", 14),
                ("GETZCNT", 15),
                ("SETVAL", 16),
                ("SETALL", 17),
            ],
            &[("IPC_INFO", 3), ("SEM_STAT", 18), ("SEM_INFO", 19), ("SEM_STAT_ANY", 20)],
        )],
        // The counts are right for a semaphore nobody waits on. A thread that a signal ended while it waited cannot be told from one that waits.
        &["GETNCNT or GETZCNT while a process waits"],
        |p, a| p.semctl(a),
    ),
    call("semtimedop", "clock", &[bits("flags", 8, &[("IPC_NOWAIT", IPC_NOWAIT)], &[("SEM_UNDO", 0x1000)])], &[], |p, a| p.semtimedop(a)),
    call("semop", "clock", &[bits("flags", 8, &[("IPC_NOWAIT", IPC_NOWAIT)], &[("SEM_UNDO", 0x1000)])], &[], |p, a| p.semop(a)),
    call("shmget", "clock", &[bits("flags", 8, KEY_FLAGS, &[("SHM_HUGETLB", 0o4000), ("SHM_NORESERVE", 0o10000)])], &[], |p, a| p.shmget(a)),
    call(
        "shmctl",
        "clock",
        &[value(
            "cmd",
            10,
            &[("IPC_RMID", 0), ("IPC_SET", 1), ("IPC_STAT", 2)],
            &[("IPC_INFO", 3), ("SHM_LOCK", 11), ("SHM_UNLOCK", 12), ("SHM_STAT", 13), ("SHM_INFO", 14), ("SHM_STAT_ANY", 15)],
        )],
        &[],
        |p, a| p.shmctl(a),
    ),
    call(
        "shmat",
        "clock",
        &[bits("flags", 8, &[("SHM_RDONLY", SHM_RDONLY), ("SHM_RND", SHM_RND)], &[("SHM_REMAP", 0o40000), ("SHM_EXEC", 0o100000)])],
        &["at an address", "of a segment made by another process", "of a segment that is attached already"],
        |p, a| p.shmat(a),
    ),
    call("shmdt", "clock", &[], &[SEGMENTS_OVER], |p, a| p.shmdt(a[0])),
];
