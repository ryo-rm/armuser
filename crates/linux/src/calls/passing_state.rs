// What a message of a local socket carries beside its bytes (unix(7)): descriptors (SCM_RIGHTS) and the credentials of its sender
// (SCM_CREDENTIALS). This file has the control messages of both ABIs, the queue of a stream with what rides on it, the descriptors in flight and the
// sweep of those that nothing can receive any more. The kernel's answers are in tests/e2e/linux/passing.c.
//
// A descriptor in flight is the open file itself (Rc<File>), owned by the queue of the socket that will receive it.
use super::identity_state;
use super::packets_state::Packet;
use super::sockets_state::{Addr, Cred, Sock};
use crate::host::{HostState, ARMU_ERRNO_EBADF, ARMU_ERRNO_EFAULT, ARMU_ERRNO_EINVAL};
use crate::syscall::err;
use crate::{File, Proc};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::rc::{Rc, Weak};

const SOL_SOCKET: i32 = 1;
const SCM_RIGHTS: i32 = 1;
const SCM_CREDENTIALS: i32 = 2;
// The most descriptors one message carries (SCM_MAX_FD).
const MOST_FDS: usize = 253;
// A control buffer of a send of this length or more is ENOBUFS (net.core.optmem_max of the pinned kernel).
const CONTROL_MAX: u64 = 131072;
// What a descriptor in flight costs the budget, beside the open file it keeps.
const IN_FLIGHT_COST: u64 = 64;
const EPERM: i32 = 1;
const ESRCH: i32 = 3;
const ENOBUFS: i32 = 105;
const ETOOMANYREFS: i32 = 109;
// The user and group a receiver is told for bytes that were sent without credentials.
const NOBODY: Cred = Cred { pid: 0, uid: 65534, gid: 65534 };

// The bytes of a struct cmsghdr for words of `word` bytes: the length (a word), the level and the type.
fn header_length(word: usize) -> usize {
    word + 8
}

// One control message of a send.
#[derive(Debug, PartialEq)]
pub(crate) enum Item<'a> {
    // Whole descriptor numbers of 4 bytes.
    Rights(&'a [u8]),
    Credentials([u32; 3]),
    // SCM_RIGHTS or SCM_CREDENTIALS of an internet socket, which drops them.
    Dropped,
    // A SOL_SOCKET message of another type, and a message of another level.
    Unknown,
    OtherLevel,
}

// The control messages in a control buffer, in order, as a kernel walks them: a next header that does not fit ends the walk, and a length that
// does not fit its header or the buffer is EINVAL.
pub(crate) struct Scan<'a> {
    raw: &'a [u8],
    word: usize,
    // The family reads SCM_RIGHTS and SCM_CREDENTIALS: the local one and netlink.
    scm: bool,
    at: usize,
    fds: usize,
    most: usize,
}

impl<'a> Scan<'a> {
    pub(crate) fn new(raw: &'a [u8], word: usize, scm: bool) -> Scan<'a> {
        Scan { raw, word, scm, at: 0, fds: 0, most: MOST_FDS }
    }
    fn item(&mut self) -> Option<Result<Item<'a>, i32>> {
        let header = header_length(self.word);
        let rest = self.raw.get(self.at..)?;
        if rest.len() < header {
            // The 32-bit ABI refuses a buffer that holds no header at all; the 64-bit one sends without it.
            return (self.word == 4 && self.at == 0 && !rest.is_empty()).then_some(Err(ARMU_ERRNO_EINVAL));
        }
        let mut length = [0u8; 8];
        length.get_mut(..self.word)?.copy_from_slice(rest.get(..self.word)?);
        let length = u64::from_le_bytes(length);
        if length < header as u64 || length > rest.len() as u64 {
            return Some(Err(ARMU_ERRNO_EINVAL));
        }
        let int = |at: usize| rest.get(at..at + 4).and_then(|b| b.try_into().ok()).map(i32::from_le_bytes);
        let (level, kind) = (int(self.word)?, int(self.word + 4)?);
        let data = rest.get(header..length as usize)?;
        // The length is within the buffer, so rounding it up cannot overflow.
        self.at += (length as usize).next_multiple_of(self.word);
        Some(match (level, kind) {
            (SOL_SOCKET, SCM_RIGHTS | SCM_CREDENTIALS) if !self.scm => Ok(Item::Dropped),
            (SOL_SOCKET, SCM_RIGHTS) => {
                let n = data.len() / 4;
                self.fds = self.fds.saturating_add(n);
                if self.fds > self.most {
                    Err(ARMU_ERRNO_EINVAL)
                } else {
                    Ok(Item::Rights(data.get(..4 * n)?))
                }
            }
            (SOL_SOCKET, SCM_CREDENTIALS) => match data.as_chunks::<4>() {
                ([pid, uid, gid], []) => Ok(Item::Credentials([u32::from_le_bytes(*pid), u32::from_le_bytes(*uid), u32::from_le_bytes(*gid)])),
                _ => Err(ARMU_ERRNO_EINVAL),
            },
            (SOL_SOCKET, _) => Ok(Item::Unknown),
            _ => Ok(Item::OtherLevel),
        })
    }
}

impl<'a> Iterator for Scan<'a> {
    type Item = Result<Item<'a>, i32>;
    fn next(&mut self) -> Option<Self::Item> {
        let item = self.item();
        if matches!(item, Some(Err(_))) {
            self.at = self.raw.len();
        }
        item
    }
}

// The control buffer of a receive as it is filled: what goes where, and whether something did not fit (MSG_CTRUNC).
struct Output {
    word: usize,
    room: u64,
    used: u64,
    cut: bool,
}

impl Output {
    fn header(&self, length: u64, kind: i32) -> Vec<u8> {
        let mut out = length.to_le_bytes().get(..self.word).unwrap_or_default().to_vec();
        out.extend_from_slice(&SOL_SOCKET.to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out
    }
    // Takes the room of a message of this length, once it is in the guest's buffer.
    fn advance(&mut self, length: u64) {
        let n = length.next_multiple_of(self.word as u64).min(self.room);
        self.used += n;
        self.room -= n;
    }
    // A message with the data, cut to the room there is, as put_cmsg does. It goes at `used`; gives its bytes and the length it takes there.
    fn message(&mut self, kind: i32, data: &[u8]) -> Option<(Vec<u8>, u64)> {
        let header = header_length(self.word) as u64;
        if self.room < header {
            self.cut = true;
            return None;
        }
        let whole = header + data.len() as u64;
        self.cut |= self.room < whole;
        let length = whole.min(self.room);
        let mut bytes = self.header(length, kind);
        bytes.extend_from_slice(data.get(..(length - header) as usize).unwrap_or_default());
        Some((bytes, whole))
    }
    // How many descriptors there is room for.
    fn fds_room(&self) -> usize {
        usize::try_from(self.room.saturating_sub(header_length(self.word) as u64) / 4).unwrap_or(usize::MAX)
    }
}

// Marks every node that an edge reaches from a marked one. held: what something outside the queues holds; edges: (holder, held).
fn reach(held: &mut [bool], edges: &[(usize, usize)]) {
    let mut more = true;
    while more {
        more = false;
        for &(from, to) in edges {
            if held.get(from) == Some(&true) {
                if let Some(mark) = held.get_mut(to).filter(|m| !**m) {
                    *mark = true;
                    more = true;
                }
            }
        }
    }
}

// What the run keeps of the descriptors in flight: HostState::flight.
#[derive(Default)]
pub(crate) struct Flight {
    // How many descriptors each real user has sent that are still in flight.
    count: RefCell<BTreeMap<u32, u64>>,
    // A descriptor was closed or left a queue since the last sweep, so a socket may have become unreachable.
    loose: Cell<bool>,
    // The sockets that are or were in flight: the only files that can hold each other.
    sockets: RefCell<Vec<Weak<File>>>,
    // The descriptors being dropped, one at a time: a socket that holds a socket that holds a socket must not recurse.
    dropping: RefCell<Vec<InFlight>>,
    releasing: Cell<bool>,
}

impl Flight {
    pub(crate) fn loosen(&self) {
        self.loose.set(true);
    }
}

pub(crate) struct InFlight {
    file: Rc<File>,
    // The real user id of the sender.
    user: u32,
}

impl InFlight {
    pub(crate) fn file(&self) -> &Rc<File> {
        &self.file
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let state = self.file.host.state();
        if let Ok(mut count) = state.flight.count.try_borrow_mut() {
            if let Some(n) = count.get_mut(&self.user) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    count.remove(&self.user);
                }
            }
        }
        state.flight.loosen();
        state.release(IN_FLIGHT_COST);
    }
}

// Drops descriptors in flight. Not to be called while the state of a socket is borrowed: the close of a file changes its peer.
pub(crate) fn release(state: &HostState, files: Vec<InFlight>) {
    if files.is_empty() {
        return;
    }
    let flight = &state.flight;
    flight.dropping.borrow_mut().extend(files);
    if flight.releasing.replace(true) {
        return;
    }
    loop {
        // The borrow ends with this statement: the drop of a file comes back here.
        let next = flight.dropping.borrow_mut().pop();
        if next.is_none() {
            break;
        }
    }
    flight.releasing.set(false);
}

// The most runs of send lengths a segment keeps for a receive that faults. A guest chooses the lengths, and a run of one send takes more than its
// bytes: past this the later sends count as part of the last one. A kernel's send buffer holds fewer sends than this.
const MAX_SEND_RUNS: usize = 512;

// Bytes of one writer: those of one send, or of several that carry the same credentials and no descriptor.
struct Segment {
    len: usize,
    first_send_left: usize,
    // The sends after the first, as runs of (length, count).
    later: VecDeque<(usize, usize)>,
    cred: Option<Cred>,
    files: Vec<InFlight>,
    // Some: the segment is exactly one message. None: bytes of a stream.
    packet: Option<Packet>,
}

impl Segment {
    // The last send goes on by n bytes.
    fn lengthen_last(&mut self, n: usize) {
        self.len += n;
        match self.later.back_mut() {
            None => self.first_send_left += n,
            Some((len, 1)) => *len += n,
            Some((len, count)) => {
                *count -= 1;
                let longer = *len + n;
                self.later.push_back((longer, 1));
            }
        }
    }

    // Removes the first n bytes, which are fewer than the segment holds.
    fn consume(&mut self, mut n: usize) {
        self.len -= n;
        while n >= self.first_send_left {
            n -= self.first_send_left;
            let Some((len, count)) = self.later.front_mut() else { break };
            self.first_send_left = *len;
            *count -= 1;
            if *count == 0 {
                self.later.pop_front();
            }
        }
        self.first_send_left -= n;
    }
}

// What the queue of one direction of a connection, or of a datagram socket, holds: bytes of a stream, or whole messages.
#[derive(Default)]
pub(crate) struct Queue {
    bytes: VecDeque<u8>,
    segments: VecDeque<Segment>,
}

impl Queue {
    pub(crate) fn len(&self) -> usize {
        self.bytes.len()
    }
    // An empty message counts as something to receive.
    pub(crate) fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }
    // The number of messages, in a queue of messages.
    pub(crate) fn count(&self) -> usize {
        self.segments.len()
    }
    // What the queue holds of the budget: its bytes, and a fixed cost for each message.
    pub(crate) fn cost(&self) -> u64 {
        let messages = self.segments.iter().filter(|s| s.packet.is_some()).count() as u64;
        self.bytes.len() as u64 + messages * super::packets_state::MESSAGE_COST
    }
    pub(crate) fn first_len(&self) -> usize {
        self.segments.front().map_or(0, |s| s.len)
    }
    pub(crate) fn push_packet(&mut self, data: &[u8], cred: Option<Cred>, files: Vec<InFlight>, packet: Packet) {
        self.bytes.extend(data);
        self.segments.push_back(Segment { len: data.len(), first_send_left: data.len(), later: VecDeque::new(), cred, files, packet: Some(packet) });
    }
    pub(crate) fn peek_packet(&self) -> Option<(Vec<u8>, Cred, Addr, Vec<Rc<File>>)> {
        let s = self.segments.front()?;
        let from = s.packet.as_ref()?.from.clone();
        Some((self.copy(0, s.len), s.cred.unwrap_or(NOBODY), from, s.files.iter().map(|f| f.file.clone()).collect()))
    }
    #[must_use]
    pub(crate) fn pop_packet(&mut self) -> Vec<InFlight> {
        let Some(s) = self.segments.pop_front() else { return Vec::new() };
        self.bytes.drain(..s.len.min(self.bytes.len()));
        s.files
    }
    // No bytes carry nothing: the files are given back. more: the bytes go on the send that the last push began.
    #[must_use]
    pub(crate) fn push(&mut self, data: &[u8], cred: Option<Cred>, files: Vec<InFlight>, more: bool) -> Vec<InFlight> {
        if data.is_empty() {
            return files;
        }
        self.bytes.extend(data);
        match self.segments.back_mut() {
            Some(last) if more => last.lengthen_last(data.len()),
            Some(last) if last.files.is_empty() && files.is_empty() && last.cred == cred => {
                let room = last.later.len() < MAX_SEND_RUNS;
                match last.later.back_mut() {
                    Some((len, count)) if *len == data.len() => *count += 1,
                    _ if room => last.later.push_back((data.len(), 1)),
                    _ => {
                        return {
                            last.lengthen_last(data.len());
                            Vec::new()
                        }
                    }
                }
                last.len += data.len();
            }
            _ => self.segments.push_back(Segment { len: data.len(), first_send_left: data.len(), later: VecDeque::new(), cred, files, packet: None }),
        }
        Vec::new()
    }
    // The most bytes one receive takes: it ends with a message that has descriptors and, when the receiver asks for credentials, before the bytes
    // of another writer.
    pub(crate) fn span(&self, credentials: bool) -> usize {
        let first = self.segments.front().and_then(|s| s.cred);
        let mut n = 0;
        for s in &self.segments {
            if credentials && s.cred != first {
                break;
            }
            n += s.len;
            if !s.files.is_empty() {
                break;
            }
        }
        n
    }
    // Who the first bytes are from.
    pub(crate) fn sender(&self) -> Cred {
        self.segments.front().and_then(|s| s.cred).unwrap_or(NOBODY)
    }
    // n bytes after the first skip.
    pub(crate) fn copy(&self, skip: usize, n: usize) -> Vec<u8> {
        self.bytes.iter().skip(skip).take(n).copied().collect()
    }
    // The last end of a send at or before the first n bytes: a kernel's receive that faults on a unix stream keeps the sends it could copy whole.
    pub(crate) fn boundary(&self, n: usize) -> usize {
        let mut at = 0;
        for s in &self.segments {
            if s.first_send_left > n - at {
                break;
            }
            at += s.first_send_left;
            for &(len, count) in &s.later {
                let fit = ((n - at) / len).min(count);
                at += fit * len;
                if fit < count {
                    return at;
                }
            }
        }
        at
    }
    // Removes the first n bytes, and gives the descriptors of the messages they began.
    #[must_use]
    pub(crate) fn take(&mut self, n: usize) -> Vec<InFlight> {
        let mut n = n.min(self.bytes.len());
        self.bytes.drain(..n);
        let mut files = Vec::new();
        while n != 0 {
            let Some(first) = self.segments.front_mut() else { break };
            files.append(&mut first.files);
            if first.len > n {
                first.consume(n);
                break;
            }
            n -= first.len;
            self.segments.pop_front();
        }
        files
    }
    // Gives the descriptors of the first message and leaves its bytes.
    #[must_use]
    pub(crate) fn detach(&mut self) -> Vec<InFlight> {
        self.segments.front_mut().map(|s| std::mem::take(&mut s.files)).unwrap_or_default()
    }
    // The files of the messages that begin in the first n bytes, which stay where they are (MSG_PEEK).
    pub(crate) fn peek_files(&self, n: usize) -> Vec<Rc<File>> {
        let mut start = 0;
        let mut files = Vec::new();
        for s in &self.segments {
            if start >= n {
                break;
            }
            files.extend(s.files.iter().map(|f| f.file.clone()));
            start += s.len;
        }
        files
    }
    fn files(&self) -> impl Iterator<Item = &Rc<File>> {
        self.segments.iter().flat_map(|s| &s.files).map(|f| &f.file)
    }
    #[must_use]
    pub(crate) fn clear(&mut self) -> Vec<InFlight> {
        self.bytes.clear();
        self.segments.drain(..).flat_map(|s| s.files).collect()
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        let files = self.clear();
        if let Some(state) = files.first().map(|f| f.file.host) {
            release(state.state(), files);
        }
    }
}

// What a send carries beside its bytes.
#[derive(Default)]
pub(crate) struct Attachment {
    pub files: Vec<InFlight>,
    pub cred: Option<Cred>,
}

// What a receive got beside its bytes: the files, and the sender's credentials when the socket asks for them (SO_PASSCRED).
#[derive(Default)]
pub(crate) struct Delivery {
    pub files: Vec<Rc<File>>,
    pub cred: Option<Cred>,
    // Of a message: the address it came from, and whether it was longer than the room for it.
    pub from: Option<Addr>,
    pub cut: bool,
}

impl Sock {
    // The files in the queue of the socket, and in the queues of the connections its listener has not handed out.
    fn queued_files(&self) -> Vec<Rc<File>> {
        let mut files: Vec<Rc<File>> = self.with(|st| st.rx.files().cloned().collect());
        for waiting in self.waiting() {
            files.extend(waiting.with(|st| st.rx.files().cloned().collect::<Vec<_>>()));
        }
        files
    }
    // Empties those queues: nothing can read them any more.
    fn purge(&self, state: &HostState) -> Vec<InFlight> {
        let mut files = Vec::new();
        let drop_queue = |s: &Sock, files: &mut Vec<InFlight>| {
            let (held, mut taken) = s.with(|st| (st.rx.cost(), st.rx.clear()));
            state.release(held);
            files.append(&mut taken);
        };
        drop_queue(self, &mut files);
        for waiting in self.waiting() {
            drop_queue(&waiting, &mut files);
        }
        files
    }
}

// Empties the queues of the sockets that no descriptor table reaches, through any chain of queues. Run after a call that may have closed one.
pub(crate) fn sweep(procs: &[Box<Proc>], state: &HostState) {
    let flight = &state.flight;
    if !flight.loose.replace(false) || flight.sockets.borrow().is_empty() {
        return;
    }
    let mut nodes: Vec<Rc<File>> = Vec::new();
    let mut index: BTreeMap<*const File, usize> = BTreeMap::new();
    let mut held: Vec<bool> = Vec::new();
    let mut add = |f: &Rc<File>, in_table: bool| {
        if f.socket().is_none() {
            return;
        }
        let at = *index.entry(Rc::as_ptr(f)).or_insert_with(|| {
            nodes.push(f.clone());
            held.push(false);
            nodes.len() - 1
        });
        if let Some(mark) = held.get_mut(at) {
            *mark |= in_table;
        }
    };
    for p in procs {
        for p in std::iter::once(&**p).chain(p.lent.as_deref()) {
            for f in p.fds.iter().filter_map(|d| d.file.as_ref()) {
                add(f, true);
            }
        }
    }
    for f in flight.sockets.borrow().iter().filter_map(Weak::upgrade) {
        add(&f, false);
    }
    let mut edges = Vec::new();
    for (from, f) in nodes.iter().enumerate() {
        let Some(s) = f.socket() else { continue };
        edges.extend(s.queued_files().iter().filter_map(|q| index.get(&Rc::as_ptr(q))).map(|&to| (from, to)));
    }
    reach(&mut held, &edges);
    let mut dropped = Vec::new();
    for (f, _) in nodes.iter().zip(&held).filter(|(_, held)| !**held) {
        if let Some(s) = f.socket() {
            dropped.extend(s.purge(state));
        }
    }
    // What is still in a queue that something can read stays listed.
    let flying = edges.iter().filter(|(from, _)| held.get(*from) == Some(&true)).filter_map(|&(_, to)| nodes.get(to));
    let flying: BTreeMap<*const File, &Rc<File>> = flying.map(|f| (Rc::as_ptr(f), f)).collect();
    *flight.sockets.borrow_mut() = flying.values().map(|f| Rc::downgrade(f)).collect();
    release(state, dropped);
}

// The run is being freed. Sockets that hold each other through their queues would keep their files for ever.
pub(crate) fn abandon(state: &HostState) {
    let sockets = std::mem::take(&mut *state.flight.sockets.borrow_mut());
    for f in sockets.iter().filter_map(Weak::upgrade) {
        if let Some(s) = f.socket() {
            release(state, s.purge(state));
        }
    }
}

impl Proc {
    // The process as the sender of bytes that carry no credentials of their own: its real ids.
    pub(crate) fn sender_cred(&self) -> Cred {
        let [user, group] = identity_state::creds(self);
        Cred { pid: self.pid as u32, uid: user.real, gid: group.real }
    }
    // Whether a process of the run, or one that waits to be waited for, has the id, its own or that of a thread, group or session.
    fn names_a_process(&self, id: i64) -> bool {
        self.task(id).is_some()
            || self.processes().any(|p| p.pgid == id || p.sid == id)
            || self.world.zombies.iter().any(|z| z.pgid == id || z.sid == id)
    }
    // The credentials a process puts in a message: its own, or with the privilege those of any process of the run and any user.
    fn claimed(&self, [pid, uid, gid]: [u32; 3]) -> Result<Cred, i64> {
        let [user, group] = identity_state::creds(self).map(|c| [c.real, c.eff, c.saved]);
        let may = |cap| identity_state::capable(self, cap);
        if (pid != self.pid as u32 && !may(identity_state::CAP_SYS_ADMIN))
            || (!user.contains(&uid) && !may(identity_state::CAP_SETUID))
            || (!group.contains(&gid) && !may(identity_state::CAP_SETGID))
        {
            return Err(err(EPERM));
        }
        if !self.names_a_process(i64::from(pid as i32)) {
            return Err(err(ESRCH));
        }
        if uid == identity_state::NO_ID || gid == identity_state::NO_ID {
            return Err(err(ARMU_ERRNO_EINVAL));
        }
        Ok(Cred { pid, uid, gid })
    }
    // The bytes of the control buffer of a send.
    pub(crate) fn read_control(&self, at: u64, len: u64) -> Result<Vec<u8>, i64> {
        if len >= CONTROL_MAX {
            return Err(err(ENOBUFS));
        }
        self.mem.read_vec(at, len).ok_or(err(ARMU_ERRNO_EFAULT))
    }
    // The control buffer of a send on s. again: the send goes on after a wait, and its descriptors have gone with its first bytes.
    pub(crate) fn outgoing(&mut self, s: &Sock, at: u64, len: u64, again: bool, call: &str) -> Result<Attachment, i64> {
        if len == 0 {
            return Ok(Attachment::default());
        }
        let raw = self.read_control(at, len)?;
        let mut files = Vec::new();
        let mut cred = None;
        // A netlink socket has the rules of the local family, but carries no descriptor.
        let netlink = s.netlink().is_some();
        let scm = s.local() || netlink;
        for item in Scan::new(&raw, crate::abi!(self, 4, 8), scm) {
            match item.map_err(err)? {
                Item::Rights(_) if netlink => return Err(err(ARMU_ERRNO_EINVAL)),
                Item::Rights(fds) if !again => {
                    for fd in fds.as_chunks::<4>().0 {
                        let fd = u64::from(u32::from_le_bytes(*fd));
                        files.push(self.file(fd).cloned().ok_or(err(ARMU_ERRNO_EBADF))?);
                    }
                }
                Item::Rights(_) | Item::Dropped => {}
                Item::Credentials(claim) => cred = Some(self.claimed(claim)?),
                Item::Unknown if scm => return Err(err(ARMU_ERRNO_EINVAL)),
                Item::OtherLevel if scm => {}
                Item::Unknown | Item::OtherLevel => return Err(self.limit(call, "with ancillary data", "")),
            }
        }
        Ok(Attachment { files: self.send_off(files)?, cred })
    }
    // The files leave for a queue.
    fn send_off(&mut self, files: Vec<Rc<File>>) -> Result<Vec<InFlight>, i64> {
        if files.is_empty() {
            return Ok(Vec::new());
        }
        let state = self.h.state();
        let user = identity_state::creds(self)[0].real;
        let flying = state.flight.count.borrow().get(&user).copied().unwrap_or(0);
        let may = |cap| identity_state::capable(self, cap);
        if !may(identity_state::CAP_SYS_RESOURCE) && !may(identity_state::CAP_SYS_ADMIN) && flying > identity_state::nofile(self) as u64 {
            return Err(err(ETOOMANYREFS));
        }
        let mut sent = Vec::with_capacity(files.len());
        for f in files {
            if !self.charge(IN_FLIGHT_COST) {
                return Err(err(ENOBUFS));
            }
            *state.flight.count.borrow_mut().entry(user).or_insert(0) += 1;
            if f.socket().is_some() {
                let mut sockets = state.flight.sockets.borrow_mut();
                sockets.retain(|w| w.strong_count() != 0);
                if !sockets.iter().any(|w| std::ptr::eq(w.as_ptr(), Rc::as_ptr(&f))) {
                    sockets.push(Rc::downgrade(&f));
                }
            }
            sent.push(InFlight { file: f, user });
        }
        Ok(sent)
    }
    // Fills the control buffer of room bytes at `at` with what a receive got, and installs the descriptors it has room for. Gives the bytes used and
    // whether something was left out (MSG_CTRUNC); what was left out is closed.
    pub(crate) fn give_control(&mut self, at: u64, room: u64, got: Delivery, cloexec: bool) -> (u64, bool) {
        let mut out = Output { word: crate::abi!(self, 4, 8), room: if at == 0 { 0 } else { room }, used: 0, cut: false };
        if let Some(c) = got.cred {
            let data = [c.pid.to_le_bytes(), c.uid.to_le_bytes(), c.gid.to_le_bytes()].concat();
            // A kernel does not report credentials it cannot write: no MSG_CTRUNC, and no room taken.
            if let Some((bytes, whole)) = out.message(SCM_CREDENTIALS, &data) {
                if self.put(at.saturating_add(out.used), &bytes).is_some() {
                    out.advance(whole);
                }
            }
        }
        let sent = got.files.len();
        if sent != 0 {
            let mut fds = Vec::new();
            for f in got.files.into_iter().take(out.fds_room()) {
                let fd = self.install(f, cloexec, 0);
                if fd < 0 {
                    break;
                }
                fds.push(fd as i32);
            }
            out.cut |= fds.len() < sent;
            if !fds.is_empty() {
                let data: Vec<u8> = fds.iter().flat_map(|fd| fd.to_le_bytes()).collect();
                if let Some((bytes, whole)) = out.message(SCM_RIGHTS, &data) {
                    if self.put(at.saturating_add(out.used), &bytes).is_some() {
                        out.advance(whole);
                    } else {
                        for fd in fds {
                            if let Some(slot) = self.fds.get_mut(fd as usize) {
                                *slot = Default::default();
                            }
                        }
                        out.cut = true;
                    }
                }
            }
        }
        (out.used, out.cut)
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    // Any control buffer of up to 48 bytes, both word sizes: the walk ends, reads nothing outside (Kani checks every index), and never hands out
    // more descriptors than the limit.
    #[kani::proof]
    #[kani::unwind(6)]
    fn control_messages() {
        let raw: [u8; 48] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= raw.len());
        let word = if kani::any() { 4 } else { 8 };
        let most: usize = kani::any();
        kani::assume(most <= 4);
        let mut scan = Scan::new(&raw[..len], word, kani::any());
        scan.most = most;
        let (mut items, mut fds) = (0, 0);
        let mut refused = false;
        for item in scan {
            items += 1;
            match item {
                Ok(Item::Rights(data)) => {
                    assert!(data.len() % 4 == 0);
                    fds += data.len() / 4;
                }
                Ok(_) => {}
                Err(e) => {
                    assert!(e == ARMU_ERRNO_EINVAL);
                    refused = true;
                }
            }
        }
        // Each item takes at least a header.
        assert!(items <= 48 / 12);
        assert!(fds <= most);
        kani::cover!(fds == 4);
        kani::cover!(refused);
        kani::cover!(items == 4);
    }

    // 4 nodes and 6 edges of any shape: a node is marked exactly when a path leads to it from a held one.
    #[kani::proof]
    #[kani::unwind(8)]
    fn sweep_marks_the_reachable() {
        const N: usize = 4;
        let held: [bool; N] = kani::any();
        let mut edges = [(0usize, 0usize); 6];
        for e in &mut edges {
            *e = (kani::any::<u8>() as usize % N, kani::any::<u8>() as usize % N);
        }
        // Paths by their length: after N rounds every simple path is counted.
        let mut path = [[false; N]; N];
        let mut i = 0;
        while i < N {
            path[i][i] = true;
            i += 1;
        }
        for &(a, b) in &edges {
            path[a][b] = true;
        }
        for via in 0..N {
            for a in 0..N {
                for b in 0..N {
                    path[a][b] |= path[a][via] && path[via][b];
                }
            }
        }
        let mut marked = held;
        reach(&mut marked, &edges);
        let mut to = 0;
        while to < N {
            let expected = (held[0] && path[0][to]) || (held[1] && path[1][to]) || (held[2] && path[2][to]) || (held[3] && path[3][to]);
            assert!(marked[to] == expected);
            to += 1;
        }
        kani::cover!(!marked[3] && edges[0] == (3, 3));
        kani::cover!(marked[3] && !held[3]);
    }
}
