// Host calls (linux.h, "Host calls"): a thread that enters the hostcall region of its process is parked and the step returns, the embedder reads and
// writes its registers in place and the thread goes on at the next step, or stays while the embedder holds it. This file holds the two steps of the
// scheduler (proofs/sched models them under the names of the functions) and the C entry points, with the copy of guest memory by address.
use crate::thread::{Thread, Wait};
use crate::{shared_of, ArmuLinux, Proc, CALLS_PER_TURN, PAGE};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_UNIMPL, ARMU_OK};
use armuser_core::CpuState;

// The most a region holds: it begins where the lazy areas end, at 2^47, and ends with the addresses of 48 bits.
pub(crate) const REGION_MAX: u64 = 1 << 47;

/// What `armu_linux_hostcall` tells of the last `ARMU_LINUX_HOSTCALL` (`armu_linux_hostcall_event`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ArmuLinuxHostcallEvent {
    /// The process that entered the region.
    pub pid: i64,
    /// Its thread that did.
    pub tid: i64,
    /// The address entered.
    pub addr: u64,
}

impl ArmuLinux {
    // ARMU_EV_HOSTCALL of the current thread. The core has returned through the link register and kept the other registers. The thread is parked and the step returns
    // the event at once, so no second entry can come before this one is reported. A host call counts as a system call does for the turn: a thread
    // that calls the host in a loop gives way to the others.
    pub(crate) fn enter_hostcall(&mut self, addr: u64) {
        self.waiting = 0;
        let many = self.threads() > 1;
        let Some(p) = self.procs.get_mut(self.cur) else { return };
        p.th.wait = Wait::Hostcall { held: false };
        self.hostcall = Some(ArmuLinuxHostcallEvent { pid: p.pid, tid: p.th.tid, addr });
        self.calls = self.calls.saturating_add(1);
        if many && self.calls >= CALLS_PER_TURN {
            // The core keeps the exclusive monitor over a host call; a thread that loses its turn loses it, as at the end of a slice.
            p.core.clear_exclusive();
            self.next();
        }
    }

    // The turn of a thread the embedder holds. A signal that ends the process ends it, as a kernel ends a process that is blocked; any other signal
    // waits for the thread to go on, since a handler would run on registers that are the embedder's. Otherwise the turn passes as that of a
    // waiting thread, and when every thread waits the run waits for the embedder (ArmuLinux::idle).
    pub(crate) fn held_turn(&mut self) {
        if let Some(sig) = self.procs.get(self.cur).and_then(|p| p.fatal_pending()) {
            return self.exit(self.cur, sig as i32);
        }
        self.pass(false);
    }

    // The thread tid, if it is parked in a host call. A run that has ended keeps the initial process as it was, but nothing of it runs again: it has
    // no parked thread.
    fn parked(&mut self, tid: i64) -> Option<&mut Thread> {
        if self.result != 0 {
            return None;
        }
        self.procs.iter_mut().flat_map(|p| p.each_thread_mut()).find(|t| t.tid == tid && t.in_hostcall())
    }
}

impl Proc {
    // Copies guest memory to out and returns how many bytes there were: all of them, or those up to the first page that is not memory of the process.
    fn copy_out_pages(&self, addr: u64, out: &mut [u8], embedder: bool) -> usize {
        let read = |at: u64, part: &mut [u8]| if embedder { self.mem.read_raw(at, part) } else { self.mem.read(at, part) };
        if read(addr, out).is_some() {
            return out.len();
        }
        let mut done = 0;
        while let Some(at) = addr.checked_add(done as u64) {
            let step = (PAGE - at % PAGE).min((out.len() - done) as u64) as usize;
            let Some(part) = out.get_mut(done..done + step).filter(|part| !part.is_empty()) else { break };
            if read(at, part).is_none() {
                break;
            }
            done += step;
        }
        done
    }

    // The same into guest memory. A page of a lazy area gets memory as a store of the guest gives it; when none is free the copy ends before that
    // page, and the mark that would end the process after a system call (GuestMem::take_short) is taken back: the embedder's write kills nothing.
    fn copy_in_pages(&mut self, addr: u64, data: &[u8], embedder: bool) -> usize {
        let mut done = 0;
        let put = if embedder { Proc::put_for_embedder } else { Proc::put };
        if put(self, addr, data).is_some() {
            done = data.len();
        } else {
            while let Some(at) = addr.checked_add(done as u64) {
                let step = (PAGE - at % PAGE).min((data.len() - done) as u64) as usize;
                let Some(part) = data.get(done..done + step).filter(|part| !part.is_empty()) else { break };
                if put(self, at, part).is_none() {
                    break;
                }
                done += step;
            }
        }
        // A system call that asks for the copy keeps the mark: the process that asked is to be ended, as when a handler's own store came up short.
        if embedder {
            self.mem.take_short();
            // With first touches recorded, the pages are those of no thread of the guest, as the loader's are.
            self.record_loader_touches();
        }
        done
    }

    // In a run with a page source a page the copy reaches may be in the source. The source is called as from a lenient call (fetch.rs): it
    // gives the page at once, or the copy is refused whole (ARMU_ERR_UNIMPL), since a short count would say that the page is no memory of the
    // process and the layer makes up no page. A failure of the source is recorded as in a step, and the run stops at its next step.
    pub(crate) fn copy_out(&self, addr: u64, out: &mut [u8], embedder: bool) -> i64 {
        if !self.mem.framed() {
            return self.copy_out_pages(addr, out, embedder) as i64;
        }
        let source = &self.h.state().source;
        let (n, met) = source.fetch.lenient_for(|| self.copy_out_pages(addr, out, embedder));
        if met || source.failure().is_some() {
            return ARMU_ERR_UNIMPL as i64;
        }
        n as i64
    }

    // The write brings the pages it reaches in before it writes a byte, so that a page the source does not give leaves nothing written.
    pub(crate) fn copy_in(&mut self, addr: u64, data: &[u8], embedder: bool) -> i64 {
        if !self.mem.framed() {
            return self.copy_in_pages(addr, data, embedder) as i64;
        }
        let source = &self.h.state().source;
        let (_, met) = source.fetch.lenient_for(|| {
            let mut byte = [0u8; 1];
            let mut done = 0u64;
            while let Some(at) = addr.checked_add(done).filter(|_| done < data.len() as u64) {
                if crate::abi!(self, self.mem.probe_write(at), self.mem.read_raw(at, &mut byte)).is_none() {
                    break;
                }
                done = done.saturating_add(PAGE - at % PAGE);
            }
        });
        if met || source.failure().is_some() {
            return ARMU_ERR_UNIMPL as i64;
        }
        let h = self.h;
        let (n, met) = h.state().source.fetch.lenient_for(|| self.copy_in_pages(addr, data, embedder));
        if met || h.state().source.failure().is_some() {
            return ARMU_ERR_UNIMPL as i64;
        }
        n as i64
    }
}

#[cfg(feature = "aarch32")]
pub use crate::a32::HOSTCALL_LO as ARMU_LINUX_HOSTCALL_REGION_LO32;

// Every entry point below is for between two calls of armu_linux_step: from a function of the host table or of the page source the run is taken.
#[allow(unsafe_code)]
unsafe fn idle_run<'a>(p: *mut ArmuLinux) -> Result<&'a mut ArmuLinux, i32> {
    if p.is_null() {
        return Err(ARMU_ERR_ARG);
    }
    if shared_of(p).running.get() {
        return Err(ARMU_ERR_BUSY);
    }
    Ok(&mut *p)
}

/// `armu_linux_hostcall`: the process, the thread and the address of the last `ARMU_LINUX_HOSTCALL`.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_hostcall(p: *const ArmuLinux, out: *mut ArmuLinuxHostcallEvent) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    let (Some(event), false) = ((*p).hostcall, out.is_null()) else { return ARMU_ERR_ARG };
    out.write(event);
    ARMU_OK
}

/// `armu_linux_hostcall_state_ptr`: the registers of a thread that is parked in a host call, or null.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_hostcall_state_ptr(p: *mut ArmuLinux, tid: i64) -> *mut CpuState {
    idle_run(p).ok().and_then(|run| run.parked(tid)).map_or(core::ptr::null_mut(), |t| {
        #[cfg(feature = "aarch32")]
        if !t.core.native() {
            return t.arm_hostcall_view();
        }
        t.core.state_ptr()
    })
}

/// `armu_linux_hostcall_hold`: keeps a thread parked in its host call over the steps that follow.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_hostcall_hold(p: *mut ArmuLinux, tid: i64) -> i32 {
    let run = match idle_run(p) {
        Ok(run) => run,
        Err(r) => return r,
    };
    let Some(t) = run.parked(tid) else { return ARMU_ERR_ARG };
    t.wait = Wait::Hostcall { held: true };
    // The other threads of its process run meanwhile: it loses its exclusive monitor, as a thread that loses its turn does.
    t.core.clear_exclusive();
    ARMU_OK
}

/// `armu_linux_hostcall_resume`: returns a parked thread to the guest at its next turn.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_hostcall_resume(p: *mut ArmuLinux, tid: i64) -> i32 {
    let run = match idle_run(p) {
        Ok(run) => run,
        Err(r) => return r,
    };
    let Some(t) = run.parked(tid) else { return ARMU_ERR_ARG };
    #[cfg(feature = "aarch32")]
    t.finish_arm_hostcall();
    t.wait = Wait::None;
    // A thread can run again: the turns that ended waiting count again from none, as after armu_linux_notify.
    run.waiting = 0;
    ARMU_OK
}

// The result of copy_out and copy_in: a count of bytes, stored in *len, or a negative ARMU_ERR_* code, which leaves *len as it was.
#[allow(unsafe_code)]
unsafe fn store_count(r: i64, len: *mut usize) -> i32 {
    match usize::try_from(r) {
        Ok(n) => {
            len.write(n);
            ARMU_OK
        }
        Err(_) => i32::try_from(r).unwrap_or(ARMU_ERR_UNIMPL),
    }
}

/// `armu_linux_mem_read`: copies guest memory of a process out, and stores the bytes copied in `*len`.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_mem_read(p: *mut ArmuLinux, pid: i64, addr: u64, buf: *mut core::ffi::c_void, n: usize, len: *mut usize) -> i32 {
    let run = match idle_run(p) {
        Ok(run) => run,
        Err(r) => return r,
    };
    if buf.is_null() || len.is_null() {
        return ARMU_ERR_ARG;
    }
    let Some(q) = run.procs.iter().find(|q| q.pid == pid) else { return ARMU_ERR_ARG };
    // The page source may be called: a function of it that calls the layer on this run finds the run taken, as inside a step.
    shared_of(p).running.set(true);
    let r = q.copy_out(addr, core::slice::from_raw_parts_mut(buf as *mut u8, n), true);
    shared_of(p).running.set(false);
    store_count(r, len)
}

/// `armu_linux_mem_write`: copies bytes into guest memory of a process, and stores the bytes copied in `*len`.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_mem_write(
    p: *mut ArmuLinux,
    pid: i64,
    addr: u64,
    buf: *const core::ffi::c_void,
    n: usize,
    len: *mut usize,
) -> i32 {
    let run = match idle_run(p) {
        Ok(run) => run,
        Err(r) => return r,
    };
    if buf.is_null() || len.is_null() {
        return ARMU_ERR_ARG;
    }
    let Some(q) = run.procs.iter_mut().find(|q| q.pid == pid) else { return ARMU_ERR_ARG };
    shared_of(p).running.set(true);
    let r = q.copy_in(addr, core::slice::from_raw_parts(buf as *const u8, n), true);
    shared_of(p).running.set(false);
    store_count(r, len)
}
