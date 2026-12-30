#![forbid(unsafe_code)]
use super::source::{HostFile, Page};
use super::*;
use crate::host::{ArmuHostStat, ARMU_HOST_O_RDONLY};
use alloc::rc::Rc;

#[derive(Default)]
struct Pages {
    runs: Vec<Page>,
    paths: Vec<HostFile>,
}

pub(super) fn populate(q: &mut Proc, core: &Parsed, files: &[FileMap]) -> Start<()> {
    let mut pages = Pages::default();
    for s in core.segments.iter().filter(|s| s.filesz != 0) {
        pages.segment(&mut q.mem, s)?;
    }
    if core.note.is_none() {
        for file in files {
            pages.mapping(q, &core.segments, file)?;
        }
    }
    pages.runs.sort_unstable_by_key(|p| p.page);
    q.h.state()
        .source
        .with_core(|c| c.populate(pages.paths, pages.runs))
        .unwrap_or_else(|| Err((ARMU_ERR_STATE, "armu_linux_exec_core: the source of the core is gone".into())))
}

fn next_page(addr: u64) -> Start<u64> {
    addr.checked_add(PAGE).ok_or_else(|| bad("a page lies outside the address space"))
}

impl Pages {
    fn segment(&mut self, mem: &mut GuestMem, s: &Segment) -> Start<()> {
        let lazy = mem.lazy_range(s.start, s.data_end);
        if !lazy && !(s.start >= mem.lo() && mem.lo().checked_add(mem.size()).is_some_and(|hi| s.end <= hi)) {
            return Err(bad(&format!("the core holds the segment at {:#x}, outside the memory and the lazy areas of the process", s.start)));
        }
        let mut a = s.start;
        while a < s.data_end {
            // A page beyond the end of its file occupies no space in the block.
            if let Some(until) = mem.beyond_until(a) {
                a = until;
                continue;
            }
            let end = next_page(a)?;
            let page = if mem.lazy_covers(a, end) {
                let v = a / PAGE;
                Some(
                    mem.lent_at(v)
                        .or_else(|| mem.lend_page(v))
                        .ok_or_else(|| limit(format!("the pages of the segment at {:#x} do not fit the block of the run", s.start)))?,
                )
            } else if lazy {
                return Err(bad(&format!("the core holds a page at {a:#x}, where the process maps nothing")));
            } else {
                mem.taken_page(a).map(u32::try_from).transpose().map_err(|_| no_memory())?
            };
            if let Some(page) = page {
                mem.mark_stored(index(page)?);
                self.runs.try_reserve(1).map_err(|_| no_memory())?;
                let delta = a.abs_diff(s.start);
                let offset = s.offset.checked_add(delta).ok_or_else(|| bad("a page lies past the largest offset of a file"))?;
                let avail = s.filesz.checked_sub(delta).ok_or_else(|| bad("invalid segment size"))?.min(PAGE);
                self.runs.push(Page { page, file: 0, offset, avail });
            }
            a = end;
        }
        Ok(())
    }

    // A Linux core can omit clean file pages. Only look up a host file when a page needs it.
    fn mapping(&mut self, q: &mut Proc, segments: &[Segment], m: &FileMap) -> Start<()> {
        let mut st = ArmuHostStat::default();
        if !normalized(&m.name) || !m.start.is_multiple_of(PAGE) || q.h.stat(&m.name, 0, &mut st) < 0 || st.mode & 0o170000 != 0o100000 {
            return Ok(());
        }
        let mut file = None;
        let first = segments.partition_point(|s| s.end <= m.start);
        for s in segments.iter().skip(first).take_while(|s| s.start < m.end) {
            let mut a = m.start.max(s.data_end);
            while a < m.end.min(s.end) {
                let page = q
                    .mem
                    .taken_page(a)
                    .map(u32::try_from)
                    .transpose()
                    .map_err(|_| no_memory())?
                    .or_else(|| q.mem.lent_at(a / PAGE).or_else(|| q.mem.lend_page(a / PAGE)))
                    .ok_or_else(|| limit(format!("the pages of the file {} do not fit the block of the run", String::from_utf8_lossy(&m.name))))?;
                let number = match file {
                    Some(value) => value,
                    None => *file.insert(self.describe(q, &m.name)?),
                };
                q.mem.mark_stored(index(page)?);
                self.runs.try_reserve(1).map_err(|_| no_memory())?;
                let offset = m.offset.checked_add(a.abs_diff(m.start)).ok_or_else(|| bad("NT_FILE names an offset past the largest of a file"))?;
                self.runs.push(Page { page, file: number, offset, avail: PAGE });
                a = next_page(a)?;
            }
        }
        Ok(())
    }

    fn describe(&mut self, q: &mut Proc, name: &Rc<[u8]>) -> Start<u32> {
        if q.may_reopen(name, 4).is_err() {
            return Err(bad(&format!("the core names the file {}, which the process may not read", String::from_utf8_lossy(name))));
        }
        self.paths.try_reserve(1).map_err(|_| no_memory())?;
        self.paths.push(described(q.h, name));
        u32::try_from(self.paths.len()).map_err(|_| no_memory())
    }
}

// The file a path names now, as the host describes an open file: its inode and its identity, which stat does not carry (host.h). A file the
// host does not open or describe has identity 0, and each read of it fails.
fn described(h: Host, name: &Rc<[u8]>) -> HostFile {
    let mut st = ArmuHostStat::default();
    let fd = h.open(name, ARMU_HOST_O_RDONLY, 0);
    if fd >= 0 {
        if h.fstat(fd, &mut st) < 0 || st.mode & 0o170000 != 0o100000 {
            st.file_identity = 0;
        }
        h.close(fd);
    }
    HostFile { path: name.clone(), ino: st.ino, identity: st.file_identity }
}
