use crate::host::HostState;
use crate::proc::StopSignal;
use crate::source::{self, ArmuPageSourceFn, ArmuSwapOutFn, Hook};
use crate::syscall::calls::sockets_state::{self, inbound_state};
use crate::terminals_state::Master;
use crate::{ArmuLinux, ARMU_ERR_ARG, ARMU_OK};
use armuser_core::CpuState;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::terminal;
use core::mem::MaybeUninit;

// A host function can call back while the step owns the run. Only the separately allocated shared state is accessible then.
pub(crate) enum DuringCall {
    Notify,
    #[cfg(target_family = "wasm")]
    HostFailed,
}

impl HostState {
    pub(crate) fn during_call(&self, event: DuringCall) {
        match event {
            DuringCall::Notify => self.notified.set(true),
            #[cfg(target_family = "wasm")]
            DuringCall::HostFailed => self.source.fail("a host function threw during the step"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StepEnd {
    Wait,
    Fetch,
    Hostcall,
    Yield,
}

impl StepEnd {
    pub(crate) fn outcome(kind: u32) -> Option<Self> {
        match kind {
            crate::ARMU_LINUX_WAIT => Some(Self::Wait),
            crate::ARMU_LINUX_FETCH => Some(Self::Fetch),
            crate::ARMU_LINUX_HOSTCALL => Some(Self::Hostcall),
            _ => None,
        }
    }
}

// A null buffer of nonzero length still reaches the run. Err keeps that length.
type ReadBuffer<'a> = Result<&'a mut [MaybeUninit<u8>], usize>;
type WriteBuffer<'a> = Result<&'a [u8], usize>;

pub(crate) enum Pty<'a> {
    OpenStdio {
        rows: u32,
        columns: u32,
    },
    Read {
        master: Master,
        buf: ReadBuffer<'a>,
    },
    Write {
        master: Master,
        data: WriteBuffer<'a>,
    },
    Poll {
        master: i32,
        events: u32,
    },
    GetAttr {
        master: Master,
        out: &'a mut MaybeUninit<[u8; 44]>,
    },
    SetAttr {
        master: Master,
        bytes: [u8; 44],
    },
    Resize {
        master: i32,
        rows: u32,
        columns: u32,
    },
    Close {
        master: i32,
    },
    #[cfg(target_family = "wasm")]
    Ended {
        master: i32,
        stop: u32,
    },
}

pub(crate) enum Connection<'a> {
    Open { port: u16 },
    Read { conn: i32, buf: ReadBuffer<'a> },
    Write { conn: i32, data: WriteBuffer<'a> },
    Poll { conn: i32, events: u32 },
    Shutdown { conn: i32, how: u32 },
    Close { conn: i32 },
}

pub(crate) enum Inbound<'a> {
    SendStop { pid: i64, tid: i64, stop: StopSignal },
    SendContinue { pid: i64, tid: i64 },
    SendSignal { pid: i64, tid: i64, sig: u32 },
    InstallFd { fd: i32, source: i32 },
    Pty(Pty<'a>),
    Connection(Connection<'a>),
    MemRead { pid: i64, addr: u64, buf: &'a mut [u8], copied: &'a mut usize },
    MemWrite { pid: i64, addr: u64, data: &'a [u8], copied: &'a mut usize },
    HostcallHold { tid: i64 },
    HostcallResume { tid: i64 },
    SetWaitForSignal { enabled: bool },
    SetDirectMmap { enabled: bool },
    SetPageSource { source: Hook<ArmuPageSourceFn> },
    SetSwapOut { swap_out: Hook<ArmuSwapOutFn> },
    SetResidentLimit { bytes: u64 },
    CoreWrite { pid: i64, sink: &'a mut dyn armuser_elf::CoreSink, size: &'a mut u64 },
    AfterRestore,
    StepAgain { after: StepEnd, budget: u64 },
}

impl<'i> Inbound<'i> {
    // A register pointer expires at resume or the next step, even for a held thread.
    // Borrow the live answer here, before an ARM view is committed or the scheduler changes threads.
    pub(crate) fn registers<'a>(&'a self, run: &'a ArmuLinux) -> impl Iterator<Item = (i64, &'a CpuState)> + use<'a, 'i> {
        let relevant = move |tid| match self {
            Self::HostcallHold { tid: target } | Self::HostcallResume { tid: target } => *target == tid,
            Self::StepAgain { .. } | Self::SetPageSource { .. } | Self::CoreWrite { .. } => true,
            Self::InstallFd { .. }
            | Self::Pty(_)
            | Self::Connection(_)
            | Self::SendStop { .. }
            | Self::SendContinue { .. }
            | Self::SendSignal { .. }
            | Self::MemRead { .. }
            | Self::MemWrite { .. }
            | Self::SetWaitForSignal { .. }
            | Self::SetDirectMmap { .. }
            | Self::SetSwapOut { .. }
            | Self::SetResidentLimit { .. }
            | Self::AfterRestore => false,
        };
        run.procs.iter().flat_map(|p| p.each_thread()).filter_map(move |t| {
            if run.result != 0 || !t.in_hostcall() || !relevant(t.tid) {
                return None;
            }
            #[cfg(feature = "aarch32")]
            if !t.core.native() {
                return t.arm_hostcall.as_deref().map(|view| (t.tid, view));
            }
            Some((t.tid, t.core.state()))
        })
    }
}

impl ArmuLinux {
    pub(crate) fn inbound(&mut self, i: Inbound<'_>) -> i32 {
        let _ = i.registers(self);
        match i {
            Inbound::SendStop { pid, tid, stop } => crate::outside_signal::send(self, pid, tid, stop.number()),
            Inbound::SendContinue { pid, tid } => crate::outside_signal::send(self, pid, tid, crate::outside_signal::SIGCONT),
            Inbound::SendSignal { pid, tid, sig } => crate::outside_signal::send(self, pid, tid, sig),
            Inbound::InstallFd { fd, source } => self.install_fd(fd, source).unwrap_or_else(negative),
            Inbound::Pty(q) => self.pty(q).unwrap_or_else(negative),
            Inbound::Connection(q) => self.incoming(q).unwrap_or_else(negative),
            Inbound::MemRead { pid, addr, buf, copied } => {
                let Some(q) = self.procs.iter().find(|q| q.pid == pid) else { return ARMU_ERR_ARG };
                crate::hostcall::count(q.copy_out(addr, buf, crate::hostcall::Access::Host), copied)
            }
            Inbound::MemWrite { pid, addr, data, copied } => {
                let Some(q) = self.procs.iter_mut().find(|q| q.pid == pid) else { return ARMU_ERR_ARG };
                crate::hostcall::count(q.copy_in(addr, data, crate::hostcall::Access::Host), copied)
            }
            Inbound::HostcallHold { tid } => self.hold_hostcall(tid),
            Inbound::HostcallResume { tid } => self.resume_hostcall(tid),
            Inbound::SetWaitForSignal { enabled } => {
                self.wait_for_signal = enabled;
                ARMU_OK
            }
            Inbound::SetDirectMmap { enabled } => {
                self.state.direct_mmap.set(enabled);
                ARMU_OK
            }
            Inbound::SetPageSource { source } => source::set_page_source(self, source),
            Inbound::SetSwapOut { swap_out } => source::set_swap_out(self, swap_out),
            Inbound::SetResidentLimit { bytes } => source::set_resident_limit(self, bytes),
            Inbound::CoreWrite { pid, sink, size } => crate::dump::export(self, pid, sink, size),
            // The FFI entry retains the handle for the restore and step calls.
            Inbound::AfterRestore => ARMU_OK,
            Inbound::StepAgain { after, budget } => {
                let _ = (after, budget);
                ARMU_OK
            }
        }
    }

    fn install_fd(&mut self, fd: i32, source: i32) -> Result<i32, Errno> {
        if matches!(self.state.startup.get(), crate::Startup::Unavailable) {
            return Err(Errno::EPERM);
        }
        self.procs.first_mut().ok_or(Errno::EPERM)?.install_host_fd(fd, source)
    }

    fn pty(&mut self, request: Pty<'_>) -> Result<i32, Errno> {
        match request {
            Pty::OpenStdio { rows, columns } => self.open_stdio(rows, columns),
            Pty::Read { master, buf } => match buf.map_err(|_| Errno::EINVAL)? {
                [] => Ok(0),
                out => master.read(self, out),
            },
            Pty::Write { master, data } => match data.map_err(|_| Errno::EINVAL)? {
                [] => Ok(0),
                bytes => master.write(self, bytes),
            },
            Pty::Poll { master, events } => Ok(self.pty_master(master)?.poll(self, events)),
            Pty::GetAttr { .. } | Pty::SetAttr { .. } if self.result != 0 => Err(Errno::EIO),
            Pty::GetAttr { master, out } => {
                out.write(master.getattr());
                Ok(0)
            }
            Pty::SetAttr { master, bytes } => {
                master.setattr(bytes);
                self.state.notified.set(true);
                Ok(0)
            }
            Pty::Resize { master, rows, columns } => self.pty_master(master)?.resize(self, rows, columns),
            Pty::Close { master } => Ok(self.pty_master(master)?.close(self)),
            #[cfg(target_family = "wasm")]
            Pty::Ended { master, stop } => {
                self.pty_master(master)?;
                if stop > 1 {
                    return Err(Errno::EINVAL);
                }
                if stop == 1 && self.result == 0 {
                    self.stop(crate::ARMU_STOP_HOST, "the driver stopped the run");
                }
                Ok(i32::from(self.result != 0))
            }
        }
    }

    fn incoming(&mut self, request: Connection<'_>) -> Result<i32, Errno> {
        // Even a bad handle or null buffer notifies the run and observes its end.
        self.state.notified.set(true);
        if self.result != 0 {
            inbound_state::over(&self.state);
        }
        let size = self.procs.first().map_or(0, |f| f.size);
        match request {
            Connection::Open { .. } if self.result != 0 => Err(Errno::ECONNREFUSED),
            Connection::Open { port } => inbound_state::connect(&self.state, size, port),
            Connection::Read { conn, buf } => inbound_state::read(&self.state, conn, buf.map_err(|_| Errno::EINVAL)?),
            Connection::Write { conn, data } => inbound_state::write(&self.state, size, conn, data.map_err(|_| Errno::EINVAL)?),
            Connection::Poll { conn, events } => inbound_state::poll(&self.state, conn, events),
            Connection::Shutdown { conn, how } => inbound_state::shutdown(&self.state, conn, how),
            Connection::Close { conn } => inbound_state::close(&self.state, conn),
        }
    }
}

fn negative(error: Errno) -> i32 {
    error.get().saturating_neg()
}

#[allow(unsafe_code)]
unsafe fn connection<'a>(p: *mut ArmuLinux, request: impl FnOnce() -> Connection<'a>) -> i32 {
    if p.is_null() {
        return negative(Errno::EINVAL);
    }
    if crate::shared_of(p).running.get() {
        return negative(Errno::EIO);
    }
    (*p).inbound(Inbound::Connection(request()))
}

/// `armu_linux_conn_open`: connects from outside the run to a port a guest listens on, and returns the connection.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_conn_open(p: *mut ArmuLinux, port: u16) -> i32 {
    connection(p, || Connection::Open { port })
}

/// `armu_linux_conn_read`: reads bytes the guest wrote to the connection.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_conn_read(p: *mut ArmuLinux, conn: i32, buf: *mut u8, n: usize) -> i32 {
    connection(p, || {
        let buf: ReadBuffer<'_> = if n == 0 {
            Ok(&mut [])
        } else if buf.is_null() {
            Err(n)
        } else {
            Ok(core::slice::from_raw_parts_mut(buf.cast(), n.min(sockets_state::CAP)))
        };
        Connection::Read { conn, buf }
    })
}

/// `armu_linux_conn_write`: writes bytes for the guest to read.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_conn_write(p: *mut ArmuLinux, conn: i32, buf: *const u8, n: usize) -> i32 {
    connection(p, || {
        let data: WriteBuffer<'_> = if n == 0 {
            Ok(&[])
        } else if buf.is_null() {
            Err(n)
        } else {
            Ok(core::slice::from_raw_parts(buf, n.min(sockets_state::CAP)))
        };
        Connection::Write { conn, data }
    })
}

/// `armu_linux_conn_poll`: what the connection is ready for, in the bits of `armu_host.poll`.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_conn_poll(p: *mut ArmuLinux, conn: i32, events: u32) -> i32 {
    connection(p, || Connection::Poll { conn, events })
}

/// `armu_linux_conn_shutdown`: ends a direction of the connection (`ARMU_HOST_SHUT_*`).
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_conn_shutdown(p: *mut ArmuLinux, conn: i32, how: u32) -> i32 {
    connection(p, || Connection::Shutdown { conn, how })
}

/// `armu_linux_conn_close`: closes the embedder's end of the connection.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_conn_close(p: *mut ArmuLinux, conn: i32) -> i32 {
    connection(p, || Connection::Close { conn })
}

/// # Safety
/// The handle follows the contract of `armu_linux_install_fd` in linux.h.
#[no_mangle]
#[expect(unsafe_code, reason = "C entry point borrowing the run")]
pub unsafe extern "C" fn armu_linux_install_fd(p: *mut ArmuLinux, fd: i32, host_fd: i32) -> i32 {
    if p.is_null() {
        return negative(Errno::EINVAL);
    }
    if crate::shared_of(p).running.get() {
        return negative(Errno::EIO);
    }
    (*p).inbound(Inbound::InstallFd { fd, source: host_fd })
}

#[allow(unsafe_code)]
unsafe fn terminal<'a>(p: *mut ArmuLinux, arrival: impl FnOnce(&ArmuLinux) -> Result<Pty<'a>, Errno>) -> i32 {
    if p.is_null() {
        return negative(Errno::EINVAL);
    }
    let state = crate::shared_of(p);
    if state.running.replace(true) {
        return negative(Errno::EIO);
    }
    // Resolve the master under the guard before borrowing any caller storage.
    let run = &mut *p;
    let result = arrival(run).map_or_else(negative, |i| run.inbound(Inbound::Pty(i)));
    state.running.set(false);
    result
}

/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_pty_master_open_stdio(p: *mut ArmuLinux, rows: u32, columns: u32) -> i32 {
    terminal(p, |_| Ok(Pty::OpenStdio { rows, columns }))
}

/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_pty_master_write(p: *mut ArmuLinux, master: i32, buf: *const u8, n: usize) -> i32 {
    terminal(p, |run| {
        let master = run.pty_master(master)?;
        let data: WriteBuffer<'_> = if n == 0 {
            Ok(&[])
        } else if buf.is_null() {
            Err(n)
        } else {
            Ok(core::slice::from_raw_parts(buf, n.min(terminal::CAP)))
        };
        Ok(Pty::Write { master, data })
    })
}

/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_pty_master_read(p: *mut ArmuLinux, master: i32, buf: *mut u8, n: usize) -> i32 {
    terminal(p, |run| {
        let master = run.pty_master(master)?;
        let buf: ReadBuffer<'_> = if n == 0 {
            Ok(&mut [])
        } else if buf.is_null() {
            Err(n)
        } else {
            Ok(core::slice::from_raw_parts_mut(buf.cast(), n.min(terminal::CAP)))
        };
        Ok(Pty::Read { master, buf })
    })
}

/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_pty_master_poll(p: *mut ArmuLinux, master: i32, events: u32) -> i32 {
    terminal(p, |_| Ok(Pty::Poll { master, events }))
}

/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_pty_master_resize(p: *mut ArmuLinux, master: i32, rows: u32, columns: u32) -> i32 {
    terminal(p, |_| Ok(Pty::Resize { master, rows, columns }))
}

/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_pty_master_close(p: *mut ArmuLinux, master: i32) -> i32 {
    terminal(p, |_| Ok(Pty::Close { master }))
}

/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[expect(unsafe_code, reason = "C entry point borrowing the caller's termios2 image")]
pub unsafe extern "C" fn armu_linux_pty_master_getattr(p: *mut ArmuLinux, master: i32, out: *mut [u8; 44]) -> i32 {
    terminal(p, |run| {
        let master = run.pty_master(master)?;
        Ok(Pty::GetAttr { master, out: out.cast::<MaybeUninit<_>>().as_mut().ok_or(Errno::EINVAL)? })
    })
}

/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[expect(unsafe_code, reason = "C entry point borrowing the caller's termios2 image")]
pub unsafe extern "C" fn armu_linux_pty_master_setattr(p: *mut ArmuLinux, master: i32, input: *const [u8; 44]) -> i32 {
    terminal(p, |run| {
        let master = run.pty_master(master)?;
        Ok(Pty::SetAttr { master, bytes: *input.as_ref().ok_or(Errno::EINVAL)? })
    })
}

/// Stops the run if requested and reports whether the master is draining final output.
///
/// # Safety
/// The handle follows the contract of `armu_linux_pty_master_poll` in linux.h.
#[cfg(target_family = "wasm")]
#[allow(unsafe_code)]
pub unsafe fn pty_master_ended(p: *mut ArmuLinux, master: i32, stop: u32) -> i32 {
    terminal(p, |_| Ok(Pty::Ended { master, stop }))
}

#[cfg(test)]
#[allow(unsafe_code)]
mod tests {
    use super::*;
    use crate::host::{ArmuHost, ArmuHostStat, ArmuHostStatfs, ARMU_ERRNO_EBADF, ARMU_ERRNO_EINVAL, ARMU_ERRNO_EIO};
    use crate::{armu_linux_free, armu_linux_new, ArmuLinuxConfig, ARMU_LINUX_MEMORY_BYTES_MIN};

    mod host {
        include!("../tests/support/host.rs");
    }

    #[test]
    fn rejected_pty_transfers_never_borrow_the_buffer() {
        let table = host::table();
        let config = ArmuLinuxConfig { host: &table, memory_bytes: ARMU_LINUX_MEMORY_BYTES_MIN, ..Default::default() };
        let mut p = core::ptr::null_mut();
        // Miri catches even forming a slice from the dangling pointer on these error paths.
        unsafe {
            assert_eq!(armu_linux_new(&config, &mut p), 0);
            for buf in [core::ptr::null_mut(), core::ptr::dangling_mut()] {
                let check = |run, error: i32| {
                    assert_eq!(armu_linux_pty_master_write(run, 0, buf, 1), -error);
                    assert_eq!(armu_linux_pty_master_read(run, 0, buf, 1), -error);
                };
                check(core::ptr::null_mut(), ARMU_ERRNO_EINVAL);
                check(p, ARMU_ERRNO_EBADF);
                crate::shared_of(p).running.set(true);
                check(p, ARMU_ERRNO_EIO);
                crate::shared_of(p).running.set(false);
            }
            armu_linux_free(p);
        }
    }

    #[test]
    fn reads_accept_uninitialized_storage() {
        let table = host::table();
        let config = ArmuLinuxConfig { host: &table, memory_bytes: ARMU_LINUX_MEMORY_BYTES_MIN, ..Default::default() };
        let mut p = core::ptr::null_mut();
        // The table outlives this exclusively owned run. Only the prefix returned by read is initialized.
        unsafe {
            assert_eq!(armu_linux_new(&config, &mut p), 0);
            let run = &mut *p;
            run.state.startup.set(crate::Startup::Ready);
            let master = run.open_stdio(24, 80).and_then(|id| run.pty_master(id)).unwrap();
            let mut buf = [MaybeUninit::uninit(); 2];
            assert_eq!(inbound_state::read(&run.state, 0, &mut buf), Err(Errno::EBADF));
            assert_eq!(master.write(run, b"x"), Ok(1));
            assert_eq!(master.read(run, &mut buf), Ok(1));
            assert_eq!(buf[0].assume_init(), b'x');
            armu_linux_free(p);
        }
    }
}
