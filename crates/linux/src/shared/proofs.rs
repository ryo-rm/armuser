use super::{byte_count, inside, object_offset, position, span, PAGE};

#[kani::proof]
fn a_word_of_an_object_is_named_alike_in_every_mapping() {
    let (addr, start, offset): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
    let (other, moved, further): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
    let here = object_offset(addr, start, offset);
    let there = object_offset(other, moved, further);
    match here {
        Some(at) => assert!(addr >= start && u128::from(at) == u128::from(addr.abs_diff(start)).saturating_add(u128::from(offset))),
        None => assert!(addr < start || u128::from(addr.abs_diff(start)).saturating_add(u128::from(offset)) >= 1u128 << 64),
    }
    if let (Some(a), Some(b)) = (here, there) {
        assert!(
            (a == b)
                == (u128::from(addr.abs_diff(start)).saturating_add(u128::from(offset))
                    == u128::from(other.abs_diff(moved)).saturating_add(u128::from(further)))
        );
        kani::cover!(a == b && start != moved && offset != further);
    }
}

// The span of any address and length is whole pages that hold the range, or nothing where the range wraps.
#[kani::proof]
fn a_span_holds_its_range_and_does_not_wrap() {
    let (addr, len): (u64, u64) = (kani::any(), kani::any());
    match span(addr, len) {
        Some((first, end)) => {
            assert!(first % PAGE == 0 && end % PAGE == 0);
            assert!(first <= addr && addr.abs_diff(first) < PAGE);
            assert!(addr.checked_add(len).is_some_and(|past| end >= past && end.abs_diff(past) < PAGE));
            kani::cover!(len > PAGE);
        }
        None => assert!(u128::from(addr).saturating_add(u128::from(len)).saturating_add(u128::from(PAGE)) > 1u128 << 64),
    }
}

#[kani::proof]
fn a_write_to_a_file_that_may_not_grow_stays_inside_it() {
    let (size, pos, n): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
    kani::assume(pos.checked_add(n).is_some());
    let take = inside(size, pos, n);
    assert!(take <= n);
    if take > 0 {
        assert!(pos.checked_add(take).is_some_and(|end| end <= size));
    }
    if pos.checked_add(n).is_some_and(|end| end <= size) {
        assert!(take == n);
    }
    kani::cover!(take > 0 && take < n);
}

// The position of any address in an object is the distance from the start of the mapping added to the offset, without overflow.
#[kani::proof]
fn a_position_is_the_offset_and_the_distance() {
    let (addr, start, offset): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
    match position(addr, start, offset) {
        Some((index, within)) => {
            assert!(addr >= start && (byte_count(within)) < PAGE);
            assert!(
                u128::from(index).saturating_mul(u128::from(PAGE)).saturating_add(u128::from(byte_count(within)))
                    == u128::from(addr.abs_diff(start)).saturating_add(u128::from(offset))
            );
            kani::cover!(index > 0 && within > 0);
        }
        None => assert!(addr < start || u128::from(addr.abs_diff(start)).saturating_add(u128::from(offset)) >= 1u128 << 64),
    }
}
