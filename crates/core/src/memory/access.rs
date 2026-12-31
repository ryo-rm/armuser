#![forbid(unsafe_code)]

use super::*;

// A store through an atom or a remembered page has completed.
#[inline(always)]
pub fn mem_wrote(e: &RawEngine, a: u64, n: u32) {
    invalidate_pages(e, untag(a), u64::from(n));
}

// What a guest access of n bytes at a that failed with r leaves in cx.fault. A page without a frame is no fault: the mark makes the run
// end with ARMU_EV_NO_FRAME (run.rs, finish), and the address is the one the frame table is indexed by: the first byte of the access in
// that page, without a tag.
pub(super) fn fault_of(transfer: Transfer, r: &Range, a: u64, n: u32) -> Fault {
    let kind = if transfer == Transfer::Write { ARMU_FAULT_WRITE } else { ARMU_FAULT_READ };
    match *r {
        Range::NoFrame(at) => Fault { code: kind | FAULT_NO_FRAME, addr: at, size: n },
        Range::Prot => Fault { code: kind | ARMU_FAULT_PROT, addr: a, size: n },
        Range::Ok | Range::Unmapped => Fault { code: kind, addr: a, size: n },
    }
}

// Slow side of a guest access that is one host atomic operation, or a probe (exclusives, atomics, cache maintenance): the access must lie in one
// region or extent. Reloads the layout (the direct region may have grown); returns the target if the access is valid now, else None with cx.fault
// set. told is what the hook hears of the access: the data of a store (0 for a load), or None for a probe and for the check of an access
// the instruction does not make, of which the hook is not told. Never touches the guest-visible state. The caller of a store calls Mem::wrote after it.
#[cold]
#[inline(never)]
#[expect(clippy::too_many_arguments, reason = "Shared atomic access interface with vmem")]
pub fn mem_miss<'m>(m: &'m mut Mem, a: u64, n: u32, need: u32, told: Option<u64>) -> Option<Atom<'m>> {
    let (l, cx, _) = m.reload();
    let ea = untag(a);
    let transfer = if need == ARMU_PROT_W { Transfer::Write } else { Transfer::Read };
    if let Ok(s) = seg_at(l, ea, transfer) {
        if n != 0 && u64::from(n) - 1 <= s.span && (s.prot & need) != 0 {
            let Some(t) = s.host.atom(n) else {
                cx.fault = Fault { code: ARMU_FAULT_ALIGN, addr: a, size: n }; // the host memory is not aligned where the guest address is
                return None;
            };
            if s.pages {
                if let (Some(hook), Some(val)) = (cx.hook, told) {
                    hook.call(
                        if transfer == Transfer::Write { ARMU_MEM_HOOK_WRITE } else { ARMU_MEM_HOOK_READ },
                        a,
                        n,
                        if transfer == Transfer::Write { val } else { s.host.peek(n) },
                    );
                }
            }
            return Some(t);
        }
    }
    let (r, _) = check_range(l, ea, u64::from(n), need); // Range::Ok: spans two segments, which one host atomic cannot
    cx.fault = fault_of(transfer, &r, a, n);
    None
}

// Slow side of a guest data access that copies n <= 16 bytes. The access may cross pages and extents. False with cx.fault set if it faults, and nothing
// is written then. buf is the destination of a read and the source of a write.
fn slow_access(m: &mut Mem, a: u64, buf: &mut [u8; 16], (n, transfer): (u32, Transfer)) -> bool {
    let (l, cx, e) = m.reload();
    let ea = untag(a);
    let n = if n > 16 { 16 } else { n };
    let (r, pages) = check_range(l, ea, u64::from(n), transfer.permission());
    if r != Range::Ok {
        cx.fault = fault_of(transfer, &r, a, n);
        return false;
    }
    let Some(bytes) = Vol::of_slice(buf).sub(0, u64::from(n)) else { return false };
    if transfer == Transfer::Read {
        copy_range(l, ea, bytes, Transfer::Read);
    }
    if pages {
        if let Some(hook) = cx.hook {
            hook.call(if transfer == Transfer::Write { ARMU_MEM_HOOK_WRITE } else { ARMU_MEM_HOOK_READ }, a, n, bytes.peek(n));
        }
    }
    if transfer == Transfer::Write {
        copy_range(l, ea, bytes, Transfer::Write);
        if pages {
            invalidate_pages(e, ea, u64::from(n));
        }
    }
    true
}

// The n <= 16 bytes at a into the first bytes of out; false with cx.fault set.
#[cold]
#[inline(never)]
pub fn mem_slow_rd(m: &mut Mem, a: u64, n: u32, out: &mut [u8; 16]) -> bool {
    slow_access(m, a, out, (n, Transfer::Read))
}
#[cold]
#[inline(never)]
pub fn mem_slow_wr(m: &mut Mem, a: u64, src: &[u8; 16], n: u32) -> bool {
    let mut b = *src;
    slow_access(m, a, &mut b, (n, Transfer::Write))
}

impl Mem<'_> {
    // The held layout keeps the extent live. Hooked and cross-extent accesses use the checked slow path.
    #[inline(always)]
    fn mapped(&self, addr: u64, transfer: Transfer) -> Option<Vol<'_>> {
        if self.cx.hook.is_some() || addr.wrapping_sub(self.layout().dlo) < self.layout().dsize {
            return None;
        }
        let layout = self.latest();
        let ea = untag(addr);
        let extent = find_extent(layout, ea)?;
        if extent.prot & transfer.permission() == 0 {
            return None;
        }
        extent.host.held(layout).sub(ea - extent.lo, extent.last - ea + 1)
    }

    // An unhooked page-map hit needs no direct-view reload (wasm32 LDXR, 0.37x).
    // On native hosts the atomic path can reuse the remembered page (0.76x LDXR versus looking up the extent again).
    #[inline(always)]
    pub(crate) fn load_acquire(&mut self, addr: u64, bytes: u32) -> Option<u64> {
        #[cfg(target_family = "wasm")]
        if let Some(atom) = self.mapped(addr, Transfer::Read).and_then(|v| v.atom(bytes)) {
            return Some(atom.load());
        }
        Some(self.atom(addr, bytes, ARMU_PROT_R, 0)?.load())
    }

    // One fixed copy for three lanes (3, 6 or 12 bytes) took 0.46–0.54x on native LD3 and ST3.
    #[inline(always)]
    pub(super) fn load_three<const N: u32>(&mut self, addr: u64) -> Option<Quad> {
        let mut out = [0; 16];
        if self.mapped(addr, Transfer::Read).is_some_and(|v| v.copy_to(&Vol::of_slice(&mut out), u64::from(N))) {
            return Some(out);
        }
        mem_slow_rd(self, addr, N, &mut out).then_some(out)
    }

    #[inline(always)]
    pub(super) fn store_three<const N: u32>(&mut self, addr: u64, mut value: Quad) -> bool {
        if self.mapped(addr, Transfer::Write).is_some_and(|v| Vol::of_slice(&mut value).copy_to(&v, u64::from(N))) {
            invalidate_pages(self.engine(), untag(addr), u64::from(N));
            return true;
        }
        mem_slow_wr(self, addr, &value, N)
    }
}
