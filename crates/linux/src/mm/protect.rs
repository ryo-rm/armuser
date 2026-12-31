#![forbid(unsafe_code)]

use crate::answer::{Answer, Halt};
use crate::mm::MAPPINGS_MOST;
use crate::{Proc, GUEST_LO};
use armuser_linux_logic::addr::{untagged, PageRange};
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::mm::{Prot, Protect, Reach};

impl Proc {
    pub(crate) fn pkey_mprotect(&mut self, args: Args) -> Answer {
        // No protection keys exist. Only -1 requests ordinary protection.
        let [_, _, _, key, ..] = args;
        if armuser_linux_logic::args::int(key) != -1 {
            return Err(Errno::EINVAL.into());
        }
        self.mprotect(args)
    }

    pub(crate) fn mprotect(&mut self, [addr, len, prot, ..]: Args) -> Answer {
        let Some(Protect { range, prot, reach }) = Protect::parse(untagged(addr), len, prot)? else { return Ok(0) };
        let range = match reach {
            Reach::AsGiven => range,
            Reach::DownToStart => self.down_to_start(range)?,
        };
        let prefix = self.mapped_prefix(range)?;
        self.may_protect(prefix, prot)?;
        self.open_backing(prefix, prot)?;
        self.apply_protection(prefix, prot);
        if prot.contains(Prot::WRITE) {
            self.shared_made_writable(prefix)?;
        }
        // Linux changes the mapped prefix before reporting the hole.
        if prefix == range {
            Ok(0)
        } else {
            Err(Errno::ENOMEM.into())
        }
    }

    // The configured memory size is at most 1 TiB.
    fn main_stack(&self) -> core::ops::Range<u64> {
        self.stack_lo..GUEST_LO.saturating_add(self.size)
    }

    fn down_to_start(&self, range: PageRange) -> Result<PageRange, Halt> {
        let (lo, hi) = range.bounds();
        let start = match self.vm.first_in(lo, hi) {
            Some((start, segment)) if segment.grows => start,
            None if self.main_stack().contains(&lo) => self.stack_lo,
            None if !self.mapped(lo, range.first_end()) => return Err(Errno::ENOMEM.into()),
            Some(_) | None => return Err(Errno::EINVAL.into()),
        };
        range.with_start(start).ok_or_else(|| Halt::internal("mprotect: invalid start of a growing mapping"))
    }

    fn mapped_prefix(&self, range: PageRange) -> Result<PageRange, Halt> {
        let (lo, hi) = range.bounds();
        if self.mapped(lo, hi) {
            return Ok(range);
        }
        let (_, end) = self.mapped_parts(lo, hi).iter().next().filter(|part| part.0 == lo).ok_or(Errno::ENOMEM)?;
        range.prefix_to(end).ok_or_else(|| Halt::internal("mprotect: invalid mapped prefix"))
    }

    fn may_protect(&self, range: PageRange, prot: Prot) -> Result<(), Halt> {
        let (lo, hi) = range.bounds();
        if prot.contains(Prot::WRITE) {
            for segment in self.vm.segments_in(range) {
                if segment.read_only {
                    return Err(Errno::EACCES.into());
                }
                let Some(device) = segment.dev else { continue };
                if !device.writable {
                    return Err(Errno::EACCES.into());
                }
                if device.granted & Prot::WRITE.bits() == 0 {
                    return Err(self.limit_halt("mprotect", "PROT_WRITE over a device mapping that the host granted read-only", ""));
                }
            }
        }
        let splits = self.vm.splits(lo, hi, prot.bits());
        if splits > MAPPINGS_MOST.saturating_sub(self.vm.len()) {
            return Err(Errno::ENOMEM.into());
        }
        Ok(())
    }

    // Opening a reservation can fail. Leave permissions unchanged until it succeeds.
    fn open_backing(&mut self, range: PageRange, prot: Prot) -> Result<(), Errno> {
        let (lo, hi) = range.bounds();
        if prot.bits() != 0 && !self.mem.lazy_range(lo, hi) && !self.mem.take_open(lo, range.len()) {
            return Err(Errno::ENOMEM);
        }
        Ok(())
    }

    fn apply_protection(&mut self, range: PageRange, prot: Prot) {
        let (lo, hi) = range.bounds();
        #[cfg(feature = "aarch32")]
        self.mem.protect(lo, hi, prot.bits());
        self.vm.protect(lo, hi, prot.bits());
        self.mem.guard(lo, hi, prot.bits());
        let exec = prot.contains(Prot::EXEC);
        self.mem.share_exec(lo, hi, exec);
        // Stores by another process while execution was disabled left decoded code here.
        if exec && self.mem.any_shared(lo, hi) {
            self.core.invalidate(lo, range.len());
        }
    }

    fn shared_made_writable(&mut self, range: PageRange) -> Result<(), Halt> {
        const LIMIT: &str = "PROT_WRITE over a shared mapping of a file";
        let (lo, hi) = range.bounds();
        if self.mem.files_in(lo, hi).iter().any(|(object, ..)| object.file.as_ref().is_some_and(|file| file.appends())) {
            return Err(self.limit_halt("mprotect", LIMIT, "read through a descriptor that appends"));
        }
        if self.shared_ro.is_empty() && self.shared.is_empty() {
            return Ok(());
        }
        if self.holds_shared_file(lo, hi) {
            return Err(self.limit_halt("mprotect", LIMIT, ""));
        }
        let now: Vec<_> = self.shared_ro.within(lo, hi).map(|(start, end)| (start.max(lo), end.min(hi))).collect();
        self.shared_ro.cut(lo, hi);
        self.shared.extend(now);
        Ok(())
    }
}
