use super::*;

#[cfg(not(target_family = "wasm"))]
mod page_switch {
    use super::*;
    use crate::{ArmuLinux, Proc, GUEST_LO};
    use armuser_linux_logic::mm::map::{MAP_ANONYMOUS, MAP_PRIVATE};

    const SIZE: u64 = 16 << 20;
    const TOP: u64 = GUEST_LO + SIZE;
    const STACK: u64 = 2 << 20;
    const HINT: u64 = 0x20_0000;

    fn refuse_mmap(after: usize) -> ArmuLinux {
        let state = crate::host::Shared::new(Default::default());
        refused::PIECES.set(Some(usize::MAX));
        let mut p = Proc::bare(state.host(), SIZE, 0, 0, 32).unwrap();
        assert!(p.mem.piece_frames.is_some());
        p.stack_lo = TOP - STACK;
        assert!(p.mem.take(p.stack_lo, STACK));
        p.mem.write(TOP - 1, &[42]).unwrap();
        p.core.set_x(8, 222);
        for (i, arg) in [HINT, 2 << 20, 0, MAP_PRIVATE | MAP_ANONYMOUS, u64::MAX, 0].into_iter().enumerate() {
            p.core.set_x(i, arg);
        }
        let mut run = ArmuLinux::test_run(state, p);
        refused::PIECES.set(Some(after));
        run.test_svc();
        assert_eq!(refused::PIECES.take(), None);
        run
    }

    #[test]
    fn mmap_returns_enomem_when_the_switch_cannot_allocate() {
        let mut run = refuse_mmap(0);
        assert_eq!((run.result, run.signal), (0, 0));
        assert_eq!(run.procs[0].core.x(0).cast_signed(), Errno::ENOMEM.negated());
        run.procs[0].core.set_x(0, HINT);
        run.test_svc();
        assert_eq!(run.procs[0].core.x(0), HINT);
        assert!(run.procs[0].mem.paged());
    }

    #[test]
    fn a_partial_switch_leaves_the_stack_touchable() {
        let mut run = refuse_mmap(2);
        let p = &mut run.procs[0];
        assert!(!p.mem.paged());
        for addr in [p.stack_lo, p.stack_lo.saturating_add(byte_count(PIECE_BYTES))] {
            assert_eq!(p.mem.touch(addr, 1), Touch::Mapped);
            assert!(GuestMem::visible(p.core.engine(), addr));
        }
        assert_eq!(p.mem.read_u8(TOP - 1), Some(42));
        assert_eq!(run.result, 0);
    }
}

#[test]
fn a_refused_piece_mapping_reports_a_shortage() {
    // Without an attached engine the fallback page map cannot accept the new piece.
    let mut mem = GuestMem::alloc(crate::GUEST_LO, 8 << 20).unwrap();
    assert!(mem.allocate_piece(0, &mut PieceUse::Access).is_none());
    assert!(mem.pieces.is_empty());
    assert!(mem.take_short());
}

#[test]
fn a_refused_show_leaves_the_process_flat() {
    let mut mem = GuestMem::alloc(crate::GUEST_LO, 2 * PAGE).unwrap();
    assert!(mem.take(crate::GUEST_LO, PAGE));
    mem.write(crate::GUEST_LO, &[42]).unwrap();
    assert!(mem.page_block(core::ptr::null_mut(), &[]).is_err());
    assert!(!mem.paged());
    assert_eq!(mem.read_u8(crate::GUEST_LO), Some(42));
    assert_eq!(mem.free_bytes(), PAGE);
}

#[test]
fn the_switch_keeps_every_byte_and_count() {
    for mode in 0..3 {
        let h = crate::host::Shared::new(Default::default());
        let lo = crate::GUEST_LO;
        let mut mem = if mode == 1 { GuestMem::alloc_frames(lo, 4 * PAGE, h.host()) } else { GuestMem::alloc(lo, 4 * PAGE) }.unwrap();
        if mode == 2 {
            mem.set_recording();
        }
        let old = crate::arm_only!(Machine::new(&mut mem, 32, 0, None), Machine::new(&mut mem, 32, 0)).unwrap();
        assert!(mem.take(lo, 2 * PAGE));
        let bytes: Vec<_> = (0..2 * PAGE).map(|i| i.to_le_bytes()[0]).collect();
        mem.write(lo, &bytes).unwrap();
        let high = 1 << 40;
        assert!(mem.lazy_map(high, high + PAGE));
        mem.write(high, &[42]).unwrap();
        let before = (mem.free_bytes(), mem.held_bytes(), mem.peak_bytes());
        let new = crate::arm_only!(Machine::build(&mut mem, (32, 0), LayoutMode::Paged, None), Machine::build(&mut mem, (32, 0), LayoutMode::Paged))
            .unwrap();
        mem.page_block(new.core().engine(), &[]).unwrap();
        drop(old);
        mem.attach(new.core().engine());
        assert_eq!(before, (mem.free_bytes(), mem.held_bytes(), mem.peak_bytes()));
        assert_eq!(mem.read_vec(lo, 2 * PAGE).unwrap(), bytes);
        assert_eq!(mem.read_u8(high), Some(42));
        assert!(mem.taken_runs().is_empty());
    }
}

#[test]
fn untouched_words_need_no_storage() {
    let pages = (1536 << 20) / PAGE_BYTES;
    let mut book = Book::new(pages);
    assert!(book.own.0.is_empty());
    book.set_own(pages - 1, Bit::Set);
    assert_eq!(book.own.0.len(), 1);
    assert!(book.own_bit(pages - 1));
    assert!(!book.own_bit(0));
}

#[test]
fn a_late_frame_failure_preserves_the_written_prefix() {
    let host = crate::host::Shared::new(Default::default());
    let lo = crate::GUEST_LO;
    let mut m = GuestMem::alloc_frames(lo, 2 * PAGE, host.host()).unwrap();
    assert!(m.take(lo, 2 * PAGE));
    assert!(m.mark_stored(1));
    let at = GuestAddr::new(lo + PAGE - 1);
    assert_eq!(m.write_at(at, &[42, 99]), Err(Errno::EFAULT));
    assert_eq!(m.array(at), Ok([42]));
    let h = host.host();
    let state = &h.state().source;
    assert_eq!(state.resident_pages(), 1);
    assert_eq!(state.failure().unwrap().0, crate::ARMU_STOP_HOST);
}

#[test]
fn a_string_ends_before_the_next_page_is_probed() {
    let lo = crate::GUEST_LO;
    let mut m = GuestMem::alloc(lo, 2 * PAGE).unwrap();
    assert!(m.take(lo, PAGE));
    let at = GuestAddr::new(lo + PAGE - 2);
    m.store(at, &[7, 0]).unwrap();
    assert_eq!(m.string(at, u64::MAX), Ok(vec![7]));
    assert_eq!(m.string(at, 1), Err(Errno::ENAMETOOLONG));
    m.store(at, &[7, 8]).unwrap();
    assert_eq!(m.string(at, 3), Err(Errno::EFAULT));
}

#[test]
fn span_writeback_copies_only_the_filled_prefix() {
    let host = crate::host::Shared::new(Default::default());
    let lo = crate::GUEST_LO;
    let mut m = GuestMem::alloc_frames(lo, 2 * PAGE, host.host()).unwrap();
    assert!(m.take(lo, 2 * PAGE));
    let at = GuestAddr::new(lo + PAGE - 1);
    m.store(at, &[1, 2, 3]).unwrap();
    let range = at.range(3).unwrap();
    m.span_mut(range, |s| (s.copy_from(0, &[4, 5, 6]), 2)).unwrap().unwrap();
    assert_eq!(m.bytes_at(range), Ok(vec![4, 5, 3]));
}

#[test]
fn a_failed_fork_keeps_the_child_frames_charged_until_drop() {
    let shared = crate::host::Shared::new(Default::default());
    let h = shared.host();
    let lo = crate::GUEST_LO;
    let mut parent = GuestMem::alloc_frames(lo, 2 * PAGE, h).unwrap();
    assert!(parent.take(lo, 2 * PAGE));
    parent.store(GuestAddr::new(lo), &[42]).unwrap();
    assert!(parent.mark_stored(1));
    assert!(parent.frames.as_mut().unwrap().mark_written(1));
    let st = &h.state().source;
    let mut child = GuestMem::alloc_frames(lo, 2 * PAGE, h).unwrap();
    assert!(child.fork_from(&parent).is_none());
    assert_eq!(st.resident_pages(), 2);
    assert_eq!(child.read_u8(lo), Some(42));
    drop(child);
    assert_eq!(st.resident_pages(), 1);
    assert_eq!(parent.read_u8(lo), Some(42));
}

#[test]
#[allow(unsafe_code)]
fn bare_regions_use_offsets_for_a_single_transfer() {
    let mut host = [0; 8];
    // SAFETY: the region has exclusive use of all eight bytes until drop.
    let mut mem = unsafe { GuestMem::new(host.as_mut_ptr(), u64::MAX, 8) };
    mem.write(u64::MAX, &[42; 8]).unwrap();
    assert_eq!(mem.read_vec(u64::MAX, 8), Some(vec![42; 8]));
    assert_eq!(mem.with_span(u64::MAX, 8, |s| s.len()), Some(8));
    assert_eq!(mem.read_cstr(u64::MAX, 8), Err(CStrError::Fault));
}

#[test]
fn a_borrow_after_a_nul_does_not_move_the_string_end() {
    let lo = crate::GUEST_LO;
    let mut m = GuestMem::alloc(lo, PAGE).unwrap();
    assert!(m.take(lo, PAGE));
    for end in 0..24 {
        let mut data = [1u8; 24];
        data[end] = 0;
        m.write(lo, &data).unwrap();
        assert_eq!(m.string(GuestAddr::new(lo), 24), Ok(vec![1; end]));
    }
}

#[test]
fn direct_strings_resume_at_the_next_unread_byte() {
    let lo = crate::GUEST_LO;
    let mut mem = GuestMem::alloc(lo, 2 * PAGE).unwrap();
    assert!(mem.take(lo, 2 * PAGE));
    let start = GuestAddr::new(lo + PAGE - 257);
    for end in [127, 128, 129, 256, 257, 258] {
        let bytes = vec![7; end];
        mem.write_at(start, &bytes).unwrap();
        let n = byte_count(end);
        assert_eq!(mem.string(start, n), Err(Errno::ENAMETOOLONG));
        assert_eq!(mem.string(start, n + 1), Ok(bytes));
    }
}
