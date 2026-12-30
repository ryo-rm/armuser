use super::{count, Access, Caller, Entry, Id, Invalid, Key, Table};
use crate::args::{int, Args};
use crate::errno::Errno;
use alloc::vec;
use alloc::vec::Vec;
use core::num::NonZeroU64;

pub mod control;
pub use control::{Command, Control, Input, Output};

const MAX_SEMS: usize = 32000;
const MAX_VALUE: u16 = 32767;
const MAX_OPS: u64 = 500;

pub type Sets = Table<Set, 32000>;

#[derive(Default)]
pub struct Semaphores {
    pub sets: Sets,
    pub waiters: Vec<Waiter>,
}

impl Semaphores {
    pub fn interrupt(&mut self, pid: i64, tid: i64) {
        self.waiters.retain(|w| (w.pid, w.tid) != (pid, tid));
    }

    pub fn forget(&mut self, pid: i64) {
        self.waiters.retain(|w| w.pid != pid);
    }
}

pub struct Get {
    key: Key,
    size: usize,
}

impl Get {
    pub fn parse([key, n, flags, ..]: Args) -> Result<Self, Invalid> {
        let key = Key::parse(key, flags)?;
        let size = usize::try_from(int(n)).ok().filter(|&n| n <= MAX_SEMS).ok_or(Errno::EINVAL)?;
        Ok(Self { key, size })
    }

    pub fn open(self, sets: &mut Sets, who: &Caller, available: u64) -> Result<Id, Errno> {
        if let Some((id, set)) = sets.lookup(self.key, who)? {
            return if self.size <= set.len() { Ok(id) } else { Err(Errno::EINVAL) };
        }
        // A zero count can look up a set but cannot create one.
        if self.size == 0 {
            return Err(Errno::EINVAL);
        }
        if count(self.size).saturating_mul(6) > available {
            return Err(Errno::ENOSPC);
        }
        sets.create(self.key, who, |_| Set { vals: vec![0; self.size], pids: vec![0; self.size], otime: 0, ctime: who.now })
    }
}

pub struct Set {
    vals: Vec<u16>,
    pids: Vec<i32>,
    otime: i64,
    ctime: i64,
}

impl Set {
    fn len(&self) -> usize {
        self.vals.len()
    }

    pub fn held(&self) -> u64 {
        count(self.len()).saturating_mul(6)
    }

    pub fn count(&self) -> u64 {
        count(self.len())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Condition {
    Zero,
    Decrement,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Blocked {
    id: Id,
    number: u16,
    condition: Condition,
}

pub struct Waiter {
    pub pid: i64,
    pub tid: i64,
    pub blocked: Blocked,
}

pub struct Batch {
    pub id: Id,
    pub addr: u64,
    pub bytes: u64,
    pub timeout: Option<NonZeroU64>,
}

impl Batch {
    #[inline]
    pub fn plain([id, addr, n, ..]: Args) -> Result<Self, Errno> {
        Self::parse(id, addr, n, None)
    }

    #[inline]
    pub fn timed([id, addr, n, timeout, ..]: Args) -> Result<Self, Errno> {
        Self::parse(id, addr, n, NonZeroU64::new(timeout))
    }

    #[inline]
    fn parse(id: u64, addr: u64, n: u64, timeout: Option<NonZeroU64>) -> Result<Self, Errno> {
        let id = Id::parse(id)?;
        let n = super::low(n);
        if n == 0 {
            return Err(Errno::EINVAL);
        }
        if n > MAX_OPS {
            return Err(Errno::E2BIG);
        }
        Ok(Self { id, addr, bytes: n.checked_mul(6).ok_or(Errno::E2BIG)?, timeout })
    }

    #[inline]
    pub fn read(&self, raw: &[u8]) -> Result<Operations, Invalid> {
        if count(raw.len()) != self.bytes {
            return Err(Errno::EFAULT.into());
        }
        let mut ops = Vec::with_capacity(raw.len() / 6);
        let mut highest = 0;
        let mut access = Access::READ;
        for &[a, b, c, d, e, f] in raw.as_chunks::<6>().0 {
            let number = u16::from_le_bytes([a, b]);
            let delta = i16::from_le_bytes([c, d]);
            let flags = u16::from_le_bytes([e, f]);
            if u64::from(flags) & !super::IPC_NOWAIT != 0 {
                return Err(Invalid::Flags(u64::from(flags)));
            }
            if delta != 0 {
                access = Access::WRITE;
            }
            highest = highest.max(number);
            ops.push(Operation { number, delta, nowait: flags != 0 });
        }
        Ok(Operations { id: self.id, ops, highest, access })
    }
}

struct Operation {
    number: u16,
    delta: i16,
    nowait: bool,
}

pub struct Operations {
    id: Id,
    ops: Vec<Operation>,
    highest: u16,
    access: Access,
}

impl Operations {
    // A batch sees its own earlier changes, but a failed or blocked operation publishes none of them.
    #[inline]
    pub fn apply(&self, sets: &mut Sets, who: &Caller) -> Result<Option<Blocked>, Errno> {
        let Entry { perm, data: set } = sets.get_mut(self.id).ok_or_else(|| who.gone())?;
        if usize::from(self.highest) >= set.len() {
            return Err(Errno::EFBIG);
        }
        perm.check(who, self.access)?;
        let mut vals = set.vals.clone();
        for op in &self.ops {
            let value = vals.get_mut(usize::from(op.number)).ok_or(Errno::EFBIG)?;
            let condition = match op.delta {
                0 if *value == 0 => continue,
                0 => Condition::Zero,
                delta => match value.checked_add_signed(delta) {
                    Some(v) if v > MAX_VALUE => return Err(Errno::ERANGE),
                    Some(v) => {
                        *value = v;
                        continue;
                    }
                    None => Condition::Decrement,
                },
            };
            if op.nowait {
                return Err(Errno::EAGAIN);
            }
            return Ok(Some(Blocked { id: self.id, number: op.number, condition }));
        }
        set.vals = vals;
        for op in &self.ops {
            if let Some(pid) = set.pids.get_mut(usize::from(op.number)) {
                *pid = who.sender();
            }
        }
        set.otime = who.now;
        Ok(None)
    }
}
