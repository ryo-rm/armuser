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
#[cfg(all(not(feature = "aot"), feature = "aarch32"))]
#[derive(Clone, Copy)]
pub(crate) struct Binding;
#[cfg(all(not(feature = "aot"), feature = "aarch32"))]
impl Session {
    pub(crate) fn adopt_begin(&self) -> Binding {
        Binding
    }
    pub(crate) fn adopt_end(&self, _failed: Option<Binding>) {}
}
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

    const COUNTERS: usize = 19;

    fn merge(sum: &mut [u64; COUNTERS], v: [u64; COUNTERS]) {
        for (a, b) in sum.iter_mut().zip(v).take(17) {
            *a = a.wrapping_add(b);
        }
        if v[18] > sum[18] {
            sum[17..19].copy_from_slice(&v[17..19]);
        }
    }

    #[derive(Default)]
    pub(crate) struct Session {
        #[cfg(feature = "jit")]
        jit: Cell<Option<armuser_core::ffi::RawJitGroupConfig>>,
        // armu_linux_jit_record.
        #[cfg(feature = "jit")]
        record: Cell<Option<u64>>,
        // armu_linux_aot_install: a copy of the entries, for the engines made later.
        aot: RefCell<Vec<AotEntry>>,
        installed_version: Cell<u64>,
        // Set while the first process of a run takes the architecture of its image: its engine's version then takes the place of the one the
        // settings were given against.
        adopting: Cell<bool>,
        // The counters of the engines of the processes that have gone.
        gone: Cell<[u64; COUNTERS]>,
    }

    #[derive(Clone, Copy)]
    pub(crate) struct Tie(*const Session);
    impl Tie {
        pub(crate) const NONE: Tie = Tie(core::ptr::null());
    }

    // What the settings were keyed to, to put back when the first load fails.
    #[cfg(feature = "aarch32")]
    #[derive(Clone, Copy)]
    pub(crate) struct Binding {
        #[cfg(feature = "jit")]
        record: Option<u64>,
        installed_version: u64,
    }

    #[cfg(feature = "aarch32")]
    impl Session {
        pub(crate) fn adopt_begin(&self) -> Binding {
            self.adopting.set(true);
            Binding {
                #[cfg(feature = "jit")]
                record: self.record.get(),
                installed_version: self.installed_version.get(),
            }
        }
        pub(crate) fn adopt_end(&self, failed: Option<Binding>) {
            self.adopting.set(false);
            if let Some(b) = failed {
                #[cfg(feature = "jit")]
                self.record.set(b.record);
                self.installed_version.set(b.installed_version);
            }
        }
        // The settings, for the engine e of a process, which no cpu runs. A fresh engine has everything off; another one (after a change, or a
        // restore) has what the settings leave off turned off too. The ARMU_ERR_* code of the first call that fails.
        #[allow(unsafe_code)]
        fn apply(&self, e: *mut RawEngine, fresh: bool) -> i32 {
            let version = match version(e) {
                Ok(v) => v,
                Err(r) => return r,
            };
            let aot = self.aot.borrow();
            // e is a live engine; the core copies the entries.
            let r = unsafe {
                if !aot.is_empty() && self.installed_version.get() == version {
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
                    Some(cfg) => unsafe { armuser_core::ffi::armu_jit_enable(e, core::ptr::addr_of!(cfg).cast()) },
                    None if !fresh => unsafe { armuser_core::ffi::armu_jit_disable(e) },
                    None => ARMU_OK,
                };
                if r != ARMU_OK {
                    return r;
                }
                let record = self.record.get() == Some(version);
                if record || !fresh {
                    return unsafe { armuser_core::ffi::armu_jit_record(e, u32::from(record)) };
                }
            }
            ARMU_OK
        }
    }

    pub(crate) fn made<'a>(m: &'a mut Machine, s: &HostState) -> Result<&'a mut Machine, i32> {
        m.jit = Tie(&s.jit);
        if s.jit.adopting.get() {
            let version = version(m.core().engine())?;
            #[cfg(feature = "jit")]
            s.jit.record.set(s.jit.record.get().map(|_| version));
            s.jit.installed_version.set(version);
        }
        match s.jit.apply(m.core().engine(), true) {
            ARMU_OK => Ok(m),
            r => Err(r),
        }
    }

    pub(crate) fn made_proc(mut p: Box<Proc>) -> Result<Box<Proc>, i32> {
        made(&mut p.machine, p.h.state())?;
        Ok(p)
    }

    #[allow(unsafe_code)]
    fn add_stats(e: *const RawEngine, sum: &mut [u64; COUNTERS]) {
        let mut s = RawJitStats { size: core::mem::size_of::<RawJitStats>() as u32, ..RawJitStats::default() };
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
                s.worker_refusals,
                s.load_failures,
                s.last_failure,
                s.failure_serial,
            ];
            merge(sum, v);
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
            merge(&mut sum, engine);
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
            s.record.set(None);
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
        let version = match for_run_header(p, |e, matches| {
            if n != 0 && matches {
                armuser_core::ffi::armu_aot_install(e, copy.as_ptr(), n)
            } else {
                armuser_core::ffi::armu_aot_clear(e)
            }
        }) {
            Ok(v) => v,
            Err(r) => return r,
        };
        s.installed_version.set(version);
        drop(s.aot.replace(copy));
        ARMU_OK
    }

    /// `armu_linux_aot_header`: armu_aot_header of the engine of the first process, which every engine of the run shares.
    #[no_mangle]
    #[allow(unsafe_code)]
    pub unsafe extern "C" fn armu_linux_aot_header(p: *const ArmuLinux, out: *mut armuser_core::AotHeader) -> i32 {
        if let Err(r) = session(p) {
            return r;
        }
        match (*p).procs.first() {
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
        let c = match armuser_core::ffi::RawJitGroupConfig::read(cfg) {
            Ok(c) => c,
            Err(r) => return r,
        };
        let r = each_engine(p, |e| armuser_core::ffi::armu_jit_enable(e, core::ptr::addr_of!(c).cast()));
        if r == ARMU_OK {
            s.jit.set(Some(c));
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
        match for_run_header(p, |e, matches| armuser_core::ffi::armu_jit_record(e, if matches { on } else { 0 })) {
            Ok(v) => {
                s.record.set((on == 1).then_some(v));
                ARMU_OK
            }
            Err(r) => r,
        }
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
        let [pages_compiled, pages_refused, pages_over_budget, pages_released, live_pages, code_bytes, entries, insns, links, misses, aot_lookups, aot_matches, aot_loads, aot_mismatches, pages_no_slot, worker_refusals, load_failures, last_failure, failure_serial, ..] =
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
            worker_refusals,
            load_failures,
            last_failure,
            failure_serial,
            reserved: [0; 2],
            worker_key_failures: armuser_core::__private::worker_key_failures(),
        };
        core::ptr::copy_nonoverlapping(&r as *const RawJitStats as *const u8, out as *mut u8, size.min(ours));
        core::ptr::write_bytes((out as *mut u8).add(size.min(ours)), 0, size - size.min(ours));
        ARMU_OK
    }

    impl Session {
        #[cfg(feature = "aarch32")]
        pub(crate) fn incompatible_with_arm(&self) -> bool {
            #[cfg(feature = "jit")]
            return self.jit.get().is_some_and(|cfg| cfg.flags == 1);
            #[cfg(not(feature = "jit"))]
            false
        }
    }

    #[allow(unsafe_code)]
    fn version(e: *const RawEngine) -> Result<u64, i32> {
        let mut header = armuser_core::AotHeader::default();
        match unsafe { armuser_core::ffi::armu_aot_header(e, &mut header) } {
            ARMU_OK => Ok(header.version),
            r => Err(r),
        }
    }

    #[allow(unsafe_code)]
    unsafe fn for_run_header(p: *mut ArmuLinux, apply: impl Fn(*mut RawEngine, bool) -> i32) -> Result<u64, i32> {
        let mut first = None;
        for q in (*p).procs.iter() {
            let e = q.core.engine();
            let v = version(e)?;
            let r = apply(e, *first.get_or_insert(v) == v);
            if r != ARMU_OK {
                return Err(r);
            }
        }
        first.ok_or(ARMU_ERR_ARG)
    }

    #[cfg(all(test, feature = "aarch32"))]
    #[allow(unsafe_code)]
    mod tests {
        use super::*;
        use crate::host::{ArmuHost, ArmuHostStat, ArmuHostStatfs};
        use crate::{armu_linux_exec, armu_linux_free, armu_linux_new, ArmuLinuxConfig, ARMU_LINUX_MEMORY_BYTES_MIN};
        mod host {
            include!("../tests/support/host.rs");
        }
        include!("../tests/support/image.rs");

        #[cfg(feature = "jit")]
        #[test]
        fn arm_sigreturn_inside_it() {
            use armuser_core::ffi::RawJitConfig;
            let table = host::table();
            let cfg = ArmuLinuxConfig { host: &table, memory_bytes: ARMU_LINUX_MEMORY_BYTES_MIN, ..Default::default() };
            let jit = RawJitConfig { size: 16, threshold: 0, ..Default::default() };
            let mut p = core::ptr::null_mut();
            let args = [c"guest".as_ptr(), core::ptr::null()];
            let install_sigsegv = [0xe3a0000b, 0xe28f1028, 0xe3a02000, 0xe3a03008, 0xe3a070ae, 0xef000000];
            let enter_thumb = [0xe3a01000, 0xe59f4024, 0xe12fff14];
            let twice_ittte_eq_add_load_add_mov_exit = [0x21002502, 0xbf032000, 0x680b3001, 0x206318c0, 0xd1f63d01, 0xdf002701];
            let repair_saved_r1 = [0xe28f1004, 0xe5821024, 0xe12fff1e, 41];
            let action = [0x10124, 4, 0, 0, 0, 0x11001];
            let code = [&install_sigsegv[..], &enter_thumb, &repair_saved_r1, &action].concat();
            let mut file = image(0x11000, 5, &code);
            file[4096..4120].copy_from_slice(twice_ittte_eq_add_load_add_mov_exit.map(u32::to_le_bytes).as_flattened());
            let mut out = crate::ArmuLinuxOutcome::default();
            let mut stats = RawJitStats { size: core::mem::size_of::<RawJitStats>() as u32, ..Default::default() };
            unsafe {
                assert_eq!(armu_linux_new(&cfg, &mut p), ARMU_OK);
                assert_eq!(armu_linux_jit_enable(p, &jit), ARMU_OK);
                assert_eq!(armu_linux_exec(p, file.as_ptr(), file.len(), args.as_ptr(), core::ptr::null()), ARMU_OK);
                assert_eq!(crate::armu_linux_step(p, 16384, &mut out), ARMU_OK);
                assert_eq!(armu_linux_jit_stats(p, &mut stats), ARMU_OK);
                armu_linux_free(p);
            }
            assert_eq!((out.kind, out.code), (crate::ARMU_LINUX_EXIT, 42));
            assert!(stats.insns >= 12, "{} compiled, {} pages", stats.insns, stats.pages_compiled);
        }

        #[test]
        fn arm_session_recording_and_aot() {
            let table = host::table();
            let cfg = ArmuLinuxConfig { host: &table, memory_bytes: ARMU_LINUX_MEMORY_BYTES_MIN, ..Default::default() };
            let mut p = core::ptr::null_mut();
            let file = image(0x11000, 6, &[0xef000000]);
            let args = [c"guest".as_ptr(), core::ptr::null()];
            // All calls use a stopped run, owned here until free.
            unsafe {
                assert_eq!(armu_linux_new(&cfg, &mut p), ARMU_OK);
                assert_eq!(armu_linux_aot_install(p, &AotEntry::default(), 1), ARMU_OK);
                #[cfg(feature = "jit")]
                {
                    assert_eq!(armu_linux_jit_record(p, 1), ARMU_OK);
                }
                assert_eq!(armu_linux_exec(p, file.as_ptr(), file.len(), args.as_ptr(), core::ptr::null()), ARMU_OK);
                let unchanged = || {
                    let q = (*p).procs.first().unwrap();
                    assert!(!q.h.state().jit.incompatible_with_arm());
                    assert_eq!(q.core.pc(), 0x10100);
                    assert_eq!(q.core.code_cache_bytes(), 0);
                };
                unchanged();
                let state = &(&(*p).state).jit;
                assert_eq!(state.installed_version.get(), 0x4133_3200_0000_000b);
                #[cfg(feature = "jit")]
                assert_eq!(state.record.get(), Some(0x4133_3200_0000_000b));
                #[cfg(feature = "jit")]
                {
                    use armuser_core::ffi::{RawJitConfig, RawJitGroupConfig};
                    let grouped = RawJitGroupConfig { base: RawJitConfig { size: 24, ..Default::default() }, flags: 1 };
                    assert_eq!(armu_linux_jit_enable(p, core::ptr::addr_of!(grouped).cast()), armuser_core::ffi::ARMU_ERR_UNIMPL);
                    unchanged();
                    assert_eq!(armu_linux_jit_enable(p, core::ptr::null()), ARMU_ERR_ARG);
                    unchanged();
                    assert_eq!(armu_linux_jit_record(p, 1), ARMU_OK);
                    unchanged();
                    assert_eq!(armu_linux_jit_record(p, 2), ARMU_ERR_ARG);
                    assert_eq!(armu_linux_jit_record(p, 0), ARMU_OK);
                }
                assert_eq!(armu_linux_aot_install(p, &AotEntry::default(), 1), ARMU_OK);
                assert_eq!(armu_linux_aot_clear(p), ARMU_OK);
                unchanged();
                let mut header = armuser_core::AotHeader::default();
                assert_eq!(armu_linux_aot_header(p, &mut header), ARMU_OK);
                assert_eq!(header.version, 0x4133_3200_0000_000b);
                unchanged();
                armu_linux_free(p);
            }
        }
    }
}
