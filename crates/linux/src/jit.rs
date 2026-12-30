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
mod on;
