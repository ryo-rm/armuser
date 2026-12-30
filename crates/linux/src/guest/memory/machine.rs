use super::*;
// An engine over one guest memory as its direct region, with the cpus of its threads, which it owns and frees; its owner keeps the memory longer.
pub struct Machine {
    core: Core,
    extra: Vec<Core>,                // the cpus of new_cpu that free_cpu has not taken back
    pub(crate) jit: crate::jit::Tie, // the run whose counters of compiled code get those of the engine when it goes (jit.rs)
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum LayoutMode {
    Direct,
    Paged,
}
impl Machine {
    // hostcall_region_size is armu_linux_config.hostcall_region_size: the region lies where the lazy areas end, so no page of the memory is in it.
    // Err is the ARMU_ERR_* code.
    pub fn new(
        mem: &mut GuestMem,
        code_chunk_insns: u32,
        hostcall_region_size: u64,
        #[cfg(feature = "aarch32")] original: Option<&GuestMem>,
    ) -> Result<Machine, i32> {
        let paged = if mem.paged() { LayoutMode::Paged } else { LayoutMode::Direct };
        let machine = crate::arm_only!(
            Self::build(mem, (code_chunk_insns, hostcall_region_size), paged, original),
            Self::build(mem, (code_chunk_insns, hostcall_region_size), paged)
        )?;
        mem.attach(machine.core.engine());
        Ok(machine)
    }
    // Safety: the engine has just been created for mem, which owns all the backing until the machine drops.
    #[allow(unsafe_code)]
    unsafe fn map_initial(mem: &mut GuestMem, eng: *mut RawEngine) -> i32 {
        use armuser_core::ffi::{ARMU_FRAMES_CLEAN_BIT, ARMU_OK, ARMU_PROT_R, ARMU_PROT_W, ARMU_PROT_X};
        let mut r = ARMU_OK;
        // With first touches recorded the pages go on the page map one by one when they are touched (GuestMem::expose), so there is no direct region.
        // A memory of frames has a frame region in its place: the table is the memory's and lives longer than the engine.
        if let Some(fr) = mem.frames.as_ref() {
            r = armuser_core::ffi::armu_mem_map_frames(
                eng,
                mem.lo,
                mem.size,
                fr.table.as_ptr().cast(),
                ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X | ARMU_FRAMES_CLEAN_BIT,
            );
        } else if !mem.recording() && mem.pieced() && mem.size <= u64::from(u32::MAX) {
            let pages = host_index(mem.size) / PAGE_BYTES;
            if mem.piece_frames.is_none() {
                mem.piece_frames = PieceTable::new(pages);
            }
            if let Some(table) = &mem.piece_frames {
                r = armuser_core::__private::map_fixed_frames(eng, mem.lo, mem.size, table.frames());
                if r == armuser_core::ffi::ARMU_ERR_NOMEM {
                    mem.piece_frames = None;
                    r = ARMU_OK;
                }
            }
        } else if !mem.recording() && !mem.pieced() {
            r = armuser_core::ffi::armu_mem_map_direct(
                eng,
                mem.lo,
                mem.size,
                mem.host.cast::<core::ffi::c_void>(),
                ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X,
            );
        }
        r
    }
    #[allow(unsafe_code)]
    pub(super) fn build(
        mem: &mut GuestMem,
        (code_chunk_insns, hostcall_region_size): (u32, u64),
        layout: LayoutMode,
        #[cfg(feature = "aarch32")] original: Option<&GuestMem>,
    ) -> Result<Machine, i32> {
        use armuser_core::ffi::RawConfig;
        let mut eng: *mut armuser_core::ffi::RawEngine = core::ptr::null_mut();
        let mut cpu: *mut armuser_core::ffi::RawCpu = core::ptr::null_mut();
        let mut cc = RawConfig::default();
        cc.code_chunk_insns = code_chunk_insns;
        // SAFETY: each successful creation initializes the next input. The engine owns the CPU
        // and is freed on every failure before the backing can be dropped.
        unsafe {
            let mut r = crate::arm_only!(original.unwrap_or(mem).create_engine(&cc, &mut eng), armuser_core::ffi::armu_engine_new(&cc, &mut eng));
            if r == ARMU_OK && layout == LayoutMode::Direct {
                r = Self::map_initial(mem, eng);
            }
            if r == ARMU_OK && hostcall_region_size != 0 {
                let lo = crate::arm_only!(if original.unwrap_or(mem).is_arm() { crate::a32::HOSTCALL_LO } else { LAZY_HI }, LAZY_HI);
                r = armuser_core::ffi::armu_engine_set_hostcall_region(eng, lo, hostcall_region_size);
            }
            if r == ARMU_OK {
                r = armuser_core::ffi::armu_cpu_new(eng, &mut cpu);
            }
            if r != ARMU_OK {
                if !eng.is_null() {
                    armuser_core::ffi::armu_engine_free(eng);
                }
                return Err(r);
            }
            Ok(Machine { core: Core::new(eng, cpu, armuser_core::ffi::armu_cpu_state_ptr(cpu)), extra: Vec::new(), jit: crate::jit::Tie::NONE })
        }
    }
    // One more cpu on the engine, for a thread: zeroed registers, the same memory and decoded code. Err is the ARMU_ERR_* code.
    #[allow(unsafe_code)]
    pub fn new_cpu(&mut self) -> Result<Core, i32> {
        let mut cpu: *mut armuser_core::ffi::RawCpu = core::ptr::null_mut();
        // SAFETY: self owns the engine. Only a successful creation supplies a CPU and register file.
        unsafe {
            let r = armuser_core::ffi::armu_cpu_new(self.core.eng, &mut cpu);
            if r != armuser_core::ffi::ARMU_OK {
                return Err(r);
            }
            let core = Core::new(self.core.eng, cpu, armuser_core::ffi::armu_cpu_state_ptr(cpu));
            self.extra.push(core);
            Ok(core)
        }
    }
    // Frees a cpu of new_cpu. The first cpu stays until the machine goes, and a cpu this machine did not make is left alone.
    #[allow(unsafe_code)]
    pub fn free_cpu(&mut self, core: Core) {
        if let Some(at) = self.extra.iter().position(|c| c.same(&core)) {
            self.extra.swap_remove(at);
            unsafe { armuser_core::ffi::armu_cpu_free(core.cpu) };
        }
    }
    pub fn core(&self) -> Core {
        self.core
    }
    // The handles a C caller reads from armu_linux.
    pub fn handles(&self) -> (*mut armuser_core::ffi::RawEngine, *mut armuser_core::ffi::RawCpu, *mut armuser_core::CpuState) {
        (self.core.eng, self.core.cpu, self.core.st)
    }
}

impl crate::Proc {
    // Mapping calls run with workers quiescent. A direct or fixed frame region lives
    // as long as its engine. Build the replacement before detaching any thread.
    pub(crate) fn use_page_map(&mut self) -> Result<(), i32> {
        if self.mem.paged() {
            return Ok(());
        }
        let size = self.h.state().hostcall_region_size.get();
        let mut machine = crate::arm_only!(
            Machine::build(&mut self.mem, (self.code_chunk_insns, size), LayoutMode::Paged, None),
            Machine::build(&mut self.mem, (self.code_chunk_insns, size), LayoutMode::Paged)
        )?;
        let mut cores = vec![crate::jit::made(&mut machine, self.h.state())?.core()];
        for _ in 0..self.rest.len() {
            cores.push(machine.new_cpu()?);
        }
        if let Err(added) = self.mem.page_block(machine.core().engine(), &self.maps) {
            drop(machine);
            self.mem.discard_pieces(added);
            return Err(crate::ARMU_ERR_NOMEM);
        }
        self.maps.clear();
        for (t, cpu) in self.each_thread_mut().zip(cores) {
            cpu.copy_registers(&t.core);
            t.core = cpu;
        }
        self.core = self.th.core;
        self.machine = machine;
        self.mem.share_engine_gone();
        self.mem.attach(self.core.engine());
        Ok(())
    }
}

impl Drop for Machine {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        unsafe {
            for c in self.extra.drain(..) {
                armuser_core::ffi::armu_cpu_free(c.cpu);
            }
            armuser_core::ffi::armu_cpu_free(self.core.cpu);
            armuser_core::ffi::armu_engine_free(crate::jit::gone(self.core.eng, self.jit));
        }
    }
}

pub fn strerror(code: i32) -> String {
    let p = armuser_core::ffi::armu_strerror(code);
    #[allow(unsafe_code)]
    unsafe {
        core::ffi::CStr::from_ptr(p.cast::<core::ffi::c_char>()).to_string_lossy().into_owned()
    }
}
