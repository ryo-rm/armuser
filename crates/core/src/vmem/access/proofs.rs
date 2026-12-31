use super::cache::Near;
use super::*;

// Kani checks every offset and access against its backing object. The pin keeps remembered
// pages alive until a checkpoint. That lifetime assumption is checked by CoreMap.tla.
use crate::engine::{CpuShared, Gate};

const N: usize = 32;
const PAGE_BYTES: usize = 4096;
const _: () = assert!(PAGE == 4096);

// A subspan fits exactly when its entire range is in bounds. Joining adjacent parts recovers the suffix.
#[kani::proof]
fn a_part_of_a_span_lies_inside_it() {
    let mut object = [0u8; N];
    let whole = model_span(&mut object, kani::any_where(|&len: &u64| len <= length(N)));
    let (off, len): (u64, u64) = (kani::any(), kani::any());
    let fits = off <= whole.len() && len <= whole.len() - off;
    match whole.sub(off, len) {
        Some(part) => {
            // SAFETY: a successful sub must start within the backing object, possibly at its end.
            assert!(fits && part.len() == len && part.address() == unsafe { whole.address().add(usize::try_from(off).unwrap_or_default()) });
            let rest = whole.sub(off + len, whole.len() - off - len);
            assert!(rest.is_some());
            let both = rest.and_then(|tail| part.join(&tail));
            assert!(both.is_some_and(|both| both.address() == part.address() && both.len() == whole.len() - off));
            kani::cover!(len == length(N));
        }
        None => assert!(!fits),
    }
}

// Vol rejects accesses beyond the backing object and atomics misaligned for their unit.
#[kani::proof]
#[kani::unwind(34)]
fn an_access_stays_inside_its_span() {
    let (mut object, mut other) = ([0u8; N], [0u8; N]);
    let len: u64 = kani::any_where(|&len: &u64| len <= length(N));
    let v = Vol::model(&mut object, len);
    let (off, n): (u64, u64) = (kani::any(), kani::any());
    let fits = |n: u64| off <= len && n <= len - off;
    match kani::any::<u8>() {
        0 => assert!(v.load::<u64>(off).is_some() == fits(8)),
        1 => assert!(v.load::<u8>(off).is_some() == fits(1)),
        2 => assert!(v.load::<u32>(off).is_some() == fits(4)),
        3 => assert!(v.load::<u16>(off).is_some() == fits(2)),
        4 => {
            // out of the span and into it; the other end is a buffer of the caller
            let buf = Vol::of_slice(&mut other);
            let ok = if kani::any() { v.copy_to(&buf, n) } else { buf.copy_to(&v, n) };
            assert!(ok == (n <= len));
        }
        5 => drop(v.peek(kani::any())),
        6 => {
            if let Some(part) = v.sub(off, n) {
                assert!(fits(n) && part.len() == n);
                assert!(part.from(0).is_some_and(|p| p.len() == n));
                assert!(n == 0 || part.load::<u8>(n - 1).is_some());
            }
        }
        _ => {
            let n: u32 = kani::any();
            if let Some(t) = v.from(off).and_then(|p| p.atom(n)) {
                assert!(fits(u64::from(n)) && (n == 1 || n == 2 || n == 4 || n == 8 || n == 16));
                // SAFETY: fits puts off inside the host object.
                assert!(
                    t.address() == unsafe { v.host_addr().add(usize::try_from(off).unwrap_or_default()) }
                        && t.address().addr() % (if n == 16 { 8 } else { index(n) }) == 0
                );
                let (lo, hi) = (t.half(0), t.half(1));
                match kani::any::<u8>() {
                    0 => drop(lo.load()),
                    1 => hi.store(kani::any()),
                    2 => drop(hi.cas(kani::any(), kani::any())),
                    _ => drop(lo.rmw(Rmw::Add, kani::any())),
                }
                kani::cover!(n == 16);
            }
        }
    }
}

// Any view a cpu can hold: none (size and prot 0), or a region of whole pages that does not wrap (memory.rs, direct_layout, refuses any other).
fn any_view(host: *mut u8) -> View {
    let d = View::model(host);
    let (lo, size, prot) = d.bounds();
    kani::assume(if size == 0 { prot == 0 } else { size >= PAGE && prot != 0 && prot <= 7 && lo.checked_add(size).is_some() });
    d
}

// View::miss is exact for both bounds and permissions, including the empty view.
#[kani::proof]
fn fast_path_is_exactly_the_region() {
    let d = any_view(core::ptr::null_mut());
    let (a, n, need): (u64, u32, u32) = (kani::any(), kani::any(), kani::any());
    kani::assume(n <= 16);
    let (lo, size, prot) = d.bounds();
    let inside = size >= u64::from(n) && a >= lo && a - lo <= size - u64::from(n);
    assert!(!d.miss(a, n, need) == (inside && prot & need != 0));
    kani::cover!(!d.miss(a, n, ARMU_PROT_R) && n == 16);
    kani::cover!(d.miss(a, n, ARMU_PROT_R) && inside);
}

// Top-byte ignore is done on the miss side only (memory.rs, untag). For a region that ends below 2^55 that loses nothing: an address that takes the fast
// path there has no tag, so both sides translate the same address. A region placed higher is refused (memory.rs, direct_layout).
#[kani::proof]
fn fast_path_address_has_no_tag() {
    let d = any_view(core::ptr::null_mut());
    let (lo, size, _) = d.bounds();
    kani::assume(size != 0 && lo + size < 1 << 55);
    let (a, n): (u64, u32) = (kani::any(), kani::any());
    kani::assume(n <= 16);
    if !d.miss(a, n, kani::any()) {
        assert!(a >> 55 == 0);
    }
    kani::cover!(!d.miss(a, n, ARMU_PROT_R));
}

// The miss side for the harness below: the access faults. The real one is safe code that the C++ unit tests and Miri test.
fn miss_rd(_m: &mut Mem, _a: u64, _n: u32, _out: &mut [u8; 16]) -> bool {
    false
}
fn miss_wr(_m: &mut Mem, _a: u64, _src: &[u8; 16], _n: u32) -> bool {
    false
}
fn miss_atom<'m>(_m: &'m mut Mem, _a: u64, _n: u32, _need: u32, _told: Option<u64>) -> Option<Atom<'m>> {
    None
}
// The page map for the harnesses below: no page, so a cpu remembers only what a harness puts into its tables.
fn miss_page(_l: &Layout, _a: u64, _need: u32) -> Option<Span> {
    None
}
fn wrote_nothing(_e: &RawEngine, _a: u64, _n: u32) {}

// All fast transfers must fit in one page at any guest address. Byte transfers clamp arbitrary counts to 16.
#[kani::proof]
#[kani::unwind(4)]
#[kani::stub(crate::memory::mem_slow_rd, miss_rd)]
#[kani::stub(crate::memory::mem_slow_wr, miss_wr)]
#[kani::stub(crate::memory::mem_miss, miss_atom)]
#[kani::stub(Mem::cached, Mem::empty_page_map)]
#[kani::stub(Mem::near, Mem::empty_page_map)]
fn fast_access_stays_in_the_region() {
    let eng = RawEngine::model();
    let (sh, mut cx) = (CpuShared::model(), Ctx::new());
    let Some(mut running) = Gate::model(&sh, eng).enter() else { return };
    let mut m = Mem::new(Pin::new(&mut running).0, &mut cx);
    let mut page = [0u8; PAGE_BYTES];
    m.d = any_view(page.as_mut_ptr());
    let (lo, size, prot) = m.d.bounds();
    kani::assume(size == PAGE);
    let (d, a): (View, u64) = (m.d, kani::any());
    match kani::any::<u8>() {
        0 => drop(m.ld::<u64>(a)),
        1 => drop(m.ld::<u8>(a)),
        2 => drop(m.st::<u32>(a, kani::any())),
        3 => drop(m.st::<u16>(a, kani::any())),
        4 => drop(m.rdn(a, kani::any())),
        5 => drop(m.wrn(a, &[0u8; 16], kani::any())),
        // a pair in the region is one access; one that ends outside it is two, and the half outside faults here
        6 => assert!(m.ld2::<u64>(a).is_some() == !d.miss(a, 16, ARMU_PROT_R)),
        7 => assert!(m.st2::<u32>(a, kani::any(), kani::any()) == !d.miss(a, 8, ARMU_PROT_W)),
        _ => {
            let (n, need): (u32, u32) = (kani::any(), kani::any());
            kani::assume(n == 1 || n == 2 || n == 4 || n == 8 || n == 16);
            kani::assume(need == ARMU_PROT_R || need == ARMU_PROT_W);
            assert!(m.probe(a, n, need) == !d.miss(a, n, need));
            let unused = m.atom_unused(a, n, need); // the check alone answers as the access does
            let both = kani::any();
            if let Some(t) = if both { m.atom_rw(a, n, 0) } else { m.atom(a, n, need, 0) } {
                assert!(both || unused);
                assert!(!both || prot & 3 == 3);
                // SAFETY: a successful atomic access must be inside this single page.
                assert!(t.address() == unsafe { page.as_mut_ptr().add(index(low32(a - lo))) });
                drop(t.half(0).load());
                t.half(1).store(kani::any());
                kani::cover!(n == 16);
                kani::cover!(both);
            }
        }
    }
}

// The direct and frame proofs leave both tables empty. Verify that fallback separately to
// avoid expanding 64 slots twice at every access.
impl Mem<'_> {
    fn empty_page_map(&mut self, _a: u64, n: u32, access: Access) -> Option<Span> {
        let need = access.permission();
        assert!(self.pin.latest().extents().is_empty() && self.cx.hook.is_none() && !self.pin.near().used);
        assert!(n <= 16 && (need == ARMU_PROT_R || need == ARMU_PROT_W));
        None
    }
}

#[kani::proof]
#[kani::unwind(4)]
fn an_empty_page_map_cannot_remember_a_page() {
    let eng = RawEngine::model();
    let (sh, mut cx) = (CpuShared::model(), Ctx::new());
    let Some(mut running) = Gate::model(&sh, eng).enter() else { return };
    let mut m = Mem::new(Pin::new(&mut running).0, &mut cx);
    let a = kani::any();
    let n = kani::any_where(|&n: &u32| n <= 16);
    let access = if kani::any() { Access::Read } else { Access::Write };
    // Both tables stay empty after a miss, including when the other half of a pair looks up another page.
    let slot = kani::any_where(|&i: &usize| i < NEAR);
    let empty = |m: &mut Mem| {
        let kept = m.pin.near();
        !kept.used && kept.rd.empty_at(slot) && kept.wr.empty_at(slot)
    };
    let gen = m.pin.near().gen;
    assert!(empty(&mut m));
    assert!(m.near(a, n, access).is_none());
    assert!(empty(&mut m) && m.pin.near().gen == gen);
    kani::cover!(n == 16 && access == Access::Read && a & (PAGE - 1) == PAGE - 16);
    kani::cover!(n == 0 && access == Access::Write);
}

// Two pages below 2^55, each absent, clean or dirty. Check the table lookup, the untagged
// address, the clean bit on writes and every access, including pairs split across frames.
// Each nonnull frame covers one page aligned to two bytes, as Frames::from_raw requires.
#[kani::proof]
#[kani::unwind(4)]
#[kani::stub(crate::memory::mem_slow_rd, miss_rd)]
#[kani::stub(crate::memory::mem_slow_wr, miss_wr)]
#[kani::stub(crate::memory::mem_miss, miss_atom)]
#[kani::stub(Mem::cached, Mem::empty_page_map)]
#[kani::stub(Mem::near, Mem::empty_page_map)]
fn frame_access_stays_in_the_frame_of_its_page() {
    let eng = RawEngine::model();
    let (sh, mut cx) = (CpuShared::model(), Ctx::new());
    let Some(mut running) = Gate::model(&sh, eng).enter() else { return };
    let mut m = Mem::new(Pin::new(&mut running).0, &mut cx);
    let (mut first, mut second) = ([0u16; PAGE_BYTES / 2], [0u16; PAGE_BYTES / 2]);
    let clean: usize = if kani::any() { 1 } else { 0 };
    // A frame, clean or not where the table has the bit, or none.
    let word = |frame: *mut u8| match kani::any::<u8>() {
        0 => core::ptr::null_mut(),
        1 if clean != 0 => frame.map_addr(|a| a | 1),
        _ => frame,
    };
    let (f0, f1) = (first.as_mut_ptr().cast::<u8>(), second.as_mut_ptr().cast::<u8>());
    let table = [AtomicPtr::new(word(f0)), AtomicPtr::new(word(f1))];
    let lo: u64 = kani::any();
    kani::assume(lo & (PAGE - 1) == 0 && lo < (1 << 55) - 2 * PAGE);
    m.f = FrameView::model(lo, &table, clean);
    let f = m.f;
    let (a, n): (u64, u32) = (kani::any(), kani::any());
    kani::assume(n <= 16);
    let off = a.wrapping_sub(lo);
    let [low, high] = &table;
    let word_of = |off: u64| if off < PAGE { low.load(Acquire) } else { high.load(Acquire) };
    let frame_of = |off: u64| word_of(off).map_addr(|a| a & !clean);
    let frame = frame_of(off);
    // The n bytes at off, an offset from lo, lie in one page of the region that has a frame, and for a write a frame that is not clean.
    let in_frame = |off: u64, n: u64| off < 2 * PAGE && (off & (PAGE - 1)) + n <= PAGE && !frame_of(off).is_null();
    let writable = |off: u64, n: u64| in_frame(off, n) && word_of(off).addr() & clean == 0;
    let inside = in_frame(off, u64::from(n));
    let write: bool = kani::any();
    let access = if write { Access::Write } else { Access::Read };
    match f.at(a, n, access) {
        Some(p) => {
            // SAFETY: inside requires a live frame, and the offset is masked to one page.
            assert!(
                inside
                    && (!write || writable(off, u64::from(n)))
                    && a >> 55 == 0
                    && p.address() == unsafe { frame.add(index(low32(off & (PAGE - 1)))) }
            )
        }
        None => assert!(!inside || (write && !writable(off, u64::from(n)))),
    }
    assert!(f.holds(a) == (off < 2 * PAGE));
    match kani::any::<u8>() {
        0 => assert!(m.ld::<u64>(a).is_some() == f.at(a, 8, Access::Read).is_some()),
        1 => drop(m.ld::<u8>(a)),
        2 => assert!(m.st::<u32>(a, kani::any()) == f.at(a, 4, Access::Write).is_some()),
        3 => drop(m.st::<u16>(a, kani::any())),
        4 => drop(m.rdn(a, kani::any())),
        5 => drop(m.wrn(a, &[0u8; 16], kani::any())),
        6 => {
            assert!(m.ld2::<u64>(a).is_some() == (in_frame(off, 8) && in_frame(off.wrapping_add(8), 8)));
            kani::cover!(off == PAGE - 8 && in_frame(off, 8) && in_frame(PAGE, 8));
        }
        7 => assert!(m.st2::<u32>(a, kani::any(), kani::any()) == (writable(off, 4) && writable(off.wrapping_add(4), 4))),
        _ => {
            let need: u32 = kani::any();
            kani::assume(n == 1 || n == 2 || n == 4 || n == 8 || n == 16);
            kani::assume(need == ARMU_PROT_R || need == ARMU_PROT_W);
            assert!(m.probe(a, n, need) == inside);
            let rw: bool = kani::any();
            if let Some(t) = if rw { m.atom_rw(a, n, 0) } else { m.atom(a, n, need, 0) } {
                assert!(
                    // SAFETY: inside requires a live frame, and the offset is masked to one page.
                    inside
                        && ((!rw && need == ARMU_PROT_R) || writable(off, u64::from(n)))
                        && t.address() == unsafe { frame.add(index(low32(off & (PAGE - 1)))) }
                );
                drop(t.half(0).load());
                t.half(1).store(kani::any());
                kani::cover!(n == 16);
            }
        }
    }
    kani::cover!(inside && n == 16 && off == 2 * PAGE - 16);
    kani::cover!(off < 2 * PAGE && frame.is_null());
    kani::cover!(inside && clean != 0 && !writable(off, u64::from(n)));
}

// Only a write clears the clean bit. Both lookups return the untagged pointer or no frame.
#[kani::proof]
fn a_write_clears_the_clean_bit_and_keeps_the_frame() {
    let (mut first, mut second) = ([0u16; PAGE_BYTES / 2], [0u16; PAGE_BYTES / 2]);
    let clean: bool = kani::any();
    let word = |frame: *mut u8| match kani::any::<u8>() {
        0 => core::ptr::null_mut(),
        1 if clean => frame.map_addr(|a| a | 1),
        _ => frame,
    };
    let (f0, f1) = (first.as_mut_ptr().cast::<u8>(), second.as_mut_ptr().cast::<u8>());
    let table = [AtomicPtr::new(word(f0)), AtomicPtr::new(word(f1))];
    // SAFETY: both atomic slots and the two page-sized backing objects live through every access.
    let raw = unsafe { Frames::from_raw(table.as_ptr().cast(), 2) };
    let frames = if clean { raw.with_clean_bit() } else { raw };
    let k: u64 = kani::any();
    let word = || table.get(offset(k)).map(|slot| slot.load(Acquire));
    let before = if k < 2 { word().unwrap_or(core::ptr::null_mut()) } else { core::ptr::null_mut() };
    let bare = before.map_addr(|a| a & !usize::from(clean));
    let read = frames.frame(k);
    assert!(read.map(|s| s.address()) == (!bare.is_null()).then_some(bare));
    if k < 2 {
        assert!(word() == Some(before));
    }
    let written = frames.frame_to_write(k);
    assert!(written.map(|s| s.address()) == (!bare.is_null()).then_some(bare));
    if k < 2 {
        assert!(word() == Some(bare));
    }
    kani::cover!(clean && k < 2 && before != bare && !bare.is_null());
}

// A remembered page answers only for bytes on that page, at the corresponding host offset.
#[kani::proof]
fn a_remembered_page_answers_for_its_own_addresses_only() {
    let mut object = [0u8; PAGE_BYTES];
    let len: u64 = kani::any_where(|&len: &u64| len <= PAGE);
    let host = model_span(&mut object, len);
    let (page, a, n): (u64, u64, u32) = (kani::any(), kani::any(), kani::any());
    kani::assume(n <= 16);
    let mut near = Near::EMPTY;
    assert!(near.at(a, n).is_none());
    near.put(page, host);
    let inside = len == PAGE && a >> 12 == page && (a & (PAGE - 1)) + u64::from(n) <= PAGE;
    match near.at(a, n) {
        // SAFETY: inside requires a whole page, and the offset is masked to one page.
        Some(p) => assert!(inside && p.address() == unsafe { host.address().add(index(low32(a & (PAGE - 1)))) }),
        None => assert!(!inside),
    }
    kani::cover!(inside && n == 16 && a & (PAGE - 1) == PAGE - 16);
}

// Only the page supplied to each cache may answer an access. The published map is empty.
#[kani::proof]
#[kani::unwind(4)]
#[kani::stub(crate::memory::mem_slow_rd, miss_rd)]
#[kani::stub(crate::memory::mem_slow_wr, miss_wr)]
#[kani::stub(crate::memory::mem_wrote, wrote_nothing)]
#[kani::stub(crate::memory::page_at, miss_page)]
fn near_access_stays_in_the_remembered_page() {
    let eng = RawEngine::model();
    let (sh, mut cx) = (CpuShared::model(), Ctx::new());
    let Some(mut running) = Gate::model(&sh, eng).enter() else { return };
    let mut m = Mem::new(Pin::new(&mut running).0, &mut cx);
    let mut page = [0u8; PAGE_BYTES];
    let (number, a): (u64, u64) = (kani::any(), kani::any());
    if kani::any() {
        m.pin.near().rd.put(number, model_span(&mut page, PAGE));
    }
    if kani::any() {
        m.pin.near().wr.put(number, model_span(&mut page, PAGE));
    }
    let (reads, writes) = (m.pin.near().rd.at(a, 8).is_some(), m.pin.near().wr.at(a, 4).is_some());
    match kani::any::<u8>() {
        0 => assert!(m.ld::<u64>(a).is_some() == reads),
        1 => drop(m.ld::<u8>(a)),
        2 => assert!(m.st::<u32>(a, kani::any()) == writes),
        3 => drop(m.st::<u16>(a, kani::any())),
        4 => drop(m.rdn(a, kani::any())),
        _ => drop(m.wrn(a, &[0u8; 16], kani::any())),
    }
    kani::cover!(reads && a & (PAGE - 1) == PAGE - 8);
}
