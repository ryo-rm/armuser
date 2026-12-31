#![forbid(unsafe_code)]

#[cfg(all(test, feature = "aarch32"))]
use super::placement::Allocation;
use crate::table::Run;
use crate::Proc;
#[cfg(feature = "aarch32")]
use armuser_linux_logic::errno::Errno;

impl Proc {
    pub(crate) fn sys_munmap(&mut self, addr: u64, len: u64) -> i64 {
        Run(Self::munmap).invoke(self, [addr, len, 0, 0, 0, 0])
    }

    #[cfg(feature = "aarch32")]
    #[expect(clippy::too_many_arguments, reason = "the ARM tests use the register interface")]
    pub(crate) fn sys_mremap(&mut self, addr: u64, old: u64, new: u64, flags: u64, target: u64) -> i64 {
        Run(Self::mremap).invoke(self, [addr, old, new, flags, target, 0])
    }

    #[cfg(feature = "aarch32")]
    #[expect(clippy::too_many_arguments, reason = "the ARM tests use the register interface")]
    pub(crate) fn sys_mmap(&mut self, addr: u64, len: u64, prot: u64, flags: u64, fd: u64, offset: u64) -> i64 {
        Run(Self::mmap).invoke(self, [addr, len, prot, flags, fd, offset])
    }

    #[cfg(all(test, feature = "aarch32"))]
    #[expect(clippy::too_many_arguments, clippy::fn_params_excessive_bools, reason = "ARM image placement tests use the original interface")]
    pub(crate) fn place(&mut self, addr: u64, len: u64, fixed: bool, reserve: bool) -> Result<u64, i64> {
        let allocation = if reserve { Allocation::Reserve } else { Allocation::Take };
        if !fixed {
            return self.place_direct(len, allocation).map_err(|h| self.halt(h));
        }
        use armuser_linux_logic::addr::{PageAddr, PageRange};
        let start = PageAddr::new(addr).ok_or(Errno::EINVAL.negated())?;
        if addr < self.lo() {
            return Err(Errno::EPERM.negated());
        }
        let range = PageRange::of_bytes(start, len).map_err(|_| Errno::ENOMEM.negated())?;
        self.place_direct_at(range, allocation).map_err(|h| self.halt(h))
    }
}
