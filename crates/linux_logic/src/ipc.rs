use crate::args::{int, uint, Args};
use crate::errno::Errno;
use crate::flags::flags;
use crate::io::byte_count as count;
use alloc::collections::BTreeMap;

pub mod messages;
pub mod segments;
pub mod semaphores;

const INDEX_BITS: u32 = 15;
const INDEX_COUNT: u32 = 1 << INDEX_BITS;

#[derive(Debug, Eq, PartialEq)]
pub enum Invalid {
    Error(Errno),
    Flags(u64),
    Command(u64),
}

impl From<Errno> for Invalid {
    #[inline]
    fn from(e: Errno) -> Self {
        Self::Error(e)
    }
}

/// The low signed word of a register, excluding negative object identifiers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Id(u32);

impl Id {
    #[inline]
    pub fn parse(raw: u64) -> Result<Self, Errno> {
        Self::new(int(raw))
    }

    #[inline]
    pub fn new(id: i32) -> Result<Self, Errno> {
        u32::try_from(id).map(Self).map_err(|_| Errno::EINVAL)
    }

    #[inline]
    pub fn number(self) -> u64 {
        u64::from(self.0)
    }

    #[inline]
    fn index(self) -> u32 {
        self.0 & (INDEX_COUNT - 1)
    }

    #[inline]
    fn matches(self, perm: &Perm) -> bool {
        self.0 >> INDEX_BITS == u32::from(perm.seq)
    }
}

#[inline]
fn low(raw: u64) -> u64 {
    u64::from(uint(raw))
}

pub const IPC_CREAT: u64 = 0o1000;
pub const IPC_EXCL: u64 = 0o2000;
pub const IPC_NOWAIT: u64 = 0o4000;
flags! { KeyFlags:u64 { MODE=0o777, CREATE=IPC_CREAT, EXCLUSIVE=IPC_EXCL } }

#[derive(Clone, Copy)]
pub struct Key {
    pub name: i32,
    flags: KeyFlags,
}

impl Key {
    #[inline]
    pub fn parse(key: u64, flags: u64) -> Result<Self, Invalid> {
        let raw = low(flags);
        Ok(Self { name: int(key), flags: KeyFlags::parse(raw).ok_or(Invalid::Flags(raw))? })
    }

    pub fn queue([key, flags, ..]: Args) -> Result<Self, Invalid> {
        Self::parse(key, flags)
    }
}

/// Credentials and time at the point of the call, before borrowing the namespace.
pub struct Caller {
    pub uid: u32,
    pub gid: u32,
    pub pid: i64,
    pub now: i64,
    pub ipc_owner: bool,
    pub admin: bool,
    pub resource: bool,
    pub resumed: bool,
}

impl Caller {
    #[inline]
    pub fn sender(&self) -> i32 {
        int(self.pid.cast_unsigned())
    }

    #[inline]
    pub fn gone(&self) -> Errno {
        if self.resumed {
            Errno::EIDRM
        } else {
            Errno::EINVAL
        }
    }
}

#[derive(Clone, Copy)]
pub struct Access(u32);

impl Access {
    pub const READ: Self = Self(4);
    pub const WRITE: Self = Self(2);
    pub const BOTH: Self = Self(6);
}

pub struct Perm {
    key: i32,
    uid: u32,
    gid: u32,
    cuid: u32,
    cgid: u32,
    mode: u32,
    seq: u16,
}

impl Perm {
    #[inline]
    pub fn check(&self, who: &Caller, want: Access) -> Result<(), Errno> {
        let bits = if who.uid == self.uid || who.uid == self.cuid {
            self.mode >> 6
        } else if who.gid == self.gid || who.gid == self.cgid {
            self.mode >> 3
        } else {
            self.mode
        };
        if who.ipc_owner || bits & want.0 == want.0 {
            Ok(())
        } else {
            Err(Errno::EACCES)
        }
    }

    pub fn owner(&self, who: &Caller) -> Result<(), Errno> {
        if who.admin || who.uid == self.uid || who.uid == self.cuid {
            Ok(())
        } else {
            Err(Errno::EPERM)
        }
    }

    pub fn encode(&self) -> [u8; 48] {
        let mut b = [0; 48];
        b[..4].copy_from_slice(&self.key.to_le_bytes());
        b[4..8].copy_from_slice(&self.uid.to_le_bytes());
        b[8..12].copy_from_slice(&self.gid.to_le_bytes());
        b[12..16].copy_from_slice(&self.cuid.to_le_bytes());
        b[16..20].copy_from_slice(&self.cgid.to_le_bytes());
        b[20..24].copy_from_slice(&self.mode.to_le_bytes());
        b[24..26].copy_from_slice(&self.seq.to_le_bytes());
        b
    }

    pub fn update(&mut self, change: Change) {
        self.uid = change.uid;
        self.gid = change.gid;
        self.mode = (self.mode & !0o777) | change.mode;
    }
}

/// IPC_SET changes only the owner, group and low nine bits of the mode.
pub struct Change {
    uid: u32,
    gid: u32,
    mode: u32,
}

impl Change {
    pub fn read(bytes: &[u8]) -> Result<Self, Errno> {
        let [_, uid, gid, _, _, mode, ..] = bytes.as_chunks::<4>().0 else { return Err(Errno::EFAULT) };
        Ok(Self { uid: u32::from_le_bytes(*uid), gid: u32::from_le_bytes(*gid), mode: u32::from_le_bytes(*mode) & 0o777 })
    }
}

pub struct Entry<T> {
    pub perm: Perm,
    pub data: T,
}

/// Each object keeps the generation in which its index was handed out.
pub struct Table<T, const LIMIT: usize> {
    entries: BTreeMap<u32, Entry<T>>,
    seq: u16,
    next: u32,
}

impl<T, const LIMIT: usize> Default for Table<T, LIMIT> {
    fn default() -> Self {
        Self { entries: BTreeMap::new(), seq: 0, next: 0 }
    }
}

impl<T, const LIMIT: usize> Table<T, LIMIT> {
    #[inline]
    pub fn get(&self, id: Id) -> Option<&Entry<T>> {
        self.entries.get(&id.index()).filter(|e| id.matches(&e.perm))
    }

    #[inline]
    pub fn get_mut(&mut self, id: Id) -> Option<&mut Entry<T>> {
        self.entries.get_mut(&id.index()).filter(|e| id.matches(&e.perm))
    }

    pub fn remove(&mut self, id: Id) {
        if self.get(id).is_some() {
            self.entries.remove(&id.index());
        }
    }

    pub fn retain(&mut self, keep: impl Fn(&Entry<T>) -> bool) {
        self.entries.retain(|_, e| keep(e));
    }

    #[inline]
    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.entries.values().map(|e| &e.data)
    }

    #[inline]
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.entries.values_mut().map(|e| &mut e.data)
    }

    pub fn highest(&self) -> u64 {
        self.entries.keys().next_back().copied().map_or(0, u64::from)
    }

    /// None asks the caller to validate creation limits. Key zero always creates a new object.
    pub fn lookup(&self, key: Key, who: &Caller) -> Result<Option<(Id, &T)>, Errno> {
        if key.name == 0 {
            return Ok(None);
        }
        let Some((&i, e)) = self.entries.iter().find(|(_, e)| e.perm.key == key.name) else {
            return if key.flags.contains(KeyFlags::CREATE) { Ok(None) } else { Err(Errno::ENOENT) };
        };
        if key.flags.contains(KeyFlags::CREATE.union(KeyFlags::EXCLUSIVE)) {
            return Err(Errno::EEXIST);
        }
        let flags = int(key.flags.bits()).cast_unsigned();
        e.perm.check(who, Access(((flags >> 6) | (flags >> 3) | flags) & 7))?;
        Ok(Some((Id(u32::from(e.perm.seq) << INDEX_BITS | i), &e.data)))
    }

    pub fn create(&mut self, key: Key, who: &Caller, build: impl FnOnce(Id) -> T) -> Result<Id, Errno> {
        if self.entries.len() >= LIMIT {
            return Err(Errno::ENOSPC);
        }
        let vacant = |start| (start..INDEX_COUNT).find(|idx| !self.entries.contains_key(idx));
        let idx = if let Some(idx) = vacant(self.next) {
            idx
        } else {
            let idx = vacant(0).ok_or(Errno::ENOSPC)?;
            // The ABI generation rolls over after all 16 bits have been used.
            self.seq = self.seq.wrapping_add(1);
            idx
        };
        self.next = idx.checked_add(1).ok_or(Errno::ENOSPC)?;
        let perm = Perm {
            key: key.name,
            uid: who.uid,
            gid: who.gid,
            cuid: who.uid,
            cgid: who.gid,
            mode: int(key.flags.bits()).cast_unsigned() & 0o777,
            seq: self.seq,
        };
        let id = Id(u32::from(self.seq) << INDEX_BITS | idx);
        self.entries.insert(idx, Entry { perm, data: build(id) });
        Ok(id)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Info {
    Limits,
    Usage,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Control {
    Remove,
    Set,
    Stat,
    Info(Info),
}

#[derive(Debug)]
pub struct Request {
    pub id: Id,
    pub op: Control,
    pub addr: u64,
}

impl Request {
    pub fn queue(args: Args) -> Result<Self, Invalid> {
        Self::parse(args, 12, 11..=13)
    }
    pub fn segment(args: Args) -> Result<Self, Invalid> {
        Self::parse(args, 14, 11..=15)
    }

    fn parse([id, cmd, addr, ..]: Args, usage: i32, unsupported: core::ops::RangeInclusive<i32>) -> Result<Self, Invalid> {
        let op = match int(cmd) {
            0 => Control::Remove,
            1 => Control::Set,
            2 => Control::Stat,
            3 => Control::Info(Info::Limits),
            n if n == usage => Control::Info(Info::Usage),
            n if unsupported.contains(&n) => return Err(Invalid::Command(low(cmd))),
            _ => return Err(Errno::EINVAL.into()),
        };
        Ok(Self { id: Id::parse(id)?, op, addr })
    }
}

#[cfg(test)]
mod tests;
