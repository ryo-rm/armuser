use super::{low, Access, Caller, Change, Entry, Id, Info, Invalid, Key, Perm, Table};
use crate::addr::{PageAddr, PAGE};
use crate::args::{int, Args};
use crate::errno::Errno;
use crate::flags::flags;

const DESTROY: u32 = 0o1000;
const MAX_SIZE: u64 = u64::MAX - (1 << 24);
pub type Segments<T> = Table<Segment<T>, 4096>;

pub struct Get {
    pub key: Key,
    pub size: u64,
}

impl Get {
    pub fn parse([key, size, flags, ..]: Args) -> Result<Self, Invalid> {
        Ok(Self { key: Key::parse(key, flags)?, size })
    }

    pub fn open<T>(&self, segments: &mut Segments<T>, who: &Caller, build: impl FnOnce(Id) -> T) -> Result<Id, Errno> {
        if let Some((id, segment)) = segments.lookup(self.key, who)? {
            return if self.size <= segment.size { Ok(id) } else { Err(Errno::EINVAL) };
        }
        if !(1..=MAX_SIZE).contains(&self.size) {
            return Err(Errno::EINVAL);
        }
        segments.create(self.key, who, |id| Segment {
            size: self.size,
            bytes: build(id),
            cpid: who.sender(),
            lpid: 0,
            atime: 0,
            dtime: 0,
            ctime: who.now,
        })
    }
}

pub const SHM_RDONLY: u64 = 0o10000;
pub const SHM_RND: u64 = 0o20000;
flags! { AttachFlags:u64 { READ_ONLY=SHM_RDONLY, ROUND=SHM_RND } }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Protection {
    ReadOnly,
    ReadWrite,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Attach {
    pub id: Id,
    pub addr: PageAddr,
    pub protection: Protection,
}

impl Attach {
    #[inline]
    pub fn parse([id, addr, flags, ..]: Args) -> Result<Self, Invalid> {
        let raw = low(flags);
        let flags = AttachFlags::parse(raw).ok_or(Invalid::Flags(raw))?;
        let addr = if flags.contains(AttachFlags::ROUND) { addr & !(PAGE - 1) } else { addr };
        let addr = PageAddr::new(addr).ok_or(Errno::EINVAL)?;
        let protection = if flags.contains(AttachFlags::READ_ONLY) { Protection::ReadOnly } else { Protection::ReadWrite };
        Ok(Self { id: Id::parse(id)?, addr, protection })
    }

    #[inline]
    pub fn find<'a, T>(&self, segments: &'a Segments<T>, who: &Caller) -> Result<&'a Segment<T>, Errno> {
        let entry = segments.get(self.id).ok_or(Errno::EINVAL)?;
        let want = match self.protection {
            Protection::ReadOnly => Access::READ,
            Protection::ReadWrite => Access::BOTH,
        };
        entry.perm.check(who, want)?;
        Ok(&entry.data)
    }
}

pub struct Segment<T> {
    pub size: u64,
    pub bytes: T,
    cpid: i32,
    lpid: i32,
    atime: i64,
    dtime: i64,
    ctime: i64,
}

#[derive(Clone, Copy)]
pub enum Event {
    Attach,
    Detach,
}

impl<T> Segment<T> {
    pub fn stamp(&mut self, event: Event, pid: i64, now: i64) {
        self.lpid = int(pid.cast_unsigned());
        match event {
            Event::Attach => self.atime = now,
            Event::Detach => self.dtime = now,
        }
    }

    pub fn stat(&self, perm: &Perm, attached: u64) -> [u8; 112] {
        let mut b = [0; 112];
        b[..48].copy_from_slice(&perm.encode());
        b[48..56].copy_from_slice(&self.size.to_le_bytes());
        b[56..64].copy_from_slice(&self.atime.to_le_bytes());
        b[64..72].copy_from_slice(&self.dtime.to_le_bytes());
        b[72..80].copy_from_slice(&self.ctime.to_le_bytes());
        b[80..84].copy_from_slice(&self.cpid.to_le_bytes());
        b[84..88].copy_from_slice(&self.lpid.to_le_bytes());
        b[88..96].copy_from_slice(&attached.to_le_bytes());
        b
    }
}

impl<T> Entry<Segment<T>> {
    pub fn removed(&self) -> bool {
        self.perm.mode & DESTROY != 0
    }

    // Detach can still find the segment by inode while no key can find it.
    pub fn mark_removed(&mut self, who: &Caller) -> Result<(), Errno> {
        self.perm.owner(who)?;
        self.perm.key = 0;
        self.perm.mode |= DESTROY;
        Ok(())
    }

    pub fn change(&mut self, who: &Caller, change: Change) -> Result<(), Errno> {
        self.perm.owner(who)?;
        self.perm.update(change);
        self.data.ctime = who.now;
        Ok(())
    }
}

pub fn fields(mode: Info, usage: impl Iterator<Item = (u64, u64)>) -> ([u64; 9], usize) {
    match mode {
        Info::Limits => ([MAX_SIZE, 1, 4096, 4096, MAX_SIZE, 0, 0, 0, 0], 9),
        Info::Usage => {
            let mut fields = [0u64; 9];
            for (pages, resident) in usage {
                fields[0] = fields[0].saturating_add(1);
                // The page total is the low word of the sum over all segments.
                fields[1] = fields[1].wrapping_add(pages);
                fields[2] = fields[2].saturating_add(resident);
            }
            (fields, 6)
        }
    }
}
