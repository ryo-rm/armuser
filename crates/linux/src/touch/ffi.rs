use super::MAX_CHAINS;
use crate::ArmuLinux;
use armuser_linux_logic::io::byte_count;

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
        chains: byte_count(log.entries.len()),
        chains_max: byte_count(MAX_CHAINS),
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
    out.write(ArmuFirstTouchChain {
        kind: u32::from(e.kind),
        frames: u32::try_from(e.chain.len()).unwrap_or_default(),
        events: e.events,
        bytes: e.bytes,
    });
    for (i, a) in e.chain.iter().take(cap).enumerate() {
        addresses.add(i).write(*a);
    }
    crate::ARMU_OK
}
