use super::{ArmuLinux, HostState, Machine, Proc, RawEngine};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_NOMEM, ARMU_OK};
use armuser_core::AotEntry;
use core::cell::{Cell, RefCell};

mod stats;
pub(crate) use stats::gone;
use stats::Counters;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Engine {
    Fresh,
    Existing,
}

#[derive(PartialEq, Eq)]
enum Header {
    Same,
    Other,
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
    gone: Cell<Counters>,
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

impl Session {
    #[cfg(feature = "aarch32")]
    pub(crate) fn adopt_begin(&self) -> Binding {
        self.adopting.set(true);
        Binding {
            #[cfg(feature = "jit")]
            record: self.record.get(),
            installed_version: self.installed_version.get(),
        }
    }
    #[cfg(feature = "aarch32")]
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
    fn apply(&self, e: *mut RawEngine, engine: Engine) -> i32 {
        let version = match version(e) {
            Ok(v) => v,
            Err(r) => return r,
        };
        let aot = self.aot.borrow();
        // e is a live engine; the core copies the entries.
        let r = unsafe {
            if !aot.is_empty() && self.installed_version.get() == version {
                let Ok(len) = u32::try_from(aot.len()) else { return ARMU_ERR_NOMEM };
                armuser_core::ffi::armu_aot_install(e, aot.as_ptr(), len)
            } else if engine == Engine::Existing {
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
                None if engine == Engine::Existing => unsafe { armuser_core::ffi::armu_jit_disable(e) },
                None => ARMU_OK,
            };
            if r != ARMU_OK {
                return r;
            }
            let record = self.record.get() == Some(version);
            if record || engine == Engine::Existing {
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
    match s.jit.apply(m.core().engine(), Engine::Fresh) {
        ARMU_OK => Ok(m),
        r => Err(r),
    }
}

pub(crate) fn made_proc(mut p: Box<Proc>) -> Result<Box<Proc>, i32> {
    made(&mut p.machine, p.h.state())?;
    Ok(p)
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
    each_engine(p, |e| s.apply(e, Engine::Existing))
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
    let Ok(len) = usize::try_from(n) else { return ARMU_ERR_NOMEM };
    let mut copy = Vec::new();
    if copy.try_reserve_exact(len).is_err() {
        return ARMU_ERR_NOMEM;
    }
    if n != 0 {
        copy.extend_from_slice(core::slice::from_raw_parts(entries, len));
    }
    // The core checks the entries: the engine of the first process refuses them before the run keeps them.
    let version = match for_run_header(p, |e, header| {
        if n != 0 && header == Header::Same {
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
    match for_run_header(p, |e, header| armuser_core::ffi::armu_jit_record(e, if header == Header::Same { on } else { 0 })) {
        Ok(v) => {
            s.record.set((on == 1).then_some(v));
            ARMU_OK
        }
        Err(r) => r,
    }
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
unsafe fn for_run_header(p: *mut ArmuLinux, apply: impl Fn(*mut RawEngine, Header) -> i32) -> Result<u64, i32> {
    let mut first = None;
    for q in (*p).procs.iter() {
        let e = q.core.engine();
        let v = version(e)?;
        let header = if *first.get_or_insert(v) == v { Header::Same } else { Header::Other };
        let r = apply(e, header);
        if r != ARMU_OK {
            return Err(r);
        }
    }
    first.ok_or(ARMU_ERR_ARG)
}

#[cfg(all(test, feature = "aarch32"))]
#[allow(unsafe_code)]
mod tests;
