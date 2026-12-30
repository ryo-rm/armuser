use crate::host::Ask;
use crate::{shared_of, ArmuLinux, Proc};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_OK};
use armuser_linux_logic::errno::Errno;

const IO_ERROR: i32 = Errno::EIO.get().wrapping_neg();

// Runs the copy on the process whose ioctl the host is serving, if p is the run that called it. The pointer is out of the cell while the copy runs: a page
// source that the copy calls and that calls an accessor finds no call to serve, so no second reference to the process exists.
#[allow(unsafe_code)]
unsafe fn serving(p: *mut ArmuLinux, copy: impl FnOnce(&mut Proc) -> i32) -> i32 {
    if p.is_null() {
        return IO_ERROR;
    }
    let cell = &shared_of(p).device_call;
    let Some(mut at) = cell.take() else { return IO_ERROR };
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
        return IO_ERROR;
    }
    serving(p, |proc| {
        let out = if n == 0 { &mut [][..] } else { core::slice::from_raw_parts_mut(buf.cast(), n) };
        i32::try_from(proc.h.ask(Ask::IoctlRead { proc, addr, out })).unwrap_or(IO_ERROR)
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
        return IO_ERROR;
    }
    serving(p, |proc| {
        let data = if n == 0 { &[][..] } else { core::slice::from_raw_parts(buf.cast(), n) };
        let host = proc.h;
        i32::try_from(host.ask(Ask::IoctlWrite { proc, addr, data })).unwrap_or(IO_ERROR)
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
    let all = mappings(&*p);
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

fn mappings(run: &ArmuLinux) -> Vec<ArmuDeviceMapping> {
    run.procs
        .iter()
        .flat_map(|q| {
            q.vm.each().filter_map(|(start, s)| {
                let d = s.dev?;
                Some(ArmuDeviceMapping {
                    pid: q.pid,
                    addr: start,
                    len: s.end.abs_diff(start),
                    offset: s.offset,
                    rdev: d.rdev,
                    ino: d.ino,
                    prot: u32::from(s.prot),
                    reserved: 0,
                    reserved2: 0,
                })
            })
        })
        .collect()
}
