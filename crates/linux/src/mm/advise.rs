#![forbid(unsafe_code)]

use super::file::FileRead;
use super::Ranges;
use crate::answer::{signed_answer, Answer, Halt};
use crate::guest::MAX_AREAS;
use crate::report::Seg;
use crate::{page_up, File, Proc, PAGE};
use armuser_linux_logic::addr::{untagged, PageAddr, PageRange};
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::mm::{Advice, Advise};

impl Proc {
    pub(crate) fn madvise(&mut self, [addr, len, raw, ..]: Args) -> Answer {
        let Some(Advise { range, advice }) = Advise::parse(untagged(addr), len, raw)? else { return Ok(0) };
        let (lo, hi) = range.bounds();
        if matches!(advice, Advice::Free | Advice::WipeOnFork) && self.mem.any_shared(lo, hi) {
            return Err(Errno::EINVAL.into());
        }
        if self.mapped(lo, hi) {
            return self.advise(range, advice);
        }
        // A hole is reported after applying the advice to every mapped part.
        if range.len() > PAGE {
            for (start, end) in self.mapped_parts(lo, hi).iter() {
                let first = PageAddr::new(start).ok_or(Errno::EINVAL)?;
                let last = PageAddr::new(end).ok_or(Errno::EINVAL)?;
                self.advise(PageRange::between(first, last).ok_or(Errno::EINVAL)?, advice)?;
                if self.stopped.is_some() {
                    return Ok(0);
                }
            }
        }
        Err(Errno::ENOMEM.into())
    }

    fn advise(&mut self, range: PageRange, advice: Advice) -> Answer {
        let (addr, end) = range.bounds();
        match advice {
            Advice::Remove => return self.remove_pages(range),
            Advice::Populate(prot) => {
                if !self.mem.protection_holds(addr, end, prot.bits()) {
                    return Err(Errno::EINVAL.into());
                }
                if self.mem.share_bound(addr, end) < end || self.mem.beyond_page(addr, range.len()).is_some() {
                    return Err(Errno::EFAULT.into());
                }
            }
            Advice::DontFork | Advice::DoFork => fork_advice(&mut self.dontfork, range, advice)?,
            Advice::WipeOnFork | Advice::KeepOnFork => fork_advice(&mut self.wipefork, range, advice)?,
            Advice::Discard => self.discard(range)?,
            Advice::Free | Advice::Hint => {}
        }
        Ok(0)
    }

    fn remove_pages(&mut self, range: PageRange) -> Answer {
        if self.vm.segments_in(range).any(|s| s.read_only) {
            return Err(Errno::EACCES.into());
        }
        let (addr, end) = range.bounds();
        for (object, first, last) in self.mem.files_in(addr, end) {
            object.punch(first, last)?;
        }
        let zeroed = self.mem.share_zero(addr, end);
        for (at, n) in self.mem.shared_code() {
            self.core.invalidate(at, n);
        }
        signed_answer(zeroed)
    }

    pub(super) fn discard(&mut self, range: PageRange) -> Result<(), Halt> {
        let (addr, end) = range.bounds();
        let mut keep: Vec<_> = self.shared.within(addr, end).chain(self.shared_ro.within(addr, end)).collect();
        for (a, b) in self.filed.within(addr, end).collect::<Vec<_>>() {
            let (lo, hi) = (a.max(addr), b.min(end));
            for (start, stop, seg) in self.vm.slice(lo, hi) {
                if !seg.shared {
                    self.refill(start, stop, &seg)?;
                    // Restoring the file position can stop the run after copying the bytes.
                    if self.stopped.is_some() {
                        return Ok(());
                    }
                }
            }
            keep.push((lo, hi));
        }
        keep.sort_unstable();
        let mut at = addr;
        for (lo, hi) in keep.into_iter().chain(core::iter::once((end, end))) {
            let lo = lo.max(at).min(end);
            if lo > at {
                if addr >= self.mem.lazy_lo() {
                    if !self.mem.lazy_drop(at, lo) {
                        return Err(Errno::ENOMEM.into());
                    }
                } else {
                    let len = lo.abs_diff(at);
                    self.mem.wipe_taken(at, len).ok_or(Errno::ENOMEM)?;
                    self.core.invalidate(at, len);
                }
            }
            at = at.max(hi.min(end));
        }
        Ok(())
    }

    // Reopen only the regular file that supplied the private copy, even if its name has been reused.
    fn refill(&mut self, lo: u64, hi: u64, seg: &Seg) -> Result<(), Halt> {
        let unsupported = |p: &Proc| p.limit_halt("madvise", "MADV_DONTNEED of a mapping of a file, of the program or of its interpreter", "");
        let (Some(path), Some(id)) = (&seg.name, seg.file_id) else { return Err(unsupported(self)) };
        let len = hi.abs_diff(lo);
        if seg.offset.checked_add(len).is_none_or(|end| end > i64::MAX.cast_unsigned()) {
            return Err(unsupported(self));
        }
        let fd = self.h.open(path, crate::host::ARMU_HOST_O_RDONLY, 0);
        if fd < 0 {
            return Err(unsupported(self));
        }
        let mut f = File::opened(self.h, fd, 0, path.to_vec(), 0);
        let mut st = crate::host::ArmuHostStat::default();
        if self.h.fstat(fd, &mut st) < 0 || st.mode & 0o170000 != 0o100000 || (st.ino, st.file_identity) != id {
            return Err(unsupported(self));
        }
        (f.ino, f.file_identity) = (st.ino, Some(st.file_identity));
        self.settle_file(&f)?;
        let read = FileRead { len, offset: seg.offset };
        let result = self.read_first(&f, read, len).and_then(|first| {
            let held = page_up(st.size).saturating_sub(seg.offset);
            self.clear_copy(lo, hi, held)?;
            self.read_into(first, lo, read)
        });
        if matches!(result, Err(Halt::FetchFirst)) {
            self.h.state().source.fetch.file_range(seg.offset, len, Some(path));
        }
        result
    }

    // A short final page and pages past EOF must lose their private bytes too.
    fn clear_copy(&mut self, lo: u64, hi: u64, held: u64) -> Result<(), Errno> {
        let len = hi.abs_diff(lo);
        if lo >= self.mem.lazy_lo() {
            if !self.mem.lazy_drop(lo, hi) {
                return Err(Errno::ENOMEM);
            }
        } else {
            self.mem.wipe_taken(lo, len).ok_or(Errno::ENOMEM)?;
        }
        self.mem.unguard_beyond(lo, hi);
        if held < len {
            self.mem.guard_beyond(lo.saturating_add(held), hi);
        }
        self.core.invalidate(lo, len);
        Ok(())
    }
}

fn fork_advice(list: &mut Ranges, range: PageRange, advice: Advice) -> Result<(), Errno> {
    if list.len() >= MAX_AREAS {
        return Err(Errno::ENOMEM);
    }
    let (lo, hi) = range.bounds();
    list.cut(lo, hi);
    if matches!(advice, Advice::DontFork | Advice::WipeOnFork) {
        list.push((lo, hi));
    }
    Ok(())
}
