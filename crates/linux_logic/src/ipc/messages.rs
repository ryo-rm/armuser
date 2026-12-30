use super::{count, low, Access, Caller, Change, Entry, Id, Info, Invalid, Perm, Table};
use crate::args::Args;
use crate::errno::Errno;
use crate::flags::flags;
use crate::io::Mode;
use alloc::collections::VecDeque;
use alloc::vec::Vec;

pub const MAX_TEXT: u64 = 8192;
const QUEUE_BYTES: u64 = 16384;
const LIMIT: usize = 32000;
pub type Queues = Table<Queue, LIMIT>;

pub const MSG_NOERROR: u64 = 0o10000;
pub const MSG_EXCEPT: u64 = 0o20000;
pub const MSG_COPY: u64 = 0o40000;
flags! { SendFlags:u64 { NOWAIT=super::IPC_NOWAIT } }
flags! { ReceiveFlags:u64 { NOWAIT=super::IPC_NOWAIT, NOERROR=MSG_NOERROR, EXCEPT=MSG_EXCEPT, COPY=MSG_COPY } }

pub struct Send {
    pub id: Id,
    pub addr: u64,
    pub size: u64,
    mode: Mode,
}

impl Send {
    #[inline]
    pub fn parse([id, addr, size, flags, ..]: Args) -> Result<Self, Invalid> {
        let raw = low(flags);
        let flags = SendFlags::parse(raw).ok_or(Invalid::Flags(raw))?;
        if size > MAX_TEXT {
            return Err(Errno::EINVAL.into());
        }
        let mode = if flags.contains(SendFlags::NOWAIT) { Mode::Nonblocking } else { Mode::Blocking };
        Ok(Self { id: Id::parse(id)?, addr, size, mode })
    }
}

enum Selection {
    Any,
    Equal(i64),
    Except(i64),
    Lowest(u64),
    Copy(i64),
}

pub struct Receive {
    pub id: Id,
    pub addr: u64,
    size: u64,
    selection: Selection,
    flags: ReceiveFlags,
}

impl Receive {
    #[inline]
    pub fn parse([id, addr, size, want, flags, ..]: Args) -> Result<Self, Invalid> {
        let raw = low(flags);
        let flags = ReceiveFlags::from_bits_truncate(raw);
        let want = want.cast_signed();
        let selection = if flags.contains(ReceiveFlags::COPY) {
            if !flags.contains(ReceiveFlags::NOWAIT) || flags.contains(ReceiveFlags::EXCEPT) {
                return Err(Errno::EINVAL.into());
            }
            Selection::Copy(want)
        } else if want < 0 {
            Selection::Lowest(want.unsigned_abs())
        } else if want == 0 {
            Selection::Any
        } else if flags.contains(ReceiveFlags::EXCEPT) {
            Selection::Except(want)
        } else {
            Selection::Equal(want)
        };
        if raw != flags.bits() {
            return Err(Invalid::Flags(raw));
        }
        if size.cast_signed() < 0 {
            return Err(Errno::EINVAL.into());
        }
        Ok(Self { id: Id::parse(id)?, addr, size, selection, flags })
    }
}

/// The type must be positive before the guest message body is read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct MessageType(i64);

impl MessageType {
    #[inline]
    pub fn new(ty: i64) -> Result<Self, Errno> {
        if ty > 0 {
            Ok(Self(ty))
        } else {
            Err(Errno::EINVAL)
        }
    }
}

#[derive(Clone, Debug)]
pub struct Message {
    pub kind: MessageType,
    pub text: Vec<u8>,
}

impl Message {
    pub fn bytes(&self, width: usize) -> Result<Vec<u8>, Errno> {
        let ty = self.kind.0.to_le_bytes();
        let header = ty.get(..width).ok_or(Errno::EINVAL)?;
        let mut bytes = Vec::with_capacity(width.checked_add(self.text.len()).ok_or(Errno::EOVERFLOW)?);
        bytes.extend_from_slice(header);
        bytes.extend_from_slice(&self.text);
        Ok(bytes)
    }
}

pub struct Queue {
    msgs: VecDeque<Message>,
    cbytes: u64,
    qbytes: u64,
    stime: i64,
    rtime: i64,
    ctime: i64,
    lspid: i32,
    lrpid: i32,
}

impl Queue {
    pub fn new(now: i64) -> Self {
        Self { msgs: VecDeque::new(), cbytes: 0, qbytes: QUEUE_BYTES, stime: 0, rtime: 0, ctime: now, lspid: 0, lrpid: 0 }
    }

    pub fn held(&self) -> u64 {
        self.cbytes
    }

    fn select(&self, selection: &Selection) -> Option<usize> {
        match *selection {
            Selection::Any => (!self.msgs.is_empty()).then_some(0),
            Selection::Equal(kind) => self.msgs.iter().position(|m| m.kind.0 == kind),
            Selection::Except(kind) => self.msgs.iter().position(|m| m.kind.0 != kind),
            Selection::Lowest(top) => {
                self.msgs.iter().enumerate().filter(|(_, m)| m.kind.0.cast_unsigned() <= top).min_by_key(|(_, m)| m.kind.0).map(|(i, _)| i)
            }
            Selection::Copy(index) => usize::try_from(index).ok().filter(|&i| i < self.msgs.len()),
        }
    }

    pub fn stat(&self, perm: &Perm) -> [u8; 120] {
        let mut b = [0; 120];
        b[..48].copy_from_slice(&perm.encode());
        b[48..56].copy_from_slice(&self.stime.to_le_bytes());
        b[56..64].copy_from_slice(&self.rtime.to_le_bytes());
        b[64..72].copy_from_slice(&self.ctime.to_le_bytes());
        b[72..80].copy_from_slice(&self.cbytes.to_le_bytes());
        b[80..88].copy_from_slice(&count(self.msgs.len()).to_le_bytes());
        b[88..96].copy_from_slice(&self.qbytes.to_le_bytes());
        b[96..100].copy_from_slice(&self.lspid.to_le_bytes());
        b[100..104].copy_from_slice(&self.lrpid.to_le_bytes());
        b
    }
}

pub struct QueueChange {
    perm: Change,
    limit: u64,
}

impl QueueChange {
    pub fn read(raw: &[u8]) -> Result<Self, Errno> {
        let word = raw.get(88..96).and_then(|b| b.try_into().ok()).ok_or(Errno::EFAULT)?;
        Ok(Self { perm: Change::read(raw)?, limit: u64::from_le_bytes(word) })
    }

    pub fn apply(self, q: &mut Entry<Queue>, who: &Caller) -> Result<(), Errno> {
        q.perm.owner(who)?;
        if self.limit > QUEUE_BYTES && !who.resource {
            return Err(Errno::EPERM);
        }
        q.perm.update(self.perm);
        q.data.qbytes = self.limit;
        q.data.ctime = who.now;
        Ok(())
    }
}

pub enum Transfer<T> {
    Done(T),
    Wait,
}

impl Queues {
    /// A queue must bound even empty messages. A full queue waits before checking the memory budget.
    #[inline]
    pub fn send(&mut self, request: &Send, msg: Message, budget: Budget<'_>) -> Result<Transfer<()>, Errno> {
        let who = budget.who;
        let entry = self.get_mut(request.id).ok_or_else(|| who.gone())?;
        entry.perm.check(who, Access::WRITE)?;
        let q = &mut entry.data;
        let size = count(msg.text.len());
        let total = q.cbytes.checked_add(size).ok_or(Errno::ENOMEM)?;
        if total > q.qbytes || count(q.msgs.len()) >= q.qbytes {
            return match request.mode {
                Mode::Nonblocking => Err(Errno::EAGAIN),
                Mode::Blocking => Ok(Transfer::Wait),
            };
        }
        if budget.held.saturating_add(size) > budget.cap {
            return Err(Errno::ENOMEM);
        }
        q.cbytes = total;
        q.msgs.push_back(msg);
        q.lspid = who.sender();
        q.stime = who.now;
        Ok(Transfer::Done(()))
    }

    #[inline]
    pub fn receive(&mut self, request: &Receive, who: &Caller) -> Result<Transfer<Message>, Errno> {
        let entry = self.get_mut(request.id).ok_or_else(|| who.gone())?;
        entry.perm.check(who, Access::READ)?;
        let q = &mut entry.data;
        let Some(at) = q.select(&request.selection) else {
            return if request.flags.contains(ReceiveFlags::NOWAIT) { Err(Errno::ENOMSG) } else { Ok(Transfer::Wait) };
        };
        let msg = q.msgs.get(at).ok_or(Errno::ENOMSG)?;
        let size = count(msg.text.len());
        if size > request.size && !request.flags.contains(ReceiveFlags::NOERROR) {
            return Err(Errno::E2BIG);
        }
        if matches!(request.selection, Selection::Copy(_)) {
            if size > request.size {
                return Err(Errno::EINVAL);
            }
            return Ok(Transfer::Done(msg.clone()));
        }
        let mut msg = q.msgs.remove(at).ok_or(Errno::EINVAL)?;
        q.cbytes = q.cbytes.saturating_sub(size);
        q.lrpid = who.sender();
        q.rtime = who.now;
        msg.text.truncate(usize::try_from(request.size).unwrap_or(usize::MAX));
        Ok(Transfer::Done(msg))
    }

    pub fn info(&self, mode: Info) -> [u8; 32] {
        let mut fields = [512000u32, 16384, 8192, 16384, 32000, 16, 16384, 65535];
        if mode == Info::Usage {
            fields[0] = 0;
            fields[1] = 0;
            fields[6] = 0;
            for q in self.values() {
                fields[0] = fields[0].saturating_add(1);
                // MSG_INFO exposes the low 32 bits of the namespace totals.
                fields[1] = fields[1].wrapping_add(crate::args::int(count(q.msgs.len())).cast_unsigned());
                fields[6] = fields[6].wrapping_add(crate::args::int(q.cbytes).cast_unsigned());
            }
        }
        let mut bytes = [0; 32];
        for (word, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(fields) {
            *word = value.to_le_bytes();
        }
        bytes
    }
}

pub struct Budget<'a> {
    pub who: &'a Caller,
    pub held: u64,
    pub cap: u64,
}
