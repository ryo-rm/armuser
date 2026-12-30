mod ffi;
pub use ffi::{armu_linux_device_mappings, armu_linux_ioctl_read, armu_linux_ioctl_write, ArmuDeviceMapping};

use crate::answer::{signed_answer, Answer, Halt};
use crate::fetch::ARMU_HOST_FETCH_FIRST;
use crate::host::{ArmuHostIoctlCall, ARMU_HOST_NOT_NOW};
use crate::hostcall::Access;
use crate::syscall::{FIOCLEX, FIONBIO, FIONCLEX};
use crate::{File, Proc};
use armuser_core::ffi::ARMU_ERR_UNIMPL;
use armuser_linux_logic::args::int;
use armuser_linux_logic::descriptors::Ioctl;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::byte_count;

// The major number of the memory devices (null, zero, random), which the layer serves itself.
const MEM_MAJOR: u64 = 1;

impl File {
    // Whether the file is a device of the host: a standard stream, or a character device opened by path whose major number is not that of the memory devices.
    pub(crate) fn is_host_device(&self) -> bool {
        self.host.state().host_devices.get()
            && !self.dir
            && if self.reopen {
                self.chr && (self.rdev >> 8) & 0xfff != MEM_MAJOR
            } else {
                self.pipe.is_none() && self.special.is_none() && self.hfd.get() >= 0
            }
    }

    // These three requests change descriptor state in the guest.
    pub(crate) fn host_serves(&self, request: u64) -> bool {
        self.is_host_device() && !matches!(request, FIOCLEX | FIONCLEX | FIONBIO)
    }
}

impl Proc {
    pub(crate) fn device_ioctl(&mut self, file: &File, Ioctl { request, arg, .. }: Ioctl) -> Answer {
        let hfd = file.handle();
        let status = file.status.get();
        if hfd < 0 {
            return Err(Halt::from_error(i64::from(hfd)));
        }
        let call = ArmuHostIoctlCall { pid: self.pid, tid: self.th.tid, request, arg, bits: crate::abi!(self, 32, 64), status, reserved: 0 };
        let host = self.h;
        // The pointer is made from this reference and the host's accessors use it while the call below runs: self is not touched until the call has returned.
        let me = core::ptr::NonNull::from(&mut *self);
        host.state().device_call.set(Some(me));
        let answer = host.ioctl(hfd, &call);
        host.state().device_call.set(None);
        self.ioctl_result(answer)
    }

    fn ioctl_result(&self, answer: Result<i32, i32>) -> Answer {
        match answer {
            Err(r) => Err(Halt::host(&format!(
                "ioctl: the host answered {}, which is no result, no errno, ARMU_HOST_NOT_NOW and no ARMU_HOST_FETCH_FIRST",
                r
            ))),
            Ok(ARMU_HOST_FETCH_FIRST) if self.h.state().source.fetch.wanting() => {
                self.h.state().source.fetch.again_ioctl();
                Err(Halt::FetchFirst)
            }
            Ok(ARMU_HOST_FETCH_FIRST) => Err(Halt::host("ioctl: the host answered ARMU_HOST_FETCH_FIRST and no page of the call is missing")),
            Ok(ARMU_HOST_NOT_NOW) => {
                self.h.state().host_wait.set(true);
                Err(Halt::RETRY)
            }
            Ok(r) => signed_answer(i64::from(r)),
        }
    }

    // Whether MAP_SHARED of the file is a mapping of a device of the host: a character device opened by path under the flag, whose major number is not that of the
    // memory devices.
    pub(crate) fn is_mappable_device(&self, f: &File) -> bool {
        f.reopen && f.is_host_device()
    }

    // Asks the host whether the device may be mapped at [offset, offset + len): Ok to grant, or the answer of mmap.
    #[expect(clippy::too_many_arguments, reason = "the mapping handler passes the register values separately")]
    pub(crate) fn ask_mappable(&mut self, f: &File, offset: u64, len: u64, prot: u64) -> Result<(), i64> {
        let hfd = f.handle();
        if hfd < 0 {
            return Err(i64::from(hfd));
        }
        match self.h.mappable(hfd, offset, len, int(prot).cast_unsigned() & 7) {
            Ok(0) => Ok(()),
            Ok(r) => Err(i64::from(r)),
            Err(r) => Err(self.halt(Halt::host(&format!("mmap: the host answered {r} to mappable, which is no errno and no 0")))),
        }
    }

    // The copy of the accessors: all n bytes or an error as armu_linux_ioctl_read says. The range is named first, so that every page the host
    // reaches is on the keep list of the step: a page that an earlier accessor call read must still be there when a later one fetches another. A
    // page that the source does not give at once goes on the list of the step, so that the call can be made again when the host has fetched
    // it.
    pub(crate) fn device_read(&self, addr: u64, out: &mut [u8]) -> i32 {
        self.name_range(addr, byte_count(out.len()));
        match self.copy_out(addr, out, Access::Guest) {
            Err(ARMU_ERR_UNIMPL) => ARMU_HOST_FETCH_FIRST,
            Ok(n) if n == out.len() => 0,
            _ => Errno::EFAULT.get().saturating_neg(),
        }
    }
    pub(crate) fn device_write(&mut self, addr: u64, data: &[u8]) -> i32 {
        self.name_range(addr, byte_count(data.len()));
        match self.copy_in(addr, data, Access::Guest) {
            Err(ARMU_ERR_UNIMPL) => ARMU_HOST_FETCH_FIRST,
            Ok(n) if n == data.len() => 0,
            _ => Errno::EFAULT.get().saturating_neg(),
        }
    }
    fn name_range(&self, addr: u64, n: u64) {
        self.h.state().source.fetch.listing(self.pid, || self.mem.name(addr, n));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Shared;

    #[test]
    fn retry_and_invalid_fetch_leave_distinct_host_state() {
        let host = Shared::new(Default::default());
        let p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        assert!(matches!(p.ioctl_result(Ok(ARMU_HOST_FETCH_FIRST)), Err(Halt::Stop(_))));
        assert!(!p.h.state().host_wait.get());
        assert!(matches!(p.ioctl_result(Ok(ARMU_HOST_NOT_NOW)), Err(Halt::Park { .. })));
        assert!(p.h.state().host_wait.get());
    }
}
