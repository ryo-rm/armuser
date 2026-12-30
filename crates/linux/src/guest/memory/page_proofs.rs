use super::*;
#[kani::proof]
#[kani::unwind(4)]
fn two_words_share_one_bitmap_chunk() {
    let words: [u64; 2] = kani::any();
    let mut bits = Bits::default();
    for (i, word) in words.into_iter().enumerate() {
        bits.update(i, |w| *w = word);
    }
    assert!(bits.0.len() == 1);
    assert!(matches!(bits.0[0], (0, [a, b, 0, 0, 0, 0, 0, 0]) if a == words[0] && b == words[1]));
    kani::cover!(words[0] == u64::MAX && words[1] == 1);
}

// Only an unmasked run starting in the first word can need a third lookup, of the first zero word.
const PAGES: usize = 66;
const SIZE: u64 = 66u64 * PAGE;
fn booked(own: [u64; 2]) -> core::mem::ManuallyDrop<GuestMem> {
    let mut book = Book::new(PAGES);
    book.own = Bits(vec![(0, [own[0], own[1], 0, 0, 0, 0, 0, 0])]);
    core::mem::ManuallyDrop::new(GuestMem {
        pieces: BTreeMap::new(),
        piece_frames: None,
        host: core::ptr::null_mut(),
        lo: 0,
        size: SIZE,
        owned: false,
        frames: Default::default(),
        book: Some(Box::new(book)),
    })
}
// The bits of the last word that name a page of the block.
const TAIL: u64 = (1u64 << (PAGES - 64)) - 1;

// The own bitmap on a block of 66 pages, any bits set: taken holds exactly when every page of the range has its bit, and room is the length of
// the run of taken pages from addr, cut at most and at the end of the block. Bound: 66 pages. Assumes a range that lies in the block (offset
// has checked it) of at least one byte.
#[kani::proof]
#[kani::unwind(3)]
fn own_bitmap_decides_taken_and_room() {
    let words = [kani::any(), kani::any::<u64>() & TAIL];
    let bits = u128::from(words[0]) | (u128::from(words[1]) << 64);
    let mem = booked(words);
    let b = mem.book.as_ref().unwrap();
    let (off, n, most): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
    kani::assume(off < SIZE && n >= 1 && n <= SIZE - off);
    let (fp, lp) = (host_index(off / PAGE), host_index((off + n - 1) / PAGE));
    let mask = (1u128 << (lp + 1)) - (1u128 << fp);
    let all = bits & mask == mask;
    assert!(mem.taken(host_index(off), n).is_some() == all);
    let room = mem.room(off, most);
    assert!(room <= most && room <= SIZE - off);
    if room > 0 {
        assert!(mem.taken(host_index(off), room).is_some());
    }
    // The run stops only at the cut, the end of the block or a page nobody took.
    if room < most && off + room < SIZE {
        assert!(!b.own_bit(host_index(((off + room) / PAGE))));
    }
    kani::cover!(all);
    kani::cover!(!all);
}

#[kani::proof]
#[kani::unwind(4)]
fn own_run_counts_the_set_bits_in_a_row() {
    let words = [kani::any(), kani::any()];
    let bits = u128::from(words[0]) | (u128::from(words[1]) << 64);
    let mem = booked(words);
    let b = mem.book.as_ref().unwrap();
    let (first, most): (usize, usize) = (kani::any(), kani::any());
    let ones = if first < 128 { host_index((bits >> first).trailing_ones()) } else { 0 };
    let run = b.own_run(first, most);
    assert!(run == most.min(ones));
    kani::cover!(first < 64 && run > 64 - first, "a run that crosses from one word into the next");
    kani::cover!(first == 63 && run == 1, "a run that ends with the last bit of a word");
    kani::cover!(first == 64 && run == 64, "a whole word from its first bit");
    kani::cover!(most == 0);
    kani::cover!(first >= 128);
}

// A length of zero names no page: taken holds at any offset, also on a page nobody took and at the end of the block, so read, write and fill,
// which ask direct, serve an empty range there; room with most = 0 is 0. contains is the one that asks for the page an empty range starts on
// (its contract). Bound: 66 pages, any bits. No assumption beyond an offset inside the block or at its end.
#[kani::proof]
#[kani::unwind(3)]
fn a_zero_length_names_no_page() {
    let mem = booked([kani::any(), kani::any::<u64>() & TAIL]);
    let off: u64 = kani::any();
    kani::assume(off <= SIZE);
    assert!(mem.taken(host_index(off), 0).is_some());
    assert!(mem.contains(off, 0) == (off < SIZE && mem.book.as_ref().unwrap().own_bit(host_index((off / PAGE)))));
    assert!(mem.direct(off, 0) == Some(Some(host_index(off))));
    assert!(mem.room(off, 0) == 0);
    kani::cover!(off < SIZE && !mem.book.as_ref().unwrap().own_bit(host_index((off / PAGE))), "on a page nobody took");
}

// A range that begins on a taken page and reaches the next page, which nobody took, is refused whole (taken, contains, direct), and room ends at
// the end of the taken page; from the untaken page room is 0 and one byte is refused. The page is any of the block but its last, so the pair also
// lies on the two sides of a word of the bitmap (pages 63 and 64). Bound: 66 pages, any other bits. Assumes the two bits as said.
#[kani::proof]
#[kani::unwind(3)]
fn a_range_that_leaves_the_taken_pages_is_refused() {
    let mem = booked([kani::any(), kani::any::<u64>() & TAIL]);
    let b = mem.book.as_ref().unwrap();
    let page: usize = kani::any();
    kani::assume(page < PAGES - 1 && b.own_bit(page) && !b.own_bit(page + 1));
    let (within, n, most): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
    kani::assume(within < PAGE);
    let off = byte_count(page) * PAGE + within;
    let left = PAGE - within;
    kani::assume(n > left && n <= SIZE - off);
    assert!(mem.taken(host_index(off), n).is_none());
    assert!(!mem.contains(off, n));
    assert!(mem.direct(off, n).is_none());
    assert!(mem.taken(host_index(off), left).is_some());
    assert!(mem.room(off, most) == left.min(most));
    let next = (byte_count(page) + 1) * PAGE + within;
    assert!(mem.room(next, most) == 0);
    assert!(mem.taken(host_index(next), 1).is_none() && !mem.contains(next, 1));
    kani::cover!(page == 63, "the taken page is the last of a word, the untaken one the first of the next");
    kani::cover!(page == 0 && within == 0);
    kani::cover!(within == PAGE - 1 && n == 2, "two bytes on the two sides of the page boundary");
}

// The last page of the block: a range in it is served exactly when the page is taken, and room from it ends at the end of the block, never
// past it, also when the bits of the word past the last page are set (they name no page). A range from the page before it to the last byte of
// the block needs both pages, and room from there ends with the block or with the first of the two that nobody took. Bound: 66 pages, any
// bits in both words. Assumes a range of at least one byte that starts in one of the last two pages and lies in the block.
#[kani::proof]
#[kani::unwind(3)]
fn the_last_page_ends_the_block() {
    let mem = booked([kani::any(), kani::any()]);
    let b = mem.book.as_ref().unwrap();
    let (within, n, most): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
    kani::assume(within < PAGE);
    let (before, last) = (b.own_bit(PAGES - 2), b.own_bit(PAGES - 1));
    let off = (66u64 - 1) * PAGE + within;
    kani::assume(n >= 1 && n <= SIZE - off);
    assert!(mem.taken(host_index(off), n).is_some() == last);
    assert!(mem.contains(off, n) == last);
    assert!(mem.room(off, most) == if last { (SIZE - off).min(most) } else { 0 });
    let off = (66u64 - 2) * PAGE + within;
    assert!(mem.taken(host_index(off), SIZE - off).is_some() == (before && last));
    assert!(
        mem.room(off, most)
            == if before && last {
                (SIZE - off).min(most)
            } else if before {
                (PAGE - within).min(most)
            } else {
                0
            }
    );
    kani::cover!(last && b.own_bit(PAGES), "the bit past the last page is set");
    kani::cover!(within == PAGE - 1 && n == 1 && last, "the last byte of the block");
}

// piece_of, which bounds every copy between guest memory and a frame (fr_read, fr_write, fr_fill): for any range that does not pass 2^64
// and any point in it, the piece is not empty, stays inside its page and inside the range, and is the page of that point.
#[kani::proof]
fn a_piece_stays_inside_its_page_and_its_range() {
    let (addr, n, done): (u64, u64, u64) = (kani::any(), kani::any(), kani::any());
    kani::assume(addr.checked_add(n).is_some() && done < n);
    let (v, within, len) = piece_of(addr, done, n);
    assert!(len >= 1 && byte_count(within) + byte_count(len) <= PAGE && done + byte_count(len) <= n);
    assert!(v == (addr + done) / PAGE && byte_count(within) == (addr + done) % PAGE);
    // The piece ends at the end of its page or at the end of the range.
    assert!(byte_count(within) + byte_count(len) == PAGE || done + byte_count(len) == n);
    kani::cover!(byte_count(within) + byte_count(len) == PAGE && done + (byte_count(len)) < n, "a piece that ends at its page");
    kani::cover!(addr + n == u64::MAX, "a range at the top of the address space");
}

// same_page reads the 4096 bytes of each frame and no more, and answers whether they are equal. Assumed: both point at 4096 readable bytes,
// which a frame of the pool and a page of the buffer of a comparison are.
#[kani::proof]
#[kani::unwind(513)]
fn same_page_compares_the_whole_page() {
    let a: [u8; 4096] = kani::any();
    let mut b = a;
    let (at, byte): (usize, u8) = (kani::any(), kani::any());
    kani::assume(at < 4096);
    b[at] = byte;
    assert!(unsafe { same_page(a.as_ptr(), b.as_ptr()) } == (a[at] == byte));
    kani::cover!(a[at] != byte);
}

// The pool of the plain module (pieces::Pieces), at a scale the verifier walks: frames of 16 bytes, pieces of two frames, and memory for
// two pieces, which grow gives one at a time and then no more. Bound: six operations, each a get, of zeros or not, or a put of a frame the
// guest holds. Then: a frame is handed out to one holder at a time, inside the memory, aligned; a frame of zeros is zeros whatever was
// written to it before; and get answers null only when every frame is held, so that no frame is lost. Assumed: what grow gives is zeros
// nothing else uses, aligned to a frame, as memory_grow gives it.
#[kani::proof]
#[kani::unwind(17)]
fn the_pool_hands_out_each_frame_to_one_holder() {
    const FRAME: usize = 16;
    const PIECE: usize = 32;
    #[repr(align(16))]
    struct Memory([u8; 64]);
    let mut memory = Memory([0; 64]);
    let base = memory.0.as_mut_ptr();
    let mut grown = 0usize;
    let mut pool = pieces::Pieces::<FRAME, PIECE>::new();
    let mut held = [0usize; 4]; // the frames the guest holds, 0 for none
    for _ in 0..6 {
        if kani::any() {
            let zeroed: bool = kani::any();
            let grow = || {
                (grown < 2).then(|| {
                    grown += 1;
                    base.expose_provenance() + (grown - 1) * PIECE
                })
            };
            let p = unsafe { pool.get(if zeroed { Init::Zero } else { Init::Overwrite }, grow) }.expose_provenance();
            if p == 0 {
                assert!(held.iter().all(|&h| h != 0));
                continue;
            }
            assert!(p >= base.expose_provenance() && p + FRAME <= base.expose_provenance() + 64 && (p - base.expose_provenance()) % FRAME == 0);
            assert!(held.iter().all(|&h| h != p));
            for i in 0..FRAME {
                let x = unsafe { base.add(p - base.expose_provenance() + i).read() };
                assert!(!zeroed || x == 0);
            }
            // The holder writes what it likes.
            unsafe { core::ptr::write_bytes(core::ptr::with_exposed_provenance_mut::<u8>(p), kani::any(), FRAME) };
            let Some(slot) = held.iter().position(|&h| h == 0) else { panic!("more frames held than there are") };
            held[slot] = p;
        } else {
            let slot: usize = kani::any();
            kani::assume(slot < 4 && held[slot] != 0);
            unsafe { pool.put(core::ptr::with_exposed_provenance_mut(held[slot])) };
            held[slot] = 0;
        }
    }
    kani::cover!(held.iter().all(|&h| h != 0), "every frame held");
}
