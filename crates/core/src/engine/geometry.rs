use super::*;

// Geo fixes the record unit and chunk size for the lifetime of an engine. For either record type the page body holds
// all records or one pointer per chunk. Kani checks the table and slab bounds in the_sizes_of_a_form_of_decoded_pages_fit_each_other.
// HALFWORD shares the exponent byte to keep the header size unchanged for 2048-position pages.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Geo(u8);
impl Geo {
    #[cfg(feature = "aarch32")]
    pub(super) const HALFWORDS: Geo = Geo(Self::HALFWORD | 5);
    const HALFWORD: u8 = 128;
    pub(super) fn shift(self) -> u8 {
        self.0 & !Self::HALFWORD
    }
    fn unit(self) -> u32 {
        if self.0 & Self::HALFWORD != 0 {
            1
        } else {
            2
        }
    }
    pub(super) fn positions(self) -> usize {
        4096 >> self.unit()
    }
    pub(super) fn entries(self) -> usize {
        self.positions() >> self.shift()
    }
    pub(super) fn accepts<I: Record>(self) -> bool {
        self.unit() == I::POSITION_SHIFT
    }
    const WHOLE: u8 = 10;
    // A page of the core's default form holds its records whole: a call into another function of the page, and the return, cost what
    // any other instruction costs, and that is what an embedder of the core alone runs (the Linux layer has its own default, linux.h).
    pub const DEFAULT: Geo = Geo(Geo::WHOLE);
    // armu_config.code_chunk_insns: the words of a chunk, 1024 for whole pages, 0 for the default. None for any other number.
    pub fn new(words: u32) -> Option<Geo> {
        match words {
            0 => Some(Geo::DEFAULT),
            32 | 64 | 128 | 256 | 512 | 1024 => Some(Geo(u8::try_from(words.trailing_zeros()).ok()?)),
            _ => None,
        }
    }
    #[inline(always)]
    pub(super) fn whole(self) -> bool {
        self.shift() >= Geo::WHOLE
    }
    #[inline(always)]
    pub(crate) fn chunk<'a, I: Record>(self, pg: Page<'a, I>, k: usize) -> Option<Chunk<'a, I>> {
        if pg.head.geo() != self {
            return None;
        }
        pg.chunk_as(self, k)
    }
    // That chunk, if the word k is decoded: what the cursor of the run loop moves to.
    #[inline(always)]
    pub(crate) fn decoded<'a, I: Record>(self, pg: Page<'a, I>, k: usize) -> Option<Chunk<'a, I>> {
        let c = self.chunk(pg, k)?;
        (!c.rec(k).load().is_empty()).then_some(c)
    }
    // The words of a chunk (of the page, when whole).
    #[inline(always)]
    pub(super) fn words(self) -> usize {
        1 << self.shift()
    }
    #[inline(always)]
    pub(super) fn slab_chunks(self) -> usize {
        PAGE_WORDS >> self.shift()
    }
    // The bits of pc minus the address of the first word of a chunk that are clear for the pcs of the chunk's words, and for no other pc.
    #[inline(always)]
    pub(super) fn nmask<I: Record>(self) -> u64 {
        !(((1u64 << self.shift()) - 1) << I::POSITION_SHIFT)
    }
    // What a page takes from the allocator: its header, and the records or the table.
    pub(super) fn page_bytes(self) -> usize {
        core::mem::size_of::<PageBox>() + if self.whole() { PAGE_WORDS * REC } else { self.entries() * core::mem::size_of::<AtomicPtr<Rec>>() }
    }
    // From a chunk of a slab to the next: its records and its trailer, a pointer to the slab.
    pub(super) fn stride(self) -> usize {
        self.words() * REC + core::mem::size_of::<u64>()
    }
    // What a slab takes from the allocator.
    pub(super) fn slab_bytes(self) -> usize {
        core::mem::size_of::<Slab>() + self.slab_chunks() * self.stride()
    }
    // Slab::used of a slab without a free chunk.
    pub(super) fn full(self) -> u32 {
        u32::MAX >> (32 - (1024u32 >> self.shift()))
    }
}

// A run of records in a row that a cursor reads: a chunk of a chunked page, the records of a whole page, or the one empty record. The run
// loop finds a record at the address of the first plus a shift of pc's offset, with one test that the pc is aligned and inside, or walks
// the records that remain behind that one.
#[derive(Clone, Copy)]
pub struct Chunk<'a, I: Record = Insn> {
    pub(super) recs: *const Rec<I>, // (!nmask >> I::POSITION_SHIFT) + 1 records, kept for 'a
    pub(super) nmask: u64,          // Geo::nmask of the page, or all ones: only the offset 0 is inside
    pub(super) _p: PhantomData<&'a Rec<I>>,
}
impl<'a, I: Record> Chunk<'a, I> {
    // What a cursor without a chunk reads: every pc finds an empty record.
    pub const NONE: Chunk<'static, I> = Chunk { recs: I::EMPTY_REC, nmask: u64::MAX, _p: PhantomData };
    // The record of the pc that is `off` bytes behind the first word of the chunk; the empty record for a pc that is not aligned or
    // not in the chunk.
    #[inline(always)]
    pub fn at(self, off: u64) -> &'a Rec<I> {
        if off & self.nmask == 0 {
            // SAFETY: The mask admits only aligned offsets below the byte length of the chunk.
            unsafe { &*self.recs.add(index(crate::bits::low32(off >> I::POSITION_SHIFT))) }
        } else {
            I::EMPTY_REC
        }
    }
    #[inline(always)]
    pub(crate) fn remaining(self, off: u64) -> &'a [Rec<I>] {
        if off & self.nmask != 0 {
            return &[];
        }
        let start = index(crate::bits::low32(off >> I::POSITION_SHIFT));
        let len = index(crate::bits::low32(!self.nmask >> I::POSITION_SHIFT)) + 1;
        // SAFETY: The mask admits only aligned offsets below the byte length of the chunk, so start < len, and the chunk keeps its len records for 'a.
        unsafe { core::slice::from_raw_parts(self.recs.add(start), len - start) }
    }
    // The address of the first word of the chunk, when pc is the address of one of its words.
    #[inline(always)]
    pub fn base(self, pc: u64) -> u64 {
        pc & self.nmask & (u64::MAX << I::POSITION_SHIFT)
    }
    // The record of the word k of the page. The index is masked to the chunk, so that it needs no check.
    #[inline(always)]
    pub(super) fn rec(self, k: usize) -> &'a Rec<I> {
        // SAFETY: The mask limits the index to the records retained by this chunk.
        unsafe { &*self.recs.add(k & index(crate::bits::low32(!self.nmask >> I::POSITION_SHIFT))) }
    }
}

// The sizes of every form of decoded pages fit each other (Geo): for each number armu_config.code_chunk_insns takes, and for no bound but
// the 64 bits of the values. The index of a word's entry is inside the table, the chunks of a slab lie inside the slab one behind
// the other with room for their trailers, a chunk is found again from its address, and a page of the form has as many words as a
// page of code. No memory is touched: these are the numbers the pointer arithmetic of Page, slab_take and slab_give is made of.
#[cfg(kani)]
#[kani::proof]
fn the_sizes_of_a_form_of_decoded_pages_fit_each_other() {
    let words: u32 = kani::any();
    let Some(g) = Geo::new(words) else {
        assert!(words != 0 && words != 1024 && !(words.is_power_of_two() && (32..=512).contains(&words)));
        return;
    };
    assert!(words == 0 || g.words() == index(words));
    check_geometry::<Insn>(g);
    #[cfg(feature = "aarch32")]
    {
        assert!(Geo::HALFWORDS.positions() == 2048 && Geo::HALFWORDS.entries() == 64 && Geo::HALFWORDS.slab_chunks() == 32);
        check_geometry::<crate::a32::classes::Insn32>(Geo::HALFWORDS);
    }
}
#[cfg(kani)]
fn check_geometry<I: Record>(g: Geo) {
    assert!(g.accepts::<I>() && g.positions() << I::POSITION_SHIFT == 4096);
    assert!(g.words() * g.entries() == g.positions());
    assert!(g.whole() == (g.entries() == 1));
    // Page::entry and Chunk::rec, for any word index
    let k: usize = kani::any();
    assert!((k & (g.positions() - 1)) >> g.shift() < g.entries());
    assert!((k & index(crate::bits::low32(!g.nmask::<I>() >> I::POSITION_SHIFT))) < g.words());
    // the two give the record of the word: its chunk, and its place in the chunk
    let w = k & (g.positions() - 1);
    assert!(((w >> g.shift()) << g.shift()) + (w & index(crate::bits::low32(!g.nmask::<I>() >> I::POSITION_SHIFT))) == w);
    if !g.whole() {
        let c: usize = kani::any();
        kani::assume(c < g.slab_chunks());
        let at = slab_at(g, c);
        assert!(at >= core::mem::size_of::<Slab>() && at % core::mem::align_of::<Rec<I>>() == 0);
        assert!(g.words() * REC + core::mem::size_of::<*mut Slab>() <= g.stride());
        assert!(at + g.stride() <= g.slab_bytes());
        assert!(slab_index(g, at) == c);
        assert!(
            g.slab_chunks() >= 2
                && g.slab_chunks() <= 32
                && index(g.full().count_ones()) == g.slab_chunks()
                && g.full() & g.full().wrapping_add(1) == 0
        );
        kani::cover!(g.slab_chunks() == 32 && c == 31);
        kani::cover!(if I::POSITION_SHIFT == 2 { g.slab_chunks() == 2 } else { w == 2047 });
    }
    assert!(g.page_bytes() > core::mem::size_of::<PageBox>() && g.page_bytes() <= core::mem::size_of::<PageBox>() + PAGE_WORDS * REC);
}

// Chunk::at, the one way the run loop reaches a record: for any pc offset, a chunk of each size hands out a record of its own
// (the verifier checks the pointer against the array) or the empty record, and it hands out its own exactly for the aligned
// offsets inside it. Bound: chunks of 32 and of 64 records; the arithmetic of the other sizes is the harness above.
#[cfg(kani)]
#[kani::proof]
fn a_chunk_hands_out_its_own_records_or_the_empty_one() {
    check_chunk::<Insn, 64>(if kani::any() { Geo(5) } else { Geo(6) });
    #[cfg(feature = "aarch32")]
    check_chunk::<crate::a32::classes::Insn32, 32>(Geo::HALFWORDS);
}
#[cfg(kani)]
fn check_chunk<I: Record, const N: usize>(g: Geo) {
    let unit = 1u64 << I::POSITION_SHIFT;
    let recs = [const { Rec::<I>(UnsafeCell::new(core::mem::MaybeUninit::zeroed())) }; N];
    let c = Chunk { recs: recs.as_ptr(), nmask: g.nmask::<I>(), _p: PhantomData };
    let off: u64 = kani::any();
    let r = core::ptr::from_ref(c.at(off));
    let inside = off % unit == 0 && off / unit < length(g.words());
    assert!((r == core::ptr::from_ref(I::EMPTY_REC)) == !inside);
    let remaining = c.remaining(off);
    assert!(remaining.is_empty() == !inside);
    if inside {
        assert!(remaining.as_ptr() == r);
        assert!(remaining.len() == g.words() - index(crate::bits::low32(off / unit)));
        assert!(r == recs.as_ptr().wrapping_add(index(crate::bits::low32(off / unit))));
    }
    assert!(!inside || c.base(0x40_0000 + off) == 0x40_0000);
    // the cursor without a chunk: the empty record for every pc
    assert!(core::ptr::from_ref(Chunk::<I>::NONE.at(off)) == core::ptr::from_ref(I::EMPTY_REC));
    let empty = Chunk::<I>::NONE.remaining(off);
    assert!(empty.len() == usize::from(off == 0));
    assert!(off != 0 || empty.as_ptr() == core::ptr::from_ref(I::EMPTY_REC));
    let k: usize = kani::any();
    let r = core::ptr::from_ref(c.rec(k));
    assert!(r == recs.as_ptr().wrapping_add(k % g.words()));
    kani::cover!(inside && off / unit == length(N) - 1);
}
