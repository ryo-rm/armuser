#![forbid(unsafe_code)]

use super::*;

// First table index whose page is >= pg.
pub(super) fn code_lower(t: &Table, pg: u64) -> u32 {
    let (mut lo, mut hi) = (0u32, t.ncode);
    while lo < hi {
        let m = lo + (hi - lo) / 2;
        if t.code.get(index(m)).is_some_and(|c| c.page < pg) {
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
pub(super) fn drop_code_pages(t: &mut Table, pages: &Pages, first: u64, last: u64) -> bool {
    // Stores above the last decoded page skip the search (wasm32 STR X, 0.79x).
    if t.ncode.checked_sub(1).and_then(|i| t.code.get(index(i))).is_some_and(|c| c.page < first) {
        return false;
    }
    let from = code_lower(t, first);
    let mut to = from;
    while to < t.ncode && t.code.get(index(to)).is_some_and(|c| c.page <= last) {
        to += 1;
    }
    if to == from {
        return false;
    }
    for c in t.code.iter().take(index(to)).skip(index(from)) {
        pages.retire(c.code);
    }
    let gap = index(to - from);
    for k in index(to)..index(t.ncode) {
        if let (Some(c), Some(k)) = (t.code.get(k).copied(), k.checked_sub(gap)) {
            if let Some(slot) = t.code.get_mut(k) {
                *slot = c;
            }
        }
    }
    t.ncode -= to - from;
    true
}

#[cfg(target_arch = "wasm32")]
impl Table {
    #[inline(always)]
    fn data_page(&mut self, page: u64) -> Option<&mut u64> {
        let slot = index(low32(page)) & (self.data_pages.len() - 1);
        self.data_pages.get_mut(slot)
    }
}

// A guest write to the page map has stored its bytes: drop the decoded pages it touches. The order is the store, then this; and here the
// fence, then nlive. fetch_slow does the mirror image (nlive, fence, then the bytes), so either this sees the page being decoded and
// drops it, or the decoder reads the new bytes (proofs/core/CoreMap.tla, late_nlive and early_invalidate). The caller is a cpu inside an
// instruction, maybe one of the page it retires: it does not collect (engine.rs).
#[inline(always)]
pub(super) fn invalidate_pages(e: &RawEngine, addr: u64, n: u64) {
    fence(SeqCst);
    if e.nlive.load(SeqCst) == 0 {
        return;
    }
    invalidate_live_pages(e, addr, n);
}

#[cfg_attr(target_arch = "wasm32", inline(always))]
#[cfg_attr(not(target_arch = "wasm32"), inline(never))]
fn invalidate_live_pages(e: &RawEngine, addr: u64, n: u64) {
    let last = addr.saturating_add(n.saturating_sub(1));
    let mut g = e.lock();
    let (_, t, pages) = g.parts();
    // Under mu this store leaves its page without decoded code. A later
    // add_code_page evicts the hint before any other store can use it.
    let first = addr >> 12;
    #[cfg(target_arch = "wasm32")]
    if first == last >> 12 {
        if let Some(slot) = t.data_page(first) {
            if *slot == first {
                return;
            }
            *slot = first;
        }
    }
    if drop_code_pages(t, &pages, first, last >> 12) {
        raise_attn(&g);
        e.nlive.store(g.table().ncode, SeqCst);
    }
}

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

struct Code<'a> {
    host: Vol<'a>,
    base: u64,
    off: u64,
    hostcalls: (u64, u64),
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
fn fill(pages: &Pages, pg: Page<'_, Insn>, from: usize, code: &Code<'_>) -> bool {
    let Code { host, base, off, hostcalls: (hlo, hsize) } = *code;
    // Start at the requested word. Skipping a zipped iterator walks the prefix on wasm32.
    for k in from..PAGE_WORDS {
        let at = crate::bits::length(k) << 2;
        if base.wrapping_add(at).wrapping_sub(hlo) < hsize {
            return k != from;
        }
        let Some(rec) = pages.rec(pg, k) else { return k != from };
        if !rec.load().is_empty() {
            break;
        }
        // A word the decoder refuses keeps its bits in the record (imm): the event of a cpu that runs into it names the word that
        // was decoded, which the guest may have stored over since (run.rs, finish).
        let i =
            match host.load::<u32>(at).map(|w| decode_for(w, base.wrapping_add(at), off).unwrap_or(Insn { op: Op::BAD, imm: i64::from(w), ..EMPTY }))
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

pub(super) struct CodeSlot {
    pub(super) base: u64,
    pub(super) at: u32,
}

// Publish an empty page under mu before reading the guest bytes.
pub(super) fn add_code_page<'e>(e: &'e RawEngine, t: &mut Table, pages: &Pages, slot: CodeSlot) -> Option<crate::engine::PageHead<'e>> {
    let CodeSlot { base, at } = slot;
    if index(t.ncode) >= t.code.len() {
        let cap = if t.code.is_empty() { 16 } else { t.code.len().saturating_mul(2) };
        let mut grown = crate::engine::Block::<CodeEntry>::zeroed(cap)?;
        for (to, from) in grown.iter_mut().zip(t.code.iter()) {
            *to = *from;
        }
        t.code = grown;
    }
    let count = t.ncode.checked_add(1)?;
    let pg = pages.new_page()?;
    #[cfg(feature = "aot")]
    crate::jit::code_map_add(t, base >> 12);
    let entries = t.code.get_mut(index(at)..index(count))?;
    // Writers must see the page before its bytes are read (invalidate_pages).
    e.nlive.store(count, SeqCst);
    fence(SeqCst);
    let code = pg.seal();
    let mut next = CodeEntry { page: base >> 12, code };
    for entry in entries {
        core::mem::swap(entry, &mut next);
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(slot) = t.data_page(base >> 12) {
        *slot = u64::MAX;
    }
    t.ncode = count;
    let pg = e.page(code)?;
    #[cfg(armuser_jit_trace)]
    crate::engine::trace::put(
        crate::engine::trace::DECODE,
        &[crate::engine::trace::id(e), low32(u64::try_from(pg.addr()).unwrap_or_default()), low32(base >> 12)],
    );
    #[cfg(feature = "aot")]
    pg.set_map_page(base >> 12);
    Some(pg)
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

    let Some(x) = find_extent(l, pc) else { return fail(ARMU_FAULT_FETCH, "instruction fetch outside mapped memory") };
    if x.prot & ARMU_PROT_X == 0 {
        return fail(ARMU_FAULT_FETCH | ARMU_FAULT_PROT, "instruction fetch from a non-executable region");
    }
    let base = pc & !(PAGE - 1);
    // an extent holds whole pages
    let Some(host) = x.host.held(l).sub(base - x.lo, PAGE) else { return fail(ARMU_FAULT_FETCH, "instruction fetch outside mapped memory") };
    let code = Code { host, base, off: e.features_off(), hostcalls: (l.hlo, l.hsize) };
    let from = index(low32(pc - base) >> 2);
    let at = code_lower(t, base >> 12);
    if let Some(c) = t.code.get(index(at)) {
        if at < t.ncode && c.page == base >> 12 {
            let Some(pg) = e.page_of(c.code) else { return fail(FAULT_NOMEM, "") }; // never: the table holds pages
            if !fill(&pages, pg, from, &code) {
                return fail(FAULT_NOMEM, "");
            }
            return Ok((pg, base));
        }
    }
    let Some(pg) = add_code_page(e, t, &pages, CodeSlot { base, at }) else { return fail(FAULT_NOMEM, "") };
    let Some(pg) = pg.view() else { return fail(FAULT_NOMEM, "") };
    if !fill(&pages, pg, from, &code) {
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
    let host = match region_page(l, idx, Transfer::Read) {
        Err(Miss::NoFrame) => {
            cx.fault = Fault { code: ARMU_FAULT_FETCH | FAULT_NO_FRAME, addr: pc, size: 4 };
            return None;
        }
        Ok(host) => Some(host),
        Err(Miss::Unmapped) => None,
    };
    let pg = host.and_then(|host| direct_page(e, l, &pages, RegionPage { idx, host, from: index(low32(pc & (PAGE - 1)) >> 2) }));
    if pg.is_none() {
        cx.fault = Fault { code: FAULT_NOMEM, addr: pc, size: 4 };
    }
    pg
}

struct RegionPage {
    idx: u64,
    host: Span,
    from: usize,
}

// The decoded page of the executable page idx of the direct region or the frame region of l, the current layout, from its slot or made
// now, with the records from index `from` filled (fill) from host, the bytes of the page (region_page). None if idx is outside the region
// or the allocator has no memory for the page or for the chunk of `from`.
fn direct_page<'e>(e: &'e RawEngine, l: &Layout, pages: &Pages, source: RegionPage) -> Option<Page<'e, Insn>> {
    let RegionPage { idx, host, from } = source;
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
            crate::engine::trace::put(
                crate::engine::trace::DECODE,
                &[crate::engine::trace::id(e), low32(u64::try_from(pg.addr()).unwrap_or_default()), low32((l.dlo >> 12) + idx)],
            );
            pg
        }
    };
    let pg = pg.view()?;
    // The hostcall region and the direct region never meet (set_hostcall_region, direct_layout): no word here is in it.
    fill(pages, pg, from, &Code { host, base: l.dlo + idx * PAGE, off: e.features_off(), hostcalls: (l.hlo, l.hsize) }).then_some(pg)
}

#[cfg(feature = "aot")]
pub(crate) fn hostcall_words(l: &Layout, base: u64) -> core::ops::Range<usize> {
    let word = |addr: u64| index(low32(addr.saturating_sub(base).min(PAGE).div_ceil(4)));
    word(l.hlo)..word(l.hlo + l.hsize)
}

#[cfg(feature = "aot")]
pub(crate) fn fill_whole(e: &RawEngine, pg: Page<'_, Insn>, base: u64, words: Option<&mut [u32; PAGE_WORDS]>) -> Option<(Option<u32>, bool)> {
    let mut g = e.lock();
    let (l, t, pages) = g.parts();
    let off = base.wrapping_sub(l.dlo);
    let host = if off >= l.dsize {
        let at = code_lower(t, base >> 12);
        let held = t.code.get(index(at)).filter(|c| at < t.ncode && c.page == base >> 12).and_then(|c| e.page(c.code));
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
        region_page(l, idx, Transfer::Read).ok()?.held(l)
    };
    let mut complete = true;
    let hostcalls = hostcall_words(l, base);
    for k in (0..hostcalls.start).chain(hostcalls.end..PAGE_WORDS) {
        if pg.load(k).is_empty() {
            complete &= fill(&pages, pg, k, &Code { host, base, off: e.features_off(), hostcalls: (l.hlo, l.hsize) });
        }
    }
    let keyed = complete
        && hostcalls.is_empty()
        && words.is_some_and(|words| page_words(host, base, (l.hlo, l.hsize), words) && decoded_from(pg, base, words, e.features_off()));
    Some((complete.then_some(u32::try_from(hostcalls.len()).ok()?), keyed))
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
    let c = t.code.get(index(at)).filter(|c| at < t.ncode && c.page == base >> 12)?;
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
        t.code.get(index(at)).filter(|c| at < t.ncode && c.page == base >> 12).and_then(|c| e.page(c.code))
    } else {
        usize::try_from(off >> 12).ok().and_then(|k| l.slots().get(k)).and_then(|s| e.page(s.get()))
    };
    held.map(|p| p.addr()) == Some(pg.addr())
}
// Every decoded word of the page is what fill decodes from words now.
#[cfg(feature = "aot")]
fn decoded_from(pg: Page<'_, Insn>, base: u64, words: &[u32; PAGE_WORDS], off: u64) -> bool {
    words.iter().zip((0..PAGE).step_by(4)).enumerate().all(|(k, (&w, at))| {
        pg.load(k).insn().is_none_or(|i| *i == decode_for(w, base.wrapping_add(at), off).unwrap_or(Insn { op: Op::BAD, imm: i64::from(w), ..EMPTY }))
    })
}
#[cfg(feature = "aot")]
pub(super) fn page_words(host: Vol<'_>, base: u64, (hlo, hsize): (u64, u64), words: &mut [u32; PAGE_WORDS]) -> bool {
    for (w, at) in words.iter_mut().zip((0..PAGE).step_by(4)) {
        *w = host.load::<u32>(at).unwrap_or(0);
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
        copy_range(l, pc, Vol::of_slice(&mut w), Transfer::Read);
    }
    u32::from_le_bytes(w)
}
