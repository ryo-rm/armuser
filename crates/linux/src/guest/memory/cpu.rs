// The core engine, one cpu and its register file, behind safe methods. eng, cpu and st come from armu_engine_new, armu_cpu_new and armu_cpu_state_ptr and stay
// valid until the owner frees them.
// A cpu that a worker of the board runs (board.rs, armu_linux_worker_run). The board gives it to one worker at a time and asks it to stop only while
// that worker has it; the process frees it only after the board has stopped every worker (ArmuLinux::exit, workers.rs).
#[derive(Clone, Copy)]
pub(crate) struct Lent(*mut armuser_core::ffi::RawCpu);

// SAFETY: cpu.h lets any thread run a cpu, one thread at a time, and any thread ask it to stop; the board hands the cpu to one worker at a time.
#[allow(unsafe_code)]
unsafe impl Send for Lent {}

impl crate::board::Cpu for Lent {
    #[allow(unsafe_code)]
    fn run(&self, budget: u64) -> crate::board::Ended {
        let mut ev = armuser_core::ffi::RawEvent::default();
        // SAFETY: a live cpu of the run (Lent), which the board lets this thread alone run.
        let r = unsafe { armuser_core::ffi::armu_cpu_run(self.0, budget, 0, &mut ev) };
        crate::board::Ended::of(r, &ev)
    }
    #[allow(unsafe_code)]
    fn request_stop(&self) {
        // SAFETY: a live cpu of the run (Lent); the call may come from any thread (cpu.h).
        unsafe { armuser_core::ffi::armu_cpu_request_stop(self.0) };
    }
}

#[derive(Clone, Copy)]
pub struct Core {
    pub(super) eng: *mut armuser_core::ffi::RawEngine,
    pub(in crate::guest) cpu: *mut armuser_core::ffi::RawCpu,
    pub(super) st: *mut armuser_core::CpuState,
}

pub(crate) enum Budget {
    Exact(u64),
    Approximate(u64),
}

impl Core {
    /// # Safety
    /// The engine owns this CPU and its register file. All copies expire before the owner frees them.
    #[allow(unsafe_code)]
    pub unsafe fn new(eng: *mut armuser_core::ffi::RawEngine, cpu: *mut armuser_core::ffi::RawCpu, st: *mut armuser_core::CpuState) -> Core {
        Core { eng, cpu, st }
    }
    // AT_HWCAP and AT_HWCAP2 for the features of the engine: armu_engine_hwcaps, the one source of them.
    #[allow(unsafe_code)]
    pub fn hwcaps(&self) -> (u64, u64) {
        let mut words = [0u64; 2];
        unsafe { armuser_core::ffi::armu_engine_hwcaps(self.eng, words.as_mut_ptr(), words.len()) };
        (words[0], words[1])
    }
    // The loader's write access to the engine's memory.
    #[allow(unsafe_code)]
    pub fn elf_mem(&self) -> armuser_elf::EngineMem {
        unsafe { armuser_elf::EngineMem::new(self.eng) }
    }
    // The register file itself, for the embedder that answers a host call of the thread in place (linux.h, armu_linux_hostcall_state_ptr).
    pub fn state_ptr(&self) -> *mut armuser_core::CpuState {
        self.st
    }
    // The registers, to read while the cpu does not run, which is whenever the layer looks at them: between two steps.
    #[allow(unsafe_code)]
    pub fn state(&self) -> &armuser_core::CpuState {
        unsafe { &*self.st }
    }
    pub fn x(&self, i: usize) -> u64 {
        self.state().x.get(i).copied().unwrap_or(0)
    }
    #[allow(unsafe_code)]
    pub fn set_x(&self, i: usize, v: u64) {
        unsafe {
            if let Some(r) = (*self.st).x.get_mut(i) {
                *r = v;
            }
        }
    }
    pub fn pc(&self) -> u64 {
        #[cfg(feature = "aarch32")]
        if let Some(s) = self.arm() {
            return s.r[15].into();
        }
        self.state().pc
    }
    #[allow(unsafe_code)]
    pub fn set_pc(&self, v: u64) {
        unsafe { (*self.st).pc = v }
    }
    pub fn set_sp(&self, v: u64) {
        self.set_x(31, v)
    }
    // TPIDR_EL0, the thread pointer.
    #[allow(unsafe_code)]
    pub fn set_tpidr(&self, v: u64) {
        unsafe { (*self.st).tpidr_el0 = v }
    }
    // The engine of the cpu, for the memory that shows its pages on the page map of that engine.
    pub(crate) fn engine(&self) -> *mut armuser_core::ffi::RawEngine {
        self.eng
    }
    // The cpu, for a worker to run (board.rs): the stepping thread reads and writes nothing of it until the worker hands it back.
    pub(crate) fn lend(&self, _: crate::workers::Dispatch) -> Lent {
        Lent(self.cpu)
    }
    // Whether both name the same cpu.
    pub fn same(&self, other: &Core) -> bool {
        self.cpu == other.cpu
    }
    // Run for about budget instructions, or for exactly that many with ARMU_RUN_EXACT. Err is the ARMU_ERR_* code.
    #[allow(unsafe_code)]
    pub(crate) fn run_for(&self, budget: Budget) -> Result<armuser_core::ffi::RawEvent, i32> {
        let mut ev = armuser_core::ffi::RawEvent::default();
        let (budget, flags) = match budget {
            Budget::Exact(n) => (n, armuser_core::ffi::ARMU_RUN_EXACT),
            Budget::Approximate(n) => (n, 0),
        };
        // SAFETY: the scheduler grants this step exclusive use of the live CPU.
        let r = unsafe { armuser_core::ffi::armu_cpu_run(self.cpu, budget, flags, &mut ev) };
        if r == armuser_core::ffi::ARMU_OK {
            Ok(ev)
        } else {
            Err(r)
        }
    }
    #[allow(unsafe_code)]
    pub fn event_text(&self) -> String {
        let mut buf = [0u8; 128];
        unsafe { armuser_core::ffi::armu_event_text(self.cpu, buf.as_mut_ptr(), buf.len()) };
        let n = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        String::from_utf8_lossy(buf.get(..n).unwrap_or(&[])).into_owned()
    }
    #[allow(unsafe_code)]
    pub fn invalidate(&self, addr: u64, n: u64) {
        unsafe { armuser_core::ffi::armu_code_invalidate(self.eng, addr, n) };
    }
    // The bytes the engine holds for decoded code (armu_code_cache_bytes of mem.h).
    #[allow(unsafe_code)]
    pub fn code_cache_bytes(&self) -> u64 {
        unsafe { armuser_core::ffi::armu_code_cache_bytes(self.eng) }
    }
    // Forgets the exclusive monitor, as a kernel does when another thread gets the cpu.
    #[allow(unsafe_code)]
    pub fn clear_exclusive(&self) {
        unsafe { armuser_core::ffi::armu_cpu_clear_exclusive(self.cpu) };
    }
    // The register file as a new program finds it: every register zero, and no exclusive monitor.
    #[allow(unsafe_code)]
    pub fn reset(&self) {
        #[cfg(feature = "aarch32")]
        if self.st.is_null() {
            self.restore_arm(Default::default());
            return;
        }
        // SAFETY: this is the inactive AArch64 register file. All zero bits form a valid reset state.
        unsafe { core::ptr::write_bytes(self.st, 0, 1) };
        self.clear_exclusive();
    }
    // The registers a signal frame keeps: x0 to x30 and sp, pc, the flags, and the floating-point registers with their status and control.
    pub fn frame_registers(&self) -> FrameRegisters {
        let state = self.state();
        FrameRegisters { xs: state.x, pc: state.pc, pstate: state.pstate, fpsr: state.fpsr, fpcr: state.fpcr, v: state.v }
    }
    #[allow(unsafe_code)]
    pub fn set_frame_registers(&self, r: &FrameRegisters) {
        unsafe {
            (*self.st).x = r.xs;
            (*self.st).pc = r.pc;
            (*self.st).pstate = r.pstate;
            (*self.st).fpsr = r.fpsr;
            (*self.st).fpcr = r.fpcr;
            (*self.st).v = r.v;
        }
        self.clear_exclusive();
    }
    // Whether a cpu of the engine can hold the registers, as a run asks before it starts (cpu.h).
    #[allow(unsafe_code)]
    pub fn holds(&self, st: &armuser_core::CpuState) -> bool {
        let mut features = 0u64;
        let r = unsafe { armuser_core::ffi::armu_engine_features(self.eng, &mut features, 1) };
        r == armuser_core::ffi::ARMU_OK && armuser_core::__private::run::state_defined(features, st)
    }
    // Sets every register, as a run started from a core file does (resume.rs), and clears the exclusive monitor.
    #[allow(unsafe_code)]
    pub fn set_state(&self, from: &armuser_core::CpuState) {
        // SAFETY: the stopped CPU owns its destination, separate from the supplied register file.
        unsafe { core::ptr::copy_nonoverlapping(from, self.st, 1) };
        self.clear_exclusive();
    }
    // Copies the whole register file of from. The exclusive monitor is not part of it and stays clear.
    pub fn copy_registers(&self, from: &Core) {
        #[cfg(feature = "aarch32")]
        if let Some(s) = from.arm() {
            self.restore_arm(s);
            return;
        }
        if self.st == from.st {
            self.clear_exclusive()
        } else {
            self.set_state(from.state())
        }
    }
}

pub struct FrameRegisters {
    pub xs: [u64; 32], // xs[31] is sp
    pub pc: u64,
    pub pstate: u32,
    pub fpsr: u32,
    pub fpcr: u32,
    pub v: [[u8; 16]; 32],
}
