use super::*;

pub(crate) fn select_features(word: u64) -> Result<u64, i32> {
    crate::features::select(word).map_err(|unknown| if unknown { ARMU_ERR_UNIMPL } else { ARMU_ERR_ARG })
}

impl RawEngine {
    pub(crate) fn caps(&self) -> Hwcaps {
        #[cfg(feature = "aarch32")]
        if self.aarch32 {
            let (hwcap, hwcap2) = crate::features::arm::hwcaps(self.arm_features);
            return Hwcaps { hwcap, hwcap2 };
        }
        // HWCAP_CPUID: EL0 can read the ID registers.
        let (hwcap, hwcap2) = crate::features::hwcaps(self.features());
        Hwcaps { hwcap: hwcap | (1 << 11), hwcap2 }
    }
}

// ---- the safe API: owning handles for Rust callers. The C functions of api.rs are the same calls on raw handles, and the headers hold the contract ----

/// The configuration of a new engine; [`Config::default`] is the defaults. It holds no pointer, so it cannot be made wrong in a way that is undefined.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// The instructions of a chunk of decoded code: 32, 64, 128, 256, 512, or 1024 (or 0) for whole pages.
    pub code_chunk_insns: u32,
    /// The feature set of the engine, a union of [`feature_mask`](crate::feature_mask) values; `None` is every feature the core reports.
    pub features: Option<Features>,
}
/// An engine: one guest address space, its decoded code and its feature set, shared by the cpus made from it (`armu_engine`).
pub struct Engine(pub(super) *mut RawEngine);
// SAFETY: Engine owns the allocation and RawEngine can cross threads.
unsafe impl Send for Engine {}
// SAFETY: Shared operations use only the synchronized RawEngine interface.
unsafe impl Sync for Engine {}
impl Engine {
    /// An engine with every feature the core reports and decoded code in whole pages, or `ARMU_ERR_NOMEM` when the allocator refuses.
    pub fn new() -> Result<Engine, Error> {
        Engine::with_config(&Config::default())
    }
    /// `armu_engine_new`: an engine for the configuration, or its `ARMU_ERR_*` code.
    pub fn with_config(config: &Config) -> Result<Engine, Error> {
        let geo = Geo::new(config.code_chunk_insns).ok_or(Error::new(ARMU_ERR_ARG))?;
        let features = match &config.features {
            Some(f) => Some(select_features(f.words().first().copied().unwrap_or_default()).map_err(Error::new)?),
            None => None,
        };
        let e = configured_engine(features, geo);
        if e.is_null() {
            Err(Error::new(ARMU_ERR_NOMEM))
        } else {
            Ok(Engine(e))
        }
    }
    /// `armu_cpu_new`: a new cpu (a guest thread), or `ARMU_ERR_NOMEM` when the allocator refuses. It borrows the engine, so the engine outlives it.
    pub fn new_cpu(&self) -> Result<Cpu<'_>, Error> {
        #[cfg(feature = "aarch32")]
        if self.raw().aarch32 {
            return Err(Error::new(ARMU_ERR_ARG));
        }
        let c = cpu_new(self.raw());
        if c.is_null() {
            Err(Error::new(ARMU_ERR_NOMEM))
        } else {
            Ok(Cpu(c, PhantomData))
        }
    }
    /// The address of the C object, for the functions of [`crate::ffi`]. It is valid while the engine is.
    pub fn as_raw(&self) -> *mut RawEngine {
        self.0
    }
    // The engine as the core's own code takes it.
    #[doc(hidden)]
    pub fn raw(&self) -> &RawEngine {
        // SAFETY: The handle owns a non-null engine until drop.
        unsafe { &*self.0 }
    }
    /// `armu_engine_features`: the feature set of the engine, a union of [`feature_mask`](crate::feature_mask) values.
    pub fn features(&self) -> Features {
        Features::of(self.raw().features())
    }
    /// `armu_engine_hwcaps`: the `AT_HWCAP` and `AT_HWCAP2` bits of Linux arm64 for the engine's features.
    pub fn hwcaps(&self) -> Hwcaps {
        self.raw().caps()
    }
    /// `armu_engine_set_hostcall_region`: a fetch from `[lo, lo + size)` ends the run with `ARMU_EV_HOSTCALL`.
    /// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
    pub fn set_hostcall_region(&self, lo: u64, size: u64) -> Result<(), Error> {
        Error::check(crate::memory::set_hostcall_region(self.raw(), lo, size))
    }
    /// `armu_engine_set_breakpoints`: a run ends with `ARMU_EV_BREAKPOINT` before it executes the instruction at one of the addresses.
    pub fn set_breakpoints(&self, addrs: &[u64]) -> Result<(), Error> {
        Error::check(crate::memory::set_breakpoints(self.raw(), addrs))
    }
    /// `armu_mem_map_direct` with zeroed memory that the engine allocates and keeps: the direct region `[lo, lo + size)`. Each call allocates
    /// new memory, so the region cannot grow through this method: a second call is `ARMU_ERR_ARG`.
    /// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
    pub fn map_direct(&self, lo: u64, size: u64, prot: Prot) -> Result<(), Error> {
        Error::check(crate::memory::map_direct(self.raw(), lo, size, prot.bits()))
    }
    /// `armu_mem_map_frames` on a [`FrameTable`]: the frame region `[lo, lo + 4096 * table.pages())`, whose pages get their memory one
    /// by one. The region lasts as long as the engine, so the engine is returned in a form that borrows the table; on an `ARMU_ERR_*`
    /// code the engine comes back unchanged.
    /// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
    pub fn map_frames(self, lo: u64, table: &FrameTable, prot: Prot) -> Result<EngineWithFrames<'_>, (Engine, Error)> {
        let size = length(table.n).saturating_mul(PAGE);
        // SAFETY: The table and its frames are valid until the table is dropped, which the borrow puts after the engine; a frame leaves the
        // table only through `&mut FrameTable`, which the borrow rules out while the engine exists.
        match crate::memory::frames(self.raw(), lo, size, unsafe { Frames::from_raw(table.words.cast(), table.n) }, prot.bits()) {
            ARMU_OK => Ok(EngineWithFrames(self, PhantomData)),
            code => Err((self, Error::new(code))),
        }
    }
    /// `armu_mem_region_set_exec`: makes pages of a direct region or a frame region mapped without [`Prot::X`] executable, or not executable again.
    /// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
    #[expect(clippy::fn_params_excessive_bools, reason = "Published Rust interface")]
    pub fn region_set_exec(&self, addr: u64, size: u64, exec: bool) -> Result<(), Error> {
        Error::check(crate::memory::region_set_exec(self.raw(), addr, size, exec))
    }
    /// `armu_mem_map` with zeroed memory that the engine owns: pages of the page map at `[addr, addr + size)`.
    /// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
    pub fn map(&self, addr: u64, size: u64, prot: Prot) -> Result<(), Error> {
        Error::check(crate::memory::map(self.raw(), addr, size, prot.bits()))
    }
    /// `armu_mem_unmap`: takes the pages of the range out of the page map.
    /// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
    pub fn unmap(&self, addr: u64, size: u64) -> Result<(), Error> {
        Error::check(crate::memory::unmap(self.raw(), addr, size))
    }
    /// `armu_mem_protect`: changes the [`Prot`] of mapped pages of the page map.
    /// A loader callback on this engine gets `ARMU_ERR_BUSY` if the change would wait.
    pub fn protect(&self, addr: u64, size: u64, prot: Prot) -> Result<(), Error> {
        Error::check(crate::memory::protect(self.raw(), addr, size, prot.bits()))
    }
    /// `armu_mem_set_hook`: sets or removes the hook that runs with [`RunFlags::MEM_HOOK`] call before each load and store on the page map.
    pub fn mem_set_hook(&self, hook: Option<MemHook>) -> Result<(), Error> {
        Error::check(crate::memory::set_hook(self.raw(), hook))
    }
    /// `armu_mem_read`: copies guest memory at `addr` into `buf`, whatever its protection; nothing is copied unless the whole range is mapped.
    /// Not on bytes that a running cpu stores to meanwhile: that is a data race (mem.h), which this method does not exclude.
    pub fn read(&self, addr: u64, buf: &mut [u8]) -> Result<(), Error> {
        Error::check(crate::memory::read(self.raw(), addr, Vol::of_slice(buf)))
    }
    /// `armu_mem_write`: copies `buf` into guest memory at `addr`, whatever its protection, and invalidates the decoded code it overlaps.
    /// Not on bytes that a running cpu loads or stores meanwhile: that is a data race (mem.h), which this method does not exclude.
    pub fn write(&self, addr: u64, buf: &[u8]) -> Result<(), Error> {
        // SAFETY: The buffer is only read, as that of the C entry.
        Error::check(crate::memory::write(self.raw(), addr, unsafe { Vol::from_raw(buf.as_ptr().cast_mut(), buf.len()) }))
    }
    /// `armu_code_invalidate`: drops the decoded code of the range, after the host changed code in the direct region behind the engine's back.
    pub fn code_invalidate(&self, addr: u64, size: u64) {
        crate::memory::code_invalidate(self.raw(), addr, size)
    }
    /// `armu_code_cache_bytes`: the host memory the decoded code of the engine holds.
    pub fn code_cache_bytes(&self) -> u64 {
        self.raw().code_cache_bytes()
    }
    /// `armu_jit_enable`: the engine compiles the pages it runs often to WebAssembly from now on, with these settings; `ARMU_ERR_BUSY` while a cpu
    /// of it runs.
    #[cfg(feature = "jit")]
    pub fn jit_enable(&self, config: &JitConfig) -> Result<(), Error> {
        Error::check(crate::jit::enable(self.raw(), config.threshold, config.max_code_bytes))
    }
    /// `armu_jit_disable`: the engine compiles no more pages and forgets those it compiled; `ARMU_ERR_BUSY` while a cpu of it runs.
    #[cfg(feature = "jit")]
    pub fn jit_disable(&self) -> Result<(), Error> {
        Error::check(crate::jit::disable(self.raw()))
    }
    /// `armu_jit_record`: the host gets each page the engine compiles from now on, with its key (`armu_jit_recorded`), or no more.
    #[cfg(feature = "jit")]
    #[expect(clippy::fn_params_excessive_bools, reason = "Published Rust interface")]
    pub fn jit_record(&self, on: bool) {
        crate::jit::record(self.raw(), on)
    }
    /// `armu_aot_install`: the engine runs the code of the installed modules where a page's key is in `entries`, which are in increasing order of key and module.
    #[cfg(feature = "aot")]
    pub fn aot_install(&self, entries: &[AotEntry]) -> Result<(), Error> {
        Error::check(crate::jit::install(self.raw(), entries.iter().copied()))
    }
    /// `armu_aot_header`: what the key of a page of this engine holds besides its words and the frame region.
    #[cfg(feature = "aot")]
    pub fn aot_header(&self) -> crate::jit::AotHeader {
        crate::jit::header(self.raw().features_off())
    }
    /// `armu_aot_clear`: the engine runs no installed module any more.
    #[cfg(feature = "aot")]
    pub fn aot_clear(&self) -> Result<(), Error> {
        Error::check(crate::jit::clear(self.raw()))
    }
    /// `armu_jit_stats`: the counters of the engine's compiled code.
    #[cfg(feature = "aot")]
    pub fn jit_stats(&self) -> JitStats {
        crate::jit::stats(self.raw())
    }
    /// `armu_jit_after_restore`: the engine was written back into a new instance of the module, and forgets every slot of the old one and its
    /// range (`armu_jit_slots`).
    #[cfg(feature = "aot")]
    pub fn jit_after_restore(&self) -> Result<(), Error> {
        Error::check(crate::jit::after_restore(self.raw()))
    }
}

#[cfg(any(feature = "jit", test))]
pub(crate) const DEFAULT_JIT_THRESHOLD: u32 = 30_000;

/// The settings of compiled code for an engine ([`Engine::jit_enable`], `armu_jit_config`).
/// The default allows 30000 page entries before the first compilations and sets no limit on emitted code.
#[cfg(feature = "jit")]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JitConfig {
    /// The entries of the run loop into a decoded page before the page is compiled: 0 compiles it at the first. A page needs more once the
    /// engine has compiled many, except while it records and with shared memory (`armu_jit_config.threshold`, include/armuser/jit.h).
    pub threshold: u32,
    /// The emitted bytes of the live compiled pages past which no page is compiled; 0 is no limit.
    pub max_code_bytes: u64,
}
#[cfg(feature = "jit")]
impl Default for JitConfig {
    fn default() -> Self {
        Self { threshold: DEFAULT_JIT_THRESHOLD, max_code_bytes: 0 }
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: The owner is consumed after all borrowed CPUs and runs end.
        unsafe { engine_free(self.0) }
    }
}

/// A frame table for [`Engine::map_frames`]: one frame of 4096 zeroed bytes for each page that was given one, owned by the table
/// (`armu_mem_map_frames` with a table and frames of the caller is the C form, in [`crate::ffi`]).
pub struct FrameTable {
    words: *mut AtomicPtr<u8>, // n pointers from calloc: null, or a frame from calloc that the table frees
    n: usize,
}
// The pointers are atomic, and a frame is guest memory, which is reached through the engine only.
// SAFETY: The table owns the allocation and its atomic frame pointers.
unsafe impl Send for FrameTable {}
// SAFETY: Only atomic publication is shared. Removal requires exclusive ownership.
unsafe impl Sync for FrameTable {}
impl FrameTable {
    /// A table of `pages` pages, none of which has a frame, or `ARMU_ERR_ARG` when `pages` is 0 and `ARMU_ERR_NOMEM` when the allocator refuses.
    pub fn new(pages: usize) -> Result<FrameTable, Error> {
        if pages == 0 {
            return Err(Error::new(ARMU_ERR_ARG));
        }
        // Zero is the null pointer in every word.
        let words = allocate::<AtomicPtr<u8>>(pages);
        if words.is_null() {
            return Err(Error::new(ARMU_ERR_NOMEM));
        }
        Ok(FrameTable { words, n: pages })
    }
    /// The number of pages of the table.
    pub fn pages(&self) -> usize {
        self.n
    }
    fn word(&self, page: usize) -> Option<&AtomicPtr<u8>> {
        if page >= self.n {
            return None;
        }
        // page < n: inside the table, which lives as long as self.
        // SAFETY: The checked index is in the live table allocation.
        Some(unsafe { &*self.words.add(page) })
    }
    /// Whether `page` has a frame.
    pub fn has_frame(&self, page: usize) -> bool {
        self.word(page).is_some_and(|w| !w.load(Acquire).is_null())
    }
    /// Gives `page` a frame of zeroed bytes, from any thread and while cpus run: `ARMU_OK`, also when the page has one already,
    /// `ARMU_ERR_ARG` for a page outside the table, `ARMU_ERR_NOMEM` when the allocator refuses. A running cpu may read the zeros before a later
    /// write: [`provide_with`](FrameTable::provide_with) fills the frame before it is given.
    pub fn provide(&self, page: usize) -> Result<(), Error> {
        self.give(page, None)
    }
    /// Gives `page` a frame that holds `bytes` from the moment a cpu can find it, with the errors of [`provide`](FrameTable::provide). A page that
    /// has a frame keeps it and its bytes.
    pub fn provide_with(&self, page: usize, bytes: &[u8; PAGE_WORDS * 4]) -> Result<(), Error> {
        self.give(page, Some(bytes))
    }
    fn give(&self, page: usize, bytes: Option<&[u8; PAGE_WORDS * 4]>) -> Result<(), Error> {
        let Some(w) = self.word(page) else { return Err(Error::new(ARMU_ERR_ARG)) };
        if !w.load(Acquire).is_null() {
            return Ok(());
        }
        // The allocator aligns to 8 bytes (Zeroed), which is what the atomics of a guest need of a frame.
        let frame = allocate::<u8>(PAGE_WORDS * 4);
        if frame.is_null() {
            return Err(Error::new(ARMU_ERR_NOMEM));
        }
        if let Some(bytes) = bytes {
            // SAFETY: The fresh frame holds exactly one page and does not overlap the input.
            unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), frame, PAGE_WORDS * 4) };
        }
        // The frame has its bytes before the pointer is stored (mem.h). Another thread may have given the page its frame meanwhile.
        if w.compare_exchange(null_mut(), frame, Release, Relaxed).is_err() {
            // SAFETY: The losing unpublished frame has no readers.
            unsafe { free(frame.cast()) };
        }
        Ok(())
    }
    /// Takes the frame of `page` back, with its bytes. The exclusive borrow is what `armu_mem_map_frames` asks for a pointer that is
    /// cleared: no engine uses the table, so no cpu runs on it.
    pub fn remove(&mut self, page: usize) {
        if let Some(w) = self.word(page) {
            // SAFETY: The exclusive borrow excludes engines. The swap removes the sole owned pointer.
            unsafe { free(w.swap(null_mut(), Relaxed).cast()) };
        }
    }
}
impl Drop for FrameTable {
    fn drop(&mut self) {
        for page in 0..self.n {
            self.remove(page);
        }
        // SAFETY: All frames have been removed and this is the sole table owner.
        unsafe { free(self.words.cast()) };
    }
}

/// An [`Engine`] with a frame region on a [`FrameTable`] it borrows ([`Engine::map_frames`]): the engine, for as long as the table lives.
pub struct EngineWithFrames<'t>(pub(super) Engine, PhantomData<&'t FrameTable>);
impl Deref for EngineWithFrames<'_> {
    type Target = Engine;
    fn deref(&self) -> &Engine {
        &self.0
    }
}
