#![forbid(unsafe_code)]
use super::*;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Progress {
    Moving,
    Stuck,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    Fetch,
    Normal,
}

// How far above the resident limit, in pages, a step lets the resident pages grow before it evicts: far enough that a page the eviction
// takes and the instruction under way needs does not set off the next one before the instruction has run.
fn headroom(limit: u64) -> u64 {
    (limit / 16).clamp(16, 256)
}

// Whether an eviction inside a step is due, and the floor it was judged against: the limit, or what more was resident when the step began or
// its last eviction ended, as far as it still is. So pages that cannot go, or that a round of "Fetch" brought, do not set off an eviction at
// every turn of the run loop. stuck: an eviction would offer a store that refuses them every page again, so the headroom is what stays above
// the limit, and the calls of the store stay in proportion to the pages.
fn due(resident: u64, limit: u64, floor: u64, progress: Progress) -> (u64, bool) {
    let floor = floor.min(resident).max(limit);
    let room = if progress == Progress::Stuck { headroom(limit).max(floor.saturating_sub(limit)) } else { headroom(limit) };
    (floor, resident >= floor.saturating_add(room))
}

impl ArmuLinux {
    // Eviction inside a step (paging.h, "Eviction"), between two stretches. True when a write to swap failed and more pages than the limit
    // are still resident: the step then ends, so that the embedder can make room.
    pub(crate) fn evict_in_step(&mut self, floor: &mut u64) -> bool {
        let st: &State = &self.state.source;
        let limit = st.limit.get();
        if limit == 0 {
            return false;
        }
        let (at, now) = due(st.resident.get(), limit, *floor, st.stuck.get());
        *floor = at;
        if !now {
            return false;
        }
        let failures = st.swap_failures.get();
        self.evict_at(End::Normal);
        let st: &State = &self.state.source;
        *floor = st.resident.get();
        let ends = st.swap_failures.get() != failures && st.over_limit();
        st.just_evicted.set(ends);
        ends
    }
    // The page source could not give a page that a thread or a system call needed: the run stops by name, whatever the call answered.
    pub(crate) fn stop_for_source(&mut self) -> bool {
        match self.state.source.failure() {
            Some((reason, why)) => {
                self.stop(reason, &why);
                true
            }
            None => false,
        }
    }

    // Eviction (linux.h): while more pages are resident than the limit allows, the processes give up pages that hold their stored contents,
    // each from where it stopped the last time, beginning with the process after the one the last eviction ended in. One round over the
    // processes: what is left then cannot go, and the count of evictions above the limit says so. End::Fetch: the step under way ended asking
    // for contents (ARMU_LINUX_FETCH), and keeps the pages it needs (Wants::step_pages) and those brought in during this call of
    // armu_linux_step, so that it gets further when it is made again (linux.h, "Fetch", "The round").
    pub(crate) fn evict_at(&mut self, end: End) {
        let st: &State = &self.state.source;
        let limit = st.limit.get();
        if limit == 0 || self.procs.is_empty() || !st.over_limit() {
            st.stuck.set(Progress::Moving);
            return;
        }
        let (evicted, failures) = (st.evicted.get(), st.swap_failures.get());
        let mut keep = Vec::new();
        if end == End::Fetch {
            st.fetch.step_pages_into(&mut keep);
            if let Ok(b) = st.brought_now.try_borrow() {
                keep.extend_from_slice(&b);
            }
            keep.sort_unstable();
            keep.dedup();
        }
        let spare = |block: u32, page: usize| !keep.is_empty() && u32::try_from(page).is_ok_and(|page| keep.binary_search(&(block, page)).is_ok());
        let first = st.hand.get();
        for i in 0..self.procs.len() {
            let st: &State = &self.state.source;
            let over = st.resident.get().saturating_sub(limit);
            if over == 0 || (st.candidates.get() == 0 && !st.swapping()) {
                break;
            }
            let at = first.saturating_add(i).checked_rem(self.procs.len()).unwrap_or_default();
            st.hand.set(at);
            if let Some(p) = self.procs.get_mut(at) {
                p.mem.evict(over, &spare);
            }
        }
        let st: &State = &self.state.source;
        if st.over_limit() {
            add(&st.above, 1);
        }
        let stuck = st.swap_failures.get() != failures && st.resident.get().saturating_sub(limit) > st.evicted.get().saturating_sub(evicted);
        st.stuck.set(if stuck { Progress::Stuck } else { Progress::Moving });
    }
}
#[cfg(kani)]
mod proofs {
    use super::{due, headroom};

    #[kani::proof]
    fn an_eviction_inside_a_step_is_due_a_headroom_above_the_floor() {
        let (resident, limit, before, stuck): (u64, u64, u64, bool) = (kani::any(), kani::any(), kani::any(), kani::any());
        kani::assume(limit != 0 && limit <= u64::MAX / 4096 && resident <= u64::MAX / 4096);
        let h = headroom(limit);
        assert!((16..=256).contains(&h));
        let (floor, now) = due(resident, limit, before, if stuck { super::Progress::Stuck } else { super::Progress::Moving });
        assert!(floor >= limit);
        let room = if stuck && floor - limit > h { floor - limit } else { h };
        assert!(now == (resident >= floor + room));
        assert!(!now || resident >= limit + 16);
        kani::cover!(now && floor > limit);
        kani::cover!(!now && resident > limit);
        kani::cover!(now && stuck && room > h);
    }
}
