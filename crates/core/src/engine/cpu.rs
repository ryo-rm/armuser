use super::*;

// ---- cpus ----

// The part of a cpu other threads reach: all atomic.
pub struct CpuShared {
    // ATTN_* bits: raised by other threads, polled by the run loop at block boundaries. Private, and lowered by nothing but a check
    // point of the cpu (Pin::checkpoint, which takes the cursor in the same call) and the answer to a stop request (Pin::take_stop,
    // which leaves the other bits): ATTN_CODE is what keeps a run from starting in a decoded page that was retired while the cpu
    // did not run (Pin::new), so code that could clear it could send a cpu into freed memory
    // (tests/compile_fail/src/bin/attn_cleared.rs).
    pub(super) attn: AtomicU32,
    pub(super) running: AtomicU32, // 1 while the cpu runs, or the calls of cpu.h that hold it; with shared memory sync::HELD while Held holds it
    pub(super) seen: AtomicU64,    // the layout generation this cpu loaded at its last block boundary; read by a change that waits
    pub(super) passed: AtomicU64,  // the epoch of retired pages this cpu passed last; written and read under mu
}
impl CpuShared {
    pub fn running(&self) -> bool {
        self.running.load(SeqCst) != 0
    }
    pub fn seen(&self) -> u64 {
        self.seen.load(SeqCst)
    }
    // armu_cpu_request_stop: from any thread.
    pub fn request_stop(&self) {
        self.attn.fetch_or(ATTN_STOP, Release);
    }
    // Other threads tell the cpu of something its next check point must see: bits of ATTN_*. SeqCst: a cpu that starts a run takes
    // over the page its last run ended in only if it does not see ATTN_CODE, having claimed `running` first; a collection reads
    // `running` after this (Pin::new).
    pub(crate) fn raise(&self, bits: u32) {
        self.attn.fetch_or(bits, SeqCst);
    }
}

// What a cpu keeps from one run to the next, so that a run that follows another at once (after a host call, a system call) does not
// start from nothing. Only the holder of the running flag reaches it (the Pin and the Cursor made from its Running), and no safe code outside this crate holds it:
// what is in it is what a run of this cpu put there.
pub struct Kept {
    pub(crate) near: Remembered, // the pages of the page map the cpu remembers (vmem.rs, Near)
    #[cfg(feature = "aot")]
    jit: crate::jit::ContextCache,
    #[cfg(target_arch = "wasm32")]
    pub(super) mapped: Mapped,
    pub(super) code: KeptCode, // the decoded page the cursor of its run loop is in
}
impl Kept {
    // Of a cpu that has not run.
    pub(super) const fn empty() -> Self {
        Self {
            #[cfg(feature = "aot")]
            jit: crate::jit::ContextCache::EMPTY,
            near: Remembered::NONE,
            #[cfg(target_arch = "wasm32")]
            mapped: Mapped::empty(),
            code: KeptCode { page: null_mut(), base: 0, gen: 0 },
        }
    }
}

// The decoded page the cursor of a cpu's run loop is in (null: none) and the guest address of its first word, with the generation of
// the layout the cpu's pin holds. The cursor's page lives here and not in the run, so that the end of a run has nothing to write and
// the next run finds the page its cursor was in. While the cpu runs the page is one its cursor keeps (Cursor::enter, Pin::checkpoint).
// While it does not run this is a note, not a hold: nothing keeps a page for such a cpu, and Pin::new decides, under the rule written
// there, whether the note is a page again.
#[derive(Clone, Copy)]
pub(super) struct KeptCode {
    pub(super) page: *mut PageBox,
    pub(super) base: u64,
    pub(super) gen: u64,
}

/// The C object behind a [`Cpu`] (`armu_cpu`): the functions of [`crate::ffi`] take its address, and a memory hook is called with it.
// armu_cpu. The state is the first field: armu_cpu_state_ptr is the handle itself. No reference to the whole is ever made: the thread that runs the cpu
// borrows st and cx, the holder of the running flag borrows kept, any thread borrows sh, and the links are the engine's, under mu.
#[repr(C, align(64))]
pub struct RawCpu {
    #[cfg(not(feature = "aarch32"))]
    pub(super) st: CpuState,
    #[cfg(feature = "aarch32")]
    pub(super) st: a32::Bank,
    pub(super) sh: CpuShared,
    pub(super) cx: Ctx,
    pub(super) kept: Kept,
    pub(super) eng: *const RawEngine,
    pub(super) next: *mut RawCpu, // the engine's cpu list
    pub(super) prev: *mut RawCpu,
    pub(super) raw: *mut c_void, // what the allocator returned
}
const _: () = assert!(core::mem::offset_of!(RawCpu, st) == 0);

// The way into a run of one cpu: the shared part with the engine it belongs to.
#[derive(Clone, Copy)]
pub struct Gate<'a> {
    cpu: *mut RawCpu,
    sh: &'a CpuShared,
    kept: *mut Kept, // of the same cpu, live for 'a
    eng: &'a RawEngine,
}
impl<'a> Gate<'a> {
    pub fn engine(&self) -> &'a RawEngine {
        self.eng
    }
    pub fn shared(&self) -> &'a CpuShared {
        self.sh
    }
    // The handle, for the hook callback.
    pub fn handle(&self) -> *mut RawCpu {
        self.cpu
    }
    // running.compare_exchange(0, 1): None when the cpu already runs, or, with shared memory, is held (Held), which refuses a run.
    pub fn enter(&self) -> Option<Running<'a>> {
        #[cfg(armuser_jit_trace)]
        let t = trace::Hold::new();
        self.sh.running.compare_exchange(0, 1, SeqCst, Relaxed).ok()?;
        #[cfg(armuser_jit_trace)]
        t.put(trace::RUN, &[trace::id(self.eng), trace::id(&self.sh.running)]);
        Some(Running { sh: self.sh, kept: self.kept, eng: self.eng })
    }
    // As enter, for the calls of cpu.h that hold the cpu for their length (api.rs): None only when the cpu runs. With shared memory a hold of
    // the cpu (Held) is waited out (sync.rs, claim_after_hold), so that such a call does what cpu.h says of a cpu that does not run.
    #[cfg(all(feature = "aot", armuser_shared_memory))]
    pub fn enter_call(&self) -> Option<Running<'a>> {
        let mut run = None;
        sync::claim_after_hold(
            || {
                run = self.enter();
                run.is_some()
            },
            || self.sh.running.load(SeqCst),
        );
        run
    }
    #[cfg(not(all(feature = "aot", armuser_shared_memory)))]
    #[inline(always)]
    pub fn enter_call(&self) -> Option<Running<'a>> {
        self.enter()
    }
}

// SAFETY: A gate may go to another thread: it holds shared references to atomics and to the engine (which is Sync), a raw pointer that is only
// handed to the hook callback as the cpu's handle, and the pointer to what the cpu keeps, which only the Running that `enter` makes
// follows. Its one action, `enter`, is a compare-exchange.
unsafe impl Send for Gate<'_> {}

// The cpu runs, from the compare-exchange on its running flag until this is dropped.
pub struct Running<'a> {
    pub(super) sh: &'a CpuShared,
    pub(super) kept: *mut Kept,
    pub(super) eng: &'a RawEngine,
}
#[cfg(feature = "aot")]
impl Running<'_> {
    pub(crate) fn pin_with_context(&mut self) -> ((Pin<'_>, Cursor<'_>, u32), &mut crate::jit::ContextCache) {
        // SAFETY: The running claim owns all three disjoint parts of Kept. Pin accesses near, Cursor accesses code.
        let cache = unsafe { &mut (*self.kept).jit };
        (Pin::new(self), cache)
    }
}
impl Drop for Running<'_> {
    fn drop(&mut self) {
        #[cfg(armuser_jit_trace)]
        {
            let t = trace::Hold::new();
            self.sh.running.store(0, SeqCst);
            t.put(trace::END, &[trace::id(self.eng), trace::id(&self.sh.running)]);
        }
        #[cfg(not(armuser_jit_trace))]
        self.sh.running.store(0, SeqCst);
        // The run may have been the last thing that kept a retired page. SeqCst after the store above: a retirement either is counted here
        // or finds this cpu stopped.
        if self.eng.nretired.load(SeqCst) != 0 {
            self.eng.collect_retired();
        } else {
            #[cfg(armuser_jit_trace)]
            trace::put(trace::END_IDLE, &[trace::id(self.eng)]);
        }
    }
}

// The registers of a cpu for the thread that may run it, held by pointer: no reference to them lives between two calls of a method, so that the
// memory hook may read them through the cpu's handle while a run is inside an access, and the run holds no `&mut CpuState` that the read would
// alias. A run with a hook works on a copy and sets the registers from it before each instruction that may call the hook (cpu_run_entered).
pub struct Regs<'a> {
    pub(super) st: *mut CpuState, // of a cpu this thread may run, live for 'a
    _p: PhantomData<&'a mut CpuState>,
}
impl Regs<'_> {
    #[inline(always)]
    pub fn get(&mut self) -> &mut CpuState {
        // SAFETY: Regs exclusively lends this live register bank for the borrow.
        unsafe { &mut *self.st }
    }
    // A copy of the registers. Every bit pattern of a CpuState is a value: integers only.
    #[inline(always)]
    pub fn copy(&mut self) -> CpuState {
        // SAFETY: The run owns the bank and every CpuState bit pattern is valid.
        unsafe { self.st.read() }
    }
    // The registers := st, but for reserved, which a run checks is zero and never writes. st cannot be borrowed from these registers, which
    // `get` alone hands out, under the exclusive borrow of self; ptr::copy does not rely on that. Out of line: the run loop calls it from
    // every instruction that gets the memory side, and a copy inlined at each would grow the loop.
    #[inline(never)]
    pub fn set(&mut self, st: &CpuState) {
        const N: usize = core::mem::offset_of!(CpuState, reserved);
        // SAFETY: The run owns the destination. N is the common prefix ending before reserved.
        unsafe { core::ptr::copy(core::ptr::from_ref(st).cast::<u8>(), self.st.cast::<u8>(), N) }
    }
}
// For the core and the crates of this repository: no part of the API.
#[doc(hidden)]
impl RawCpu {
    /// # Safety
    /// The parts of a cpu for the thread that may run it: c is a live handle, and no other thread runs it or touches its state meanwhile (cpu.h).
    pub unsafe fn parts<'a>(c: *mut RawCpu) -> (Regs<'a>, &'a mut Ctx, Gate<'a>) {
        // SAFETY: The exclusive runner borrows disjoint registers and context. Gate only borrows shared state.
        unsafe { (Regs { st: (&raw mut (*c).st).cast(), _p: PhantomData }, &mut (*c).cx, RawCpu::gate(c)) }
    }
    /// # Safety
    /// The way into a run, made from the shared part alone: no reference to the registers or the run's part exists yet, so a caller may find the cpu
    /// already running (ARMU_ERR_BUSY) without having aliased the running thread's `&mut`. c is a live handle.
    pub unsafe fn gate<'a>(c: *mut RawCpu) -> Gate<'a> {
        // SAFETY: The handle and engine are live. No exclusive register or context borrow is created.
        unsafe { Gate { cpu: c, sh: &(*c).sh, kept: &raw mut (*c).kept, eng: &*(*c).eng } }
    }
    /// # Safety
    /// The part any thread may use: c is a live handle.
    pub unsafe fn shared<'a>(c: *const RawCpu) -> &'a CpuShared {
        // SAFETY: The live CPU keeps this atomic subobject for the handle lifetime.
        unsafe { &(*c).sh }
    }
    /// # Safety
    /// The registers alone: c is a live A64 handle that does not run.
    pub unsafe fn state<'a>(c: *mut RawCpu) -> &'a mut CpuState {
        // SAFETY: The caller owns the stopped A64 register bank.
        unsafe { &mut *Self::state_ptr(c) }
    }
    /// # Safety
    /// armu_cpu_clear_exclusive: c is a live handle that does not run.
    pub unsafe fn clear_monitor(c: *mut RawCpu) {
        // SAFETY: The stopped CPU is exclusive to the caller.
        unsafe {
            (*c).cx.mon_ok = false;
        }
    }
    /// # Safety
    /// A copy of the name of the last fault: c is a live handle that does not run (the run writes the text).
    pub unsafe fn text(c: *const RawCpu) -> [u8; 128] {
        // SAFETY: The caller keeps the context stopped for the copy.
        unsafe { (&raw const (*c).cx.text).read() }
    }
    /// # Safety
    /// The CPU and engine must be live. A null result identifies the ARM bank.
    pub unsafe fn state_ptr(c: *mut RawCpu) -> *mut CpuState {
        // SAFETY: Both handles are live and the architecture is immutable.
        unsafe {
            #[cfg(feature = "aarch32")]
            if (*(*c).eng).aarch32 {
                return null_mut();
            }
            (&raw mut (*c).st).cast()
        }
    }
    /// # Safety
    /// The feature set of the cpu's engine.
    /// The CPU and its engine must remain live for the read.
    pub unsafe fn features(c: *const RawCpu) -> u64 {
        // SAFETY: The caller keeps the CPU and its engine alive.
        unsafe { (*(*c).eng).features }
    }
}

// For the harnesses of the Kani verifier: the shared part of a cpu that is on no engine's list, and the way into a run of it. The harnesses run one
// thread, so nothing waits for such a cpu; they avoid cpu_new, whose alignment of the allocation the verifier's solver is slow on.
#[cfg(kani)]
impl CpuShared {
    pub fn model() -> CpuShared {
        CpuShared { attn: AtomicU32::new(0), running: AtomicU32::new(0), seen: AtomicU64::new(0), passed: AtomicU64::new(0) }
    }
}
#[cfg(kani)]
impl<'a> Gate<'a> {
    pub fn model(sh: &'a CpuShared, eng: &'a RawEngine) -> Gate<'a> {
        extern crate std;
        let kept = std::boxed::Box::leak(std::boxed::Box::new(Kept::empty()));
        Gate { cpu: null_mut(), sh, kept, eng }
    }
}
