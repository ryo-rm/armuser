use super::*;

#[cfg(all(feature = "aot", not(feature = "jit")))]
pub(crate) struct Charges;

#[cfg(all(feature = "aot", not(feature = "jit")))]
impl Charges {
    pub(crate) const EMPTY: Self = Self;
    pub(crate) fn retire(&mut self, charge: u32) -> u64 {
        u64::from(charge)
    }
}

// The instance's slots, and the functions of jit/ on them.
#[cfg(feature = "aot")]
static SLOTS: Slots = Slots::new();

#[cfg(all(feature = "aot", not(armuser_shared_memory)))]
#[no_mangle]
pub extern "C" fn armu_private_jit_bound(count: u32) -> *const u32 {
    SLOTS.bound_ptr(count)
}

#[cfg(all(feature = "aot", not(armuser_shared_memory)))]
pub(crate) fn slots_contain(first: u32, count: u32) -> bool {
    SLOTS.contains(first, count)
}

/// `armu_jit_slots`: the range of slots of the instance, once.
#[cfg(feature = "aot")]
pub(crate) fn slots_set(first: u32, count: u32) -> i32 {
    SLOTS.set(first, count)
}
#[cfg(feature = "aot")]
pub(crate) fn slots_ready() -> bool {
    SLOTS.ready()
}
#[cfg(feature = "aot")]
pub(crate) fn slots_forget() {
    SLOTS.forget()
}
#[cfg(feature = "aot")]
pub(crate) fn slots_take(n: u32, who: crate::jit::Worker) -> Option<u32> {
    #[cfg(armuser_shared_memory)]
    return SLOTS.take(n, who.number());
    #[cfg(not(armuser_shared_memory))]
    {
        let _ = who;
        SLOTS.take(n, 0)
    }
}
#[cfg(feature = "aot")]
pub(crate) fn slots_give(first: u32, n: u32) {
    SLOTS.give(first, n)
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) fn slots_release(first: u32, n: u32, empty: impl FnMut(u32, u32)) {
    SLOTS.release(Reservation { first, count: n }, &crate::api::JsWorker(None), empty)
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) fn slots_drain(w: crate::jit::Worker, empty: impl FnMut(u32)) {
    SLOTS.drain(w.number(), empty)
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
#[expect(clippy::fn_params_excessive_bools, reason = "Shared JIT worker interface")]
pub(crate) fn slots_worker(take: bool) -> Option<u32> {
    SLOTS.worker(if take { Claim::Acquire } else { Claim::Existing }, &crate::api::JsWorker(None))
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
#[expect(clippy::fn_params_excessive_bools, reason = "Shared JIT worker interface")]
pub(crate) fn slots_worker_asked(take: bool, e: &RawEngine) -> (Option<u32>, bool) {
    SLOTS.worker_asked(if take { Claim::Acquire } else { Claim::Existing }, &crate::api::JsWorker(Some(e)))
}
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) fn slots_still_held<G>(w: crate::jit::Worker, g: G) -> Option<G> {
    SLOTS.still_held(w.number(), &crate::api::JsWorker(None), g)
}
// With shared memory: the calling worker gives its number back (Slots::give_back), after sweep(w) forgot its code in every engine.
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) fn slots_give_back(sweep: impl FnOnce(crate::jit::Worker)) {
    SLOTS.give_back(&crate::api::JsWorker(None), |w| sweep(crate::jit::Worker::numbered(w)))
}
// With shared memory: the engines of the instance, linked by RawEngine::next from FIRST_ENGINE under the lock ENGINES. engine_new puts an engine
// in, engine_free takes it out before it frees it; each_engine holds the lock across f, so an engine it reaches is not freed meanwhile. The lock
// is taken before an engine's mu, never inside it.
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(super) static ENGINES: Lock = Lock::new();
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(super) static FIRST_ENGINE: AtomicPtr<RawEngine> = AtomicPtr::new(null_mut());
#[cfg(all(feature = "aot", armuser_shared_memory))]
pub(crate) fn each_engine(mut f: impl FnMut(&RawEngine)) {
    let _g = ENGINES.lock();
    let mut e = FIRST_ENGINE.load(Relaxed);
    // SAFETY: The registry lock prevents removal and destruction during traversal.
    while let Some(r) = unsafe { e.as_ref() } {
        f(r);
        e = r.next.load(Relaxed);
    }
}
#[cfg(all(feature = "aot", armuser_shared_memory, armuser_test_entries))]
pub(crate) fn numbers_take(n: u32) {
    SLOTS.numbers_take(n)
}
