#![forbid(unsafe_code)]

use super::file::{FileRead, FirstPiece};
use super::{MAPPINGS_MOST, TASK_SIZE};
use crate::answer::{signed_answer, Answer, Halt};
use crate::guest::MAX_AREAS;
use crate::report::{DevMap, Seg};
use crate::shared::{Object, ObjectAt};
use crate::shared_file::{self, Backing, FileKey};
use crate::syscall::calls::identity_state;
use crate::syscall::O_PATH;
use crate::{File, Proc, PAGE};
use alloc::rc::Rc;
use armuser_linux_logic::addr::PageRange;
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::mm::map::{map_len, Address, Map};
use armuser_linux_logic::mm::Prot;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Contents {
    Default,
    Provided,
}

pub(super) struct Plan {
    pub q: Map,
    pub contents: Contents,
    pub file: Option<Rc<File>>,
    pub object: bool,
    pub written: bool,
    pub file_end: Option<u64>,
    device: bool,
    read_only: bool,
    path: Vec<u8>,
    backing: Option<(Rc<File>, FileKey, u64)>,
    replaces: bool,
}

pub(crate) struct ObjectMap {
    pub addr: u64,
    pub bytes: u64,
    pub flags: u64,
    pub prot: Prot,
    pub object: ObjectAt,
    pub read_only: bool,
}

impl Proc {
    pub(crate) fn mmap(&mut self, args: Args) -> Answer {
        self.map_request(args, Contents::Default)
    }

    pub(crate) fn map_request(&mut self, args: Args, contents: Contents) -> Answer {
        let limit = crate::abi!(self, crate::a32::USER_TOP, TASK_SIZE);
        let (q, file) = Map::parse(args, limit, |fd| {
            self.fds.get(usize::try_from(fd.get()).ok()?)?.file.clone().filter(|f| u64::from(f.status.get()) & O_PATH == 0)
        })?;
        self.check_address(q.address)?;

        if let Some(f) = &file {
            if let Some(kind) = f.special.as_ref().and_then(|s| s.kind()) {
                return kind.mmap(self, f, q);
            }
            self.check_map_file(&q, f)?;
        }
        self.check_map_space(q.len)?;
        let Some(mut plan) = self.prepare_map(q, file, contents)? else { return Ok(0) };
        let first = self.probe_map(&plan)?;
        if !q.shared && contents == Contents::Default && first.as_ref().is_some_and(Result::is_ok) {
            plan.file_end = self.held_of(plan.file.as_deref(), q.offset).filter(|&held| held < q.len);
        }
        let at = self.place_map(&plan)?;
        self.fill_map(&plan, at, first)?;
        self.publish_map(plan, at);
        Ok(at)
    }

    fn check_map_space(&self, len: u64) -> Result<(), Errno> {
        if !identity_state::address_space(self, len) || self.vm.len() > MAPPINGS_MOST {
            return Err(Errno::ENOMEM);
        }
        Ok(())
    }

    fn check_map_file(&self, q: &Map, f: &File) -> Result<(), Halt> {
        if f.pipe.is_some() && f.writes() {
            return Err(Errno::EACCES.into());
        }
        if f.pipe.is_some() || f.dir || (f.chr && f.rdev != crate::syscall::RDEV_ZERO && !self.is_mappable_device(f)) {
            return Err(Errno::ENODEV.into());
        }
        if !f.can_read() {
            return Err(Errno::EACCES.into());
        }
        if q.offset.checked_add(q.len).is_none_or(|end| end > i64::MAX.cast_unsigned()) {
            return Err(Errno::EOVERFLOW.into());
        }
        if q.shared && q.prot.contains(Prot::WRITE) && f.status.get() & 3 != 2 {
            return Err(Errno::EACCES.into());
        }
        if self.is_mappable_device(f) && !q.shared {
            return Err(self.limit_halt("mmap", "a private mapping of a device of the host", ""));
        }
        Ok(())
    }

    fn prepare_map(&mut self, q: Map, file: Option<Rc<File>>, contents: Contents) -> Result<Option<Plan>, Halt> {
        let f = file.as_ref();
        let device = f.is_some_and(|f| self.is_mappable_device(f));
        let share = q.shared && contents == Contents::Default && !device;
        let key = f.filter(|_| share).and_then(|f| shared_file::key(f));
        let written = q.shared && q.prot.contains(Prot::WRITE) && !device && f.is_some_and(|f| !f.chr);
        let path = f.filter(|f| f.reopen).map(|f| f.path()).unwrap_or_default();
        if written && key.is_none() {
            let unnamed = f.is_some_and(|f| f.reopen && f.file_identity.is_some());
            let detail = match (unnamed, path.is_empty()) {
                (true, false) => format!("of {:?} that the host does not name", String::from_utf8_lossy(&path)),
                (true, true) => "that the host does not name".into(),
                (false, _) => String::new(),
            };
            return Err(self.limit_halt("mmap", "a shared mapping of a file that can be written", &detail));
        }
        // A read-only descriptor for /dev/zero maps zeros that can never be written.
        let read_only = q.shared && !device && f.is_some_and(|f| f.chr && f.status.get() & 3 != 2);
        if f.is_some() && self.filed.len() >= MAX_AREAS {
            return Err(Errno::ENOMEM.into());
        }
        if let Some(f) = f.filter(|_| device) {
            // A malformed device response has already stopped the run.
            if let Err(r) = self.ask_mappable(f, q.offset, q.len, q.raw_prot) {
                signed_answer(r)?;
                return Ok(None);
            }
        }
        let replaces = match q.address {
            Address::Hint(_) => false,
            Address::Replace(r) | Address::Vacant(r) => self.overlaps(r.lo().get(), r.hi().get()),
        };
        let backing = f.zip(key).map(|(f, key)| self.map_backing(f, key, q.prot)).transpose()?;
        let object = share && !read_only && f.is_none_or(|f| f.chr || backing.is_some());
        Ok(Some(Plan { q, file, contents, device, object, written, file_end: None, read_only, path, backing, replaces }))
    }

    fn map_backing(&mut self, f: &Rc<File>, key: FileKey, prot: Prot) -> Result<(Rc<File>, FileKey, u64), Halt> {
        let mut st = crate::host::ArmuHostStat::default();
        let fd = f.handle();
        let r = if fd < 0 { fd } else { self.h.fstat(fd, &mut st) };
        if r < 0 {
            return Err(Halt::from_error(i64::from(r)));
        }
        let handle = self.writing_handle(f, &key, prot)?;
        Ok((handle, key, st.size))
    }

    // Only a fetch retry must precede placement. Other read errors undo the new mapping.
    fn probe_map(&mut self, plan: &Plan) -> Result<Option<Result<FirstPiece, Halt>>, Halt> {
        let Some(f) = plan.file.as_ref().filter(|f| !f.chr) else { return Ok(None) };
        if !plan.q.shared {
            self.settle_file(f)?;
        }
        let read = FileRead { len: plan.q.len, offset: plan.q.offset };
        let probe = if plan.backing.is_some() { PAGE } else { read.len };
        match self.read_first(f, read, probe) {
            Err(Halt::FetchFirst) => Err(Halt::FetchFirst),
            // A failed restore stops the run but leaves the requested placement in the memory report.
            Err(stop @ Halt::Stop(_)) => {
                self.halt(stop);
                Ok(None)
            }
            value => Ok(Some(value)),
        }
    }

    fn fill_map(&mut self, plan: &Plan, at: u64, first: Option<Result<FirstPiece, Halt>>) -> Result<(), Halt> {
        let Map { len, offset, .. } = plan.q;
        let end = at.saturating_add(len);
        if at < self.mem.lazy_lo() {
            self.core.invalidate(at, len);
        }
        self.mem.unguard(at, end);
        if let Some(first) = first.filter(|first| plan.backing.is_none() || !self.mem.lazy_covers(at, end) || first.is_err()) {
            #[cfg(feature = "aarch32")]
            self.mem.protect(at, end, 2);
            if let Err(halt) = first.and_then(|first| self.read_into(first, at, FileRead { len, offset })) {
                self.rollback_placement(at, len);
                if matches!(halt, Halt::FetchFirst) && plan.replaces {
                    return Err(Halt::host("mmap: the host answered ARMU_HOST_FETCH_FIRST for a part of the file after its first bytes, when the mapping had replaced another (linux.h, \"Fetch\")"));
                }
                return Err(if self.mem.take_short() { Errno::ENOMEM.into() } else { halt });
            }
        }
        if let Some(held) = plan.file_end.filter(|_| at >= self.mem.lazy_lo() || !matches!(plan.q.address, Address::Hint(_))) {
            self.mem.guard_beyond(at.saturating_add(held), end);
        }
        Ok(())
    }

    fn publish_map(&mut self, plan: Plan, at: u64) {
        let Plan { q, file, object, device, path, backing, read_only, .. } = plan;
        let end = at.saturating_add(q.len);
        let f = file.as_ref();
        let of_file = backing.is_some() && self.mem.lazy_covers(at, end);
        let read_only = read_only || (of_file && f.is_some_and(|f| f.status.get() & 3 != 2));
        let object = (object && self.mem.lazy_covers(at, end))
            .then(|| ObjectAt { object: self.map_shared_object(backing, q.len), offset: if file.is_some() { q.offset } else { 0 } });
        if let Some(o) = &object {
            self.mem.share(at, end, o.clone(), q.prot.contains(Prot::EXEC), !read_only);
        } else if q.shared {
            if q.prot.contains(Prot::WRITE) { &mut self.shared } else { &mut self.shared_ro }.push((at, end));
            if let Some(f) = f.filter(|f| f.reopen && !device && !f.chr) {
                // A later open for truncation must find the settled path.
                if let Some(name) = f.name.as_ref() {
                    let _ = self.settle_name(name);
                }
                self.h.state().shared_maps.borrow_mut().add(f, self.pid, at, end);
            }
        }
        let prot = q.prot.bits();
        #[cfg(feature = "aarch32")]
        self.mem.protect(at, end, prot);
        if f.is_some_and(|f| !f.chr) && !of_file {
            self.filed.push((at, end));
        }
        let name = (!path.is_empty() && (object.is_none() || of_file)).then(|| Rc::from(path.as_slice()));
        let dev = f.filter(|_| device).map(|f| DevMap { rdev: f.rdev, ino: f.ino, granted: prot, writable: f.status.get() & 3 == 2 });
        let offset = if file.is_some() && (object.is_none() || of_file) { q.offset } else { 0 };
        self.mem.guard(at, end, prot);
        let file_id = f.filter(|f| !q.shared && f.reopen).and_then(|f| Some((f.ino, f.file_identity?)));
        self.vm.map(at, end, Seg { end: 0, prot, shared: q.shared, offset, name, dev, object, read_only, grows: q.grows, file_id, past_end: None });
    }

    fn map_shared_object(&self, backing: Option<(Rc<File>, FileKey, u64)>, len: u64) -> Rc<Object> {
        let Some((handle, key, size)) = backing else { return Object::new(self.h, self.size, len) };
        if let Some(object) = shared_file::object_of(self.h, &key) {
            object.offer(&handle);
            return object;
        }
        let object = Object::of_file(self.h, self.size, Backing::new(handle, size, key));
        self.h.state().files.borrow_mut().insert(key, Rc::downgrade(&object));
        object
    }

    fn object_range(&self, addr: u64, bytes: u64, flags: u64) -> Result<PageRange, Errno> {
        let len = map_len(bytes)?;
        self.check_map_space(len)?;
        let limit = crate::abi!(self, crate::a32::USER_TOP, TASK_SIZE);
        let address = Address::parse(addr, len, flags, limit)?;
        self.check_address(address)?;
        self.target_range(address, len)?.or_else(|| self.lazy_gap(len)).ok_or(Errno::ENOMEM)
    }

    pub(crate) fn attach_object(&mut self, request: ObjectMap) -> Answer {
        let ObjectMap { addr, bytes, flags, prot, object, read_only } = request;
        let range = self.object_range(addr, bytes, flags)?;
        let at = self.place_lazy_at(range)?;
        let end = range.hi().get();
        self.mem.guard(at, end, prot.bits());
        self.mem.share(at, end, object.clone(), prot.contains(Prot::EXEC), !read_only);
        #[cfg(feature = "aarch32")]
        self.mem.protect(at, end, prot.bits());
        self.vm.map(at, end, Seg { shared: true, offset: object.offset, object: Some(object), read_only, ..Seg::anonymous(prot.bits()) });
        Ok(at)
    }
}
