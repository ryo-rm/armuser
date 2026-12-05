// The record of first touches (linux.h, "First touch"): for every page that got memory, and every mmap, brk and mremap call, the call chain of the thread
// that caused it, counted per distinct chain. Off unless armu_linux_config.first_touch_frames is set, and then nothing here runs.
use crate::{ArmuLinux, Proc};
use std::collections::BTreeMap;

// The most distinct chains the record keeps. Events of a chain past the cap are counted in `dropped_*` and in no chain.
pub(crate) const MAX_CHAINS: usize = 16384;
// The most frames a chain may have: the value of first_touch_frames is at most this.
pub(crate) const MAX_FRAMES: u32 = 128;

pub(crate) const KIND_INSN: u8 = 0;
pub(crate) const KIND_CALL: u8 = 1;
pub(crate) const KIND_MMAP: u8 = 2;
pub(crate) const KIND_BRK: u8 = 3;
pub(crate) const KIND_MREMAP: u8 = 4;

pub(crate) struct Entry {
    kind: u8,
    chain: Vec<u64>,
    events: u64,
    bytes: u64,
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
    fn add(&mut self, kind: u8, chain: Vec<u64>, events: u64, bytes: u64) {
        if kind <= KIND_CALL {
            self.pages += bytes / crate::PAGE;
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
    // The program counter of the current thread and the return addresses of its frame records: x29 points at a pair (the caller's x29, the return address),
    // as a function compiled with frame pointers keeps. Every read goes through the checked accessor, and the walk ends at a pointer that is zero, not
    // aligned, outside guest memory, or not above the one before, so a guest that corrupts its stack shortens the chain and nothing more. A function
    // without a frame record adds no frame: its caller is missing from the chain, and a guest built without frame pointers gives its innermost
    // frame (the program counter) and little else.
    pub(crate) fn call_chain(&self, frames: usize) -> Vec<u64> {
        let mut out = vec![self.core.pc()];
        let mut fp = self.core.x(29);
        while out.len() < frames && fp != 0 && fp.is_multiple_of(8) {
            let Some(record) = self.mem.read_array::<16>(fp) else { break };
            let (prev, lr) =
                (u64::from_le_bytes(record[..8].try_into().unwrap_or([0; 8])), u64::from_le_bytes(record[8..].try_into().unwrap_or([0; 8])));
            if lr == 0 {
                break;
            }
            out.push(lr);
            if prev <= fp {
                break;
            }
            fp = prev;
        }
        out
    }

    // The pages that the loader and the building of the first stack touched, which no thread of the guest caused: a chain of no frames.
    pub(crate) fn record_loader_touches(&mut self) {
        let pages: u64 = self.mem.take_touched().iter().map(|r| r.1).sum();
        if pages != 0 {
            self.h.state().touch.borrow_mut().add(KIND_CALL, Vec::new(), pages, pages * crate::PAGE);
        }
    }

    // Notes what the pages that got memory since the last call, and the call that was just made, cost, under the chain of the current thread.
    pub(crate) fn record_touches(&mut self, kind: u8, call: Option<(u8, u64)>) {
        let runs = self.mem.take_touched();
        let pages: u64 = runs.iter().map(|r| r.1).sum();
        if pages == 0 && call.is_none() {
            return;
        }
        let state = self.h.state();
        let frames = state.touch.borrow().frames as usize;
        if frames == 0 {
            return;
        }
        let chain = self.call_chain(frames);
        let mut log = state.touch.borrow_mut();
        if pages != 0 {
            log.add(kind, chain.clone(), pages, pages * crate::PAGE);
        }
        if let Some((call_kind, bytes)) = call {
            log.add(call_kind, chain, 1, bytes);
        }
    }
}

// The C view (include/armuser/diagnostics.h).
/// The record of first touches in totals (`armu_first_touch_totals`).
#[repr(C)]
pub struct ArmuFirstTouchTotals {
    /// `first_touch_frames` of the configuration.
    pub frames: u32,
    /// 0.
    pub pad: u32,
    /// The call chains recorded.
    pub chains: u64,
    /// The most chains the record holds.
    pub chains_max: u64,
    /// The first touches whose chain found no room.
    pub dropped_events: u64,
    /// Their bytes.
    pub dropped_bytes: u64,
    /// Every first touched page, those of the dropped chains too.
    pub pages: u64,
    /// Zero; the place of later counters.
    pub reserved: [u64; 4],
}

const _: () = assert!(core::mem::size_of::<ArmuFirstTouchTotals>() == 80);

/// One call chain of first touches (`armu_first_touch_chain`).
#[repr(C)]
pub struct ArmuFirstTouchChain {
    /// An `ARMU_FIRST_TOUCH_*` value: what touched.
    pub kind: u32,
    /// The number of addresses of the chain.
    pub frames: u32,
    /// The first touches with this chain.
    pub events: u64,
    /// Their bytes.
    pub bytes: u64,
}

/// `armu_linux_first_touch_totals`: the record of first touches in totals.
///
/// # Safety
/// The pointers are as `include/armuser/diagnostics.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_first_touch_totals(p: *const ArmuLinux, out: *mut ArmuFirstTouchTotals) -> i32 {
    if p.is_null() || out.is_null() {
        return crate::ARMU_ERR_ARG;
    }
    if crate::shared_of(p).running.get() {
        return crate::ARMU_ERR_BUSY;
    }
    let Some(first) = (*p).procs.first() else { return crate::ARMU_ERR_ARG };
    let log = first.h.state().touch.borrow();
    out.write(ArmuFirstTouchTotals {
        frames: log.frames,
        pad: 0,
        chains: log.entries.len() as u64,
        chains_max: MAX_CHAINS as u64,
        dropped_events: log.dropped_events,
        dropped_bytes: log.dropped_bytes,
        pages: log.pages,
        reserved: [0; 4],
    });
    crate::ARMU_OK
}

// Chain `index`: its kind, counts and the number of addresses it has, and the first `cap` of them in addresses.
/// `armu_linux_first_touch_chain`: one chain by index, with its first `cap` addresses.
///
/// # Safety
/// The pointers are as `include/armuser/diagnostics.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_first_touch_chain(
    p: *const ArmuLinux,
    index: usize,
    out: *mut ArmuFirstTouchChain,
    addresses: *mut u64,
    cap: usize,
) -> i32 {
    if p.is_null() || out.is_null() || (addresses.is_null() && cap != 0) {
        return crate::ARMU_ERR_ARG;
    }
    if crate::shared_of(p).running.get() {
        return crate::ARMU_ERR_BUSY;
    }
    let Some(first) = (*p).procs.first() else { return crate::ARMU_ERR_ARG };
    let log = first.h.state().touch.borrow();
    let Some(e) = log.entries.get(index) else { return crate::ARMU_ERR_ARG };
    out.write(ArmuFirstTouchChain { kind: e.kind as u32, frames: e.chain.len() as u32, events: e.events, bytes: e.bytes });
    for (i, a) in e.chain.iter().take(cap).enumerate() {
        addresses.add(i).write(*a);
    }
    crate::ARMU_OK
}
