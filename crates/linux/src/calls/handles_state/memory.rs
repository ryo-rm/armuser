use super::super::hooks::Kind;
use super::{Seals, F_SEALS_AGAINST_WRITING};
use crate::answer::{Answer, Halt};
use crate::host::{ArmuHostStat, ARMU_HOST_CLOCK_REALTIME, ARMU_HOST_ID_KEEP};
use crate::mm::{Contents, ObjectMap};
use crate::shared::{inside, Object, ObjectAt};
use crate::{page_up, File, Proc, Special, PAGE};
use alloc::rc::Rc;
use armuser_linux_logic::args::Args;
use armuser_linux_logic::descriptors::files::Action;
use armuser_linux_logic::descriptors::handles::{seek, Create, Transfer};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::Buffer;
use armuser_linux_logic::mm::{map::Map, Prot};
use armuser_linux_logic::open::OpenFlags;
use core::cell::Cell;

mod transfer;

const TMPFS_MAGIC: u64 = 0x0102_1994;
const S_IFREG: u32 = 0o100000;
const MAP_ANONYMOUS: u64 = 0x20;
const F_ADD_SEALS: u64 = 1033;

struct Data {
    object: Rc<Object>,
    mtime: Cell<i64>,
    mode: Cell<u32>,
}

impl File {
    pub(crate) fn memfd(&self) -> Option<&MemFd> {
        if let Some(Special::Mem(m)) = &self.special {
            Some(m)
        } else {
            None
        }
    }
}

#[derive(Clone)]
pub(crate) struct MemFd {
    data: Rc<Data>,
    ino: u64,
    ctime: i64,
    name: Vec<u8>,
}

pub(crate) fn memfd_create(p: &mut Proc, args: Args) -> Answer {
    let q = Create::parse(args)?;
    let name = p.string_max(q.name, 250, Errno::EINVAL.get()).map_err(Halt::from_error)?;
    // The name is checked even when the kernel has no huge pages.
    if q.huge {
        return Err(Errno::ENOSYS.into());
    }
    let ino = {
        let mut g = p.h.state().handles.try_borrow_mut().map_err(|_| Halt::internal("memory file table is in use"))?;
        g.next_ino = g.next_ino.saturating_add(1);
        g.next_ino
    };
    let ctime = p.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0);
    let shown = [b"/memfd:".as_slice(), &name, b" (deleted)"].concat();
    let object = Object::named(p.h, p.size, 0, ino, shown);
    object.seals.set(q.seals);
    let data = Data { object, mtime: Cell::new(0), mode: Cell::new(q.mode) };
    let mut f = File::new(p.h, -1, 2 | OpenFlags::LARGEFILE.bits());
    f.special = Some(Special::Mem(MemFd { data: Rc::new(data), ino, ctime, name }));
    p.install(Rc::new(f), q.cloexec, 0)
}

impl MemFd {
    pub(crate) fn name(&self) -> &[u8] {
        &self.name
    }
    pub(crate) fn share(&self) -> MemFd {
        self.clone()
    }
    pub(super) fn identity(&self) -> usize {
        Rc::as_ptr(&self.data).addr()
    }

    pub(crate) fn clear(&self, p: &mut Proc) -> Result<(), Errno> {
        self.set_size(p, 0)
    }
    fn set_size(&self, p: &mut Proc, length: u64) -> Result<(), Errno> {
        let size = self.size();
        let seals = Seals::from_bits_truncate(self.data.object.seals.get());
        if length < size && seals.contains(Seals::SHRINK) || length > size && seals.contains(Seals::GROW) {
            return Err(Errno::EPERM);
        }
        p.resize_object(&self.data.object, length);
        self.changed(p);
        Ok(())
    }

    fn changed(&self, p: &mut Proc) {
        p.shared_bytes_changed(&self.data.object);
        self.data.mtime.set(p.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0));
    }
    pub(crate) fn read_bytes(&self, at: u64, buf: &mut [u8]) {
        self.data.object.copy_out(at, buf);
    }

    pub(crate) fn size(&self) -> u64 {
        self.data.object.size()
    }

    pub(crate) fn allocate_range(&self, p: &mut Proc, action: Action, range: core::ops::Range<u64>) -> Result<(), Errno> {
        if action == Action::Unsupported {
            return Err(Errno::EOPNOTSUPP);
        }
        let object = &self.data.object;
        let seals = object.seals.get();
        if action == Action::Punch {
            if seals & F_SEALS_AGAINST_WRITING != 0 {
                return Err(Errno::EPERM);
            }
            object.zero(range.start, range.end);
            self.changed(p);
        } else if range.end > object.size() {
            if seals & Seals::GROW.bits() != 0 {
                return Err(Errno::EPERM);
            }
            if action == Action::Extend {
                self.set_size(p, range.end)?;
            }
        }
        Ok(())
    }

    pub(crate) fn chmod(&self, mode: u32) -> Answer {
        let mode = mode & 0o7777;
        if self.data.object.seals.get() & Seals::EXEC.bits() != 0 && (self.data.mode.get() ^ mode) & 0o111 != 0 {
            return Err(Errno::EPERM.into());
        }
        self.data.mode.set(mode);
        Ok(0)
    }

    pub(crate) fn chown(&self, p: &Proc, uid: u32, gid: u32) -> Answer {
        if (uid != ARMU_HOST_ID_KEEP && uid != p.uid) || (gid != ARMU_HOST_ID_KEEP && gid != p.gid) {
            return Err(p.limit_halt("fchown", "that gives a memfd another owner", ""));
        }
        let mode = self.data.mode.get();
        let group = if mode & 0o010 != 0 { 0o2000 } else { 0 };
        self.data.mode.set(mode & !0o4000 & !group);
        Ok(0)
    }
}

fn held_seals(p: &mut Proc, f: &File) -> Result<u32, Errno> {
    if let Some(m) = f.memfd() {
        return Ok(m.data.object.seals.get());
    }
    if f.plain() && p.statfs_of(f).is_ok_and(|s| s.kind == TMPFS_MAGIC) {
        return Ok(Seals::SEAL.bits());
    }
    Err(Errno::EINVAL)
}

pub(crate) fn seals(p: &mut Proc, f: &File, cmd: u64, arg: u64) -> Answer {
    let result = if cmd == F_ADD_SEALS { add_seals(p, f, arg) } else { held_seals(p, f) };
    Ok(u64::from(result?))
}

fn add_seals(p: &mut Proc, f: &File, arg: u64) -> Result<u32, Errno> {
    if !f.can_write() {
        return Err(Errno::EPERM);
    }
    let held = held_seals(p, f)?;
    let add = Seals::adding(arg)?;
    let memfd = f.memfd().filter(|_| held & Seals::SEAL.bits() == 0).ok_or(Errno::EPERM)?;
    let data = &memfd.data;
    let add = add.for_mode(data.mode.get()).bits();
    let write = add & !held & Seals::WRITE.bits() != 0;
    if write && p.may_map_writably(&data.object) {
        return Err(Errno::EBUSY);
    }
    #[cfg(armuser_sched_trace)]
    if write {
        data.object.record_seal();
    }
    data.object.seals.set(held | add);
    Ok(0)
}

impl MemFd {
    fn copy_pages(&self, p: &mut Proc, at: u64, range: core::ops::Range<u64>) -> Answer {
        let object = &self.data.object;
        let mut page = vec![0u8; 4096];
        for index in object.residents(range.start / PAGE, range.end / PAGE) {
            let pos = index.saturating_mul(PAGE);
            object.copy_out(pos, &mut page);
            let dest = at.checked_add(pos.abs_diff(range.start)).ok_or(Errno::EFAULT)?;
            p.put_for_embedder(dest, &page).ok_or(Errno::EFAULT)?;
        }
        let span = range.end.abs_diff(range.start);
        let end = at.checked_add(span).ok_or(Errno::EFAULT)?;
        let held = page_up(object.size()).saturating_sub(range.start);
        if held < span {
            if at >= p.mem.lazy_lo() {
                p.mem.guard_beyond(at.saturating_add(held), end);
            }
            p.vm.set_past_end(at, end, object, range.start);
        }
        p.filed.push((at, end));
        Ok(at)
    }
}

impl Kind for MemFd {
    fn read(&self, p: &mut Proc, f: &File, buf: Buffer) -> Answer {
        let pos = f.pos.get();
        let result = self.read_from(p, f, Transfer { buf, pos });
        Self::advance(f, pos, result)
    }

    fn write(&self, p: &mut Proc, f: &File, buf: Buffer) -> Answer {
        let pos = self.write_at(f, f.pos.get());
        let result = self.write_to(p, f, Transfer { buf, pos });
        Self::advance(f, pos, result)
    }

    fn at(&self, p: &mut Proc, f: &File, is_write: bool, Transfer { buf, pos: offset }: Transfer) -> Answer {
        let result = if is_write {
            self.write_to(p, f, Transfer { buf, pos: self.write_at(f, offset) })
        } else {
            self.read_from(p, f, Transfer { buf, pos: offset })
        };
        result.map_err(Halt::from)
    }

    fn stat(&self, p: &Proc, _f: &File) -> Option<ArmuHostStat> {
        let changed = self.data.mtime.get().max(self.ctime);
        Some(ArmuHostStat {
            ino: self.ino,
            size: self.size(),
            atime_ns: self.ctime,
            mtime_ns: changed,
            ctime_ns: changed,
            mode: S_IFREG | self.data.mode.get(),
            nlink: 0,
            uid: p.uid,
            gid: p.gid,
            ..ArmuHostStat::default()
        })
    }
    fn fs_magic(&self) -> u64 {
        TMPFS_MAGIC
    }

    fn seek(&self, p: &mut Proc, f: &File, offset: i64, whence: u64) -> Answer {
        match seek(f.pos.get(), self.size(), offset, whence) {
            Some(Ok(at)) => {
                f.pos.set(at);
                Ok(at.cast_unsigned())
            }
            Some(Err(e)) => Err(e.into()),
            None => Err(p.limit_halt("lseek", "SEEK_DATA or SEEK_HOLE of a memory file", "")),
        }
    }

    fn truncate(&self, p: &mut Proc, f: &File, length: i64) -> Answer {
        if f.status.get() & 3 == 0 {
            return Err(Errno::EINVAL.into());
        }
        self.set_size(p, length.cast_unsigned())?;
        Ok(0)
    }

    fn mmap(&self, p: &mut Proc, f: &File, q: Map) -> Answer {
        if f.writes() {
            return Err(Errno::EACCES.into());
        }
        let writable = f.status.get() & 3 == 2;
        let writes = q.prot.contains(Prot::WRITE);
        if q.shared && writes && !writable {
            return Err(Errno::EACCES.into());
        }
        let end = q.offset.checked_add(q.len).filter(|&n| n <= i64::MAX.cast_unsigned()).ok_or(Errno::EOVERFLOW)?;
        if q.shared {
            let sealed = self.data.object.seals.get() & F_SEALS_AGAINST_WRITING != 0;
            if sealed && writes {
                return Err(Errno::EPERM.into());
            }
            let object = ObjectAt { object: self.data.object.clone(), offset: q.offset };
            return p.attach_object(ObjectMap {
                addr: q.address.addr(),
                bytes: q.bytes,
                flags: q.flags,
                prot: q.prot,
                object,
                read_only: sealed || !writable,
            });
        }
        if p.filed.len() >= crate::guest::MAX_AREAS {
            return Err(Errno::ENOMEM.into());
        }
        let args = [q.address.addr(), q.bytes, q.raw_prot, q.flags | MAP_ANONYMOUS, 0, 0];
        let at = p.map_request(args, Contents::Provided)?;
        if p.stopped.is_some() {
            return Ok(at);
        }
        self.copy_pages(p, at, q.offset..end)
    }
}
