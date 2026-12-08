// Compiled code (include/armuser/jit.h) for the engine of every process of a run, in a build with the feature aot or jit. The settings belong to the
// run (Session, in its HostState): the functions of linux.h set them for the engines of the live processes and the run keeps them for the engines
// it makes later (made), at a fork, an exec and a compact snapshot. Each engine keeps its counters, and the run adds those of the engines that go
// (gone). A restore forgets the settings (after_restore): the embedder gives them again. Without the features nothing here has any effect.

use crate::guest::Machine;
use crate::host::HostState;
use crate::{ArmuLinux, Proc};
use armuser_core::ffi::RawEngine;

// The settings and the counters of the processes that have gone, of one run.
#[cfg(not(feature = "aot"))]
#[derive(Default)]
pub(crate) struct Session;
// What a machine knows of the run that made it: where the counters of its engine go when it goes.
#[cfg(not(feature = "aot"))]
#[derive(Clone, Copy)]
pub(crate) struct Tie;
#[cfg(not(feature = "aot"))]
impl Tie {
    pub(crate) const NONE: Tie = Tie;
}

// A machine just made for a process of the run whose state is s, given the settings of the run, or the ARMU_ERR_* code of the first refusal: the
// caller then drops the machine.
#[cfg(not(feature = "aot"))]
#[inline(always)]
pub(crate) fn made<'a>(m: &'a mut Machine, s: &HostState) -> Result<&'a mut Machine, i32> {
    let _: &Session = &s.jit;
    Ok(m)
}
// A process just made, its machine given the settings of its run as by made.
#[cfg(not(feature = "aot"))]
#[inline(always)]
pub(crate) fn made_proc(p: Box<Proc>) -> Result<Box<Proc>, i32> {
    Ok(p)
}

// The engine e of a machine tied to t, which goes after this.
#[cfg(not(feature = "aot"))]
#[inline(always)]
pub(crate) fn gone(e: *mut RawEngine, _t: Tie) -> *mut RawEngine {
    e
}

// After a restore (lib.rs, armu_linux_after_restore), in two steps. `restoring` first has every engine drop the slots of the instance that wrote the
// snapshot, and the core their range (jit.h, armu_jit_slots), before anything that can fail, and then runs `held`, the rest of the restore; `after_restore`, the last step of `held`, turns the settings
// of the run and of every engine off. Both give the ARMU_ERR_* code of the first engine that refuses, or ARMU_OK.
#[cfg(not(feature = "aot"))]
#[inline(always)]
#[allow(unsafe_code)]
pub(crate) unsafe fn restoring(p: *mut ArmuLinux, held: unsafe fn(*mut ArmuLinux) -> i32) -> i32 {
    held(p)
}
#[cfg(not(feature = "aot"))]
#[inline(always)]
pub(crate) fn after_restore(_p: *mut ArmuLinux) -> i32 {
    armuser_core::ffi::ARMU_OK
}

#[cfg(feature = "aot")]
pub(crate) use on::{after_restore, gone, made, made_proc, restoring, Session, Tie};

#[cfg(feature = "aot")]
mod on {
    use super::{ArmuLinux, HostState, Machine, Proc, RawEngine};
    use armuser_core::ffi::{RawJitStats, ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_NOMEM, ARMU_ERR_SIZE, ARMU_OK};
    use armuser_core::AotEntry;
    use core::cell::{Cell, RefCell};

    // The counters of armu_jit_stats, in its order.
    const COUNTERS: usize = 15;

    #[derive(Default)]
    pub(crate) struct Session {
        // armu_linux_jit_enable: the threshold and max_code_bytes of armu_jit_config, or None for no compiling.
        #[cfg(feature = "jit")]
        jit: Cell<Option<(u32, u64)>>,
        // armu_linux_jit_record.
        #[cfg(feature = "jit")]
        record: Cell<bool>,
        // armu_linux_aot_install: a copy of the entries, for the engines made later.
        aot: RefCell<Vec<AotEntry>>,
        // The counters of the engines of the processes that have gone.
        gone: Cell<[u64; COUNTERS]>,
    }

    #[derive(Clone, Copy)]
    pub(crate) struct Tie(*const Session);
    impl Tie {
        pub(crate) const NONE: Tie = Tie(core::ptr::null());
    }

    impl Session {
        // The settings, for the engine e of a process, which no cpu runs. A fresh engine has everything off; another one (after a change, or a
        // restore) has what the settings leave off turned off too. The ARMU_ERR_* code of the first call that fails.
        #[allow(unsafe_code)]
        fn apply(&self, e: *mut RawEngine, fresh: bool) -> i32 {
            let aot = self.aot.borrow();
            // e is a live engine; the core copies the entries.
            let r = unsafe {
                if !aot.is_empty() {
                    armuser_core::ffi::armu_aot_install(e, aot.as_ptr(), aot.len() as u32)
                } else if !fresh {
                    armuser_core::ffi::armu_aot_clear(e)
                } else {
                    ARMU_OK
                }
            };
            if r != ARMU_OK {
                return r;
            }
            #[cfg(feature = "jit")]
            {
                let r = match self.jit.get() {
                    Some((threshold, max_code_bytes)) => enable(e, threshold, max_code_bytes),
                    None if !fresh => unsafe { armuser_core::ffi::armu_jit_disable(e) },
                    None => ARMU_OK,
                };
                if r != ARMU_OK {
                    return r;
                }
                if self.record.get() || !fresh {
                    return unsafe { armuser_core::ffi::armu_jit_record(e, u32::from(self.record.get())) };
                }
            }
            ARMU_OK
        }
    }

    #[cfg(feature = "jit")]
    #[allow(unsafe_code)]
    fn enable(e: *mut RawEngine, threshold: u32, max_code_bytes: u64) -> i32 {
        let cfg = armuser_core::ffi::RawJitConfig { size: core::mem::size_of::<armuser_core::ffi::RawJitConfig>() as u32, threshold, max_code_bytes };
        // e is a live engine.
        unsafe { armuser_core::ffi::armu_jit_enable(e, &cfg) }
    }

    pub(crate) fn made<'a>(m: &'a mut Machine, s: &HostState) -> Result<&'a mut Machine, i32> {
        m.jit = Tie(&s.jit);
        match s.jit.apply(m.core().engine(), true) {
            ARMU_OK => Ok(m),
            r => Err(r),
        }
    }

    pub(crate) fn made_proc(mut p: Box<Proc>) -> Result<Box<Proc>, i32> {
        made(&mut p.machine, p.h.state())?;
        Ok(p)
    }

    // The counters of the engine e, added to sum.
    #[allow(unsafe_code)]
    fn add_stats(e: *const RawEngine, sum: &mut [u64; COUNTERS]) {
        let mut s = RawJitStats { size: core::mem::size_of::<RawJitStats>() as u32, ..RawJitStats::default() };
        // e is a live engine.
        if unsafe { armuser_core::ffi::armu_jit_stats(e, &mut s) } == ARMU_OK {
            let v = [
                s.pages_compiled,
                s.pages_refused,
                s.pages_over_budget,
                s.pages_released,
                s.live_pages,
                s.code_bytes,
                s.entries,
                s.insns,
                s.links,
                s.misses,
                s.aot_lookups,
                s.aot_matches,
                s.aot_loads,
                s.aot_mismatches,
                s.pages_no_slot,
            ];
            for (a, b) in sum.iter_mut().zip(v) {
                *a = a.wrapping_add(b);
            }
        }
    }

    #[allow(unsafe_code)]
    pub(crate) fn gone(e: *mut RawEngine, t: Tie) -> *mut RawEngine {
        // A tied machine goes before the state of its run (ArmuLinux declares the state last).
        if let Some(s) = unsafe { t.0.as_ref() } {
            let mut sum = s.gone.get();
            let mut engine = [0; COUNTERS];
            add_stats(e, &mut engine);
            // live_pages and code_bytes (4 and 5) are of the engines that exist: an engine that has gone holds none.
            (engine[4], engine[5]) = (0, 0);
            for (a, b) in sum.iter_mut().zip(engine) {
                *a = a.wrapping_add(b);
            }
            s.gone.set(sum);
        }
        e
    }

    // p is the handle armu_linux_after_restore checked.
    #[allow(unsafe_code)]
    pub(crate) unsafe fn restoring(p: *mut ArmuLinux, held: unsafe fn(*mut ArmuLinux) -> i32) -> i32 {
        // The writer's range is forgotten before any engine is asked, so that no engine of this instance names a slot of it.
        armuser_core::ffi::armu_jit_forget_slots();
        for q in (*p).procs.iter() {
            let r = armuser_core::ffi::armu_jit_after_restore(q.core.engine());
            if r != ARMU_OK {
                return r;
            }
        }
        held(p)
    }

    #[allow(unsafe_code)]
    pub(crate) fn after_restore(p: *mut ArmuLinux) -> i32 {
        // p is the handle armu_linux_after_restore checked. The entries of the snapshot are freed here, in the memory that holds them.
        let s = &unsafe { &(*p).state }.jit;
        #[cfg(feature = "jit")]
        {
            s.jit.set(None);
            s.record.set(false);
        }
        drop(s.aot.replace(Vec::new()));
        each_engine(p, |e| s.apply(e, false))
    }

    // f for the engine of every live process, until one refuses.
    #[allow(unsafe_code)]
    fn each_engine(p: *mut ArmuLinux, f: impl Fn(*mut RawEngine) -> i32) -> i32 {
        // p is a checked handle, between two steps.
        for q in unsafe { (*p).procs.iter() } {
            let r = f(q.core.engine());
            if r != ARMU_OK {
                return r;
            }
        }
        ARMU_OK
    }

    // The session of the handle p, for a call of linux.h between two steps, or the code it is refused with.
    #[allow(unsafe_code)]
    unsafe fn session<'a>(p: *const ArmuLinux) -> Result<&'a Session, i32> {
        if p.is_null() {
            return Err(ARMU_ERR_ARG);
        }
        if crate::shared_of(p).running.get() {
            return Err(ARMU_ERR_BUSY);
        }
        let state: &crate::host::Shared = &(*p).state;
        Ok(&state.jit)
    }

    /// `armu_linux_aot_install`: the run installs the n entries for the engine of every process, those made later included.
    #[no_mangle]
    #[allow(unsafe_code)]
    pub unsafe extern "C" fn armu_linux_aot_install(p: *mut ArmuLinux, entries: *const AotEntry, n: u32) -> i32 {
        let s = match session(p) {
            Ok(s) => s,
            Err(r) => return r,
        };
        if n != 0 && entries.is_null() {
            return ARMU_ERR_ARG;
        }
        let mut copy = Vec::new();
        if copy.try_reserve_exact(n as usize).is_err() {
            return ARMU_ERR_NOMEM;
        }
        if n != 0 {
            copy.extend_from_slice(core::slice::from_raw_parts(entries, n as usize));
        }
        // The core checks the entries: the engine of the first process refuses them before the run keeps them.
        let r =
            each_engine(p, |e| if n != 0 { armuser_core::ffi::armu_aot_install(e, copy.as_ptr(), n) } else { armuser_core::ffi::armu_aot_clear(e) });
        if r == ARMU_OK {
            drop(s.aot.replace(copy));
        }
        r
    }

    /// `armu_linux_aot_header`: armu_aot_header of the engine of the first process, which every engine of the run shares.
    #[no_mangle]
    #[allow(unsafe_code)]
    pub unsafe extern "C" fn armu_linux_aot_header(p: *const ArmuLinux, out: *mut armuser_core::AotHeader) -> i32 {
        if let Err(r) = session(p) {
            return r;
        }
        match (*p).procs.iter().next() {
            Some(q) => armuser_core::ffi::armu_aot_header(q.core.engine(), out),
            None => ARMU_ERR_ARG,
        }
    }

    /// `armu_linux_aot_clear`: no engine of the run runs installed code any more.
    #[no_mangle]
    #[allow(unsafe_code)]
    pub unsafe extern "C" fn armu_linux_aot_clear(p: *mut ArmuLinux) -> i32 {
        armu_linux_aot_install(p, core::ptr::null(), 0)
    }

    /// `armu_linux_jit_enable`: the engine of every process of the run compiles with the settings of cfg, read as `armu_jit_enable` reads them.
    #[cfg(feature = "jit")]
    #[no_mangle]
    #[allow(unsafe_code)]
    pub unsafe extern "C" fn armu_linux_jit_enable(p: *mut ArmuLinux, cfg: *const armuser_core::ffi::RawJitConfig) -> i32 {
        let s = match session(p) {
            Ok(s) => s,
            Err(r) => return r,
        };
        if cfg.is_null() {
            return ARMU_ERR_ARG;
        }
        // As armu_jit_enable reads it (core api.rs): the size first, a shorter structure at the end of a member, a longer one with zeros past ours.
        let size = (cfg as *const u32).read_unaligned() as usize;
        let ours = core::mem::size_of::<armuser_core::ffi::RawJitConfig>();
        if size > 65536
            || (size < ours && !armuser_core::ffi::JIT_CONFIG_MEMBER_ENDS.contains(&size))
            || (ours..size).any(|at| (cfg as *const u8).add(at).read() != 0)
        {
            return ARMU_ERR_SIZE;
        }
        let mut c = armuser_core::ffi::RawJitConfig::default();
        core::ptr::copy_nonoverlapping(cfg as *const u8, &mut c as *mut armuser_core::ffi::RawJitConfig as *mut u8, size.min(ours));
        let r = each_engine(p, |e| enable(e, c.threshold, c.max_code_bytes));
        if r == ARMU_OK {
            s.jit.set(Some((c.threshold, c.max_code_bytes)));
        }
        r
    }

    /// `armu_linux_jit_disable`: no engine of the run compiles any more.
    #[cfg(feature = "jit")]
    #[no_mangle]
    #[allow(unsafe_code)]
    pub unsafe extern "C" fn armu_linux_jit_disable(p: *mut ArmuLinux) -> i32 {
        let s = match session(p) {
            Ok(s) => s,
            Err(r) => return r,
        };
        let r = each_engine(p, |e| armuser_core::ffi::armu_jit_disable(e));
        if r == ARMU_OK {
            s.jit.set(None);
        }
        r
    }

    /// `armu_linux_jit_record`: on = 1, every engine of the run records the pages it compiles (armu_jit_recorded); 0, none does.
    #[cfg(feature = "jit")]
    #[no_mangle]
    #[allow(unsafe_code)]
    pub unsafe extern "C" fn armu_linux_jit_record(p: *mut ArmuLinux, on: u32) -> i32 {
        let s = match session(p) {
            Ok(s) => s,
            Err(r) => return r,
        };
        if on > 1 {
            return ARMU_ERR_ARG;
        }
        let r = each_engine(p, |e| armuser_core::ffi::armu_jit_record(e, on));
        if r == ARMU_OK {
            s.record.set(on == 1);
        }
        r
    }

    /// `armu_linux_jit_stats`: the counters of the engines of the run, live and gone, into out, as `armu_jit_stats` writes them.
    #[no_mangle]
    #[allow(unsafe_code)]
    pub unsafe extern "C" fn armu_linux_jit_stats(p: *const ArmuLinux, out: *mut RawJitStats) -> i32 {
        let s = match session(p) {
            Ok(s) => s,
            Err(r) => return r,
        };
        if out.is_null() {
            return ARMU_ERR_ARG;
        }
        let size = (out as *const u32).read_unaligned() as usize;
        let ours = core::mem::size_of::<RawJitStats>();
        if !(8..=65536).contains(&size) || !size.is_multiple_of(8) {
            return ARMU_ERR_SIZE;
        }
        let mut sum = s.gone.get();
        for q in (*p).procs.iter() {
            add_stats(q.core.engine(), &mut sum);
        }
        let [pages_compiled, pages_refused, pages_over_budget, pages_released, live_pages, code_bytes, entries, insns, links, misses, aot_lookups, aot_matches, aot_loads, aot_mismatches, pages_no_slot] =
            sum;
        let r = RawJitStats {
            size: size as u32,
            reserved0: 0,
            pages_compiled,
            pages_refused,
            pages_over_budget,
            pages_released,
            live_pages,
            code_bytes,
            entries,
            insns,
            links,
            misses,
            aot_lookups,
            aot_matches,
            aot_loads,
            aot_mismatches,
            pages_no_slot,
            reserved: [0; 6],
        };
        core::ptr::copy_nonoverlapping(&r as *const RawJitStats as *const u8, out as *mut u8, size.min(ours));
        core::ptr::write_bytes((out as *mut u8).add(size.min(ours)), 0, size - size.min(ours));
        ARMU_OK
    }
}
