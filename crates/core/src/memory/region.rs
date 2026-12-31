#![forbid(unsafe_code)]

use super::*;

// The arguments of armu_mem_map_direct that need no layout to check.
fn direct_args(lo: u64, size: u64, prot: u32) -> bool {
    (lo | size) & (PAGE - 1) == 0 && size >= PAGE && prot & !7 == 0 && prot != 0 && lo.checked_add(size).is_some_and(|end| end < 1 << 55)
}

struct Region {
    lo: u64,
    size: u64,
    prot: u32,
}

// The layout that old becomes by armu_mem_map_direct, without its slot table. Ok(None): the region is already this one.
fn direct_layout(old: &Layout, region: Region, host: Span) -> Result<Option<NewLayout>, i32> {
    let Region { lo, size, prot } = region;
    // The region ends below 2^55: the fast path compares whole addresses (vmem.rs, View::miss), and below 2^55 an address has no tag
    // for the slow side to ignore (untag), so both sides find the same memory for an address (vmem.rs, fast_path_address_has_no_tag).
    if !direct_args(lo, size, prot) || host.len() != size {
        return Err(ARMU_ERR_ARG);
    }
    if !old.dframes.is_none() {
        return Err(ARMU_ERR_ARG); // the engine has a frame region, which takes the place of the direct region
    }
    if old.dsize != 0 {
        if lo != old.dlo || host.addr() != old.dhost.addr() || prot != old.dprot || size < old.dsize {
            return Err(ARMU_ERR_ARG);
        }
        if size == old.dsize {
            return Ok(None);
        }
    }
    let last = lo + (size - 1);
    if old.hsize != 0 && meet(lo, last, old.hlo, old.hlo.wrapping_add(old.hsize - 1)) {
        return Err(ARMU_ERR_ARG);
    }
    if old.extents().iter().any(|x| meet(lo, last, x.lo, x.last)) {
        return Err(ARMU_ERR_ARG);
    }
    let Some(mut l) = layout_clone(old, old.breakpoints().len()) else { return Err(ARMU_ERR_NOMEM) };
    l.dlo = lo;
    l.dsize = size;
    l.dhost = host;
    l.dprot = prot;
    Ok(Some(l))
}

// The layout that old becomes by armu_mem_map_frames, without its slot table. Ok(None): the region is already this one.
fn frames_layout(old: &Layout, region: Region, table: Frames) -> Result<Option<NewLayout>, i32> {
    let Region { lo, size, prot } = region;
    // Below 2^55 for the reason of direct_layout: the inline test compares whole addresses (vmem.rs, FrameView::at, and its harness).
    // Reads and writes of every page: the inline test has no permission to look at, and a page that must not be read or written yet
    // is a page without a frame.
    if (lo | size) & (PAGE - 1) != 0
        || size < PAGE
        || prot & !(ARMU_PROT_X | ARMU_FRAMES_CLEAN_BIT) != FRAMES_PROT
        || lo.checked_add(size).is_none_or(|end| end >= 1 << 55)
        || u64::try_from(table.len()).unwrap_or(u64::MAX) != size / PAGE
    {
        return Err(ARMU_ERR_ARG);
    }
    // The clean bit is a property of the table, which the views read; the region's permissions are those of every frame region.
    let (table, prot) = if prot & ARMU_FRAMES_CLEAN_BIT != 0 { (table.with_clean_bit(), prot & !ARMU_FRAMES_CLEAN_BIT) } else { (table, prot) };
    if old.dsize != 0 {
        // One region for the life of the engine: the same call again changes nothing, any other is refused.
        return if old.dframes.same_table(&table) && lo == old.dlo && size == old.dsize && prot == old.dprot { Ok(None) } else { Err(ARMU_ERR_ARG) };
    }
    let last = lo + (size - 1);
    if old.hsize != 0 && meet(lo, last, old.hlo, old.hlo.wrapping_add(old.hsize - 1)) {
        return Err(ARMU_ERR_ARG);
    }
    if old.extents().iter().any(|x| meet(lo, last, x.lo, x.last)) {
        return Err(ARMU_ERR_ARG);
    }
    let Some(mut l) = layout_clone(old, old.breakpoints().len()) else { return Err(ARMU_ERR_NOMEM) };
    l.dlo = lo;
    l.dsize = size;
    l.set_frames(table);
    l.dprot = prot;
    Ok(Some(l))
}

// armu_mem_map_direct. host is size bytes of the caller's, or of keep, which the engine then owns until it is freed.
#[expect(clippy::too_many_arguments, reason = "Shared memory mapping interface with the C entry points")]
pub(crate) fn direct(e: &RawEngine, lo: u64, size: u64, host: Span, prot: u32, keep: Option<HostAlloc>) -> i32 {
    #[cfg(feature = "aarch32")]
    if e.aarch32 && lo.saturating_add(size) > 1 << 32 {
        return ARMU_ERR_SIZE;
    }
    let Some(op) = e.change() else { return ARMU_ERR_BUSY };
    let l = direct_layout(op.current(), Region { lo, size, prot }, host);
    install_region(e, op, l, keep)
}

// armu_mem_map_frames. table is the caller's, with its frames, until the engine is freed.
#[expect(clippy::too_many_arguments, reason = "Shared memory mapping interface with the C entry points")]
pub(crate) fn frames(e: &RawEngine, lo: u64, size: u64, table: Frames, prot: u32) -> i32 {
    #[cfg(feature = "aarch32")]
    if e.aarch32 && lo.saturating_add(size) > 1 << 32 {
        return ARMU_ERR_SIZE;
    }
    let Some(op) = e.change() else { return ARMU_ERR_BUSY };
    let l = frames_layout(op.current(), Region { lo, size, prot }, table);
    install_region(e, op, l, None)
}

// The holder of op publishes l, a layout with a new or a larger region (direct_layout, frames_layout), with a slot table of its size.
// A region that grows gets a new slot table; the old one is retired and freed as a decoded page is (engine.rs), and the layouts before
// this one are freed here as far as no cpu runs on one of them, the rest by a later change: the call itself never waits.
fn install_region(e: &RawEngine, mut op: Change, l: Result<Option<NewLayout>, i32>, keep: Option<HostAlloc>) -> i32 {
    let gen = {
        let old = op.current();
        let mut l = match l {
            Ok(Some(l)) => l,
            Ok(None) => return ARMU_OK,
            Err(code) => return code,
        };
        let size = l.dsize;
        let mut g = e.lock();
        let pages = g.parts().2;
        let Some(table) = usize::try_from(size / PAGE).ok().and_then(|n| pages.new_slots(n)) else { return ARMU_ERR_NOMEM };
        l.set_slots(table);
        pages.regrow(old, &l);
        debug_assert!(well_formed(&l));
        let gen = g.install(&op, l, keep);
        raise_attn(&g); // the cpus pass the old table at their next check point
        e.nlive.store(g.table().ncode, SeqCst);
        g.collect();
        gen
    };
    sweep_behind(&mut op, gen, Publication::Code);
    ARMU_OK
}

// The layout that old becomes when the pages [addr, addr + size) of its direct region are made executable (Grant) or not executable.
// Ok(None): nothing changes.
fn exec_layout(old: &Layout, addr: u64, size: u64, change: Execute) -> Result<Option<NewLayout>, i32> {
    if (addr | size) & (PAGE - 1) != 0 || size == 0 || old.dsize == 0 || old.dprot & ARMU_PROT_X != 0 {
        return Err(ARMU_ERR_ARG);
    }
    let off = addr.wrapping_sub(old.dlo);
    if off >= old.dsize || size > old.dsize - off {
        return Err(ARMU_ERR_UNMAPPED);
    }
    let end = addr + size; // at most the end of the region, which does not wrap
    let Some(mut l) = layout_clone(old, old.breakpoints().len()) else { return Err(ARMU_ERR_NOMEM) };
    let Some(room) = old.exec().len().checked_add(2).and_then(|n| l.exec_room(n)) else { return Err(ARMU_ERR_NOMEM) };
    let n = exec_edit(old.exec(), room, addr..end, change);
    l.set_exec(n);
    if l.exec() == old.exec() {
        return Ok(None);
    }
    Ok(Some(l))
}

// armu_mem_region_set_exec. An addition is published like a new map and does not wait. A removal is a protect that takes a right away: the
// decoded pages of the range leave their slots in the hold of mu that publishes the layout (page_install decides under mu against the
// current layout, so none comes back), every cpu is told, and the call waits until each running cpu has passed a check point, where it
// gave up its cursor (proofs/core/CoreMap.tla: EditStart with xon or xoff, then E3 to E7; split_exec_drop is the order that fails).
#[expect(clippy::fn_params_excessive_bools, reason = "Shared interface with the C and Rust entry points")]
pub fn region_set_exec(e: &RawEngine, addr: u64, size: u64, on: bool) -> i32 {
    let Some(mut op) = e.change() else { return ARMU_ERR_BUSY };
    let gen = {
        let old = op.current();
        let l = match exec_layout(old, addr, size, if on { Execute::Grant } else { Execute::Revoke }) {
            Ok(Some(l)) => l,
            Ok(None) => return ARMU_OK,
            Err(code) => return code,
        };
        debug_assert!(well_formed(&l));
        if !on && !op.can_wait {
            return ARMU_ERR_BUSY;
        }
        let mut g = e.lock();
        if !on {
            let (cur, _, pages) = g.parts();
            let from = (addr - cur.dlo) / PAGE;
            pages.clear(cur, from, from + (size / PAGE - 1));
        }
        let gen = g.install(&op, l, None);
        if !on {
            raise_attn(&g);
            g.collect();
        }
        gen
    };
    if !on {
        quiesce(e, gen);
        sweep(&mut op, gen);
    } else {
        sweep_behind(&mut op, gen, Publication::Layout);
    }
    ARMU_OK
}

// A direct region of zeroed memory that the engine allocates and keeps until it is freed: armu_mem_map_direct for a caller without memory of its own.
// Each call allocates new memory, so a second call names another host and the region cannot grow. Arguments the C function refuses are refused
// before the allocation, which could otherwise fail first and give ARMU_ERR_NOMEM.
pub fn map_direct(e: &RawEngine, lo: u64, size: u64, prot: u32) -> i32 {
    #[cfg(feature = "aarch32")]
    if e.aarch32 && lo.saturating_add(size) > 1 << 32 {
        return ARMU_ERR_SIZE;
    }
    if !direct_args(lo, size, prot) {
        return ARMU_ERR_ARG;
    }
    let Some(host) = HostAlloc::zeroed(size) else { return ARMU_ERR_NOMEM };
    direct(e, lo, size, host.span(), prot, Some(host.kept()))
}

// armu_engine_set_hostcall_region. The decoded pages of the page map that the new region meets go in the hold of mu that publishes it, and
// every cpu is told: a word of the region that ran as code before is not found decoded again (fill leaves it out from here on).
pub fn set_hostcall_region(e: &RawEngine, lo: u64, size: u64) -> i32 {
    #[cfg(feature = "aarch32")]
    if e.aarch32 && size != 0 && lo.saturating_add(size) > 1 << 32 {
        return ARMU_ERR_ARG;
    }
    if lo.checked_add(size).is_none() {
        return ARMU_ERR_ARG;
    }
    let Some(mut op) = e.change() else { return ARMU_ERR_BUSY };
    let old = op.current();
    if size != 0 && old.dsize != 0 && lo <= old.dlo + (old.dsize - 1) && old.dlo <= lo + (size - 1) {
        return ARMU_ERR_ARG;
    }
    let Some(mut l) = layout_clone(old, old.breakpoints().len()) else { return ARMU_ERR_NOMEM };
    l.hlo = lo;
    l.hsize = size;
    let gone = if size != 0 { Some((lo >> 12, (lo + (size - 1)) >> 12)) } else { None };
    let change = gone.map_or(Publication::Layout, |(first, last)| Publication::Drop { first, last });
    let gen = publish(&op, l, None, change);
    sweep_behind(&mut op, gen, change);
    ARMU_OK
}

// armu_engine_set_breakpoints
pub fn set_breakpoints(e: &RawEngine, addrs: &[u64]) -> i32 {
    if u32::try_from(addrs.len()).is_err() {
        return ARMU_ERR_ARG;
    }
    let Some(mut op) = e.change() else { return ARMU_ERR_BUSY };
    let Some(mut l) = layout_clone(op.current(), addrs.len()) else { return ARMU_ERR_NOMEM };
    let ex = l.breakpoints_mut();
    let mut k = 0usize;
    for &v in addrs {
        // insertion sort without duplicates
        let mut j = k;
        while j != 0 && ex.get(j - 1).is_some_and(|&x| x > v) {
            j -= 1;
        }
        if j != 0 && ex.get(j - 1) == Some(&v) {
            continue;
        }
        let mut i = k;
        while i > j {
            if let Some(x) = ex.get(i - 1).copied() {
                if let Some(slot) = ex.get_mut(i) {
                    *slot = x;
                }
            }
            i -= 1;
        }
        if let Some(slot) = ex.get_mut(j) {
            *slot = v;
        }
        k += 1;
    }
    l.set_breakpoints(k);
    let gen = publish(&op, l, None, Publication::Layout);
    sweep_behind(&mut op, gen, Publication::Layout);
    ARMU_OK
}

// armu_mem_set_hook
pub fn set_hook(e: &RawEngine, w: Option<MemHook>) -> i32 {
    let mut g = e.lock();
    if !g.each_cpu(|c| !c.running()) {
        return ARMU_ERR_BUSY;
    }
    g.set_hook(w);
    ARMU_OK
}

// Why a host access of the range cannot be made, or ARMU_OK.
fn host_range(l: &Layout, addr: u64, n: u64) -> i32 {
    match check_range(l, addr, n, 0).0 {
        Range::Ok => ARMU_OK,
        Range::NoFrame(_) => ARMU_ERR_NO_FRAME,
        Range::Prot | Range::Unmapped => ARMU_ERR_UNMAPPED,
    }
}

// armu_mem_read and armu_mem_write: the host accesses hold mu so that a concurrent unmap cannot free the memory under them.
pub fn read(e: &RawEngine, addr: u64, buf: Vol<'_>) -> i32 {
    if buf.len() == 0 {
        return ARMU_OK;
    }
    let g = e.lock();
    let l = g.current();
    let code = host_range(l, addr, buf.len());
    if code != ARMU_OK {
        return code;
    }
    copy_range(l, addr, buf, Transfer::Read);
    ARMU_OK
}
// armu_mem_host_ptr: the host address of [addr, addr + size) when it lies in one range of host memory (mem.h). The range is checked as
// armu_mem_read checks it, then it must lie in the segment of addr (the direct region or the page of a frame region), or in extents of the
// page map each of which continues the host memory of the one before within one owner, as push would join them but for prot.
pub fn host_ptr(e: &RawEngine, addr: u64, size: u64) -> Result<*mut u8, i32> {
    let last = size.checked_sub(1).and_then(|n| addr.checked_add(n)).ok_or(ARMU_ERR_ARG)?;
    let g = e.lock();
    let l = g.current();
    let code = host_range(l, addr, size);
    if code != ARMU_OK {
        return Err(code);
    }
    if addr.wrapping_sub(l.dlo) < l.dsize {
        let s = seg_at(l, addr, Transfer::Read).map_err(|_| ARMU_ERR_UNMAPPED)?;
        if size - 1 > s.span {
            return Err(ARMU_ERR_ARG);
        }
        // The caller may store through the pointer, which the engine does not see: a clean page is not clean any more.
        return seg_at(l, addr, Transfer::Write).map(|s| s.host.host_addr()).map_err(|_| ARMU_ERR_UNMAPPED);
    }
    let first = find_extent(l, addr).ok_or(ARMU_ERR_UNMAPPED)?;
    let mut x = first;
    while x.last < last {
        // x.last < last <= u64::MAX, and the byte after x is mapped (host_range): in an extent, or in the direct region.
        let next = find_extent(l, x.last + 1).ok_or(ARMU_ERR_ARG)?;
        if next.own != x.own || x.host.join(&next.host).is_none() {
            return Err(ARMU_ERR_ARG);
        }
        x = next;
    }
    first.host.held(l).sub(addr - first.lo, 0).map(|v| v.host_addr()).ok_or(ARMU_ERR_UNMAPPED)
}

pub fn write(e: &RawEngine, addr: u64, buf: Vol<'_>) -> i32 {
    if buf.len() == 0 {
        return ARMU_OK;
    }
    {
        let g = e.lock();
        let l = g.current();
        let code = host_range(l, addr, buf.len());
        if code != ARMU_OK {
            return code;
        }
        copy_range(l, addr, buf, Transfer::Write);
    }
    code_invalidate(e, addr, buf.len());
    ARMU_OK
}
