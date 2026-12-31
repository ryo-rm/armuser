use super::*;

#[kani::proof]
fn lazy_floor_follows_direct_memory() {
    let size: u64 = kani::any();
    kani::assume((crate::ARMU_LINUX_MEMORY_BYTES_MIN..=crate::ARMU_LINUX_MEMORY_BYTES_MAX).contains(&size) && size % 65536 == 0);
    let end = crate::GUEST_LO + size;
    let floor = lazy_floor(crate::GUEST_LO, size);
    assert!(floor == end + PAGE && floor.is_multiple_of(PAGE) && floor < LAZY_HI);
    kani::cover!(size == 1 << 30 && floor == 0x4001_1000);
    kani::cover!(size == 31 << 20 && floor < 32 << 20);
}

// A region over host memory of the harness: lo and size are any, the host bytes any too.
fn region(host: &mut [u8; 32]) -> GuestMem {
    let (lo, size): (u64, u64) = (kani::any(), kani::any());
    kani::assume(size <= 32);
    unsafe { GuestMem::new(host.as_mut_ptr(), lo, size) }
}
fn inside(m: &GuestMem, addr: u64, n: u64) -> bool {
    addr >= m.lo && u128::from(addr - m.lo) + u128::from(n) <= u128::from(m.size)
}

// offset, room and contains, for a region of any size at any address (also one whose end would pass 2^64): an offset returned is that of
// [addr, addr + n) wholly inside the region, a range that is wholly inside is never refused, and room is the distance to the end.
#[kani::proof]
fn offset_lies_in_the_region() {
    let (lo, size, addr, n): (u64, u64, u64, u64) = (kani::any(), kani::any(), kani::any(), kani::any());
    let mem = unsafe { GuestMem::new(core::ptr::null_mut(), lo, size) };
    let ins = inside(&mem, addr, n);
    match mem.offset(addr, n) {
        Some(off) => assert!(ins && byte_count(off) == addr - lo),
        None => assert!(!ins),
    }
    assert!(mem.contains(addr, n) == ins);
    let room = mem.room(addr, u64::MAX);
    assert!(room == if addr >= lo && addr - lo < size { size - (addr - lo) } else { 0 });
    assert!(n == 0 || (n <= room) == ins);
    kani::cover!(mem.offset(addr, n).is_some() && n > 0);
}

// read and write: a non-empty range is served exactly when it lies inside, and then moves exactly its bytes; an empty one is served anywhere.
#[kani::proof]
#[kani::unwind(34)]
fn read_and_write_move_the_range() {
    let mut host: [u8; 32] = kani::any();
    let before = host;
    let mut mem = region(&mut host);
    let (addr, k): (u64, usize) = (kani::any(), kani::any());
    kani::assume(k <= 16);
    let mut buf: [u8; 16] = kani::any();
    let data = buf;
    let off = host_index(addr.wrapping_sub(mem.lo));
    let ins = inside(&mem, addr, byte_count(k));
    if kani::any() {
        let r = mem.read(addr, &mut buf[..k]);
        assert!(r.is_some() == (k == 0 || ins));
        if r.is_some() && k != 0 {
            for i in 0..k {
                assert!(buf[i] == before[off + i]);
            }
        }
        drop(r);
    } else {
        let r = mem.write(addr, &data[..k]);
        assert!(r.is_some() == (k == 0 || ins));
        drop(mem);
        for i in 0..32 {
            let written = r.is_some() && k != 0 && i >= off && i < off + k;
            assert!(host[i] == if written { data[i - off] } else { before[i] });
        }
    }
    kani::cover!(ins && k == 16);
    kani::cover!(!ins && k != 0);
}

// fill: the n bytes at addr are set, and no other byte of the region changes.
#[kani::proof]
#[kani::unwind(34)]
fn fill_sets_exactly_the_range() {
    let mut host: [u8; 32] = kani::any();
    let before = host;
    let mut mem = region(&mut host);
    let (addr, n): (u64, u64) = (kani::any(), kani::any());
    let byte: u8 = kani::any();
    let off = host_index(addr.wrapping_sub(mem.lo));
    let ins = inside(&mem, addr, n);
    let r = mem.fill(addr, n, byte);
    assert!(r.is_some() == (n == 0 || ins));
    drop(mem);
    for i in 0..32 {
        let written = r.is_some() && n != 0 && i >= off && byte_count((i - off)) <= n - 1;
        assert!(host[i] == if written { byte } else { before[i] });
    }
    kani::cover!(ins && n == 32);
}

// copy_from: both ranges must lie inside, also when n is 0; then the bytes of the source arrive at addr and the source is unchanged.
#[kani::proof]
#[kani::unwind(34)]
fn copy_from_checks_both_ranges() {
    let (mut a, mut b): ([u8; 32], [u8; 32]) = (kani::any(), kani::any());
    let (a0, b0) = (a, b);
    let mut dst = region(&mut a);
    let src = region(&mut b);
    let (to, from, n): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
    let (to_off, from_off) = (host_index(to.wrapping_sub(dst.lo)), host_index(from.wrapping_sub(src.lo)));
    let ok = inside(&dst, to, n) && inside(&src, from, n);
    let r = dst.copy_from(to, &src, (from, n));
    assert!(r.is_some() == ok);
    drop(dst);
    drop(src);
    for i in 0..32 {
        let written = r.is_some() && n != 0 && i >= to_off && byte_count((i - to_off)) <= n - 1;
        assert!(a[i] == if written { b0[from_off + (i - to_off)] } else { a0[i] });
        assert!(b[i] == b0[i]);
    }
    kani::cover!(r.is_some() && n == 16);
}

// read_vec: the range is checked before the buffer is made, so a length that does not fit is None and never an allocation; one that fits is that many bytes.
#[kani::proof]
#[kani::unwind(34)]
fn read_vec_checks_before_it_allocates() {
    let mut host: [u8; 32] = kani::any();
    let mem = region(&mut host);
    let (addr, n): (u64, u64) = (kani::any(), kani::any());
    let ins = inside(&mem, addr, n);
    let off = host_index(addr.wrapping_sub(mem.lo));
    let r = mem.read_vec(addr, n);
    assert!(r.is_some() == (n == 0 || ins));
    if let Some(v) = r {
        assert!(byte_count(v.len()) == n);
        if n != 0 {
            assert!(v[0] == host[off] && v[host_index(n) - 1] == host[off + host_index(n) - 1]);
        }
    }
    kani::cover!(ins && n == 32);
}

// read_array and the integer reads: the width asked, from inside, or None.
#[kani::proof]
#[kani::unwind(12)]
fn integer_reads_stay_inside() {
    let mut host: [u8; 32] = kani::any();
    let mem = region(&mut host);
    let addr: u64 = kani::any();
    let off = host_index(addr.wrapping_sub(mem.lo));
    assert!(mem.read_u8(addr).is_some() == inside(&mem, addr, 1));
    assert!(mem.read_u32(addr).is_some() == inside(&mem, addr, 4));
    let r = mem.read_u64(addr);
    assert!(r.is_some() == inside(&mem, addr, 8));
    if let Some(v) = r {
        assert!(
            v.to_le_bytes() == [host[off], host[off + 1], host[off + 2], host[off + 3], host[off + 4], host[off + 5], host[off + 6], host[off + 7]]
        );
    }
    kani::cover!(r.is_some());
}

// The string harness admits at most four bytes. Give the same sized, initialized slice to the original reader.
fn bounded_cstr_scratch<T>(max: u64, use_buffer: impl FnOnce(&mut [u8]) -> T) -> T {
    assert!(max <= 4);
    let mut short = [0u8; 4];
    use_buffer(&mut short[..host_index(max)])
}

#[kani::proof]
#[kani::unwind(6)]
fn cstr_scratch_providers_match_for_bounded_strings() {
    let max: u64 = kani::any();
    kani::assume(max <= 4);
    let answer: u64 = kani::any();
    let replacement: [u8; 4] = kani::any();
    let visits = core::cell::Cell::new(0);
    let mut contract = |buf: &mut [u8]| {
        visits.set(visits.get() + 1);
        assert!(buf.len() == host_index(max));
        for i in 0..4 {
            if i < buf.len() {
                assert!(buf[i] == 0);
                buf[i] = replacement[i];
            }
        }
        for i in 0..4 {
            if i < buf.len() {
                assert!(buf[i] == replacement[i]);
            }
        }
        answer
    };
    assert!(with_cstr_scratch(max, &mut contract) == answer);
    assert!(visits.get() == 1);
    assert!(bounded_cstr_scratch(max, &mut contract) == answer);
    assert!(visits.get() == 2);
    kani::cover!(max == 0);
    kani::cover!(max == 4);
}

// read_cstr: a string it returns ends at a NUL inside the region, is shorter than max and holds no NUL; TooLong only when max bytes passed without a NUL
// inside the region; Fault only when a byte before the NUL is outside it (or the address passes 2^64).
#[kani::proof]
#[kani::unwind(6)]
// On a large-memory machine, RUSTFLAGS="--cfg armuser_kani_page_scratch" checks the same harness with the production allocation.
#[cfg_attr(not(armuser_kani_page_scratch), kani::stub(with_cstr_scratch, bounded_cstr_scratch))]
fn cstr_ends_inside_the_region() {
    let mut host: [u8; 32] = kani::any();
    let mem = region(&mut host);
    let (addr, max): (u64, u64) = (kani::any(), kani::any());
    kani::assume(max <= 4);
    let off = host_index(addr.wrapping_sub(mem.lo));
    match mem.read_cstr(addr, max) {
        Ok(v) => {
            assert!((byte_count(v.len())) < max && inside(&mem, addr, byte_count(v.len()) + 1));
            for i in 0..v.len() {
                assert!(v[i] != 0 && v[i] == host[off + i]);
            }
            assert!(host[off + v.len()] == 0);
            kani::cover!();
        }
        Err(CStrError::TooLong) => {
            assert!(max == 0 || inside(&mem, addr, max));
            for i in 0..host_index(max) {
                assert!(host[off + i] != 0);
            }
        }
        Err(CStrError::Fault) => {
            // The window is not wholly readable, because it leaves the region or the address space (a region may claim bytes past 2^64), and every
            // byte before that point is non-zero: a NUL inside the region would have ended the string first.
            let r = mem.room(addr, u64::MAX);
            assert!(max != 0 && (r < max || addr.checked_add(max - 1).is_none()));
            for i in 0..core::cmp::min(r, max) {
                if addr.checked_add(i).is_some() {
                    assert!(host[off + host_index(i)] != 0);
                }
            }
        }
    }
}

// with_span and with_span_mut: the span handed to the closure is the n bytes at addr, inside the region, and its copies stay inside the span.
#[kani::proof]
#[kani::unwind(34)]
fn spans_lie_in_the_region() {
    let mut host: [u8; 32] = kani::any();
    let base = host.as_mut_ptr();
    let mut mem = region(&mut host);
    let (addr, n): (u64, u64) = (kani::any(), kani::any());
    let o: usize = kani::any();
    kani::assume(o <= 20);
    let ins = inside(&mem, addr, n);
    let r = mem.with_span(addr, n, |s| {
        let (p, len) = s.raw();
        assert!(byte_count(len) == n && p == unsafe { base.add(host_index(addr.wrapping_sub(mem.lo))) }.cast_const());
        if len != 0 {
            let _ = unsafe { p.read() };
            let _ = unsafe { p.add(len - 1).read() };
        }
        let mut out = [0u8; 8];
        s.copy_to(o, &mut out).is_some() == (o + 8 <= len)
    });
    assert!(r.is_some() == ins);
    let w = mem.with_span_mut(addr, n, |s| {
        let (p, len) = s.raw();
        assert!(byte_count(len) == n);
        if len != 0 {
            unsafe { p.write(1) };
            unsafe { p.add(len - 1).write(2) };
        }
        (s.copy_from(o, &[0u8; 8]).is_some() == (o + 8 <= len), n)
    });
    assert!(w.is_some() == ins);
    assert!(r.unwrap_or(true) && w.unwrap_or(true));
    kani::cover!(ins && n == 32);
}

// filled_pieces, which with_span_mut writes back of a copy of the lazy areas: the pieces are the first filled bytes of the copy (all of it
// when filled passes its end), in order, each inside one page and at the guest address of its first byte. Bound: a copy of 8 bytes, which
// may cross one end of a page, so at most two pieces.
#[kani::proof]
#[kani::unwind(10)]
fn a_write_back_is_the_bytes_filled_page_by_page() {
    let copy: [u8; 8] = kani::any();
    let (addr, len, filled): (u64, usize, u64) = (kani::any(), kani::any(), kani::any());
    kani::assume(len <= 8 && addr.checked_add(byte_count(len)).is_some());
    let mut next = 0usize;
    let r = filled_pieces(addr, &copy[..len], filled, |at, piece| {
        assert!(!piece.is_empty() && at == addr + byte_count(next));
        assert!(at / PAGE == (at + byte_count(piece.len()) - 1) / PAGE);
        for i in 0..piece.len() {
            assert!(piece[i] == copy[next + i]);
        }
        next += piece.len();
        Some(())
    });
    assert!(r.is_some() && byte_count(next) == filled.min(byte_count(len)));
    kani::cover!(filled < byte_count(len) && filled > 0 && addr % PAGE > PAGE - 4);
}
