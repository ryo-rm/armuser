// One armuser engine with one cpu, reached through the C API of include/armuser/cpu.h and mem.h. The unsafe calls into the core are confined here.
use armuser_core::ffi::RawConfig as Config;
use armuser_core::ffi::RawEvent as Event;
use armuser_core::ffi::{self, RawMemHookFn};
use armuser_core::ffi::{RawCpu, RawEngine, ARMU_OK};
use armuser_core::CpuState;
use core::ffi::c_void;
use core::ptr::null_mut;

pub struct Machine {
    eng: *mut RawEngine,
    cpu: *mut RawCpu,
    st: *mut CpuState,
}

impl Machine {
    pub fn new() -> Result<Machine, i32> {
        let cfg = Config::default();
        let mut eng: *mut RawEngine = null_mut();
        let mut cpu: *mut RawCpu = null_mut();
        unsafe {
            let r = ffi::armu_engine_new(&cfg, &mut eng);
            if r != ARMU_OK {
                return Err(r);
            }
            let r = ffi::armu_cpu_new(eng, &mut cpu);
            if r != ARMU_OK {
                ffi::armu_engine_free(eng);
                return Err(r);
            }
            Ok(Machine { eng, cpu, st: ffi::armu_cpu_state_ptr(cpu) })
        }
    }
    // user must stay valid for as long as the machine lives.
    pub fn set_hook(&self, f: RawMemHookFn, user: *mut c_void) -> i32 {
        unsafe { ffi::armu_mem_set_hook(self.eng, Some(f), user) }
    }
    // The closures must not call back into the embedder: the state is the core's, and a run may be in progress below a memory hook.
    pub fn state<R>(&self, f: impl FnOnce(&CpuState) -> R) -> R {
        unsafe { f(&*self.st) }
    }
    pub fn state_mut<R>(&self, f: impl FnOnce(&mut CpuState) -> R) -> R {
        unsafe { f(&mut *self.st) }
    }
    pub fn pc(&self) -> u64 {
        self.state(|s| s.pc)
    }
    pub fn run(&self, budget: u64, flags: u32) -> Result<Event, i32> {
        let mut ev = Event::default();
        let r = unsafe { ffi::armu_cpu_run(self.cpu, budget, flags, &mut ev) };
        if r == ARMU_OK {
            Ok(ev)
        } else {
            Err(r)
        }
    }
    pub fn request_stop(&self) {
        unsafe { ffi::armu_cpu_request_stop(self.cpu) }
    }
    pub fn clear_exclusive(&self) {
        unsafe { ffi::armu_cpu_clear_exclusive(self.cpu) }
    }
    pub fn set_breakpoints(&self, addrs: &[u64]) -> i32 {
        unsafe { ffi::armu_engine_set_breakpoints(self.eng, addrs.as_ptr(), addrs.len()) }
    }
    pub fn sysreg_read(&self, enc: u32) -> Option<u64> {
        let mut v = 0u64;
        (unsafe { ffi::armu_sysreg_read(self.cpu, enc, &mut v) } == ARMU_OK).then_some(v)
    }
    pub fn sysreg_write(&self, enc: u32, v: u64) -> bool {
        unsafe { ffi::armu_sysreg_write(self.cpu, enc, v) == ARMU_OK }
    }
    // host null = memory of the engine; otherwise the caller of uc_mem_map_ptr keeps it valid.
    pub fn map(&self, addr: u64, size: u64, prot: u32, host: *mut c_void) -> i32 {
        unsafe { ffi::armu_mem_map(self.eng, addr, size, prot, host) }
    }
    pub fn unmap(&self, addr: u64, size: u64) -> i32 {
        unsafe { ffi::armu_mem_unmap(self.eng, addr, size) }
    }
    pub fn protect(&self, addr: u64, size: u64, prot: u32) -> i32 {
        unsafe { ffi::armu_mem_protect(self.eng, addr, size, prot) }
    }
    pub fn read(&self, addr: u64, buf: &mut [u8]) -> i32 {
        unsafe { ffi::armu_mem_read(self.eng, addr, buf.as_mut_ptr() as *mut c_void, buf.len()) }
    }
    pub fn write(&self, addr: u64, buf: &[u8]) -> i32 {
        unsafe { ffi::armu_mem_write(self.eng, addr, buf.as_ptr() as *const c_void, buf.len()) }
    }
    pub fn invalidate(&self, addr: u64, size: u64) {
        unsafe { ffi::armu_code_invalidate(self.eng, addr, size) };
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        unsafe {
            ffi::armu_cpu_free(self.cpu);
            ffi::armu_engine_free(self.eng);
        }
    }
}
