//! AArch32 uses the same layout, frame and page publication protocols as A64.
#![forbid(unsafe_code)]

use super::*;
use crate::a32::classes::Insn32;
use crate::a32::{Access, Cause, Stop};
use crate::engine::PageHead;

impl<'r> Mem<'r> {
    pub(crate) fn alignment(&mut self, address: u32, access: Access, size: u32) -> Stop {
        self.cx.fault.size = size;
        Stop::Fault { address, access, cause: Cause::Alignment }
    }

    #[inline(always)]
    pub(crate) fn read(&mut self, addr: u32, out: &mut [u8]) -> Result<(), Stop> {
        self.access(addr, out, Access::Read)
    }

    // As in slow_access, check the entire transfer before modifying memory.
    // A VFP register list can be larger than the scalar 16-byte scratch buffer.
    #[inline(always)]
    pub(crate) fn access(&mut self, addr: u32, out: &mut [u8], access: Access) -> Result<(), Stop> {
        let write = access == Access::Write;
        if access == Access::Fetch || !self.arm_scalar(addr, out, write) {
            self.transfer::<false>(addr, out, access)?;
        }
        if write {
            self.arm_stored(u64::from(addr), u64::try_from(out.len()).map_err(|_| Stop::Unpredictable)?);
        }
        Ok(())
    }

    fn arm_stored(&mut self, a: u64, n: u64) {
        let cx = &mut *self.cx;
        // An overlapping local store breaks the Cortex-A76 reservation
        // even when it puts back the bytes just loaded.
        if cx.mon_ok && a < cx.mon_addr + cx.mon_val2 && cx.mon_addr < a + n {
            cx.mon_ok = false;
        }
        code_invalidate_running(self.engine(), a, n);
    }

    #[inline(never)]
    fn transfer<const FETCH: bool>(&mut self, addr: u32, out: &mut [u8], access: Access) -> Result<(), Stop> {
        let a = u64::from(addr);
        let n = u64::try_from(out.len()).map_err(|_| Stop::Unpredictable)?;
        if a + n > 1 << 32 {
            return Err(Stop::Unpredictable);
        }
        let e = self.engine();
        let transfer = if access == Access::Write { Transfer::Write } else { Transfer::Read };
        let need = match access {
            Access::Read => ARMU_PROT_R,
            Access::Write => ARMU_PROT_W,
            Access::Fetch => ARMU_PROT_X,
        };
        if let Some(at) = e.denied(a, n, need) {
            self.cx.fault = fault_of(transfer, &Range::Prot, at, low32(n));
            return Err(Stop::Fault { address: low32(at), access, cause: Cause::Permission });
        }
        let (l, cx, _) = self.reload();
        // An execute override applies to the backing region only.
        let need = if access == Access::Fetch && a.wrapping_sub(l.dlo) < l.dsize && exec_at(l, a) { 0 } else { need };
        if FETCH && access == Access::Fetch && fetch_segment(l, a, out, need) {
            return Ok(());
        }
        let (r, _) = check_range(l, a, n, need);
        if r != Range::Ok {
            cx.fault = fault_of(transfer, &r, a, low32(n));
            let next = (a | 4095) + 1;
            if next < a + n && check_range(l, a, next - a, need).0 == Range::Ok {
                cx.fault.addr = next;
            }
            return Err(Stop::Fault {
                address: low32(cx.fault.addr),
                access,
                cause: if r == Range::Prot { Cause::Permission } else { Cause::Translation },
            });
        }
        copy_range(l, a, Vol::of_slice(out), transfer);
        Ok(())
    }

    #[expect(clippy::fn_params_excessive_bools, reason = "Shared ARM and Thumb fetch interface")]
    pub(crate) fn arm_bytes(&mut self, pc: u32, thumb: bool, ev: &mut RawEvent) -> Result<(), Stop> {
        let mut fetch = |addr, out: &mut [u8]| self.transfer::<true>(addr, out, Access::Fetch);
        let mut bytes = [0; 4];
        ev.reserved[1] = if thumb { 2 } else { 4 };
        if thumb {
            fetch(pc, &mut bytes[..2])?;
            ev.insn = u32::from_le_bytes(bytes);
            if ev.insn >= 0xe800 {
                ev.reserved[1] = 4;
                fetch(pc.checked_add(2).ok_or(Stop::Unpredictable)?, &mut bytes[2..])?;
            }
        } else {
            fetch(pc, &mut bytes)?;
        }
        ev.insn = u32::from_le_bytes(bytes);
        Ok(())
    }

    #[expect(clippy::fn_params_excessive_bools, reason = "Shared ARM and Thumb fetch interface")]
    pub(crate) fn arm_fill(&mut self, pc: u32, thumb: bool, ev: &mut RawEvent) -> Result<(Option<Page<'r, Insn32>>, Insn32), Stop> {
        let base = u64::from(pc) & !(PAGE - 1);
        let k = (index(pc) & 4095) >> 1;
        let e = self.engine();
        let mut g = e.lock();
        let (l, t, pages) = g.parts();
        let off = base.wrapping_sub(l.dlo);
        let at = if off < l.dsize { low32(off >> 12) } else { code_lower(t, base >> 12) };
        let held = arm_held(e, l, t, CodeSlot { base, at });
        self.arm_bytes(pc, thumb, ev)?;
        let i = Insn32::new(ev.insn, thumb, e.arm_features);
        if u64::from(pc & 4095) + i.len() > PAGE {
            return Ok((None, i));
        }
        let page = if held.is_some() {
            held
        } else if off < l.dsize {
            pages.new_page().and_then(|buf| e.page(pages.fill(l, index(at), buf))).inspect(|_pg| {
                #[cfg(feature = "aot")]
                {
                    crate::jit::code_map_add(t, base >> 12);
                    _pg.set_map_page(base >> 12);
                }
            })
        } else {
            add_code_page(e, t, &pages, CodeSlot { base, at })
        };
        let Some(page) = page.and_then(PageHead::view::<Insn32>) else {
            self.cx.fault.code = FAULT_NOMEM;
            return Err(Stop::Unsupported);
        };
        if page.load(k).insn().is_some_and(|old| !old.matches(thumb)) {
            return Ok((None, i));
        }
        let Some(r) = pages.rec(page, k) else {
            self.cx.fault.code = FAULT_NOMEM;
            return Err(Stop::Unsupported);
        };
        pages.put(r, i);
        Ok((Some(page), i))
    }
}

fn fetch_segment(l: &Layout, a: u64, out: &mut [u8], need: u32) -> bool {
    let Ok(seg) = seg_at(l, a, Transfer::Read) else { return false };
    let bytes = Vol::of_slice(out);
    let n = bytes.len();
    n.wrapping_sub(1) <= seg.span && (need == 0 || seg.prot & need != 0) && seg.host.copy_to(&bytes, n)
}

fn arm_held<'e>(e: &'e RawEngine, l: &Layout, t: &Table, CodeSlot { base, at }: CodeSlot) -> Option<PageHead<'e>> {
    if base.wrapping_sub(l.dlo) < l.dsize {
        return e.page(l.slots().get(index(at))?.get());
    }
    let c = t.code.get(index(at)).filter(|c| at < t.ncode && c.page == base >> 12)?;
    e.page(c.code)
}
#[cfg(feature = "aot")]
impl RawEngine {
    pub(crate) fn arm_page(&self, base: u64, snapshot: Option<&mut [u32; PAGE_WORDS]>) -> Option<PageHead<'_>> {
        let mut guard = self.lock();
        let (l, t, _) = guard.parts();
        let off = base.wrapping_sub(l.dlo);
        let at = if off < l.dsize { low32(off >> 12) } else { code_lower(t, base >> 12) };
        let page = arm_held(self, l, t, CodeSlot { base, at })?;
        if let Some(words) = snapshot {
            let seg = seg_at(l, base, Transfer::Read).ok()?;
            if seg.span < PAGE - 1 || !page_words(seg.host, base, (l.hlo, l.hsize), words) {
                return None;
            }
        }
        Some(page)
    }
}
