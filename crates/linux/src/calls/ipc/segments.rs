use super::{request, Answer, Args, Errno, Halt, Ipc, Proc};
use crate::mm::{ObjectMap, MAP_FIXED_NOREPLACE, MAP_SHARED};
use crate::page_up;
use crate::shared::{Object, ObjectAt};
use alloc::format;
use alloc::rc::Rc;
use alloc::vec::Vec;
use armuser_linux_logic::addr::PageAddr;
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::ipc::segments::{fields, Attach, Event, Get, Protection};
use armuser_linux_logic::ipc::{Access, Change, Control, Info, Request};
use armuser_linux_logic::mm::Prot;

struct Stamp {
    event: Event,
    pid: i64,
    now: i64,
}

impl Ipc {
    #[expect(
        clippy::too_many_arguments,
        clippy::fn_params_excessive_bools,
        reason = "process and mapping callers pass the attachment direction separately"
    )]
    pub(crate) fn stamp_segments(&mut self, inos: &[u64], pid: i64, now: i64, attach: bool) {
        let event = if attach { Event::Attach } else { Event::Detach };
        self.stamp(inos, Stamp { event, pid, now });
    }

    fn stamp(&mut self, inos: &[u64], stamp: Stamp) {
        for s in self.segments.values_mut().filter(|s| inos.contains(&s.bytes.ino)) {
            s.stamp(stamp.event, stamp.pid, stamp.now);
        }
    }

    pub(crate) fn sweep_segments(&mut self) {
        // A removed segment survives while a mapping still owns a reference.
        self.segments.retain(|e| !e.removed() || Rc::strong_count(&e.data.bytes) > 1);
    }

    pub(crate) fn drop_segments(&mut self) {
        self.segments = Default::default();
    }
}

impl Proc {
    pub(super) fn shmget(&mut self, args: Args) -> Answer {
        let q = request("shmget", Get::parse(args))?;
        let who = self.ipc_caller();
        let mut ipc = self.ipc_table()?;
        ipc.sweep_segments();
        let id = q.open(&mut ipc.segments, &who, |id| {
            let path = format!("/SYSV{:08x} (deleted)", q.key.name.cast_unsigned());
            Object::named(self.h, self.size, q.size, id.number(), path.into_bytes())
        })?;
        Ok(id.number())
    }

    pub(crate) fn segments_detached(&mut self, inos: &[u64]) {
        let who = self.ipc_caller();
        let outcome = self.ipc_table().map(|mut ipc| {
            ipc.stamp(inos, Stamp { event: Event::Detach, pid: who.pid, now: who.now });
            ipc.sweep_segments();
        });
        if let Err(halt) = outcome {
            self.halt(halt);
        }
    }

    pub(super) fn shmat(&mut self, args: Args) -> Answer {
        let q = request("shmat", Attach::parse(args))?;
        let who = self.ipc_caller();
        let (size, bytes) = {
            let ipc = self.ipc_table()?;
            let s = q.find(&ipc.segments, &who)?;
            (s.size, s.bytes.clone())
        };
        let addr = q.addr.get();
        let ino = bytes.ino;
        let flags = MAP_SHARED | if addr == 0 { 0 } else { MAP_FIXED_NOREPLACE };
        let object = ObjectAt { object: bytes, offset: 0 };
        let read_only = q.protection == Protection::ReadOnly;
        let prot = if read_only { Prot::READ } else { Prot::READ.union(Prot::WRITE) };
        let at = match self.attach_object(ObjectMap { addr, bytes: page_up(size), flags, prot, object, read_only }) {
            Err(Halt::Errno(Errno::EEXIST)) => return Err(Errno::EINVAL.into()),
            result => result?,
        };
        if at > 0 {
            self.ipc_table()?.stamp(&[ino], Stamp { event: Event::Attach, pid: who.pid, now: who.now });
        }
        Ok(at)
    }

    pub(super) fn shmdt(&mut self, [addr, ..]: Args) -> Answer {
        let addr = PageAddr::new(addr).ok_or(Errno::EINVAL)?.get();
        let mut views = self.mem.views_from(addr);
        views.retain(|v| v.start.checked_sub(addr) == Some(v.offset));
        let ipc = self.ipc_table()?;
        let (ino, len) =
            views.iter().find_map(|v| ipc.segments.values().find(|s| s.bytes.ino == v.ino).map(|s| (v.ino, page_up(s.size)))).ok_or(Errno::EINVAL)?;
        drop(ipc);
        // A recorded stop with a zero result still unmaps later views of this attachment.
        for v in views.into_iter().filter(|v| v.ino == ino && v.start.abs_diff(addr) < len) {
            match self.munmap([v.start, v.end.abs_diff(v.start), 0, 0, 0, 0]) {
                Err(stop @ Halt::Stop(_)) => {
                    self.halt(stop);
                }
                result => {
                    result?;
                }
            }
        }
        Ok(0)
    }

    fn segment_info(&mut self, mode: Info, addr: u64) -> Answer {
        let mut ipc = self.ipc_table()?;
        ipc.sweep_segments();
        let index = ipc.segments.highest();
        let (words, n) = fields(
            mode,
            ipc.segments.values().map(|s| {
                let pages = s.bytes.pages();
                (pages, byte_count(s.bytes.residents(0, pages).len()))
            }),
        );
        drop(ipc);
        let values = words.into_iter().take(n);
        let bytes: Vec<_> = crate::abi!(
            self,
            values.flat_map(|n| u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes()).collect(),
            values.flat_map(u64::to_le_bytes).collect()
        );
        self.put_ipc(addr, &bytes)?;
        Ok(index)
    }

    pub(super) fn shmctl(&mut self, args: Args) -> Answer {
        let q = request("shmctl", Request::segment(args))?;
        if let Control::Info(mode) = q.op {
            return self.segment_info(mode, q.addr);
        }
        let who = self.ipc_caller();
        let change = if q.op == Control::Set {
            let raw =
                crate::abi!(self, crate::a32::ipc::Control::Segment.input(self, q.addr), self.mem.read_vec(q.addr, 112)).ok_or(Errno::EFAULT)?;
            Some(Change::read(&raw)?)
        } else {
            None
        };
        // Count every process's views, releasing this reference before sweeping removed segments.
        let bytes = self.ipc_table()?.segments.get(q.id).map(|s| s.data.bytes.clone());
        let attached = bytes.map_or(0, |b| self.memories().map(|m| m.views_of(&b)).fold(0, u64::saturating_add));
        let mut ipc = self.ipc_table()?;
        ipc.sweep_segments();
        let entry = ipc.segments.get_mut(q.id).ok_or(Errno::EINVAL)?;
        if let Some(change) = change {
            entry.change(&who, change)?;
            return Ok(0);
        }
        if q.op == Control::Remove {
            entry.mark_removed(&who)?;
            ipc.sweep_segments();
            return Ok(0);
        }
        entry.perm.check(&who, Access::READ)?;
        let bytes = entry.data.stat(&entry.perm, attached);
        drop(ipc);
        crate::abi!(self, crate::a32::ipc::Control::Segment.output(self, q.addr, &bytes), self.put_ipc(q.addr, &bytes))
    }
}
