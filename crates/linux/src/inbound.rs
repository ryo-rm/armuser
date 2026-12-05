// The C entry points of the connections from outside the run (linux.h, "Connections from outside"). What a connection is and holds is in
// calls/inbound_state.rs. Each call is one the embedder makes between two calls of armu_linux_step, and it may end a wait of the guest: the count
// of waiting turns starts again, as after armu_linux_notify, so that every thread asks again before the run reports that all wait.
use crate::host::{HostState, ARMU_ERRNO_EINVAL, ARMU_ERRNO_EIO};
use crate::syscall::calls::sockets_state::{inbound_state, ECONNREFUSED};
use crate::ArmuLinux;

// The state of the run and the guest memory of a process, which is the budget of host memory. Err is the answer of the call: ARMU_ERRNO_EINVAL for a
// null handle, and ARMU_ERRNO_EIO for a call that a host function makes, while armu_linux_step holds the run.
// A run that has ended closes no descriptor (its processes are dropped when it is freed), so the ends learn here that the guest is gone.
#[allow(unsafe_code)]
unsafe fn run_of<'a>(p: *mut ArmuLinux) -> Result<(&'a HostState, u64), i32> {
    if p.is_null() {
        return Err(-ARMU_ERRNO_EINVAL);
    }
    if crate::shared_of(p).running.get() {
        return Err(-ARMU_ERRNO_EIO);
    }
    let k = &mut *p;
    k.state.notified.set(true);
    if k.result != 0 {
        inbound_state::over(&k.state);
    }
    Ok((&*k.state, k.procs.first().map_or(0, |f| f.size)))
}

/// `armu_linux_conn_open`: connects from outside the run to a port a guest listens on, and returns the connection.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_conn_open(p: *mut ArmuLinux, port: u16) -> i32 {
    let (state, size) = match run_of(p) {
        Ok(run) => run,
        Err(e) => return e,
    };
    if (*p).result != 0 {
        return -ECONNREFUSED;
    }
    inbound_state::connect(state, size, port)
}

/// `armu_linux_conn_read`: reads bytes the guest wrote to the connection.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_conn_read(p: *mut ArmuLinux, conn: i32, buf: *mut u8, n: usize) -> i32 {
    let (state, _) = match run_of(p) {
        Ok(run) => run,
        Err(e) => return e,
    };
    if buf.is_null() && n != 0 {
        return -ARMU_ERRNO_EINVAL;
    }
    let mut none = [0u8; 0];
    inbound_state::read(state, conn, if n == 0 { &mut none } else { core::slice::from_raw_parts_mut(buf, n) })
}

/// `armu_linux_conn_write`: writes bytes for the guest to read.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_conn_write(p: *mut ArmuLinux, conn: i32, buf: *const u8, n: usize) -> i32 {
    let (state, size) = match run_of(p) {
        Ok(run) => run,
        Err(e) => return e,
    };
    if buf.is_null() && n != 0 {
        return -ARMU_ERRNO_EINVAL;
    }
    inbound_state::write(state, size, conn, if n == 0 { &[] } else { core::slice::from_raw_parts(buf, n) })
}

/// `armu_linux_conn_poll`: what the connection is ready for, in the bits of `armu_host.poll`.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_conn_poll(p: *mut ArmuLinux, conn: i32, events: u32) -> i32 {
    let (state, _) = match run_of(p) {
        Ok(run) => run,
        Err(e) => return e,
    };
    inbound_state::poll(state, conn, events)
}

/// `armu_linux_conn_shutdown`: ends a direction of the connection (`ARMU_HOST_SHUT_*`).
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_conn_shutdown(p: *mut ArmuLinux, conn: i32, how: u32) -> i32 {
    let (state, _) = match run_of(p) {
        Ok(run) => run,
        Err(e) => return e,
    };
    inbound_state::shutdown(state, conn, how)
}

/// `armu_linux_conn_close`: closes the embedder's end of the connection.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_conn_close(p: *mut ArmuLinux, conn: i32) -> i32 {
    let (state, _) = match run_of(p) {
        Ok(run) => run,
        Err(e) => return e,
    };
    inbound_state::close(state, conn)
}
