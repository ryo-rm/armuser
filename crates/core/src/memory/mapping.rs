#![forbid(unsafe_code)]

use super::*;

// A copy of the layout old with the same extents and room for nbreakpoints breakpoints (the breakpoints are copied when the count stays).
pub(super) fn layout_clone(old: &Layout, nbreakpoints: usize) -> Option<NewLayout> {
    let count = u32::try_from(old.extents().len()).ok()?;
    let mut l = NewLayout::like(old, count, nbreakpoints)?;
    for (to, from) in l.room().iter_mut().zip(old.extents()) {
        *to = *from;
    }
    l.set_count(count);
    if nbreakpoints == old.breakpoints().len() {
        for (to, from) in l.breakpoints_mut().iter_mut().zip(old.breakpoints()) {
            *to = *from;
        }
    }
    Some(l)
}

// Every cpu is told that decoded pages or a slot table went (engine.rs, CpuShared::raise has the ordering).
pub(super) fn raise_attn(g: &MuGuard) {
    #[cfg(armuser_jit_trace)]
    let t = crate::engine::trace::Hold::new();
    #[cfg(armuser_jit_trace)]
    t.put(crate::engine::trace::RAISE, &[crate::engine::trace::id(g.trace_engine())]);
    g.each_cpu(|c| {
        c.raise(ATTN_CODE);
        true
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Publication {
    Layout,
    Code,
    Drop { first: u64, last: u64 },
}

// The holder of op installs l and gets its generation. Dropping decoded pages
// always raises ATTN_CODE in the same critical section as the layout change.
// Otherwise fetch_slow could decode the old mapping again before the new layout was installed (proofs/core/CoreMap.tla, split_drop).
pub(super) fn publish(op: &Change, l: NewLayout, host: Option<HostAlloc>, change: Publication) -> u64 {
    debug_assert!(well_formed(&l));
    let e = op.engine();
    let mut g = e.lock();
    if let Publication::Drop { first, last } = change {
        let (_, t, pages) = g.parts();
        drop_code_pages(t, &pages, first, last);
    }
    let gen = g.install(op, l, host);
    debug_assert!(table_sound(&g));
    if change != Publication::Layout {
        raise_attn(&g);
    }
    e.nlive.store(g.table().ncode, SeqCst);
    g.collect();
    gen
}

// TableSound of proofs/core/CoreMap.tla: every decoded page of the page map lies in an extent of the current layout.
fn table_sound(g: &MuGuard) -> bool {
    let (l, t) = (g.current(), g.table());
    t.code.iter().take(index(t.ncode)).all(|c| {
        let addr = c.page << 12;
        find_extent(l, addr).is_some()
    })
}

// Block until every cpu that runs has reloaded a layout of generation >= gen (or stopped).
// The cpus told of the change take mu at their check point (Pin::checkpoint), so the waiter leaves it free between two looks: retaken at once,
// it would starve them, all the more on WebAssembly, where spin_loop is no instruction at all.
pub(super) fn quiesce(e: &RawEngine, gen: u64) {
    loop {
        #[cfg(not(armuser_jit_trace))]
        if e.lock().each_cpu(|c| !(c.running() && c.seen() < gen)) {
            return;
        }
        // The event under mu, which the pause below does not hold.
        #[cfg(armuser_jit_trace)]
        {
            let g = e.lock();
            if g.each_cpu(|c| !(c.running() && c.seen() < gen)) {
                crate::engine::trace::put(crate::engine::trace::WAIT, &[crate::engine::trace::id(e)]);
                return;
            }
        }
        for i in 0..QUIESCE_PAUSE {
            core::hint::black_box(i);
            core::hint::spin_loop();
        }
    }
}
// The turns of the pause between two looks of quiesce: long enough for a cpu to take mu in between, short beside the change it waits for.
const QUIESCE_PAUSE: u32 = 256;

// Every cpu has passed the generation gen of the current layout (quiesce): the engine frees the layouts before it and the page-map
// memory no extent of it refers to.
pub(super) fn sweep(op: &mut Change, gen: u64) {
    let e = op.engine();
    e.lock().sweep(op, gen);
}

// A change that does not wait has published the layout of generation gen. One scan of the cpus, as one round of quiesce: the layouts
// older than every layout a running cpu may hold are freed here, and a cpu that runs on a layout before this one is told to reload
// (ATTN_LAYOUT), so that the next change finds it on a later one and frees what this call must keep. A cpu holds no layout older than
// the generation it announced (`seen` only rises, and a layout loaded inside an instruction is the one published last); a cpu that does
// not run holds none and loads the current one when it starts (Pin::new).
// Code and Drop raised ATTN_CODE for every cpu after it published the layout, so a cpu found on an older layout here has that bit
// pending (a check point that took the bit loaded the layout after it) and needs no other.
// Without the scan every map of a new page would keep the layout it replaced until some change waited; with a scan that frees all or nothing
// and tells nobody, the same would hold for as long as any cpu ran, because a cpu passes a check point only when its attention word is
// raised: memory quadratic in the number of maps either way.
// proofs/core/CoreMap.tla: QScan at g5, then E6 with the lowest generation found; sweep_unscanned is the sweep without the scan, and
// sweep_all_behind the sweep that frees the layout a running cpu announced.
pub(super) fn sweep_behind(op: &mut Change, gen: u64, change: Publication) {
    let mut g = op.engine().lock();
    let mut low = gen;
    g.each_cpu(|c| {
        if c.running() {
            let seen = c.seen();
            if seen < gen {
                if change == Publication::Layout {
                    c.raise(ATTN_LAYOUT);
                }
                low = low.min(seen);
            }
        }
        true
    });
    g.sweep(op, low);
}

// Append x to out[..*n], joining the neighbour that it continues. Without room the extent is dropped: the callers allocate the room they need.
// Memory of the engine joins only with itself (one Owner is one allocation). Memory of the caller joins wherever guest and host
// addresses both continue, also across two calls: an embedder that maps a block of its own page by page gets one extent, not one for
// each page, which every later change would copy. The caller therefore owes that host memory which continues that of a neighbouring
// map is part of the same object (mem.h, armu_mem_map): a copy or an offset may run from one into the other.
fn push(out: &mut [Extent], n: &mut u32, x: Extent) {
    if let Some(p) = index(*n).checked_sub(1).and_then(|k| out.get_mut(k)) {
        if p.last != u64::MAX && p.last + 1 == x.lo && p.prot == x.prot && p.own == x.own {
            if let Some(both) = p.host.join(&x.host) {
                p.last = x.last;
                p.host = both;
                return;
            }
        }
    }
    if let Some(slot) = out.get_mut(index(*n)) {
        *slot = x;
        *n += 1;
    }
}

// The part [from, to] of x.
fn cut(x: &Extent, from: u64, to: u64) -> Extent {
    Extent { lo: from, last: to, host: x.host.sub(from - x.lo, (to - from).wrapping_add(1)).unwrap_or(Span::NONE), own: x.own, prot: x.prot }
}

#[derive(PartialEq, Eq, Clone, Copy)]
pub enum Mode {
    Map,
    Unmap,
    Prot,
}

// What an edit of the extents did.
struct Edited {
    n: u32,        // extents written
    touched: bool, // the range met an extent
    removes: bool, // a protect took a permission away
    changes: bool, // a protect changed a permission
}

// The extents of old with the range [addr, last] mapped to nw, unmapped, or set to prot, written to out, which has room for two more than old.
fn edit_extents(old: &[Extent], out: &mut [Extent], m: Mode, nw: Extent) -> Edited {
    let Extent { lo: addr, last, prot, .. } = nw;
    let mut r = Edited { n: 0, touched: false, removes: false, changes: false };
    let n = &mut r.n;
    let mut placed = m != Mode::Map;
    for x in old {
        if x.last < addr {
            push(out, n, *x);
            continue;
        }
        if x.lo > last {
            if !placed {
                push(out, n, nw);
                placed = true;
            }
            push(out, n, *x);
            continue;
        }
        r.touched = true;
        if x.lo < addr {
            push(out, n, cut(x, x.lo, addr - 1));
        }
        if m == Mode::Map && !placed {
            push(out, n, nw);
            placed = true;
        }
        if m == Mode::Prot {
            let mut y = cut(x, x.lo.max(addr), x.last.min(last));
            r.changes |= y.prot != prot;
            r.removes |= y.prot & !prot != 0;
            y.prot = prot;
            push(out, n, y);
        }
        if x.last > last {
            push(out, n, cut(x, last + 1, x.last));
        }
    }
    if !placed {
        push(out, n, nw);
    }
    r
}

// Whether every page of [addr, last] is mapped.
fn covered(old: &[Extent], addr: u64, last: u64) -> bool {
    let mut next = addr; // the first address not known to be mapped yet
    for x in old {
        if x.last < next {
            continue;
        }
        if x.lo > next {
            break;
        }
        if x.last >= last {
            return true;
        }
        next = x.last + 1;
    }
    false
}

// A change of the page map that is ready to publish.
struct Built {
    l: NewLayout,
    host: Option<HostAlloc>,  // new memory of the engine's that l names
    wait: bool,               // the change takes something away: the caller may free the memory once the call returns, so the call waits
    gone: Option<(u64, u64)>, // the pages whose content changed or went: their decoded code goes too
}

#[derive(Clone, Copy)]
struct Edit {
    mode: Mode,
    addr: u64,
    size: u64,
    prot: u32,
    host: Option<Span>,
}

impl Edit {
    fn last(self, old: &Layout) -> Result<u64, i32> {
        let Self { mode: m, addr, size, prot, host } = self;
        if (addr | size) & (PAGE - 1) != 0 || size == 0 || prot & !7 != 0 {
            return Err(ARMU_ERR_ARG);
        }
        let end = addr.wrapping_add(size);
        if end != 0 && end < addr {
            return Err(ARMU_ERR_ARG); // past 2^64 (end == 0 is a range that ends exactly there)
        }
        let last = end.wrapping_sub(1);
        if host.is_some_and(|h| h.len() != size) {
            return Err(ARMU_ERR_ARG);
        }
        if old.dsize != 0 && meet(addr, last, old.dlo, old.dlo + (old.dsize - 1)) {
            return Err(ARMU_ERR_ARG);
        }
        // every page of the range of a protect must be mapped
        if m == Mode::Prot && !covered(old.extents(), addr, last) {
            return Err(ARMU_ERR_UNMAPPED);
        }

        Ok(last)
    }
}

// The layout that old becomes by a map, an unmap or a protect of [addr, addr + size). Ok(None): nothing changes. Err: the ARMU_ERR_* code, nothing changes.
// host = the caller's memory of a map, size bytes; None = the engine's.
fn build(old: &Layout, edit: Edit) -> Result<Option<Built>, i32> {
    let Edit { mode: m, addr, size, prot, host } = edit;
    let last = edit.last(old)?;
    let mut alloc: Option<HostAlloc> = None;
    let mut h = host.unwrap_or(Span::NONE);
    if m == Mode::Map && host.is_none() {
        let Some(a) = HostAlloc::zeroed(size) else { return Err(ARMU_ERR_NOMEM) };
        h = a.span();
        alloc = Some(a);
    }
    let Some(count) = u32::try_from(old.extents().len()).ok().and_then(|n| n.checked_add(2)) else { return Err(ARMU_ERR_NOMEM) };
    let Some(mut nl) = NewLayout::like(old, count, old.breakpoints().len()) else { return Err(ARMU_ERR_NOMEM) };
    for (to, from) in nl.breakpoints_mut().iter_mut().zip(old.breakpoints()) {
        *to = *from;
    }
    let nw = Extent { lo: addr, last, host: h, own: alloc.as_ref().map_or(Owner::CALLER, |a| a.owner()), prot };
    let r = edit_extents(old.extents(), nl.room(), m, nw);
    nl.set_count(r.n);

    if (m == Mode::Unmap && !r.touched) || (m == Mode::Prot && !r.changes) {
        return Ok(None);
    }
    Ok(Some(Built {
        l: nl,
        host: alloc,
        // A new map and added permissions do not wait.
        wait: (m == Mode::Map && r.touched) || m == Mode::Unmap || r.removes,
        gone: if r.touched && (m != Mode::Prot || (r.removes && prot & ARMU_PROT_X == 0)) { Some((addr >> 12, last >> 12)) } else { None },
    }))
}

// The one body of map, unmap and protect (armu_mem_map, armu_mem_unmap, armu_mem_protect): take op, build the new layout from the current one, publish it,
// and wait when the change takes something away. A change that only adds frees the older layouts that no running cpu holds.
#[expect(clippy::too_many_arguments, reason = "Shared memory mapping interface with the C entry points")]
pub(crate) fn edit(e: &RawEngine, m: Mode, addr: u64, size: u64, prot: u32, host: Option<Span>) -> i32 {
    #[cfg(feature = "aarch32")]
    if e.aarch32 && addr.saturating_add(size) > 1 << 32 {
        return ARMU_ERR_SIZE;
    }
    let Some(mut op) = e.change() else { return ARMU_ERR_BUSY };
    let b = match build(op.current(), Edit { mode: m, addr, size, prot, host }) {
        Ok(Some(b)) => b,
        Ok(None) => return ARMU_OK,
        Err(code) => return code,
    };
    if b.wait && !op.can_wait {
        return ARMU_ERR_BUSY;
    }
    let change = match b.gone {
        Some((first, last)) => Publication::Drop { first, last },
        None if b.wait => Publication::Code,
        None => Publication::Layout,
    };
    let gen = publish(&op, b.l, b.host, change);
    if b.wait {
        quiesce(e, gen);
        sweep(&mut op, gen);
    } else {
        sweep_behind(&mut op, gen, change);
    }
    ARMU_OK
}

// armu_mem_map of zeroed memory of the engine's (host NULL), armu_mem_unmap and armu_mem_protect, for a Rust caller. A map of the caller's own memory
// needs the promise that the memory is valid, which only the C entry can take.
pub fn map(e: &RawEngine, addr: u64, size: u64, prot: u32) -> i32 {
    edit(e, Mode::Map, addr, size, prot, None)
}
pub fn unmap(e: &RawEngine, addr: u64, size: u64) -> i32 {
    edit(e, Mode::Unmap, addr, size, 0, None)
}
pub fn protect(e: &RawEngine, addr: u64, size: u64, prot: u32) -> i32 {
    edit(e, Mode::Prot, addr, size, prot, None)
}
