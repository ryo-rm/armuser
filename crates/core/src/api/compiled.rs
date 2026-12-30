use super::*;

/// The settings of compiled code for an engine (`armu_jit_config`): a structure the caller fills, which grows at its end (cpu.h, armu_config).
#[cfg(any(feature = "jit", test))]
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RawJitConfig {
    pub size: u32,
    pub threshold: u32,
    pub max_code_bytes: u64,
}
#[cfg(any(feature = "jit", test))]
impl Default for RawJitConfig {
    fn default() -> Self {
        Self { size: 0, threshold: crate::engine::DEFAULT_JIT_THRESHOLD, max_code_bytes: 0 }
    }
}
#[cfg(any(feature = "jit", test))]
/// The sizes a shorter `RawJitConfig` may have: the end of a member.
pub const JIT_CONFIG_MEMBER_ENDS: [usize; 3] = [4, 8, core::mem::size_of::<RawJitConfig>()];

/// A complete configuration, including the optional flags of `armu_jit_group_config`.
#[cfg(any(feature = "jit", test))]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RawJitGroupConfig {
    pub base: RawJitConfig,
    pub flags: u64,
}

#[cfg(any(feature = "jit", test))]
impl RawJitGroupConfig {
    /// Copy the members supplied by the caller and normalize size for reuse by another engine.
    /// # Safety
    /// A non-null cfg must point to a readable size and the number of bytes it declares.
    pub unsafe fn read(cfg: *const RawJitConfig) -> Result<Self, i32> {
        // SAFETY: These prefix lengths end on group configuration member boundaries.
        let mut c = unsafe { config::<Self>(cfg.cast(), &JIT_CONFIG_MEMBER_ENDS) }?;
        if c.flags > 1 {
            return Err(ARMU_ERR_SIZE);
        }
        c.base.size = u32::try_from(core::mem::size_of::<Self>()).map_err(|_| ARMU_ERR_SIZE)?;
        Ok(c)
    }
}

#[test]
fn jit_config_defaults_an_omitted_threshold() {
    let mut cfg = RawJitConfig { size: 4, threshold: 0, max_code_bytes: 0 };
    // SAFETY: The declared prefix is contained in cfg.
    assert_eq!(unsafe { RawJitGroupConfig::read(&cfg) }.map(|c| c.base.threshold), Ok(30_000));
    cfg.size = 8;
    // SAFETY: The declared prefix is contained in cfg.
    assert_eq!(unsafe { RawJitGroupConfig::read(&cfg) }.map(|c| c.base.threshold), Ok(0));
}

#[test]
fn jit_config_requires_complete_members() {
    let mut cfg = RawJitGroupConfig::default();
    for size in 0..=24 {
        cfg.base.size = size;
        assert_eq!(
            // SAFETY: The test allocation contains the size word and every declared prefix.
            unsafe { RawJitGroupConfig::read(core::ptr::addr_of!(cfg).cast()) }.err(),
            if [4, 8, 16, 24].contains(&size) { None } else { Some(ARMU_ERR_SIZE) }
        );
    }
}

/// `armu_jit_enable`: the engine compiles its hot pages from now on, with the settings of cfg.
///
/// # Safety
/// A non-null engine must remain live for this call. Supply a readable size and that many configuration bytes.
#[cfg(feature = "jit")]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_enable(e: *mut RawEngine, cfg: *const RawJitConfig) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    // SAFETY: The host supplies the size word and the indicated configuration bytes.
    match unsafe { RawJitGroupConfig::read(cfg) } {
        Ok(c) => crate::jit::enable_groups(e, c.base.threshold, c.base.max_code_bytes, c.flags == 1),
        Err(code) => code,
    }
}

/// `armu_jit_disable`: the engine compiles no more pages and forgets the pages it compiled.
///
/// # Safety
/// A non-null engine must remain live for this call.
#[cfg(feature = "jit")]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_disable(e: *mut RawEngine) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    crate::jit::disable(e)
}

/// `armu_jit_record`: on = 1 hands the host each page the engine compiles, with its key (armu_jit_recorded); 0 stops.
///
/// # Safety
/// A non-null engine must remain live for this call.
#[cfg(feature = "jit")]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_record(e: *mut RawEngine, on: u32) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    let on = match on {
        0 => false,
        1 => true,
        _ => return ARMU_ERR_ARG,
    };
    crate::jit::record(e, on);
    ARMU_OK
}

/// `armu_aot_install`: the index of the modules made ahead of time that the engine runs, n entries, copied.
///
/// # Safety
/// A non-null engine must remain live for this call. Supply n readable entries.
#[cfg(feature = "aot")]
#[no_mangle]
pub unsafe extern "C" fn armu_aot_install(e: *mut RawEngine, entries: *const AotEntry, n: u32) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    // SAFETY: Installation consumes the iterator before returning to the caller.
    let Some(entries) = (unsafe { inputs(entries, index(n)) }) else { return ARMU_ERR_ARG };
    crate::jit::install(e, entries)
}

/// `armu_aot_header`: what the key of a page of the engine holds besides its words and the frame region, into out.
///
/// # Safety
/// A non-null engine must remain live for this call. A supplied output must hold one header.
#[cfg(feature = "aot")]
#[no_mangle]
pub unsafe extern "C" fn armu_aot_header(e: *const RawEngine, out: *mut AotHeader) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    // SAFETY: The host reserves space for one header.
    let Some(out) = (unsafe { Output::new(out) }) else { return ARMU_ERR_ARG };
    #[cfg(feature = "aarch32")]
    if e.aarch32 {
        out.write(crate::jit::arm_header(e.arm_features));
        return ARMU_OK;
    }
    out.write(crate::jit::header(e.features_off()));
    ARMU_OK
}

/// `armu_jit_engine_serial`: with shared memory, the number of the engine that no other engine of the instance has had.
///
/// # Safety
/// A non-null engine must remain live for this call.
#[cfg(all(feature = "aot", armuser_shared_memory))]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_engine_serial(e: *const RawEngine) -> u64 {
    // SAFETY: A supplied engine remains live while reading its serial.
    unsafe { e.as_ref() }.map_or(0, |e| e.jit.serial)
}

/// `armu_jit_worker_end`: with shared memory, the calling worker gives its number back before it ends.
#[cfg(all(feature = "aot", armuser_shared_memory))]
#[no_mangle]
pub extern "C" fn armu_jit_worker_end() {
    crate::jit::worker_end();
}

/// `armu_aot_clear`: the engine runs no installed module any more.
///
/// # Safety
/// A non-null engine must remain live for this call.
#[cfg(feature = "aot")]
#[no_mangle]
pub unsafe extern "C" fn armu_aot_clear(e: *mut RawEngine) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    crate::jit::clear(e)
}

/// `armu_jit_after_restore`: the engine was written back into a new instance of the module; it forgets every slot of the one that wrote it,
/// and the instance its range.
///
/// # Safety
/// A non-null engine must remain live for this call. The restored instance must be quiescent as specified in jit.h.
#[cfg(feature = "aot")]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_after_restore(e: *mut RawEngine) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    crate::jit::after_restore(e)
}

/// `armu_jit_slots`: the range of the function table the host reserved for the slots of compiled code, for every engine of the instance.
#[cfg(feature = "aot")]
#[no_mangle]
pub extern "C" fn armu_jit_slots(first: u32, count: u32) -> i32 {
    crate::jit::slots(first, count)
}

/// `armu_jit_forget_slots`: the instance forgets the range of slots it holds, which after a restore is the writer's.
#[cfg(feature = "aot")]
#[no_mangle]
pub extern "C" fn armu_jit_forget_slots() {
    crate::jit::forget_slots();
}

/// The counters of an engine's compiled code (`armu_jit_stats`): a structure the library fills, which begins with its size.
#[cfg(feature = "aot")]
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RawJitStats {
    pub size: u32,
    pub reserved0: u32,
    pub pages_compiled: u64,
    pub pages_refused: u64,
    pub pages_over_budget: u64,
    pub pages_released: u64,
    pub live_pages: u64,
    pub code_bytes: u64,
    pub entries: u64,
    pub insns: u64,
    pub links: u64,
    pub misses: u64,
    pub aot_lookups: u64,
    pub aot_matches: u64,
    pub aot_loads: u64,
    pub aot_mismatches: u64,
    pub pages_no_slot: u64,
    pub worker_refusals: u64,
    pub load_failures: u64,
    pub last_failure: u64,
    pub failure_serial: u64,
    pub reserved: [u64; 2],
    pub worker_key_failures: u64,
}

/// `armu_jit_stats`: the counters of the engine into out, whose size member the caller set.
///
/// # Safety
/// A non-null engine must remain live for this call. Supply an initialized size word and that many writable bytes.
#[cfg(feature = "aot")]
#[no_mangle]
pub unsafe extern "C" fn armu_jit_stats(e: *const RawEngine, out: *mut RawJitStats) -> i32 {
    // SAFETY: The caller keeps a supplied engine alive for this call.
    let Some(e) = (unsafe { e.as_ref() }) else { return ARMU_ERR_ARG };
    if out.is_null() {
        return ARMU_ERR_ARG;
    }
    // SAFETY: A supplied block starts with the readable size word.
    let declared = unsafe { out.cast::<u32>().read_unaligned() };
    let size = index(declared);
    let ours = core::mem::size_of::<RawJitStats>();
    if !(8..=65536).contains(&size) || !size.is_multiple_of(8) {
        return ARMU_ERR_SIZE;
    }
    let r = counters(e, declared);
    let prefix = size.min(ours);
    // SAFETY: The validated capacity contains the copied prefix and the zero extension.
    unsafe {
        core::ptr::copy_nonoverlapping(core::ptr::from_ref(&r).cast::<u8>(), out.cast(), prefix);
        core::ptr::write_bytes(out.cast::<u8>().add(prefix), 0, size - prefix);
    }
    ARMU_OK
}

#[cfg(feature = "aot")]
fn counters(e: &RawEngine, size: u32) -> RawJitStats {
    let s = crate::jit::stats(e);
    RawJitStats {
        size,
        reserved0: 0,
        pages_compiled: s.pages_compiled,
        pages_refused: s.pages_refused,
        pages_over_budget: s.pages_over_budget,
        pages_released: s.pages_released,
        live_pages: s.live_pages,
        code_bytes: s.code_bytes,
        entries: s.entries,
        insns: s.insns,
        links: s.links,
        misses: s.misses,
        aot_lookups: s.aot_lookups,
        aot_matches: s.aot_matches,
        aot_loads: s.aot_loads,
        aot_mismatches: s.aot_mismatches,
        pages_no_slot: s.pages_no_slot,
        worker_refusals: s.worker_refusals,
        load_failures: s.load_failures,
        last_failure: s.last_failure,
        failure_serial: s.failure_serial,
        reserved: [0; 2],
        worker_key_failures: s.worker_key_failures,
    }
}

#[cfg(all(test, feature = "aarch32", feature = "jit"))]
#[test]
fn arm_recording() -> Result<(), crate::Error> {
    let engine = crate::a32::Engine::new_a32()?;
    // SAFETY: The test engine is live and stopped.
    assert_eq!(unsafe { armu_jit_record(engine.as_raw(), 1) }, ARMU_OK);
    // SAFETY: The same test engine remains stopped.
    assert_eq!(unsafe { armu_jit_record(engine.as_raw(), 0) }, ARMU_OK);
    Ok(())
}

#[cfg(all(test, feature = "aarch32", feature = "aot"))]
#[test]
fn arm_header() -> Result<(), crate::Error> {
    let engine = crate::a32::Engine::with_arm_features(1)?;
    let mut arm = AotHeader::default();
    // SAFETY: The test engine is live and arm reserves an entire header.
    assert_eq!(unsafe { armu_aot_header(engine.as_raw(), &mut arm) }, ARMU_OK);
    let a64 = crate::Engine::new()?.aot_header();
    assert_eq!(a64.version, 24);
    assert_ne!(arm.version, a64.version);
    assert_ne!(arm.layout, a64.layout);
    assert_eq!(arm.features, features::arm::all() & !1);
    assert_eq!(arm.features >> 63, 0);
    Ok(())
}
