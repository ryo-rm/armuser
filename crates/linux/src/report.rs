use crate::guest::GuestMem;
use crate::shared::{Object, ObjectAt};
use crate::{Proc, GUEST_LO, PAGE};
use alloc::rc::Rc;
use armuser_elf::{ElfSource, Unread};
use armuser_linux_logic::mm::vm::{self, ImageFile, MappedObject};
pub(crate) use armuser_linux_logic::mm::vm::{DevMap, PROT_EXEC, PROT_READ, PROT_WRITE};

mod ffi;
pub use ffi::*;

pub(crate) const UNKNOWN: u64 = u64::MAX;
pub(crate) type Seg = vm::Seg<ObjectAt>;

impl MappedObject for ObjectAt {
    type Object = Object;
    fn advanced(&self, by: u64) -> Self {
        self.advanced(by)
    }
    fn continues(&self, by: u64, next: &Self) -> bool {
        self.continues(by, next)
    }
}

#[derive(Clone, Default)]
pub(crate) struct Vm(vm::Vm<ObjectAt>);

impl core::ops::Deref for Vm {
    type Target = vm::Vm<ObjectAt>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl core::ops::DerefMut for Vm {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Vm {
    pub(crate) fn fork_bytes(&self, cuts: usize) -> u64 {
        crate::proc::tree_bytes::<(u64, Seg)>(self.len().saturating_add(cuts)).saturating_add(armuser_linux_logic::io::byte_count(self.image_bytes()))
    }

    #[expect(clippy::too_many_arguments, reason = "memory file descriptor hook passes separate bounds")]
    pub fn set_past_end(&mut self, lo: u64, hi: u64, object: &Rc<Object>, offset: u64) {
        self.0.mark_copy(lo..hi, object, offset);
    }
}

// The byte bounds at exec survive changes to the mappings, registers and argument strings.
#[derive(Clone, Copy, Default)]
pub(crate) struct ExecLayout {
    pub code: (u64, u64),
    pub data: (u64, u64),
    pub sp: u64,
    pub arg_start: u64,
    pub env_start: u64,
    pub env_end: u64,
}

// What the report says of a mapping. kind: 0 a mapping of the guest, 1 the heap, 2 the stack.
pub(crate) struct Mapping {
    pub start: u64,
    pub end: u64,
    pub prot: u8,
    pub shared: bool,
    pub offset: u64,
    pub name: Option<Rc<[u8]>>,
    pub kind: u8,
    pub object: u64, // names the shared object the mapping shows, 0 for none: two of them are two mappings
    pub shown: Option<(u64, Rc<[u8]>)>,
}

const HEAP: &[u8] = b"[heap]";
const STACK: &[u8] = b"[stack]";

impl Proc {
    // The mappings of the process in address order. Neighbours that a kernel would hold as one (anonymous, or of one file at the next offset, with the
    // same protection) are one.
    pub(crate) fn mappings(&self) -> Vec<Mapping> {
        let mut all: Vec<Mapping> = self
            .vm
            .each()
            .map(|(start, s)| Mapping {
                start,
                end: s.end,
                prot: s.prot,
                shared: s.shared,
                offset: s.object.as_ref().map_or(if s.name.is_none() && !s.shared { 0 } else { s.offset }, |o| o.offset),
                name: s.name.clone(),
                kind: 0,
                object: s.object.as_ref().filter(|o| o.object.file.is_none()).map_or(0, |o| o.object.ino),
                shown: s.object.as_ref().and_then(|o| o.object.shown.clone()),
            })
            .collect();
        // A move or a shrink can leave holes and explicit mappings in either range.
        for (lo, hi, kind) in [(crate::page_up(self.brk_lo), crate::page_up(self.brk), 1), (self.stack_lo, GUEST_LO.saturating_add(self.size), 2)] {
            if lo == 0 || lo >= hi {
                continue;
            }
            for (start, end) in self.implicit_parts(lo, hi).iter() {
                all.push(Mapping { start, end, prot: self.protection_at(start), shared: false, offset: 0, name: None, kind, object: 0, shown: None });
            }
        }
        Self::merge_mappings(all)
    }

    fn merge_mappings(mut all: Vec<Mapping>) -> Vec<Mapping> {
        all.sort_by_key(|m| m.start);
        let mut out: Vec<Mapping> = Vec::with_capacity(all.len());
        for m in all {
            let joins = out.last().is_some_and(|l| {
                l.kind == 0
                    && m.kind == 0
                    && l.end == m.start
                    && l.prot == m.prot
                    && l.shared == m.shared
                    && l.name == m.name
                    && l.object == m.object
                    && (l.name.is_none() && l.object == 0 || l.offset.saturating_add(l.end.abs_diff(l.start)) == m.offset)
            });
            match out.last_mut().filter(|_| joins) {
                Some(l) => l.end = m.end,
                None => out.push(m),
            }
        }
        out
    }

    // The bytes the process holds for [lo, hi): the pages that have memory in a lazy area, and in the direct region the pages that are taken (every
    // page of a mapping, since the layer takes a mapping whole), or, when the run records first touches, the pages that were touched.
    fn held_in(&self, lo: u64, hi: u64) -> u64 {
        self.mem.held_range(lo, hi)
    }

    pub(crate) fn mapping_totals(&self, m: &Mapping) -> (u64, u64) {
        let rss = self.held_in(m.start, m.end);
        // A page that holds something in an anonymous mapping was written (or read once, in a lazy area, which holds it too). The layer does not tell
        // the pages of a file mapping that still equal the file from the others: that would be a read of the file again.
        let dirty = if m.name.is_some() || m.shared { UNKNOWN } else { rss };
        (rss, dirty)
    }

    // The name the report gives a mapping: a path, a bracket name, or none.
    pub(crate) fn mapping_name(m: &Mapping) -> &[u8] {
        match m.kind {
            1 => HEAP,
            2 => STACK,
            _ => m.name.as_deref().unwrap_or(b""),
        }
    }

    pub(crate) fn remember_image(&mut self, image: armuser_elf::ArmuElfImage, path: Rc<[u8]>) {
        if path.is_empty() {
            return;
        }
        let mut st = crate::host::ArmuHostStat::default();
        if self.h.stat(&path, 0, &mut st) < 0 || st.mode & 0o170000 != 0o100000 {
            return;
        }
        if let Some(name) = self.vm.first_in(image.lo, image.hi).and_then(|(_, s)| s.name.clone()) {
            self.vm.remember_image(ImageFile { name, path, ino: st.ino, size: st.size, mtime: st.mtime_ns });
        }
    }

    // The mappings of a program the loader placed: each segment as a kernel maps it, the part the file holds under the file's name and the zeros past
    // it anonymous.
    pub(crate) fn map_image(&mut self, file: &dyn ElfSource, bias: u64, name: Option<&Rc<[u8]>>) -> Result<ExecLayout, Unread> {
        let mut layout = ExecLayout::default();
        let mut id = [0; armuser_elf::PROFILE_BUILD_ID_MAX];
        if let (Some(name), Some(n)) = (name, crate::abi!(self, None, armuser_elf::build_id_from(file, &mut id)?)) {
            self.vm.remember_id(name.clone(), Rc::from(id.get(..n).unwrap_or_default()));
        }
        let mut segs = Vec::new();
        crate::abi!(self, self.arm_segments(file, &mut segs)?, armuser_elf::segments_from(file, |s| segs.push(s))?);
        for s in segs {
            let prot = (if s.flags & 4 != 0 { PROT_READ } else { 0 })
                | (if s.flags & 2 != 0 { PROT_WRITE } else { 0 })
                | (if s.flags & 1 != 0 { PROT_EXEC } else { 0 });
            let Some(va) = s.vaddr.checked_add(bias) else { continue };
            let lo = va & !(PAGE - 1);
            // Linux takes the last load address for start_data and excludes zero fill from both ends.
            let bytes_end = va.checked_add(s.filesz).ok_or(Unread)?;
            layout.data = (layout.data.0.max(va), layout.data.1.max(bytes_end));
            if prot & PROT_EXEC != 0 {
                layout.code.0 = if layout.code.0 == 0 { va } else { va.min(layout.code.0) };
                layout.code.1 = layout.code.1.max(bytes_end);
            }
            let file_end = crate::page_up(bytes_end);
            let end = crate::page_up(va.saturating_add(s.memsz));
            if s.filesz != 0 {
                let offset = s.offset & !(PAGE - 1);
                self.vm.map(lo, file_end.min(end), Seg { offset, name: name.cloned(), ..Seg::anonymous(prot) });
            }
            self.mem.guard(lo, end.max(lo), prot);
            // A segment the file holds nothing of is anonymous from its first page; one it holds some of has the zeros after the last page of the file.
            let zeros = if s.filesz == 0 { lo } else { file_end };
            if end > zeros {
                self.vm.map(zeros, end, Seg::anonymous(prot));
            }
        }
        Ok(layout)
    }
}

impl GuestMem {
    // The bytes held for the pages of [lo, hi): see Proc::held_in.
    pub(crate) fn held_range(&self, lo: u64, hi: u64) -> u64 {
        self.held_pages(lo, hi).saturating_mul(PAGE)
    }
}
