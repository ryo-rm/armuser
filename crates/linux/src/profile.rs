use crate::host::HostState;
use crate::thread::Thread;
use crate::Proc;
use armuser_elf::{Profile, Sample};
use core::num::NonZeroU64;

pub(crate) const PROFILE_BYTES: u64 = 64 << 20;
pub(crate) const PROFILE_FRAMES: usize = 128;
// The size of an AArch64 instruction: a system call's sample is at its svc, the instruction before the pc the call returns to.
const SVC: u64 = 4;

const TYPES: [(&[u8], &[u8]); 4] = [(b"instructions", b"count"), (b"cpu", b"nanoseconds"), (b"syscalls", b"count"), (b"syscall", b"nanoseconds")];

struct Trace {
    chain: Vec<u64>,
    space: u64,
    tid: i64,
    comm: [u8; 16],
}

pub(crate) struct At {
    trace: Trace,
    began: i64,
}

pub(crate) fn new_profile(period: u64, limit: u64) -> Option<Profile> {
    let limit = usize::try_from(if limit == 0 { PROFILE_BYTES } else { limit }).ok()?;
    let mut p = Profile::new(limit);
    for (name, unit) in TYPES {
        p.sample_type(name, unit).ok()?;
    }
    p.set_period(0, i64::try_from(period).ok()?).ok()?;
    Some(p)
}

impl HostState {
    pub(crate) fn new_space(&self) -> u64 {
        let s = self.spaces.get().wrapping_add(1);
        self.spaces.set(s);
        s
    }
}

// A stretch can cross several sampling boundaries. Charge complete periods and carry the rest.
fn advance(period: NonZeroU64, left: u64, ran: u64) -> (u64, Option<u64>) {
    let Some(over) = ran.checked_sub(left) else { return (left.abs_diff(ran), None) };
    let next = period.get().abs_diff(over % period);
    let weight = (over / period).saturating_add(1).saturating_mul(period.get());
    (next, Some(weight))
}

impl Proc {
    pub(crate) fn profile_left(&self) -> u64 {
        self.profile_left_of(&self.th)
    }

    pub(crate) fn profile_left_of(&self, t: &Thread) -> u64 {
        match (self.h.state().profile_period.get(), t.prof_left) {
            (0, _) => u64::MAX,
            (p, 0) => p,
            (_, left) => left,
        }
    }

    pub(crate) fn profile_ran(&mut self, ran: u64, ns: u64) {
        let tid = self.th.tid;
        self.profile_ran_of(tid, ran, ns);
    }

    pub(crate) fn profile_ran_of(&mut self, tid: i64, ran: u64, ns: u64) {
        let Some(period) = NonZeroU64::new(self.h.state().profile_period.get()) else { return };
        let Some(th) = self.each_thread_mut().find(|t| t.tid == tid) else { return };
        let left = if th.prof_left == 0 { period.get() } else { th.prof_left };
        th.prof_ns = th.prof_ns.saturating_add(ns);
        let (next, weight) = advance(period, left, ran);
        th.prof_left = next;
        let Some(weight) = weight else { return };
        let ns = core::mem::take(&mut th.prof_ns);
        let (core, comm) = (th.core, th.comm);
        let chain = self.call_chain_of(core, PROFILE_FRAMES);
        self.add_sample(&Trace { chain, space: self.space, tid, comm }, [weight, ns, 0, 0], None);
    }

    pub(crate) fn flush_threads(&mut self, count: usize) {
        let period = self.h.state().profile_period.get();
        if period == 0 {
            return;
        }
        let pending: Vec<_> = self
            .each_thread()
            .take(count)
            .filter_map(|t| {
                let ran = if t.prof_left == 0 { 0 } else { period.saturating_sub(t.prof_left) };
                let ns = t.prof_ns;
                (ran != 0 || ns != 0).then(|| {
                    let trace = Trace { chain: self.call_chain_of(t.core, PROFILE_FRAMES), space: self.space, tid: t.tid, comm: t.comm };
                    (trace, [ran, ns, 0, 0])
                })
            })
            .collect();
        for t in self.each_thread_mut().take(count) {
            (t.prof_left, t.prof_ns) = (0, 0);
        }
        for (trace, values) in &pending {
            self.add_sample(trace, *values, None);
        }
    }

    pub(crate) fn profile_at(&self) -> At {
        let began = self.h.clock(crate::host::ARMU_HOST_CLOCK_MONOTONIC);
        let mut chain = self.call_chain_of(self.core, PROFILE_FRAMES);
        if let Some(pc) = chain.first_mut() {
            *pc = pc.wrapping_sub(SVC);
        }
        At { trace: Trace { chain, space: self.space, tid: self.th.tid, comm: self.th.comm }, began }
    }

    #[expect(clippy::fn_params_excessive_bools, reason = "syscall dispatch passes a retry flag")]
    pub(crate) fn profile_call(&self, at: &At, name: &str, again: bool) {
        let ns = u64::try_from(self.h.clock(crate::host::ARMU_HOST_CLOCK_MONOTONIC).saturating_sub(at.began)).unwrap_or(0);
        self.add_sample(&at.trace, [0, 0, u64::from(!again), ns], Some(name));
    }

    fn add_sample(&self, trace: &Trace, values: [u64; 4], call: Option<&str>) {
        let Trace { chain, space, tid, comm } = trace;
        let thread = comm.split(|&b| b == 0).next().unwrap_or_default();
        let (key, label): (&[u8], &[u8]) = match call {
            Some(name) => (b"syscall", name.as_bytes()),
            None => (b"", b""),
        };
        let values = values.map(|v| i64::try_from(v).unwrap_or(i64::MAX));
        if *space == self.space {
            self.profile_sync();
        }
        let state = self.h.state();
        let mut prof = state.profile.borrow_mut();
        if let Some(p) = prof.as_mut() {
            let _ = p.sample(&Sample { space: *space, chain, values: &values, tid: *tid, thread, key, label });
        }
    }

    pub(crate) fn profile_sync(&self) {
        let state = self.h.state();
        if state.profile_period.get() == 0 || self.prof_seen.get() == (self.space, self.vm.changes()) {
            return;
        }
        let maps = self.mappings();
        let now: Vec<(u64, u64, u64, &[u8], &[u8])> = maps
            .iter()
            .filter(|m| m.prot & crate::report::PROT_EXEC != 0)
            .map(|m| {
                let name = m.name.as_deref().unwrap_or(&[]);
                (m.start, m.end, m.offset, name, self.vm.build_id(name))
            })
            .collect();
        let mut prof = state.profile.borrow_mut();
        let Some(p) = prof.as_mut() else { return };
        let _ = p.space_mappings(self.space, &now);
        self.prof_seen.set((self.space, self.vm.changes()));
    }
}

type SinkFn = unsafe extern "C" fn(user: *mut core::ffi::c_void, bytes: *const core::ffi::c_void, n: usize) -> i32;

#[allow(unsafe_code)]
unsafe fn profiled<'a>(p: *mut crate::ArmuLinux) -> Result<&'a crate::ArmuLinux, i32> {
    if p.is_null() {
        return Err(crate::ARMU_ERR_ARG);
    }
    if crate::shared_of(p).running.get() {
        return Err(crate::ARMU_ERR_BUSY);
    }
    let run = &*p;
    if run.procs.is_empty() {
        return Err(crate::ARMU_ERR_ARG);
    }
    if !run.profile {
        return Err(armuser_core::ffi::ARMU_ERR_STATE);
    }
    Ok(run)
}

/// `armu_linux_profile_write`: the profile of the run as profile.proto bytes.
///
/// # Safety
/// The pointers are as `include/armuser/diagnostics.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_profile_write(
    p: *mut crate::ArmuLinux,
    sink: Option<SinkFn>,
    user: *mut core::ffi::c_void,
    size: *mut u64,
) -> i32 {
    let Some(sink) = sink else { return crate::ARMU_ERR_ARG };
    let run = match profiled(p) {
        Ok(run) => run,
        Err(e) => return e,
    };
    let Some(first) = run.procs.first() else { return crate::ARMU_ERR_ARG };
    let state = first.h.state();
    let mut prof = state.profile.borrow_mut();
    let Some(profile) = prof.as_mut() else { return armuser_core::ffi::ARMU_ERR_STATE };
    let mut to = |b: &[u8]| sink(user, b.as_ptr().cast(), b.len());
    crate::shared_of(p).running.set(true);
    let result = profile.write(&mut to);
    crate::shared_of(p).running.set(false);
    match result {
        Ok(n) => {
            if !size.is_null() {
                size.write(n);
            }
            crate::ARMU_OK
        }
        Err(e) => e,
    }
}

/// `armu_linux_profile_clear`: empties the profile of the run.
///
/// # Safety
/// The pointer is as `include/armuser/diagnostics.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_profile_clear(p: *mut crate::ArmuLinux) -> i32 {
    let run = match profiled(p) {
        Ok(run) => run,
        Err(e) => return e,
    };
    let Some(first) = run.procs.first() else { return crate::ARMU_ERR_ARG };
    let state = first.h.state();
    let mut prof = state.profile.borrow_mut();
    let Some(profile) = prof.as_mut() else { return armuser_core::ffi::ARMU_ERR_STATE };
    if let Err(e) = profile.clear() {
        return e;
    }
    for p in &run.procs {
        p.prof_seen.set((0, 0));
    }
    crate::ARMU_OK
}

#[test]
fn sampling_carries_partial_periods_and_saturates_weight() {
    let period = NonZeroU64::new(10).unwrap();
    assert_eq!(advance(period, 4, 3), (1, None));
    assert_eq!(advance(period, 4, 4), (10, Some(10)));
    assert_eq!(advance(period, 4, 29), (5, Some(30)));
    assert_eq!(advance(period, 1, u64::MAX), (6, Some(u64::MAX)));
}
