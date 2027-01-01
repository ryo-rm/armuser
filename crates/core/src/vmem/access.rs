//! Guest memory is never borrowed. A Span describes storage, a Vol ties access to a held
//! layout or caller buffer, and an Atom additionally checks unit size and alignment.
//! Mem resolves direct, frame and remembered pages under the running CPU's pin.
//! Keep raw host operations in span, views and atom. Verify translations in proofs.
#![deny(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks)]

use super::sealed;
use crate::bits::{index, length, low16, low32, low8};
use crate::engine::{Cursor, Geo, Layout, Pin, RawEngine};
use crate::memory::{mem_miss, mem_slow_rd, mem_slow_wr, mem_wrote, page_at, Transfer as Access};
use crate::state::*;
use core::marker::PhantomData;
use core::sync::atomic::Ordering::{Acquire, SeqCst};
use core::sync::atomic::{AtomicPtr, AtomicU32};

mod atom;
mod cache;
#[cfg(kani)]
mod proofs;
mod span;
#[cfg(test)]
mod tests;
mod transfer;

pub use atom::{Atom, Rmw};
pub use cache::Remembered;
#[cfg(feature = "aot")]
pub(crate) use cache::JIT_CODE;
#[cfg(any(feature = "jit", kani))]
pub(crate) use cache::NEAR;
#[cfg(kani)]
pub use span::model_span;
pub use span::views::Frames;
pub(crate) use span::views::{FrameView, View};
#[cfg(feature = "aot")]
pub(crate) use span::NEAR_ENTRY;
pub use span::{Scalar, Span, Vol};

const NO_PAGE: u64 = u64::MAX;

#[cfg(armuser_test_entries)]
pub(crate) static SCALAR_HELPERS: AtomicU32 = AtomicU32::new(0);

#[inline(always)]
fn offset(n: u64) -> usize {
    usize::try_from(n & length(usize::MAX)).unwrap_or_default()
}

pub struct Mem<'r> {
    pin: Pin<'r>,
    pub cx: &'r mut Ctx,
    d: View,
    f: FrameView,
    #[cfg(feature = "aot")]
    view_gen: u64,
    // jit/: with shared memory, the worker the run is on (jit/mod.rs, Worker): asked of the host at the first entry into compiled code.
    #[cfg(all(feature = "aot", armuser_shared_memory))]
    worker: Option<Option<crate::jit::Worker>>,
}

impl<'r> Mem<'r> {
    // For a cpu whose run has begun: cx.hook is that of the run.
    pub fn new(mut pin: Pin<'r>, cx: &'r mut Ctx) -> Mem<'r> {
        let d = pin.layout().direct_view;
        let gen = pin.layout().gen();
        pin.near().start(gen, cx.hook);
        #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
        if cx.hook.is_some() {
            pin.engine().jit.operand_epoch.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        }
        let f = pin.layout().frame_view;
        Mem {
            pin,
            cx,
            d,
            f,
            #[cfg(feature = "aot")]
            view_gen: gen,
            #[cfg(all(feature = "aot", armuser_shared_memory))]
            worker: None,
        }
    }
    // A check point of the run loop: the pin moves to the layout published last, and the view follows. It takes the cursor of the run loop,
    // cur, by exclusive reference: no page and no chunk of it is held across (Pin::checkpoint), and the loop goes on with the empty chunk;
    // the result is the attention word the check point took. The remembered pages go first: from here on the memory of a layout that
    // was replaced may be freed.
    #[inline(always)]
    pub fn checkpoint(&mut self, cur: &mut Cursor<'_>) -> u32 {
        self.forget();
        let attn = self.pin.checkpoint(cur);
        #[cfg(feature = "aot")]
        {
            self.view_gen = self.pin.layout().gen();
        }
        self.d = self.pin.layout().direct_view;
        self.f = self.pin.layout().frame_view;
        attn
    }
    // Out of line: a check point is rare, and the run loop stays as small as it is without the tables.
    #[cold]
    #[inline(never)]
    fn forget(&mut self) {
        self.pin.near().forget();
        #[cfg(all(feature = "aot", not(armuser_shared_memory)))]
        self.engine().jit.operand_epoch.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    }
    // Invalidate decoded code only after a successful store through a remembered page.
    #[inline(always)]
    fn store_page(&self, a: u64, n: u32, write: impl FnOnce() -> bool) -> bool {
        let ok = write();
        if ok {
            mem_wrote(self.pin.engine(), a, n);
        }
        ok
    }
    // The form of the decoded pages of the engine (engine.rs, Geo::chunk).
    #[inline(always)]
    pub fn geo(&self) -> Geo {
        self.pin.engine().geo()
    }
    // The layout of the last check point.
    #[inline(always)]
    pub fn layout(&self) -> &Layout {
        self.pin.layout()
    }
    // Inside an instruction: the layout published last (layout.load(Acquire)).
    #[inline(always)]
    pub fn latest(&self) -> &Layout {
        self.pin.latest()
    }
    // Inside an instruction: the layout published last, with the view reloaded from it (the direct region may have grown), and the rest of the cpu.
    #[inline(always)]
    pub fn reload(&mut self) -> (&Layout, &mut Ctx, &'r RawEngine) {
        let l = self.pin.latest();
        #[cfg(feature = "aot")]
        {
            self.view_gen = l.gen();
        }
        self.d = l.direct_view;
        self.f = l.frame_view;
        (l, &mut *self.cx, self.pin.engine())
    }
    #[inline(always)]
    pub fn engine(&self) -> &'r RawEngine {
        self.pin.engine()
    }
    #[cfg(feature = "aot")]
    pub(crate) fn view_gen(&self) -> u64 {
        self.view_gen
    }
    #[cfg(feature = "aot")]
    pub fn attn_addr(&self) -> usize {
        self.pin.attn_addr()
    }
    // jit/: the worker of the run, None on a worker without compiled code.
    #[cfg(all(feature = "aot", armuser_shared_memory))]
    pub fn jit_worker(&mut self) -> Option<crate::jit::Worker> {
        let pin = &self.pin;
        *self.worker.get_or_insert_with(|| crate::jit::Worker::here(pin.engine()))
    }
    // Whether a check point is due (Pin::attention).
    #[inline(always)]
    pub fn attention(&self) -> bool {
        self.pin.attention()
    }
    // The run answers the stop request that was pending at its start.
    pub(crate) fn take_stop(&self) {
        self.pin.take_stop()
    }
}
#[cfg(all(test, feature = "aarch32"))]
#[test]
fn arm_narrow_transfers_remember_read_and_write_pages_separately() -> Result<(), crate::Error> {
    use crate::engine::{ArmEngine, RawCpu};
    use crate::Prot;

    let e = ArmEngine::new_a32()?;
    e.map(0x1000, PAGE, Prot::R | Prot::W)?;
    let cpu = e.new_a32_cpu()?;
    // SAFETY: This test owns the idle cpu for the lifetime of the pin.
    let (_, cx, gate) = unsafe { RawCpu::parts(cpu.as_raw()) };
    let mut running = gate.enter().ok_or_else(|| crate::Error::new(ARMU_ERR_BUSY))?;
    let mut m = Mem::new(Pin::new(&mut running).0, cx);
    assert_eq!(m.access(0x1fff, &mut [42], crate::a32::Access::Write), Ok(()));
    assert!(m.cached(0x1fff, 1, Access::Write).is_some());
    assert!(m.cached(0x1fff, 1, Access::Read).is_none());
    let mut bytes = [0; 2];
    assert_eq!(m.read(0x1ffe, &mut bytes), Ok(()));
    assert_eq!(bytes, [0, 42]);
    assert!(m.cached(0x1ffe, 2, Access::Read).is_some());
    assert!(m.cached(0x1fff, 2, Access::Write).is_none());
    Ok(())
}
