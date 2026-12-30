use super::{session, ArmuLinux, RawEngine, Tie, ARMU_ERR_ARG, ARMU_OK};
use armuser_core::ffi::{RawJitStats, ARMU_ERR_SIZE};

pub(super) type Counters = [u64; 19];

fn merge(sum: &mut Counters, v: Counters) {
    for (a, b) in sum.iter_mut().zip(v).take(17) {
        *a = a.wrapping_add(b);
    }
    let [.., last, serial] = sum;
    let [.., failure, next] = v;
    if next > *serial {
        (*last, *serial) = (failure, next);
    }
}

#[allow(unsafe_code)]
fn add_stats(e: *const RawEngine, sum: &mut Counters) {
    let Ok(size) = u32::try_from(core::mem::size_of::<RawJitStats>()) else { return };
    let mut s = RawJitStats { size, ..RawJitStats::default() };
    if unsafe { armuser_core::ffi::armu_jit_stats(e, &mut s) } == ARMU_OK {
        let v = [
            s.pages_compiled,
            s.pages_refused,
            s.pages_over_budget,
            s.pages_released,
            s.live_pages,
            s.code_bytes,
            s.entries,
            s.insns,
            s.links,
            s.misses,
            s.aot_lookups,
            s.aot_matches,
            s.aot_loads,
            s.aot_mismatches,
            s.pages_no_slot,
            s.worker_refusals,
            s.load_failures,
            s.last_failure,
            s.failure_serial,
        ];
        merge(sum, v);
    }
}

#[allow(unsafe_code)]
pub(crate) fn gone(e: *mut RawEngine, t: Tie) -> *mut RawEngine {
    // A tied machine goes before the state of its run (ArmuLinux declares the state last).
    if let Some(s) = unsafe { t.0.as_ref() } {
        let mut sum = s.gone.get();
        let mut engine = Counters::default();
        add_stats(e, &mut engine);
        // live_pages and code_bytes (4 and 5) are of the engines that exist: an engine that has gone holds none.
        let [_, _, _, _, live_pages, code_bytes, ..] = &mut engine;
        (*live_pages, *code_bytes) = (0, 0);
        merge(&mut sum, engine);
        s.gone.set(sum);
    }
    e
}

fn report(size: u32, sum: Counters) -> RawJitStats {
    let [pages_compiled, pages_refused, pages_over_budget, pages_released, live_pages, code_bytes, entries, insns, links, misses, aot_lookups, aot_matches, aot_loads, aot_mismatches, pages_no_slot, worker_refusals, load_failures, last_failure, failure_serial, ..] =
        sum;
    RawJitStats {
        size,
        reserved0: 0,
        pages_compiled,
        pages_refused,
        pages_over_budget,
        pages_released,
        live_pages,
        code_bytes,
        entries,
        insns,
        links,
        misses,
        aot_lookups,
        aot_matches,
        aot_loads,
        aot_mismatches,
        pages_no_slot,
        worker_refusals,
        load_failures,
        last_failure,
        failure_serial,
        reserved: [0; 2],
        worker_key_failures: armuser_core::__private::worker_key_failures(),
    }
}

/// `armu_linux_jit_stats`: the counters of the engines of the run, live and gone, into out, as `armu_jit_stats` writes them.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_jit_stats(p: *const ArmuLinux, out: *mut RawJitStats) -> i32 {
    let s = match session(p) {
        Ok(s) => s,
        Err(r) => return r,
    };
    if out.is_null() {
        return ARMU_ERR_ARG;
    }
    let size = out.cast::<u32>().read_unaligned();
    let ours = core::mem::size_of::<RawJitStats>();
    if !(8..=65536).contains(&size) || !size.is_multiple_of(8) {
        return ARMU_ERR_SIZE;
    }
    let mut sum = s.gone.get();
    for q in (*p).procs.iter() {
        add_stats(q.core.engine(), &mut sum);
    }
    let Ok(len) = usize::try_from(size) else { return ARMU_ERR_SIZE };
    let r = report(size, sum);
    let copied = len.min(ours);
    core::ptr::copy_nonoverlapping(core::ptr::from_ref(&r).cast::<u8>(), out.cast(), copied);
    core::ptr::write_bytes(out.cast::<u8>().add(copied), 0, len.saturating_sub(copied));
    ARMU_OK
}

#[test]
fn counters_wrap_and_the_most_recent_failure_wins() {
    let mut sum = Counters::default();
    let [compiled, .., failure, serial] = &mut sum;
    (*compiled, *failure, *serial) = (u64::MAX, 7, 9);
    let mut next = Counters::default();
    let [compiled, .., failure, serial] = &mut next;
    (*compiled, *failure, *serial) = (2, 3, 8);
    merge(&mut sum, next);
    let first = report(32, sum);
    assert_eq!((first.pages_compiled, first.last_failure, first.failure_serial), (1, 7, 9));
    let [.., serial] = &mut next;
    *serial = 10;
    merge(&mut sum, next);
    let second = report(32, sum);
    assert_eq!((second.pages_compiled, second.last_failure, second.failure_serial), (3, 3, 10));
}
