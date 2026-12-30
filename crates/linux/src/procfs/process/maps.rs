use crate::host::ArmuHostStat;
use crate::report;
use crate::{Proc, PAGE};
use std::io::Write;

const PROT_READ: u8 = 1;
const PROT_WRITE: u8 = 2;
const PROT_EXEC: u8 = 4;
const STACK: u8 = 2;

pub(super) struct Sizes {
    pub(super) mapped: u64,
    pub(super) resident: u64,
    pub(super) file_resident: u64,
    pub(super) text: u64,
    pub(super) data: u64,
    pub(super) stack: u64,
}

pub(super) fn sizes(p: &Proc) -> Sizes {
    let mut s = Sizes { mapped: 0, resident: 0, file_resident: 0, text: 0, data: 0, stack: 0 };
    for m in p.mappings() {
        let (size, rss) = (m.end.saturating_sub(m.start), p.mapping_totals(&m).0);
        s.mapped = s.mapped.saturating_add(size);
        s.resident = s.resident.saturating_add(rss);
        if m.name.is_some() {
            s.file_resident = s.file_resident.saturating_add(rss);
        }
        if m.kind == STACK {
            s.stack = s.stack.saturating_add(size);
        } else if m.prot & PROT_EXEC != 0 {
            s.text = s.text.saturating_add(size);
        } else if m.prot & PROT_WRITE != 0 {
            s.data = s.data.saturating_add(size);
        }
    }
    s
}

impl Proc {
    // proc(5), /proc/pid/maps.
    pub(super) fn maps_text(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for m in self.mappings() {
            self.maps_line(&m, &mut out);
        }
        out
    }

    // proc(5), /proc/pid/smaps: the line of maps and the sizes the memory report has. A field the layer cannot tell is left out, and so are
    // Shared_Clean and Shared_Dirty: a fork copies here, so no number would be what a kernel says of pages a parent and its child share.
    pub(super) fn smaps_text(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for m in self.mappings() {
            self.maps_line(&m, &mut out);
            let (rss, dirty) = self.mapping_totals(&m);
            let fields = [
                ("Size", Some(m.end.saturating_sub(m.start))),
                ("KernelPageSize", Some(PAGE)),
                ("MMUPageSize", Some(PAGE)),
                ("Rss", Some(rss)),
                ("Pss", (!m.shared).then_some(rss)),
                ("Private_Clean", (dirty != report::UNKNOWN).then(|| rss.saturating_sub(dirty))),
                ("Private_Dirty", (dirty != report::UNKNOWN).then_some(dirty)),
                ("Swap", Some(0)),
            ];
            for (name, bytes) in fields {
                if let Some(bytes) = bytes {
                    let _ = writeln!(out, "{:<16}{:>8} kB", format!("{name}:"), bytes / 1024);
                }
            }
        }
        out
    }

    fn maps_inode(&self, m: &report::Mapping) -> u64 {
        let Some(name) = m.name.as_deref() else { return m.shown.as_ref().map_or(m.object, |s| s.0) };
        let mut stat = ArmuHostStat::default();
        if self.h.stat(name, 0, &mut stat) >= 0 {
            stat.ino
        } else {
            0
        }
    }

    // The device is that of every file the layer's stat reports.
    fn maps_line(&self, m: &report::Mapping, out: &mut Vec<u8>) {
        let flag = |bit: u8, c: char| if m.prot & bit != 0 { c } else { '-' };
        // A shared object is what a kernel calls a deleted file of zeros.
        let file = m.name.is_some() || m.object != 0;
        let ino = self.maps_inode(m);
        let start = out.len();
        let _ = write!(
            out,
            "{:08x}-{:08x} {}{}{}{} {:08x} {} {} ",
            m.start,
            m.end,
            flag(PROT_READ, 'r'),
            flag(PROT_WRITE, 'w'),
            flag(PROT_EXEC, 'x'),
            if m.shared { 's' } else { 'p' },
            if file { m.offset } else { 0 },
            if file { "00:01" } else { "00:00" },
            ino,
        );
        let name: &[u8] = match &m.shown {
            Some((_, name)) => name,
            None if m.object != 0 => b"/dev/zero (deleted)",
            // The heap label follows the break range. Only the stack piece containing the initial SP carries the stack label.
            None if !file && !m.shared && m.start < self.brk && crate::page_up(self.brk_lo) < m.end => b"[heap]",
            None if m.kind == STACK && self.layout.sp != 0 && !(m.start..m.end).contains(&self.layout.sp) => b"",
            None => Proc::mapping_name(m),
        };

        if !name.is_empty() {
            out.resize(out.len().max(start.saturating_add(73)), b' ');
            for &c in name {
                match c {
                    b'\n' => out.extend_from_slice(b"\\012"),
                    _ => out.push(c),
                }
            }
        }
        out.push(b'\n');
    }
}
