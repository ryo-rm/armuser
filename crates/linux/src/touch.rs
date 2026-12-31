// With first_touch_frames enabled, count page allocations and memory calls by the thread's call chain.
use crate::Proc;
use alloc::collections::BTreeMap;

mod ffi;
pub use ffi::*;

// The most distinct chains the record keeps. Events of a chain past the cap are counted in `dropped_*` and in no chain.
pub(crate) const MAX_CHAINS: usize = 16384;
// The most frames a chain may have: the value of first_touch_frames is at most this.
pub(crate) const MAX_FRAMES: u32 = 128;

pub(crate) const KIND_INSN: u8 = 0;
pub(crate) const KIND_CALL: u8 = 1;
pub(crate) const KIND_MMAP: u8 = 2;
pub(crate) const KIND_BRK: u8 = 3;
pub(crate) const KIND_MREMAP: u8 = 4;

struct Entry {
    kind: u8,
    chain: Vec<u64>,
    events: u64,
    bytes: u64,
}

impl Entry {
    fn pages(kind: u8, chain: Vec<u64>, pages: u64) -> Self {
        Self { kind, chain, events: pages, bytes: pages.saturating_mul(crate::PAGE) }
    }
}

// Chains in the order they were first seen, so that the index of a chain does not change while the run goes on.
#[derive(Default)]
pub(crate) struct TouchLog {
    pub frames: u32,
    index: BTreeMap<(u8, Vec<u64>), usize>,
    entries: Vec<Entry>,
    dropped_events: u64,
    dropped_bytes: u64,
    pages: u64,
}

impl TouchLog {
    fn add(&mut self, Entry { kind, chain, events, bytes }: Entry) {
        if kind <= KIND_CALL {
            self.pages = self.pages.saturating_add(bytes / crate::PAGE);
        }
        let key = (kind, chain);
        if let Some(&i) = self.index.get(&key) {
            if let Some(e) = self.entries.get_mut(i) {
                e.events = e.events.saturating_add(events);
                e.bytes = e.bytes.saturating_add(bytes);
            }
            return;
        }
        if self.entries.len() >= MAX_CHAINS {
            self.dropped_events = self.dropped_events.saturating_add(events);
            self.dropped_bytes = self.dropped_bytes.saturating_add(bytes);
            return;
        }
        self.index.insert((key.0, key.1.clone()), self.entries.len());
        self.entries.push(Entry { kind, chain: key.1, events, bytes });
    }
}

impl Proc {
    pub(crate) fn call_chain(&self, frames: usize) -> Vec<u64> {
        self.call_chain_of(self.core, frames)
    }
    pub(crate) fn call_chain_of(&self, core: crate::guest::Core, frames: usize) -> Vec<u64> {
        // A running worker owns its registers until it stops.
        if self.each_thread().any(|t| t.core.same(&core) && matches!(t.worker, crate::thread::Worker::Running { .. })) {
            return Vec::new();
        }
        let mut out = vec![0u64; frames.max(1)];
        let n = armuser_core::__private::chain::call_chain(core.pc(), core.x(29), &mut out, |fp| self.mem.read_array::<16>(fp));
        out.truncate(n);
        out
    }

    // The pages that the loader and the building of the first stack touched, which no thread of the guest caused: a chain of no frames.
    pub(crate) fn record_loader_touches(&mut self) {
        let pages: u64 = self.mem.take_touched().iter().map(|r| r.1).fold(0u64, u64::saturating_add);
        if pages != 0 {
            self.h.state().touch.borrow_mut().add(Entry::pages(KIND_CALL, Vec::new(), pages));
        }
    }

    // Charge both new pages and the call itself to the same chain.
    pub(crate) fn record_touches(&mut self, kind: u8, call: Option<(u8, u64)>) {
        let runs = self.mem.take_touched();
        let pages: u64 = runs.iter().map(|r| r.1).fold(0u64, u64::saturating_add);
        if pages == 0 && call.is_none() {
            return;
        }
        let state = self.h.state();
        let frames = usize::try_from(state.touch.borrow().frames).unwrap_or_default();
        if frames == 0 {
            return;
        }
        let chain = self.call_chain(frames);
        let mut log = state.touch.borrow_mut();
        if pages != 0 {
            log.add(Entry::pages(kind, chain.clone(), pages));
        }
        if let Some((call_kind, bytes)) = call {
            log.add(Entry { kind: call_kind, chain, events: 1, bytes });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_pages_and_calls_keep_distinct_totals() {
        let mut log = TouchLog::default();
        log.add(Entry::pages(KIND_CALL, vec![1], 2));
        log.add(Entry { kind: KIND_BRK, chain: vec![1], events: 1, bytes: 1 });
        log.add(Entry::pages(KIND_CALL, vec![1], 3));
        assert_eq!(log.pages, 5);
        assert_eq!(log.entries.len(), 2);
        assert_eq!(log.entries.first().map(|e| (e.events, e.bytes)), Some((5, 5 * crate::PAGE)));
        assert_eq!(log.entries.last().map(|e| (e.events, e.bytes)), Some((1, 1)));
    }
}
