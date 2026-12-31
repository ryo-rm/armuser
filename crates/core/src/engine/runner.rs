use super::*;

/// One cpu of an engine: a guest thread with its registers (`armu_cpu`). One thread at a time owns it.
pub struct Cpu<'e>(pub(super) *mut RawCpu, pub(super) PhantomData<&'e RawEngine>);
// SAFETY: Cpu owns the run state exclusively. Its borrowed engine is Sync.
unsafe impl Send for Cpu<'_> {}
impl Cpu<'_> {
    /// `armu_cpu_state_ptr`: the registers, to read and to write between runs.
    pub fn state(&mut self) -> &mut CpuState {
        // SAFETY: A public Cpu is an A64 handle exclusively borrowed here.
        unsafe { RawCpu::state(self.0) }
    }
    /// `armu_event_text`: the name of the last fault, without a terminating NUL (ASCII; empty before the first fault).
    pub fn event_text(&self) -> &str {
        // SAFETY: The CPU borrow excludes a run for the returned string’s lifetime.
        let text = unsafe { &(*self.0).cx.text };
        let len = text.iter().position(|&b| b == 0).unwrap_or(text.len());
        core::str::from_utf8(text.get(..len).unwrap_or_default()).unwrap_or("")
    }
    // The cpu as the core's own code takes it.
    pub(crate) fn parts(&mut self) -> (Regs<'_>, &mut Ctx, Gate<'_>) {
        // SAFETY: The exclusive CPU borrow covers the registers, context and gate.
        unsafe { RawCpu::parts(self.0) }
    }
    /// `armu_cpu_run`: runs until an event, at most about `budget` instructions (0: no limit), with [`RunFlags`]. `Err` is the error of a run that did not start.
    pub fn run(&mut self, budget: u64, flags: RunFlags) -> Result<Event, Error> {
        let (mut st, cx, gate) = self.parts();
        crate::run::cpu_run(&mut st, cx, gate, budget, flags.bits()).map_err(Error::new).and_then(|raw| crate::safe::event(&raw))
    }
    /// `armu_cpu_request_stop`: the next run of the cpu ends at its first check point with `ARMU_YIELD_STOP_REQUEST`. For a stop of a run in
    /// progress, from another thread, take a [`StopHandle`] with [`Cpu::split`].
    pub fn request_stop(&self) {
        // SAFETY: The live CPU keeps the shared atomics until the borrow ends.
        unsafe { RawCpu::shared(self.0) }.request_stop();
    }
    /// `armu_cpu_clear_exclusive`: forgets the address a load-exclusive marked, as `clrex` does (a context switch of the embedder's).
    pub fn clear_exclusive(&mut self) {
        // SAFETY: The mutable handle excludes a concurrent run.
        unsafe { RawCpu::clear_monitor(self.0) }
    }
    /// `armu_sysreg_read`: the value an `mrs` of the system register `enc` reads, or `ARMU_ERR_ARG` for a register the core does not have.
    pub fn sysreg_read(&mut self, enc: u32) -> Result<u64, Error> {
        let mut v = 0;
        // SAFETY: The CPU is live and the output is a local word.
        match unsafe { crate::api::armu_sysreg_read(self.0, enc, &mut v) } {
            ARMU_OK => Ok(v),
            code => Err(Error::new(code)),
        }
    }
    /// `armu_sysreg_write`: what an `msr` to the system register `enc` does.
    pub fn sysreg_write(&mut self, enc: u32, value: u64) -> Result<(), Error> {
        // SAFETY: The CPU is live and exclusively borrowed.
        Error::check(unsafe { crate::api::armu_sysreg_write(self.0, enc, value) })
    }
    /// The address of the C object, for the functions of [`crate::ffi`]: what a [`MemHookFn`](crate::MemHookFn) is called with.
    pub fn as_raw(&self) -> *mut RawCpu {
        self.0
    }
    /// The cpu as two halves: one runs it, the other stops that run from any thread.
    pub fn split(&mut self) -> (CpuRunner<'_>, StopHandle<'_>) {
        let (st, cx, gate) = self.parts();
        (CpuRunner { st, cx, gate }, StopHandle(gate.shared()))
    }
}
impl Drop for Cpu<'_> {
    fn drop(&mut self) {
        // SAFETY: The CPU has no remaining borrows and its engine is still alive.
        unsafe { cpu_free(self.0) }
    }
}

// For the tests of this repository (__private): the parts of a cpu, as the core's own code takes them. Not a method of Cpu: the public
// type offers nothing that hands out the way into a run.
#[doc(hidden)]
pub fn cpu_parts<'a>(cpu: &'a mut Cpu<'_>) -> (Regs<'a>, &'a mut Ctx, Gate<'a>) {
    cpu.parts()
}

/// The half of a [`Cpu::split`] that runs the cpu and holds its registers.
pub struct CpuRunner<'a> {
    st: Regs<'a>,
    cx: &'a mut Ctx,
    gate: Gate<'a>,
}
impl CpuRunner<'_> {
    /// The registers, as [`Cpu::state`].
    pub fn state(&mut self) -> &mut CpuState {
        self.st.get()
    }
    /// A run, as [`Cpu::run`].
    pub fn run(&mut self, budget: u64, flags: RunFlags) -> Result<Event, Error> {
        crate::run::cpu_run(&mut self.st, self.cx, self.gate, budget, flags.bits()).map_err(Error::new).and_then(|raw| crate::safe::event(&raw))
    }
}
// SAFETY: The registers and the run's part go where the runner goes, as with the Cpu they are borrowed from; the gate is Send.
unsafe impl Send for CpuRunner<'_> {}

/// The half of a [`Cpu::split`] that any thread may hold: it stops a run of the cpu.
#[derive(Clone, Copy)]
pub struct StopHandle<'a>(pub(super) &'a CpuShared);
impl StopHandle<'_> {
    /// `armu_cpu_request_stop`: the run in progress, or else the next one, ends at its next check point with `ARMU_YIELD_STOP_REQUEST`.
    pub fn request_stop(&self) {
        self.0.request_stop();
    }
}
