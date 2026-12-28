// The devices of the host (linux.h, "Devices of the host"): the guest's ioctl on a standard stream or on a character device the host serves goes to the
// host table, and the host reaches the guest memory of the call through armu_linux_ioctl_read and armu_linux_ioctl_write while it serves it.
use crate::fetch::{AGAIN, ARMU_HOST_FETCH_FIRST};
use crate::host::*;
use crate::syscall::{err, FIOCLEX, FIONBIO, FIONCLEX};
use crate::thread::Wait;
use crate::{shared_of, ArmuLinux, File, Proc, ARMU_STOP_HOST};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_UNIMPL, ARMU_OK};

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
}

impl Proc {
    // The ioctl of a device of the host, or None when the layer answers it as for any file: the flag is off, the file is no device of the host, or the request is
    // one of the three the layer keeps.
    pub(crate) fn host_ioctl(&mut self, f: &File, a: &[u64; 6]) -> Option<i64> {
        let request = a[1] & 0xffff_ffff;
        if !f.is_host_device() || matches!(request, FIOCLEX | FIONCLEX | FIONBIO) {
            return None;
        }
        let hfd = f.handle();
        if hfd < 0 {
            return Some(hfd as i64);
        }
        let call = ArmuHostIoctlCall {
            pid: self.pid,
            tid: self.th.tid,
            request,
            arg: a[2],
            bits: crate::abi!(self, 32, 64),
            status: f.status.get(),
            reserved: 0,
        };
        let host = self.h;
        // The pointer is made from this reference and the host's accessors use it while the call below runs: self is not touched until the call has returned.
        let me = core::ptr::NonNull::from(&mut *self);
        host.state().device_call.set(Some(me));
        let answer = host.ioctl(hfd, &call);
        host.state().device_call.set(None);
        Some(match answer {
            Err(r) => self.stop(
                ARMU_STOP_HOST,
                &format!("ioctl: the host answered {}, which is no result, no errno, ARMU_HOST_NOT_NOW and no ARMU_HOST_FETCH_FIRST", r),
            ),
            Ok(ARMU_HOST_FETCH_FIRST) if self.h.state().source.fetch.wanting() => {
                self.h.state().source.fetch.again_ioctl();
                i64::from(AGAIN)
            }
            Ok(ARMU_HOST_FETCH_FIRST) => {
                self.stop(ARMU_STOP_HOST, "ioctl: the host answered ARMU_HOST_FETCH_FIRST and no page of the call is missing")
            }
            Ok(ARMU_HOST_NOT_NOW) => {
                self.h.state().host_wait.set(true);
                self.wait_for(Wait::Retry, None)
            }
            Ok(r) => i64::from(r),
        })
    }

    // Whether MAP_SHARED of the file is a mapping of a device of the host: a character device opened by path under the flag, whose major number is not that of the
    // memory devices.
    pub(crate) fn is_mappable_device(&self, f: &File) -> bool {
        f.reopen && f.is_host_device()
    }

    // Asks the host whether the device may be mapped at [offset, offset + len): Ok to grant, or the answer of mmap.
    pub(crate) fn ask_mappable(&mut self, f: &File, offset: u64, len: u64, prot: u64) -> Result<(), i64> {
        let hfd = f.handle();
        if hfd < 0 {
            return Err(hfd as i64);
        }
        match self.h.mappable(hfd, offset, len, (prot & 7) as u32) {
            Ok(0) => Ok(()),
            Ok(r) => Err(i64::from(r)),
            Err(r) => Err(self.stop(ARMU_STOP_HOST, &format!("mmap: the host answered {} to mappable, which is no errno and no 0", r))),
        }
    }

    // The copy of the accessors: all n bytes or an error as armu_linux_ioctl_read says. The range is named first, so that every page the host
    // reaches is on the keep list of the step: a page that an earlier accessor call read must still be there when a later one fetches another. A
    // page that the source does not give at once goes on the list of the step, so that the call can be made again when the embedder has fetched
    // it.
    fn device_read(&self, addr: u64, out: &mut [u8]) -> i32 {
        self.name_range(addr, out.len() as u64);
        match self.copy_out(addr, out, false) {
            r if r == i64::from(ARMU_ERR_UNIMPL) => ARMU_HOST_FETCH_FIRST,
            r if r == out.len() as i64 => 0,
            _ => err(crate::host::ARMU_ERRNO_EFAULT) as i32,
        }
    }
    fn device_write(&mut self, addr: u64, data: &[u8]) -> i32 {
        self.name_range(addr, data.len() as u64);
        match self.copy_in(addr, data, false) {
            r if r == i64::from(ARMU_ERR_UNIMPL) => ARMU_HOST_FETCH_FIRST,
            r if r == data.len() as i64 => 0,
            _ => err(crate::host::ARMU_ERRNO_EFAULT) as i32,
        }
    }
    fn name_range(&self, addr: u64, n: u64) {
        self.h.state().source.fetch.listing(self.pid, || self.mem.name(addr, n));
    }
}

// Runs the copy on the process whose ioctl the host is serving, if p is the run that called it. The pointer is out of the cell while the copy runs: a page
// source that the copy calls and that calls an accessor finds no call to serve, so no second reference to the process exists.
#[allow(unsafe_code)]
unsafe fn serving(p: *mut ArmuLinux, copy: impl FnOnce(&mut Proc) -> i32) -> i32 {
    if p.is_null() {
        return -ARMU_ERRNO_EIO;
    }
    let cell = &shared_of(p).device_call;
    let Some(mut at) = cell.take() else { return -ARMU_ERRNO_EIO };
    let r = copy(at.as_mut());
    cell.set(Some(at));
    r
}

/// `armu_linux_ioctl_read`: copies guest memory of the call that `armu_host.ioctl` is serving.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_ioctl_read(p: *mut ArmuLinux, addr: u64, buf: *mut core::ffi::c_void, n: usize) -> i32 {
    if buf.is_null() && n > 0 {
        return -ARMU_ERRNO_EIO;
    }
    serving(p, |proc| {
        let out = if n == 0 { &mut [][..] } else { core::slice::from_raw_parts_mut(buf as *mut u8, n) };
        proc.device_read(addr, out)
    })
}

/// `armu_linux_ioctl_write`: copies bytes into guest memory of the call that `armu_host.ioctl` is serving.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_ioctl_write(p: *mut ArmuLinux, addr: u64, buf: *const core::ffi::c_void, n: usize) -> i32 {
    if buf.is_null() && n > 0 {
        return -ARMU_ERRNO_EIO;
    }
    serving(p, |proc| {
        let data = if n == 0 { &[][..] } else { core::slice::from_raw_parts(buf as *const u8, n) };
        proc.device_write(addr, data)
    })
}

/// `armu_linux_device_mappings`: the mappings of devices of the host, of every process.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_device_mappings(
    p: *const ArmuLinux,
    first: usize,
    out: *mut ArmuDeviceMapping,
    cap: usize,
    total: *mut usize,
) -> i32 {
    if p.is_null() || total.is_null() || (out.is_null() && cap > 0) {
        return ARMU_ERR_ARG;
    }
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    let all: Vec<ArmuDeviceMapping> = (*p)
        .procs
        .iter()
        .flat_map(|q| {
            q.vm.each().filter_map(|(start, s)| {
                let d = s.dev?;
                Some(ArmuDeviceMapping {
                    pid: q.pid,
                    addr: start,
                    len: s.end - start,
                    offset: s.offset,
                    rdev: d.rdev,
                    ino: d.ino,
                    prot: u32::from(s.prot),
                    reserved: 0,
                    reserved2: 0,
                })
            })
        })
        .collect();
    total.write(all.len());
    for (i, m) in all.into_iter().skip(first).take(cap).enumerate() {
        // i < cap, and out has room for cap mappings (linux.h).
        out.add(i).write(m);
    }
    ARMU_OK
}

/// `armu_device_mapping` (64 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ArmuDeviceMapping {
    pub pid: i64,
    pub addr: u64,
    pub len: u64,
    pub offset: u64,
    pub rdev: u64,
    pub ino: u64,
    pub prot: u32,
    pub reserved: u32,
    pub reserved2: u64,
}

const _: () = assert!(core::mem::size_of::<ArmuDeviceMapping>() == 64);
