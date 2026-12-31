use super::*;

// Geometry, instruction set and rights are selected together before the engine
// appears in the worker registry.
pub(super) enum Architecture {
    A64 {
        features: Option<u64>,
        geo: Geo,
    },
    #[cfg(feature = "aarch32")]
    Arm {
        set: u64,
        rights: *const a32::Rights,
    },
}

pub fn engine_new(features: u64, geo: Geo) -> *mut RawEngine {
    configured_engine(Some(features), geo)
}

pub(crate) fn configured_engine(features: Option<u64>, geo: Geo) -> *mut RawEngine {
    Architecture::A64 { features, geo }.allocate()
}

impl Architecture {
    pub(super) fn allocate(self) -> *mut RawEngine {
        let Some(layout) = NewLayout::empty() else { return null_mut() };
        let Some(engine) = NonNull::new(alloc_one::<RawEngine>()) else { return null_mut() };
        // SAFETY: alloc_one supplied fresh storage for exactly one engine.
        unsafe { self.initialize(engine, layout) };
        engine.as_ptr()
    }

    // The caller owns space for one uninitialized engine, with no registered users.
    unsafe fn initialize(self, engine: NonNull<RawEngine>, layout: NewLayout) {
        let n = layout.0;
        core::mem::forget(layout);
        let value = self.build(n);
        let e = engine.as_ptr();
        // SAFETY: Only a fully initialized engine is linked into the registry.
        unsafe { e.write(value) };
        #[cfg(all(feature = "aot", armuser_shared_memory))]
        {
            let _g = ENGINES.lock();
            // SAFETY: e is initialized and this lock guards both registry links.
            unsafe { (*e).next.store(FIRST_ENGINE.load(Relaxed), Relaxed) };
            FIRST_ENGINE.store(e, Relaxed);
        }
        #[cfg(armuser_jit_trace)]
        {
            // SAFETY: The creating caller retains the registered engine until return.
            let serial = unsafe { (*e).jit.serial };
            trace::put(trace::ENGINE_NEW, &[trace::id(e), crate::bits::low32(serial)]);
        }
    }

    fn build(self, n: *mut Node) -> RawEngine {
        let (requested, geo) = match self {
            Self::A64 { features, geo } => (features, geo),
            #[cfg(feature = "aarch32")]
            Self::Arm { .. } => (Some(0), Geo::HALFWORDS),
        };
        // The model never executes a guest. Walking the feature table has no bounded unwind.
        let all = if cfg!(kani) { 0 } else { crate::features::all() };
        // Sharing the feature scan with features_off takes 0.49× native and 0.52× wasm32 time for default engine creation and HWCAP lookup.
        let features = requested.unwrap_or(all);
        #[cfg(feature = "aarch32")]
        let (aarch32, arm_features, arm_rights) = match self {
            Self::A64 { .. } => (false, 0, null()),
            Self::Arm { set, rights } => (true, set, rights),
        };
        RawEngine {
            #[cfg(feature = "aarch32")]
            aarch32,
            #[cfg(feature = "aarch32")]
            arm_features,
            #[cfg(feature = "aarch32")]
            arm_rights,
            mu: Lock::new(),
            op: Lock::new(),
            sh: UnsafeCell::new(Shared::new(n)),
            layout: AtomicPtr::new(n),
            nlive: AtomicU32::new(0),
            nretired: AtomicU32::new(0),
            code_cache_bytes: AtomicUsize::new(0),
            alias_lo: AtomicU64::new(0),
            alias_hi: AtomicU64::new(0),
            geo,
            features,
            features_off: all & !features,
            #[cfg(feature = "aot")]
            jit: crate::jit::EngineJit::new(),
            #[cfg(all(feature = "aot", armuser_shared_memory))]
            next: AtomicPtr::new(null_mut()),
        }
    }
}

impl Shared {
    fn new(n: *mut Node) -> Self {
        Self {
            cur: n,
            gen: 0,
            cpus: null_mut(),
            live: null_mut(),
            nlive: 0,
            allocs: null_mut(),
            table: Table {
                code: Block::empty(),
                ncode: 0,
                #[cfg(target_arch = "wasm32")]
                data_pages: [u64::MAX; 64],
                #[cfg(feature = "aot")]
                filter: Block::empty(),
                #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
                spans: Block::empty(),
                #[cfg(feature = "aot")]
                charges: Charges::EMPTY,
            },
            hook: None,
            epoch: 0,
            retired: null_mut(),
            retired_tail: null_mut(),
            slabs: null_mut(),
            #[cfg(feature = "aot")]
            installed: crate::jit::Installed::NONE,
        }
    }
}

/// Reuse the address of a stopped engine for the worker tests. Allocation failure leaves it intact.
/// # Safety
/// The caller owns this engine exclusively and has already freed all CPUs.
#[cfg(all(armuser_test_entries, feature = "aot", armuser_shared_memory))]
pub unsafe fn engine_renew(e: *mut RawEngine) -> bool {
    let Some(engine) = NonNull::new(e) else { return false };
    let Some(l) = NewLayout::empty() else { return false };
    // SAFETY: This test entry owns the stopped engine and reuses its allocation only after removal.
    unsafe {
        let arch = Architecture::A64 { features: Some((*e).features), geo: (*e).geo };
        engine_drop(e);
        arch.initialize(engine, l);
    }
    true
}

/// Release an engine. Detach leftover CPUs so their eventual deallocation follows no stale links.
/// # Safety
/// A non-null engine must be owned by the caller. No other user may access it or its CPUs.
pub unsafe fn engine_free(e: *mut RawEngine) {
    if e.is_null() {
        return;
    }
    // SAFETY: The caller surrendered the engine and the allocation obtained from alloc_one.
    unsafe {
        engine_drop(e);
        #[cfg(not(kani))]
        free(e.cast());
    }
}

// The caller owns the engine exclusively. Leave its allocation available for reuse.
unsafe fn engine_drop(e: *mut RawEngine) {
    #[cfg(armuser_jit_trace)]
    trace::put(trace::ENGINE_FREE, &[trace::id(e)]);
    #[cfg(all(feature = "aot", armuser_shared_memory))]
    unregister(e);
    // SAFETY: Once unregistered, the caller is the only remaining user of the engine.
    unsafe {
        let sh = &mut *(*e).sh.get();
        sh.detach_cpus();
        sh.release_pages(&*e);
        #[cfg(feature = "aot")]
        crate::jit::engine_freed(&*e, &mut sh.installed);
        sh.release_layouts();
        core::ptr::drop_in_place(e);
    }
}

#[cfg(all(feature = "aot", armuser_shared_memory))]
fn unregister(e: *mut RawEngine) {
    let _g = ENGINES.lock();
    let mut at = &FIRST_ENGINE;
    // SAFETY: The registry lock keeps every link alive until removal.
    while let Some(r) = unsafe { at.load(Relaxed).as_ref() } {
        if core::ptr::eq(r, e) {
            at.store(r.next.load(Relaxed), Relaxed);
            break;
        }
        at = &r.next;
    }
}

impl Shared {
    fn detach_cpus(&mut self) {
        let mut c = self.cpus;
        // SAFETY: Destruction owns the list and no registered CPU can still run.
        unsafe {
            while !c.is_null() {
                let next = (*c).next;
                (*c).eng = null();
                c = next;
            }
        }
    }

    fn release_pages(&mut self, _engine: &RawEngine) {
        let mut reclaim = Reclaim {
            slabs: &mut self.slabs,
            #[cfg(feature = "aot")]
            engine: _engine,
            #[cfg(feature = "aot")]
            filter: &mut self.table.filter,
            #[cfg(feature = "aot")]
            charges: &mut self.table.charges,
        };
        // SAFETY: The table, direct list and retirement queue own disjoint allocations.
        // Destruction has excluded cursors and readers of the current slot table.
        unsafe {
            for c in self.table.code.iter().take(index(self.table.ncode)) {
                reclaim.page(c.code.0);
            }
            let mut p = self.live;
            while !p.is_null() {
                let n = (*p).next;
                reclaim.page(p);
                p = n;
            }
            let slots = (*self.cur).l.slots.p;
            if !slots.is_null() {
                reclaim.retired(slots.cast_mut().cast::<Retired>().sub(1));
            }
            let mut r = self.retired;
            while !r.is_null() {
                let n = (*r).next;
                reclaim.retired(r);
                r = n;
            }
        }
    }

    fn release_layouts(&mut self) {
        // SAFETY: The engine owns each node and backing allocation once. All readers have left.
        unsafe {
            let mut p = self.cur;
            while !p.is_null() {
                let n = (*p).prev;
                free_node(p);
                p = n;
            }
            let mut a = self.allocs;
            while !a.is_null() {
                let n = (*a).next;
                free((*a).p.cast());
                free(a.cast());
                a = n;
            }
        }
    }
}

// A new cpu on the engine's list, or null.
pub fn cpu_new(e: &RawEngine) -> *mut RawCpu {
    let raw = allocate::<u8>(core::mem::size_of::<RawCpu>() + 63);
    if raw.is_null() {
        return null_mut();
    }
    let c = raw.wrapping_add(raw.addr().wrapping_neg() & 63).cast::<RawCpu>();
    // SAFETY: The extra 63 bytes cover alignment. No handle reaches this CPU before registration.
    unsafe {
        // CpuState and CpuShared are valid as the zeros calloc gave.
        (&raw mut (*c).cx).write(Ctx::new());
        (&raw mut (*c).kept).write(Kept::empty());
        (*c).raw = raw.cast();
        (*c).eng = e;
        let g = e.lock();
        let sh = g.sh();
        (*c).sh.passed.store((*sh).epoch, Relaxed); // it holds no page, and is not told of the retirements before it
        (*c).next = (*sh).cpus;
        if !(*sh).cpus.is_null() {
            (*(*sh).cpus).prev = c;
        }
        (*sh).cpus = c;
        #[cfg(armuser_jit_trace)]
        trace::put(trace::CPU_NEW, &[trace::id(e), trace::id(&(*c).sh.running)]);
        c
    }
}

/// # Safety
/// A non-null CPU must come from cpu_new and have no remaining users.
/// Its engine must be alive or have detached this CPU before destruction.
pub unsafe fn cpu_free(c: *mut RawCpu) {
    if c.is_null() {
        return;
    }
    // SAFETY: The surrendered CPU owns its allocation. The engine lock protects the remaining links.
    unsafe {
        if !(*c).eng.is_null() {
            let g = (*(*c).eng).lock();
            #[cfg(armuser_jit_trace)]
            trace::put(trace::CPU_FREE, &[trace::id((*c).eng), trace::id(&(*c).sh.running)]);
            let sh = g.sh();
            if !(*c).prev.is_null() {
                (*(*c).prev).next = (*c).next;
            } else {
                (*sh).cpus = (*c).next;
            }
            if !(*c).next.is_null() {
                (*(*c).next).prev = (*c).prev;
            }
        }
        free((*c).raw);
    }
}

// For the harnesses of the Kani verifier: an engine that is never freed, so that the verifier does not walk engine_free on every way out of a harness.
#[cfg(kani)]
impl RawEngine {
    pub fn model() -> &'static RawEngine {
        let e = engine_new(0, Geo::DEFAULT);
        assert!(!e.is_null(), "the model allocates");
        // SAFETY: The non-null model engine is deliberately never freed.
        unsafe { &*e }
    }
}
