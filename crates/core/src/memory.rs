// Guest memory: the layout lookups and edits, the slow side of guest accesses, the decoded pages, and the work of the functions of include/armuser/mem.h.
// Safe code: host memory is reached through vmem.rs (Span, Vol), and what the engine owns through engine.rs.
//
// The page map is a sorted list of extents in an immutable layout; every change builds a new layout and publishes it. A change that takes something away
// waits until every running cpu has loaded the new one (quiesce) before the caller may free the memory (read-copy update: McKenney and Slingwine, PDCS 1998).
use crate::api::MemHook;
pub use crate::api::{
    armu_code_invalidate, armu_mem_host_ptr, armu_mem_map, armu_mem_map_direct, armu_mem_map_frames, armu_mem_protect, armu_mem_read,
    armu_mem_region_set_exec, armu_mem_set_hook, armu_mem_unmap, armu_mem_write,
};
use crate::decode::{decode_for, Insn, Op, EMPTY};
use crate::engine::{Change, HostAlloc, Layout, MuGuard, NewLayout, Owner, Page, PageRef, Pages, RawEngine, Table};
use crate::state::*;
use crate::vmem::{Atom, Frames, Mem, Span, Vol};
use core::sync::atomic::fence;
use core::sync::atomic::Ordering::*;

// A run of mapped pages [lo, last] on the page path, backed by contiguous host memory.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Extent {
    pub lo: u64,
    pub last: u64,         // inclusive, so that a range may end at 2^64
    pub(crate) host: Span, // last - lo + 1 bytes
    pub own: Owner,        // whose the host memory is
    pub prot: u32,
}
impl Extent {
    pub const NONE: Extent = Extent { lo: 0, last: 0, host: Span::NONE, own: Owner::CALLER, prot: 0 };
}

// A decoded page of the page map. The table is sorted by page number (guest address >> 12).
#[derive(Clone, Copy)]
pub struct CodeEntry {
    pub page: u64,
    pub code: PageRef,
}

#[inline(always)]
fn meet(alo: u64, alast: u64, blo: u64, blast: u64) -> bool {
    alo <= blast && blo <= alast
}

// What every published layout satisfies, and what the lookups below rely on: the direct region and the extents are whole pages, do not wrap, do not
// overlap, each has the host memory of its size, and the extents are sorted; a frame region has a pointer for each of its pages, grants
// reads and writes, and has no host memory as a whole. Checked in debug builds where a layout is published.
fn well_formed(l: &Layout) -> bool {
    if (l.dlo | l.dsize) & (PAGE - 1) != 0 || l.dlo.checked_add(l.dsize).is_none() || (l.dsize == 0) != (l.dprot == 0) || l.dprot & !7 != 0 {
        return false;
    }
    if l.dframes.is_none() {
        if l.dhost.len() < l.dsize {
            return false;
        }
    } else if l.dframes.len() as u64 != l.dsize / PAGE || l.dhost.len() != 0 || l.dprot & FRAMES_PROT != FRAMES_PROT {
        return false;
    }
    // The executable ranges: only in a region without X, whole pages inside it, rising and apart (Layout::exec).
    let x = l.exec();
    if !x.len().is_multiple_of(2)
        || (!x.is_empty() && l.dprot & ARMU_PROT_X != 0)
        || x.iter().any(|&a| a & (PAGE - 1) != 0 || a < l.dlo || a - l.dlo > l.dsize)
        || x.iter().zip(x.iter().skip(1)).any(|(a, b)| a >= b)
    {
        return false;
    }
    let mut before: Option<&Extent> = None;
    for x in l.extents() {
        if x.lo & (PAGE - 1) != 0
            || x.last & (PAGE - 1) != PAGE - 1
            || x.lo > x.last
            || x.prot & !7 != 0
            || x.host.len() != (x.last - x.lo).wrapping_add(1)
        {
            return false;
        }
        if l.dsize != 0 && meet(x.lo, x.last, l.dlo, l.dlo + (l.dsize - 1)) {
            return false;
        }
        if before.is_some_and(|b| b.last >= x.lo) {
            return false;
        }
        before = Some(x);
    }
    true
}

// ---- lookup ----

fn find_extent(l: &Layout, ea: u64) -> Option<&Extent> {
    let ext = l.extents();
    let (mut lo, mut hi) = (0usize, ext.len()); // the first extent that starts after ea
    while lo < hi {
        let m = lo + (hi - lo) / 2;
        if ext.get(m)?.lo <= ea {
            lo = m + 1;
        } else {
            hi = m;
        }
    }
    let x = ext.get(lo.checked_sub(1)?)?;
    if ea <= x.last {
        Some(x)
    } else {
        None
    }
}

// The direct region or the extent that holds ea, as host memory from ea to the end of the segment.
struct Seg<'a> {
    host: Vol<'a>,
    span: u64, // bytes from ea to the end of the segment, minus one
    prot: u32,
    pages: bool, // an extent of the page map
}

// Why an address has no segment.
#[derive(PartialEq, Eq, Clone, Copy)]
enum Miss {
    Unmapped,
    NoFrame, // a page of the frame region whose pointer is null
}

// What a frame region grants: reads and writes of every page (frames_layout).
const FRAMES_PROT: u32 = ARMU_PROT_R | ARMU_PROT_W;

// The PAGE bytes of the page idx of the region of l: of the direct region, or the frame the page has at this moment. One load of the
// pointer: the answer is not asked twice for one decision, because a page may get its frame in between. write: the caller writes the
// page, which is then not clean any more (vmem.rs, Frames::frame_to_write).
fn region_page(l: &Layout, idx: u64, write: bool) -> Result<Span, Miss> {
    if l.dframes.is_none() {
        return idx.checked_mul(PAGE).and_then(|off| l.dhost.sub(off, PAGE)).ok_or(Miss::Unmapped);
    }
    if idx >= l.dframes.len() as u64 {
        return Err(Miss::Unmapped);
    }
    if write { l.dframes.frame_to_write(idx) } else { l.dframes.frame(idx) }.ok_or(Miss::NoFrame)
}

// A frame region is a segment per page: the rest of the page of ea, if the page has a frame. write as for region_page.
fn seg_at(l: &Layout, ea: u64, write: bool) -> Result<Seg<'_>, Miss> {
    let off = ea.wrapping_sub(l.dlo);
    if off < l.dsize && !l.dframes.is_none() {
        let within = off & (PAGE - 1);
        let host = region_page(l, off >> 12, write)?.held(l).sub(within, PAGE - within).ok_or(Miss::Unmapped)?;
        return Ok(Seg { host, span: PAGE - within - 1, prot: l.dprot, pages: false });
    }
    if off < l.dsize {
        return Ok(Seg {
            host: l.dhost.held(l).sub(off, l.dsize - off).ok_or(Miss::Unmapped)?,
            span: l.dsize - off - 1,
            prot: l.dprot,
            pages: false,
        });
    }
    let x = find_extent(l, ea).ok_or(Miss::Unmapped)?;
    Ok(Seg { host: x.host.held(l).sub(ea - x.lo, x.last - ea + 1).ok_or(Miss::Unmapped)?, span: x.last - ea, prot: x.prot, pages: true })
}

// The whole page of the page map of l that holds a, when its extent grants need (ARMU_PROT_R or ARMU_PROT_W): what a running cpu may
// remember (vmem.rs, Near). None for a tagged address, which only the slow side translates (untag), so that the page a cpu remembers
// under a page number is the page the slow side finds for every address with that number.
pub(crate) fn page_at(l: &Layout, a: u64, need: u32) -> Option<Span> {
    if untag(a) != a {
        return None;
    }
    let x = find_extent(l, a)?;
    if x.prot & need == 0 {
        return None;
    }
    x.host.sub((a & !(PAGE - 1)) - x.lo, PAGE) // an extent holds whole pages
}

// Whether a fetch from pc, an address of the direct region of l, is allowed: the region is executable, or pc is in one of its executable
// ranges (Layout::exec: an odd number of range ends at or below pc).
fn exec_at(l: &Layout, pc: u64) -> bool {
    if l.dprot & ARMU_PROT_X != 0 {
        return true;
    }
    let x = l.exec();
    let (mut lo, mut hi) = (0usize, x.len()); // the first end above pc
    while lo < hi {
        let m = lo + (hi - lo) / 2;
        if x.get(m).is_some_and(|&a| a <= pc) {
            lo = m + 1;
        } else {
            hi = m;
        }
    }
    lo % 2 == 1
}

// The ends `old` of executable ranges with [a, b) added (on) or taken away, written to out, which has room for two more than old; the
// number written. An end of old inside [a, b] goes; a is an end of the result when the address before it is on the other side of the change
// (not executable for an addition), and b when the address b itself is.
fn exec_edit(old: &[u64], out: &mut [u64], a: u64, b: u64, on: bool) -> usize {
    let mut n = 0;
    let mut put = |v: u64| {
        if let Some(slot) = out.get_mut(n) {
            *slot = v;
            n += 1;
        }
    };
    let below = old.iter().take_while(|&&v| v < a).count();
    let upto = old.iter().take_while(|&&v| v <= b).count();
    for &v in old.iter().take(below) {
        put(v);
    }
    if (below % 2 == 1) != on {
        put(a);
    }
    if (upto % 2 == 1) != on {
        put(b);
    }
    for &v in old.iter().skip(upto) {
        put(v);
    }
    n
}

#[derive(PartialEq, Eq)]
enum Range {
    Ok,
    Unmapped,
    Prot,
    NoFrame(u64), // the first byte of the range in a page of the frame region that has no frame
}

// Check that [ea, ea + n) is mapped and holds the permissions in need (0 = any). The bool tells whether it touches the page map.
// The answer is that of the first byte that fails, from ea on.
fn check_range(l: &Layout, mut ea: u64, mut n: u64, need: u32) -> (Range, bool) {
    let mut pages = false;
    while n != 0 {
        let s = match seg_at(l, ea, false) {
            Ok(s) => s,
            Err(Miss::NoFrame) => return (Range::NoFrame(ea), pages),
            Err(Miss::Unmapped) => return (Range::Unmapped, pages),
        };
        if need != 0 && (s.prot & need) == 0 {
            return (Range::Prot, pages);
        }
        pages |= s.pages;
        if n - 1 <= s.span {
            break;
        }
        n -= s.span + 1;
        ea = ea.wrapping_add(s.span + 1);
        if ea == 0 {
            return (Range::Unmapped, pages); // the segment ended at 2^64
        }
    }
    (Range::Ok, pages)
}

// Copy between [ea, ea + buf.len()) and buf after check_range succeeded: into guest memory when write, else out of it.
fn copy_range(l: &Layout, mut ea: u64, mut buf: Vol<'_>, write: bool) {
    while buf.len() != 0 {
        let n = buf.len();
        let Ok(s) = seg_at(l, ea, write) else { return };
        let k = if n - 1 <= s.span { n } else { s.span + 1 };
        if write {
            buf.copy_to(&s.host, k);
        } else {
            s.host.copy_to(&buf, k);
        }
        let Some(rest) = buf.from(k) else { return };
        buf = rest;
        ea = ea.wrapping_add(k);
    }
}

// Top-byte ignore, as Linux enables it for user data accesses (bit 55 clear): the fast path never sees a tagged address, so it costs nothing there.
#[inline(always)]
fn untag(a: u64) -> u64 {
    if (a >> 55) & 1 != 0 {
        a
    } else {
        a & 0x00ff_ffff_ffff_ffff
    }
}

// ---- layouts ----

// A copy of the layout old with the same extents and room for nbreakpoints breakpoints (the breakpoints are copied when the count stays).
fn layout_clone(old: &Layout, nbreakpoints: usize) -> Option<NewLayout> {
    let mut l = NewLayout::like(old, old.extents().len() as u32, nbreakpoints)?;
    for (to, from) in l.room().iter_mut().zip(old.extents()) {
        *to = *from;
    }
    l.set_count(old.extents().len() as u32);
    if nbreakpoints == old.breakpoints().len() {
        for (to, from) in l.breakpoints_mut().iter_mut().zip(old.breakpoints()) {
            *to = *from;
        }
    }
    Some(l)
}

// Every cpu is told that decoded pages or a slot table went (engine.rs, CpuShared::raise has the ordering).
fn raise_attn(g: &MuGuard) {
    #[cfg(armuser_jit_trace)]
    let t = crate::engine::trace::Hold::new();
    #[cfg(armuser_jit_trace)]
    t.put(crate::engine::trace::RAISE, &[crate::engine::trace::id(g.trace_engine())]);
    g.each_cpu(|c| {
        c.raise(ATTN_CODE);
        true
    });
}

// The holder of op makes l the current layout and gets its generation. host is new memory for the engine to own, raise tells the cpus to
// reload, drop = the pages [first, last] whose decoded code goes with the change. The decoded pages go in the same critical section as the layout:
// fetch_slow decodes under mu from the current layout, so between two critical sections it would decode the old mapping again and the page would
// outlive it (proofs/core/CoreMap.tla, split_drop).
fn publish(op: &Change, l: NewLayout, host: Option<HostAlloc>, raise: bool, drop: Option<(u64, u64)>) -> u64 {
    debug_assert!(well_formed(&l));
    let e = op.engine();
    let mut g = e.lock();
    if let Some((first, last)) = drop {
        debug_assert!(raise); // a cpu may run in a page that goes: it must be told
        let (_, t, pages) = g.parts();
        drop_code_pages(t, &pages, first, last);
    }
    let gen = g.install(op, l, host);
    debug_assert!(table_sound(&g));
    if raise {
        raise_attn(&g);
    }
    e.nlive.store(g.table().ncode, SeqCst);
    g.collect();
    gen
}

// TableSound of proofs/core/CoreMap.tla: every decoded page of the page map lies in an extent of the current layout.
fn table_sound(g: &MuGuard) -> bool {
    let (l, t) = (g.current(), g.table());
    t.code.iter().take(t.ncode as usize).all(|c| {
        let addr = c.page << 12;
        find_extent(l, addr).is_some()
    })
}

// Block until every cpu that runs has reloaded a layout of generation >= gen (or stopped).
// The cpus told of the change take mu at their check point (Pin::checkpoint), so the waiter leaves it free between two looks: retaken at once,
// it would starve them, all the more on WebAssembly, where spin_loop is no instruction at all.
fn quiesce(e: &RawEngine, gen: u64) {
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
fn sweep(op: &mut Change, gen: u64) {
    let e = op.engine();
    e.lock().sweep(op, gen);
}

// A change that does not wait has published the layout of generation gen. One scan of the cpus, as one round of quiesce: the layouts
// older than every layout a running cpu may hold are freed here, and a cpu that runs on a layout before this one is told to reload
// (ATTN_LAYOUT), so that the next change finds it on a later one and frees what this call must keep. A cpu holds no layout older than
// the generation it announced (`seen` only rises, and a layout loaded inside an instruction is the one published last); a cpu that does
// not run holds none and loads the current one when it starts (Pin::new).
// told: the change raised ATTN_CODE for every cpu after it published the layout, so a cpu found on an older layout here has that bit
// pending (a check point that took the bit loaded the layout after it) and needs no other.
// Without the scan every map of a new page would keep the layout it replaced until some change waited; with a scan that frees all or nothing
// and tells nobody, the same would hold for as long as any cpu ran, because a cpu passes a check point only when its attention word is
// raised: memory quadratic in the number of maps either way.
// proofs/core/CoreMap.tla: QScan at g5, then E6 with the lowest generation found; sweep_unscanned is the sweep without the scan, and
// sweep_all_behind the sweep that frees the layout a running cpu announced.
fn sweep_behind(op: &mut Change, gen: u64, told: bool) {
    let mut g = op.engine().lock();
    let mut low = gen;
    g.each_cpu(|c| {
        if c.running() {
            let seen = c.seen();
            if seen < gen {
                if !told {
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
    if let Some(p) = (*n as usize).checked_sub(1).and_then(|k| out.get_mut(k)) {
        if p.last != u64::MAX && p.last + 1 == x.lo && p.prot == x.prot && p.own == x.own {
            if let Some(both) = p.host.join(&x.host) {
                p.last = x.last;
                p.host = both;
                return;
            }
        }
    }
    if let Some(slot) = out.get_mut(*n as usize) {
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
fn edit_extents(old: &[Extent], out: &mut [Extent], m: Mode, addr: u64, last: u64, prot: u32, nw: Extent) -> Edited {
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
            if y.prot != prot {
                r.changes = true;
            }
            if y.prot & !prot != 0 {
                r.removes = true;
            }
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

// The layout that old becomes by a map, an unmap or a protect of [addr, addr + size). Ok(None): nothing changes. Err: the ARMU_ERR_* code, nothing changes.
// host = the caller's memory of a map, size bytes; None = the engine's.
fn build(old: &Layout, m: Mode, addr: u64, size: u64, prot: u32, host: Option<Span>) -> Result<Option<Built>, i32> {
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

    let mut alloc: Option<HostAlloc> = None;
    let mut h = host.unwrap_or(Span::NONE);
    if m == Mode::Map && host.is_none() {
        let Some(a) = HostAlloc::zeroed(size) else { return Err(ARMU_ERR_NOMEM) };
        h = a.span();
        alloc = Some(a);
    }
    let Some(count) = (old.extents().len() as u32).checked_add(2) else { return Err(ARMU_ERR_NOMEM) };
    let Some(mut nl) = NewLayout::like(old, count, old.breakpoints().len()) else { return Err(ARMU_ERR_NOMEM) };
    for (to, from) in nl.breakpoints_mut().iter_mut().zip(old.breakpoints()) {
        *to = *from;
    }
    let nw = Extent { lo: addr, last, host: h, own: alloc.as_ref().map_or(Owner::CALLER, |a| a.owner()), prot };
    let r = edit_extents(old.extents(), nl.room(), m, addr, last, prot, nw);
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
pub(crate) fn edit(e: &RawEngine, m: Mode, addr: u64, size: u64, prot: u32, host: Option<Span>) -> i32 {
    #[cfg(feature = "aarch32")]
    if e.aarch32 && addr.saturating_add(size) > 1 << 32 {
        return ARMU_ERR_SIZE;
    }
    let Some(mut op) = e.change() else { return ARMU_ERR_BUSY };
    let b = match build(op.current(), m, addr, size, prot, host) {
        Ok(Some(b)) => b,
        Ok(None) => return ARMU_OK,
        Err(code) => return code,
    };
    if b.wait && !op.can_wait {
        return ARMU_ERR_BUSY;
    }
    let gen = publish(&op, b.l, b.host, b.wait, b.gone);
    if b.wait {
        quiesce(e, gen);
        sweep(&mut op, gen);
    } else {
        sweep_behind(&mut op, gen, false);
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

// ---- decoded pages of the page map ----

// First table index whose page is >= pg.
fn code_lower(t: &Table, pg: u64) -> u32 {
    let (mut lo, mut hi) = (0u32, t.ncode);
    while lo < hi {
        let m = lo + (hi - lo) / 2;
        if t.code.get(m as usize).is_some_and(|c| c.page < pg) {
            lo = m + 1;
        } else {
            hi = m;
        }
    }
    lo
}

// Take the decoded pages in [first, last] of the page map out of the table and retire them (a cpu may still run in one). Under mu. Returns
// whether any went; the caller then raises attn.
// The caller stores nlive after raise_attn, not before: a writer that reads nlive == 0 skips its own invalidation, so by then every cpu
// (the writer too) must have been told about the pages that went (proofs/core/CoreMap.tla, nlive_before_raise).
fn drop_code_pages(t: &mut Table, pages: &Pages, first: u64, last: u64) -> bool {
    let from = code_lower(t, first);
    let mut to = from;
    while to < t.ncode && t.code.get(to as usize).is_some_and(|c| c.page <= last) {
        to += 1;
    }
    if to == from {
        return false;
    }
    for c in t.code.iter().take(to as usize).skip(from as usize) {
        pages.retire(c.code);
    }
    let gap = (to - from) as usize;
    for k in to as usize..t.ncode as usize {
        if let (Some(c), Some(k)) = (t.code.get(k).copied(), k.checked_sub(gap)) {
            if let Some(slot) = t.code.get_mut(k) {
                *slot = c;
            }
        }
    }
    t.ncode -= to - from;
    true
}

// A guest write to the page map has stored its bytes: drop the decoded pages it touches. The order is the store, then this; and here the
// fence, then nlive. fetch_slow does the mirror image (nlive, fence, then the bytes), so either this sees the page being decoded and
// drops it, or the decoder reads the new bytes (proofs/core/CoreMap.tla, late_nlive and early_invalidate). The caller is a cpu inside an
// instruction, maybe one of the page it retires: it does not collect (engine.rs).
fn invalidate_pages(e: &RawEngine, addr: u64, n: u64) {
    fence(SeqCst);
    if e.nlive.load(SeqCst) == 0 {
        return;
    }
    let last = addr.saturating_add(n.saturating_sub(1));
    let mut g = e.lock();
    let (_, t, pages) = g.parts();
    if drop_code_pages(t, &pages, addr >> 12, last >> 12) {
        raise_attn(&g);
        e.nlive.store(g.table().ncode, SeqCst);
    }
}

// ---- the slow side of guest data accesses ----

// The slow side of Mem::wrote: a store through an Atom of mem_miss is done.
#[cold]
#[inline(never)]
pub fn mem_wrote(e: &RawEngine, a: u64, n: u32) {
    invalidate_pages(e, untag(a), n as u64);
}

// What a guest access of n bytes at a that failed with r leaves in cx.fault. A page without a frame is no fault: the mark makes the run
// end with ARMU_EV_NO_FRAME (run.rs, finish), and the address is the one the frame table is indexed by: the first byte of the access in
// that page, without a tag.
fn fault_of(write: bool, r: &Range, a: u64, n: u32) -> Fault {
    let kind = if write { ARMU_FAULT_WRITE } else { ARMU_FAULT_READ };
    match *r {
        Range::NoFrame(at) => Fault { code: kind | FAULT_NO_FRAME, addr: at, size: n },
        Range::Prot => Fault { code: kind | ARMU_FAULT_PROT, addr: a, size: n },
        _ => Fault { code: kind, addr: a, size: n },
    }
}

// Slow side of a guest access that is one host atomic operation, or a probe (exclusives, atomics, cache maintenance): the access must lie in one
// region or extent. Reloads the layout (the direct region may have grown); returns the target if the access is valid now, else None with cx.fault
// set. told is what the hook hears of the access: the data of a store (0 for a load), or None for a probe and for the check of an access
// the instruction does not make, of which the hook is not told. Never touches the guest-visible state. The caller of a store calls Mem::wrote after it.
#[cold]
#[inline(never)]
pub fn mem_miss<'m>(m: &'m mut Mem, a: u64, n: u32, need: u32, told: Option<u64>) -> Option<Atom<'m>> {
    let (l, cx, _) = m.reload();
    let ea = untag(a);
    let write = need == ARMU_PROT_W;
    if let Ok(s) = seg_at(l, ea, write) {
        if n != 0 && n as u64 - 1 <= s.span && (s.prot & need) != 0 {
            let Some(t) = s.host.atom(n) else {
                cx.fault = Fault { code: ARMU_FAULT_ALIGN, addr: a, size: n }; // the host memory is not aligned where the guest address is
                return None;
            };
            if s.pages {
                if let (Some(hook), Some(val)) = (cx.hook, told) {
                    hook.call(if write { ARMU_MEM_HOOK_WRITE } else { ARMU_MEM_HOOK_READ }, a, n, if write { val } else { s.host.peek(n) });
                }
            }
            return Some(t);
        }
    }
    let (r, _) = check_range(l, ea, n as u64, need); // Range::Ok: spans two segments, which one host atomic cannot
    cx.fault = fault_of(write, &r, a, n);
    None
}

// Slow side of a guest data access that copies n <= 16 bytes. The access may cross pages and extents. False with cx.fault set if it faults, and nothing
// is written then. buf is the destination of a read and the source of a write.
fn slow_access(m: &mut Mem, a: u64, buf: &mut [u8; 16], n: u32, write: bool) -> bool {
    let (l, cx, e) = m.reload();
    let ea = untag(a);
    let n = if n > 16 { 16 } else { n };
    let (r, pages) = check_range(l, ea, n as u64, if write { ARMU_PROT_W } else { ARMU_PROT_R });
    if r != Range::Ok {
        cx.fault = fault_of(write, &r, a, n);
        return false;
    }
    let Some(bytes) = Vol::of_slice(buf).sub(0, n as u64) else { return false };
    if !write {
        copy_range(l, ea, bytes, false);
    }
    if pages {
        if let Some(hook) = cx.hook {
            hook.call(if write { ARMU_MEM_HOOK_WRITE } else { ARMU_MEM_HOOK_READ }, a, n, bytes.peek(n));
        }
    }
    if write {
        copy_range(l, ea, bytes, true);
        if pages {
            invalidate_pages(e, ea, n as u64);
        }
    }
    true
}

// The n <= 16 bytes at a into the first bytes of out; false with cx.fault set.
#[cold]
#[inline(never)]
pub fn mem_slow_rd(m: &mut Mem, a: u64, n: u32, out: &mut [u8; 16]) -> bool {
    slow_access(m, a, out, n, false)
}
#[cold]
#[inline(never)]
pub fn mem_slow_wr(m: &mut Mem, a: u64, src: &[u8; 16], n: u32) -> bool {
    let mut b = *src;
    slow_access(m, a, &mut b, n, true)
}

// ---- decoded pages ----

// A page is decoded where it is executed: a cpu that runs into an empty record (run.rs, fetch_page) fills the records from there to the
// end of the straight line, under mu. Most words of a page of code never run, and are never decoded.
//
// The instruction after one of these is reached only through a taken branch or by a new run, or not at all: there the straight line ends.
// A conditional branch and a call do not end it (the code after them runs sooner or later), and neither does svc.
// So a cpu meets an empty record only where its cursor misses or a check point is due anyway (after a taken branch, at a page crossing, at
// the start of a run): the check points of mem.h are what they are with whole pages decoded.
fn ends_fill(op: Op) -> bool {
    matches!(op, Op::B | Op::BR | Op::RET | Op::BRK | Op::BAD)
}

// Decode the words of the page pg from index `from` on, up to the end of the straight line, a record that is decoded already, or the end
// of the page. host is the 4 KiB of the page and base its guest address; off: the features the engine leaves out (RawEngine::features_off).
// pg is a page that the table or a slot holds in this hold of mu (Pages::put). What it leaves behind: the record `from` has an
// instruction, and a record with an instruction that does not end the straight line is followed by one with an instruction, to the end
// of the page or to the hostcall region. A straight line that runs into a chunk the page lacks gets the chunk; without memory for it
// the line ends there, and the result is false if not even the record `from` got its instruction.
// A word of the hostcall region [hlo, hlo + hsize) of the current layout is never an instruction: the line ends before it and its
// record stays empty, so a cpu that gets there, by whatever way, misses its cursor and finds the region (run.rs, fetch_near and
// fetch_page). The callers do not ask for a `from` inside the region.
fn fill(pages: &Pages, pg: Page<'_, Insn>, host: Vol<'_>, base: u64, from: usize, off: u64, (hlo, hsize): (u64, u64)) -> bool {
    for k in from..PAGE_WORDS {
        let at = 4 * k as u64;
        if base.wrapping_add(at).wrapping_sub(hlo) < hsize {
            return k != from;
        }
        let Some(rec) = pages.rec(pg, k) else { return k != from };
        if !rec.load().is_empty() {
            break;
        }
        // A word the decoder refuses keeps its bits in the record (imm): the event of a cpu that runs into it names the word that
        // was decoded, which the guest may have stored over since (run.rs, finish).
        let i = match host.load::<u32>(at).map(|w| decode_for(w, base.wrapping_add(at), off).unwrap_or(Insn { op: Op::BAD, imm: w as i64, ..EMPTY }))
        {
            Some(i) => i,
            None => Insn { op: Op::BAD, ..EMPTY },
        };
        pages.put(rec, i);
        if ends_fill(i.op) {
            break;
        }
    }
    true
}

// Publish an empty page under mu, before reading the guest bytes.
macro_rules! add_code_page {
    ($pg:ident, $e:ident, $t:ident, $pages:ident, $base:ident, $at:ident, $fail:expr) => {
        if $t.ncode as usize >= $t.code.len() {
            let cap = if $t.code.is_empty() { 16 } else { $t.code.len().saturating_mul(2) };
            let Some(mut grown) = crate::engine::Block::<CodeEntry>::zeroed(cap) else { return $fail };
            for (to, from) in grown.iter_mut().zip($t.code.iter()) {
                *to = *from;
            }
            $t.code = grown;
        }
        let Some(pg) = $pages.new_page() else { return $fail };
        // And the filter of compiled stores (jit/mod.rs, FILTER).
        #[cfg(feature = "aot")]
        crate::jit::code_map_add($t, $base >> 12);
        // Writers must see the page before its bytes are read (invalidate_pages).
        $e.nlive.store($t.ncode + 1, SeqCst);
        fence(SeqCst);
        let code = pg.seal();
        let mut k = $t.ncode as usize;
        while k > $at as usize {
            if let Some(c) = $t.code.get(k - 1).copied() {
                if let Some(slot) = $t.code.get_mut(k) {
                    *slot = c;
                }
            }
            k -= 1;
        }
        if let Some(slot) = $t.code.get_mut($at as usize) {
            *slot = CodeEntry { page: $base >> 12, code };
        }
        $t.ncode += 1;
        let Some($pg) = $e.page(code) else { return $fail }; // never: the page was sealed above
        #[cfg(armuser_jit_trace)]
        crate::engine::trace::put(crate::engine::trace::DECODE, &[crate::engine::trace::id($e), $pg.addr() as u32, ($base >> 12) as u32]);
        #[cfg(feature = "aot")]
        $pg.set_map_page($base >> 12);
    };
}

// Why fetch_slow has no page.
pub(crate) enum NoPage {
    Fault,    // cx.fault and cx.text are set
    Hostcall, // pc is in the hostcall region of the current layout
}

// The decoded page for a pc outside the direct region, with the record of pc filled: the page and the guest address of its first
// instruction. On a fault, NoPage::Fault with cx.fault and cx.text set. The page enters the table empty; whenever records of it are filled, nlive
// has counted the page since before the bytes are read (invalidate_pages).
#[cold]
#[inline(never)]
pub(crate) fn fetch_slow<'e>(e: &'e RawEngine, cx: &mut Ctx, pc: u64) -> Result<(Page<'e, Insn>, u64), NoPage> {
    // FAULT_NOMEM is the host's failure, not a fault of the guest: the text of the last fault stays (cpu.h).
    let mut fail = |code: u32, why: &str| {
        cx.fault = Fault { code, addr: pc, size: 4 };
        if code & FAULT_NOMEM == 0 {
            set_text(cx, why);
        }
        Err(NoPage::Fault)
    };
    let mut g = e.lock();
    let (l, t, pages) = g.parts();
    // Against the layout the records are filled from, which may be newer than the one the caller tested: the region comes before any mapping.
    if pc.wrapping_sub(l.hlo) < l.hsize {
        return Err(NoPage::Hostcall);
    }
    let region = (l.hlo, l.hsize);
    let Some(x) = find_extent(l, pc) else { return fail(ARMU_FAULT_FETCH, "instruction fetch outside mapped memory") };
    if x.prot & ARMU_PROT_X == 0 {
        return fail(ARMU_FAULT_FETCH | ARMU_FAULT_PROT, "instruction fetch from a non-executable region");
    }
    let base = pc & !(PAGE - 1);
    // an extent holds whole pages
    let Some(host) = x.host.held(l).sub(base - x.lo, PAGE) else { return fail(ARMU_FAULT_FETCH, "instruction fetch outside mapped memory") };
    let from = ((pc - base) >> 2) as usize;
    let at = code_lower(t, base >> 12);
    if let Some(c) = t.code.get(at as usize) {
        if at < t.ncode && c.page == base >> 12 {
            let Some(pg) = e.page_of(c.code) else { return fail(FAULT_NOMEM, "") }; // never: the table holds pages
            if !fill(&pages, pg, host, base, from, e.features_off(), region) {
                return fail(FAULT_NOMEM, "");
            }
            return Ok((pg, base));
        }
    }
    add_code_page!(pg, e, t, pages, base, at, fail(FAULT_NOMEM, ""));
    let Some(pg) = pg.view() else { return fail(FAULT_NOMEM, "") };
    if !fill(&pages, pg, host, base, from, e.features_off(), region) {
        return fail(FAULT_NOMEM, "");
    }
    Ok((pg, base))
}

// The decoded page for the 4 KiB page of the direct region that holds pc, at page index idx, with the record of pc filled. On a fault, None
// with cx.fault and cx.text set, as fetch_slow. This is the one place that decides whether a page of the region may be executed: under mu and
// against the current layout, so that a slot never holds a page the current layout does not make executable (engine.rs, Slot;
// proofs/core/CoreMap.tla, SlotSound).
#[cold]
#[inline(never)]
pub(crate) fn page_install<'e>(e: &'e RawEngine, cx: &mut Ctx, pc: u64, idx: u64) -> Option<Page<'e, Insn>> {
    let mut g = e.lock();
    let (l, _, pages) = g.parts(); // l may be newer than the caller's
    if idx < l.dsize / PAGE && !exec_at(l, l.dlo + idx * PAGE) {
        cx.fault = Fault { code: ARMU_FAULT_FETCH | ARMU_FAULT_PROT, addr: pc, size: 4 };
        set_text(cx, "instruction fetch from a non-executable region");
        return None;
    }
    // The bytes to decode. A page of a frame region without a frame has none: the run ends with ARMU_EV_NO_FRAME, and the fetch is made
    // again when the page has its frame. A slot gets a page only past this test, so a page that has decoded code has had a frame, and
    // whoever takes the frame away drops the code (mem.h, armu_mem_map_frames).
    let host = match region_page(l, idx, false) {
        Err(Miss::NoFrame) => {
            cx.fault = Fault { code: ARMU_FAULT_FETCH | FAULT_NO_FRAME, addr: pc, size: 4 };
            return None;
        }
        host => host.ok(),
    };
    let pg = host.and_then(|host| direct_page(e, l, &pages, idx, host, ((pc & (PAGE - 1)) >> 2) as usize));
    if pg.is_none() {
        cx.fault = Fault { code: FAULT_NOMEM, addr: pc, size: 4 };
    }
    pg
}

// The decoded page of the executable page idx of the direct region or the frame region of l, the current layout, from its slot or made
// now, with the records from index `from` filled (fill) from host, the bytes of the page (region_page). None if idx is outside the region
// or the allocator has no memory for the page or for the chunk of `from`.
fn direct_page<'e>(e: &'e RawEngine, l: &Layout, pages: &Pages, idx: u64, host: Span, from: usize) -> Option<Page<'e, Insn>> {
    if idx >= l.dsize / PAGE {
        return None;
    }
    let k = usize::try_from(idx).ok()?;
    let host = host.held(l);
    let pg = match e.page(l.slots().get(k)?.get()) {
        Some(pg) => pg,
        None => {
            let pg = e.page(pages.fill(l, k, pages.new_page()?))?;
            #[cfg(armuser_jit_trace)]
            crate::engine::trace::put(crate::engine::trace::DECODE, &[crate::engine::trace::id(e), pg.addr() as u32, ((l.dlo >> 12) + idx) as u32]);
            pg
        }
    };
    let pg = pg.view()?;
    // The hostcall region and the direct region never meet (set_hostcall_region, direct_layout): no word here is in it.
    fill(pages, pg, host, l.dlo + idx * PAGE, from, e.features_off(), (l.hlo, l.hsize)).then_some(pg)
}

#[cfg(feature = "aot")]
pub(crate) fn hostcall_words(l: &Layout, base: u64) -> core::ops::Range<usize> {
    let word = |addr: u64| addr.saturating_sub(base).min(PAGE).div_ceil(4) as usize;
    word(l.hlo)..word(l.hlo + l.hsize)
}

#[cfg(feature = "aot")]
pub(crate) fn fill_whole(e: &RawEngine, pg: Page<'_, Insn>, base: u64, words: Option<&mut [u32; PAGE_WORDS]>) -> Option<(Option<u32>, bool)> {
    let mut g = e.lock();
    let (l, t, pages) = g.parts();
    let off = base.wrapping_sub(l.dlo);
    let host = if off >= l.dsize {
        let at = code_lower(t, base >> 12);
        let held = t.code.get(at as usize).filter(|c| at < t.ncode && c.page == base >> 12).and_then(|c| e.page(c.code));
        if held.map(|p| p.addr()) != Some(pg.head.addr()) {
            return None;
        }
        let x = find_extent(l, base)?;
        if x.prot & ARMU_PROT_X == 0 {
            return None;
        }
        x.host.held(l).sub(base - x.lo, PAGE)?
    } else {
        let idx = off >> 12;
        let slot = usize::try_from(idx).ok().and_then(|k| l.slots().get(k))?;
        if e.page(slot.get()).map(|p| p.addr()) != Some(pg.head.addr()) {
            return None;
        }
        region_page(l, idx, false).ok()?.held(l)
    };
    let mut complete = true;
    let hostcalls = hostcall_words(l, base);
    for k in (0..hostcalls.start).chain(hostcalls.end..PAGE_WORDS) {
        if pg.load(k).is_empty() {
            complete &= fill(&pages, pg, host, base, k, e.features_off(), (l.hlo, l.hsize));
        }
    }
    let keyed = complete
        && hostcalls.is_empty()
        && words.is_some_and(|words| page_words(host, base, (l.hlo, l.hsize), words) && decoded_from(pg, base, words, e.features_off()));
    Some((complete.then_some(hostcalls.len() as u32), keyed))
}
#[cfg(feature = "jit")]
pub(crate) fn decoded_neighbor<'r>(m: &crate::vmem::Mem<'r>, base: u64) -> Option<Page<'r, Insn>> {
    let e = m.engine();
    let mut g = e.lock();
    let (l, t, _) = g.parts();
    let off = base.wrapping_sub(l.dlo);
    if off < l.dsize {
        return e.page_of(l.slots().get(usize::try_from(off >> 12).ok()?)?.get());
    }
    let at = code_lower(t, base >> 12);
    let c = t.code.get(at as usize).filter(|c| at < t.ncode && c.page == base >> 12)?;
    e.page_of(c.code)
}

// Whether the slot of the direct region or the code table holds pg at base still, as fill_whole asks first. A store or a
// change on another thread may retire the page while a worker compiles it (jit/container.rs, compile_page).
#[cfg(feature = "jit")]
pub(crate) fn holds(e: &RawEngine, pg: crate::engine::PageHead<'_>, base: u64) -> bool {
    #[cfg(feature = "aarch32")]
    if e.aarch32 {
        return e.arm_page(base, None).is_some_and(|p| p.addr() == pg.addr());
    }
    let mut g = e.lock();
    let (l, t, _) = g.parts();
    let off = base.wrapping_sub(l.dlo);
    let held = if off >= l.dsize {
        let at = code_lower(t, base >> 12);
        t.code.get(at as usize).filter(|c| at < t.ncode && c.page == base >> 12).and_then(|c| e.page(c.code))
    } else {
        usize::try_from(off >> 12).ok().and_then(|k| l.slots().get(k)).and_then(|s| e.page(s.get()))
    };
    held.map(|p| p.addr()) == Some(pg.addr())
}
// Every decoded word of the page is what fill decodes from words now.
#[cfg(feature = "aot")]
fn decoded_from(pg: Page<'_, Insn>, base: u64, words: &[u32; PAGE_WORDS], off: u64) -> bool {
    words.iter().enumerate().all(|(k, &w)| {
        pg.load(k)
            .insn()
            .is_none_or(|i| *i == decode_for(w, base.wrapping_add(4 * k as u64), off).unwrap_or(Insn { op: Op::BAD, imm: w as i64, ..EMPTY }))
    })
}
#[cfg(feature = "aot")]
fn page_words(host: Vol<'_>, base: u64, (hlo, hsize): (u64, u64), words: &mut [u32; PAGE_WORDS]) -> bool {
    for (k, w) in words.iter_mut().enumerate() {
        *w = host.load::<u32>(4 * k as u64).unwrap_or(0);
    }
    hsize == 0 || base.wrapping_add(PAGE) <= hlo || base >= hlo.wrapping_add(hsize)
}

// Drop the decoded pages overlapping [addr, addr + size) and, if one went, tell every cpu (ATTN_CODE): armu_code_invalidate, for a caller
// outside a run, which then frees the retired pages no cpu can reach.
pub fn code_invalidate(e: &RawEngine, addr: u64, size: u64) {
    code_drop(e, addr, size).collect();
}

// The guest's ic ivau: the same without the collection, for a cpu inside an instruction (engine.rs). The address is the guest's, and
// its top byte is ignored as that of a data access is (untag): the probe of the instruction looked at the address without the tag,
// and with the tag left on the call would find no code, and the guest would go on running what it had just replaced.
// The instruction cache is indexed by physical address (CTR_EL0.L1Ip), so this serves every address of the bytes: those of the alias range too.
pub fn code_invalidate_running(e: &RawEngine, addr: u64, size: u64) {
    code_drop(e, untag(addr), size);
    let (lo, hi) = (e.alias_lo.load(SeqCst), e.alias_hi.load(SeqCst));
    if hi > lo {
        code_drop(e, lo, hi - lo);
    }
}

// A range without a decoded page tells nobody, as a guest store does (invalidate_pages): the attention bit costs a cpu the page its
// next run would start in and the pages it remembers, and the embedder of a guest whose every system call writes guest memory calls
// this for each of them.
fn code_drop(e: &RawEngine, addr: u64, size: u64) -> MuGuard<'_> {
    let mut g = e.lock();
    let (l, t, pages) = g.parts();
    let mut went = false;
    if size != 0 {
        let end = addr.saturating_add(size - 1); // inclusive, clamped at 2^64
        if l.dsize != 0 {
            let dend = l.dlo + (l.dsize - 1);
            if end >= l.dlo && addr <= dend {
                let (from, to) = (addr.max(l.dlo) - l.dlo, end.min(dend) - l.dlo);
                went |= pages.clear(l, from / PAGE, to / PAGE);
            }
        }
        let first = addr >> 12;
        went |= drop_code_pages(t, &pages, first, end >> 12);
    }
    if went {
        raise_attn(&g);
        e.nlive.store(g.table().ncode, SeqCst);
    }
    g
}

// The instruction word at pc on any path, or 0 if it cannot be read.
pub fn peek_word(l: &Layout, pc: u64) -> u32 {
    let mut w = [0u8; 4];
    if check_range(l, pc, 4, 0).0 == Range::Ok {
        copy_range(l, pc, Vol::of_slice(&mut w), false);
    }
    u32::from_le_bytes(w)
}

// ---- the work of the C functions ----

// The arguments of armu_mem_map_direct that need no layout to check.
fn direct_args(lo: u64, size: u64, prot: u32) -> bool {
    (lo | size) & (PAGE - 1) == 0 && size >= PAGE && prot & !7 == 0 && prot != 0 && lo.checked_add(size).is_some_and(|end| end < 1 << 55)
}

// The layout that old becomes by armu_mem_map_direct, without its slot table. Ok(None): the region is already this one.
fn direct_layout(old: &Layout, lo: u64, size: u64, host: Span, prot: u32) -> Result<Option<NewLayout>, i32> {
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
fn frames_layout(old: &Layout, lo: u64, size: u64, table: Frames, prot: u32) -> Result<Option<NewLayout>, i32> {
    // Below 2^55 for the reason of direct_layout: the inline test compares whole addresses (vmem.rs, FrameView::at, and its harness).
    // Reads and writes of every page: the inline test has no permission to look at, and a page that must not be read or written yet
    // is a page without a frame.
    if (lo | size) & (PAGE - 1) != 0
        || size < PAGE
        || prot & !(ARMU_PROT_X | ARMU_FRAMES_CLEAN_BIT) != FRAMES_PROT
        || lo.checked_add(size).is_none_or(|end| end >= 1 << 55)
        || table.len() as u64 != size / PAGE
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
pub(crate) fn direct(e: &RawEngine, lo: u64, size: u64, host: Span, prot: u32, keep: Option<HostAlloc>) -> i32 {
    #[cfg(feature = "aarch32")]
    if e.aarch32 && lo.saturating_add(size) > 1 << 32 {
        return ARMU_ERR_SIZE;
    }
    let Some(op) = e.change() else { return ARMU_ERR_BUSY };
    let l = direct_layout(op.current(), lo, size, host, prot);
    install_region(e, op, l, keep)
}

// armu_mem_map_frames. table is the caller's, with its frames, until the engine is freed.
pub(crate) fn frames(e: &RawEngine, lo: u64, size: u64, table: Frames, prot: u32) -> i32 {
    #[cfg(feature = "aarch32")]
    if e.aarch32 && lo.saturating_add(size) > 1 << 32 {
        return ARMU_ERR_SIZE;
    }
    let Some(op) = e.change() else { return ARMU_ERR_BUSY };
    let l = frames_layout(op.current(), lo, size, table, prot);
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
    sweep_behind(&mut op, gen, true);
    ARMU_OK
}

// The layout that old becomes when the pages [addr, addr + size) of its direct region are made executable (on) or not executable.
// Ok(None): nothing changes.
fn exec_layout(old: &Layout, addr: u64, size: u64, on: bool) -> Result<Option<NewLayout>, i32> {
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
    let n = exec_edit(old.exec(), room, addr, end, on);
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
pub fn region_set_exec(e: &RawEngine, addr: u64, size: u64, on: bool) -> i32 {
    let Some(mut op) = e.change() else { return ARMU_ERR_BUSY };
    let gen = {
        let old = op.current();
        let l = match exec_layout(old, addr, size, on) {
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
        sweep_behind(&mut op, gen, false);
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
    let gen = publish(&op, l, None, gone.is_some(), gone);
    sweep_behind(&mut op, gen, gone.is_some());
    ARMU_OK
}

// armu_engine_set_breakpoints
pub fn set_breakpoints(e: &RawEngine, addrs: &[u64]) -> i32 {
    if addrs.len() > u32::MAX as usize {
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
    let gen = publish(&op, l, None, false, None);
    sweep_behind(&mut op, gen, false);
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
        _ => ARMU_ERR_UNMAPPED,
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
    copy_range(l, addr, buf, false);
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
        let s = seg_at(l, addr, false).map_err(|_| ARMU_ERR_UNMAPPED)?;
        if size - 1 > s.span {
            return Err(ARMU_ERR_ARG);
        }
        // The caller may store through the pointer, which the engine does not see: a clean page is not clean any more.
        return seg_at(l, addr, true).map(|s| s.host.host_addr()).map_err(|_| ARMU_ERR_UNMAPPED);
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
        copy_range(l, addr, buf, true);
    }
    code_invalidate(e, addr, buf.len());
    ARMU_OK
}

#[cfg(feature = "aarch32")]
#[path = "memory/a32.rs"]
mod a32;
