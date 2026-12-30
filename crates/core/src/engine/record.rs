use super::*;

// ---- decoded pages, and slot tables ----

// Decoded pages. Each decoded start has a 32-byte record. AArch32 needs 2048 positions because Thumb can start on either halfword.
// An engine keeps the records of its pages in one of two forms, chosen when it is made (armu_config.code_chunk_insns, Geo):
//   whole    the 1024 records in a row behind the header of the page, taken from the allocator with it. A record is found from the
//            page with no load in between: the form for code that calls across its pages all the time.
//   chunked  a table of pointers behind the header, one for each chunk of the page (the records of 32, 64, ... or 512 words in a
//            row), null until a cpu first runs into a word of the chunk (memory.rs, fill). Most words of a page never run, so the
//            page costs its table and the chunks code ran in; a cpu that leaves a chunk inside the page loads the table (run.rs).
// A record is empty (zero tag, the zeros the allocator gave) until its word is decoded. The cpus share a page, also while it fills, so
// it is written under this protocol:
//   one writer at a time, the holder of mu (Pages::put), and only into an empty record and into an empty entry of the table;
//   a new chunk enters the table with one atomic store (Release) when every record of it is empty, and stays until the page is freed:
//   a reader that loads an entry (Acquire) sees no chunk or a chunk of records that are empty or whole;
//   the writer stores every field of a record but the operation, then the operation with one atomic store (Release);
//   a reader loads the operation atomically (Acquire) and looks at the rest only for a nonzero tag (Rec::load, Seen::insn).
// So a reader sees an empty record or a whole instruction, and a record that holds an instruction never changes again: the reference a reader
// gets is to memory nobody writes. Which lock or order protects what:
//   a record                 written under mu by Pages::put, read without a lock: the two stores above
//   an entry of the table    written under mu by Pages::chunk, once, null to a chunk; read without a lock (Page::chunk, Acquire)
//   PageBox::geo             written before the page is sealed (Pages::new_page), never again
//   the trailer of a chunk   (its slab) written under mu when a page takes the chunk, read when the page is freed (Reclaim::page)
//   a slab and Shared::slabs under mu, or with the engine to oneself (engine_free)
//   the memory of a chunk    goes back to its slab only with its page, in Reclaim::page: a page is freed when no cpu can reach it
//                            (pages.rs), and a cpu reaches a chunk only through the cursor that reached the page
// Model: proofs/core/CoreMap.tla, where a page with its chunks is one unit (its note A11 says why that is enough). The steps:
//   Rec::load of an empty record under the cursor            Empty (the cursor has the page) or Miss (it has none, or another)
//   run.rs, next_chunk: the cursor moves to another chunk    no step: the cpu holds the page it held, Exec with p = th[c].pg
//   Pages::rec, Pages::new_chunk and Pages::put in the fill  FInst (a page of the direct region) and FSlow (of the page map), under mu;
//                                                            without memory for a chunk, their branch to the fault under ~HasFree
//   Pin::checkpoint taking the cursor                        CA2: th[c].cur becomes NoDec, before the pass of the epoch
//   Reclaim::page giving the chunks back to their slabs          the collection that frees the page (ColTake; PageLive is what it must keep)
#[repr(transparent)]
pub struct Rec<I = Insn>(pub(super) UnsafeCell<core::mem::MaybeUninit<I>>);
// SAFETY: The tag publishes the immutable payload once, with release/acquire ordering.
unsafe impl<I: Record> Sync for Rec<I> {}
const fn op_bits(op: Op) -> u16 {
    // SAFETY: Op is repr(u16), the atomic representation of its discriminant.
    unsafe { core::mem::transmute::<Op, u16>(op) }
}

const _: () = assert!(
    core::mem::offset_of!(Insn, op) == 0
        && core::mem::size_of::<Op>() == 2
        && core::mem::align_of::<Insn>() >= 2
        && core::mem::align_of::<Insn>() <= 8
        && core::mem::size_of::<Insn>() == 32
        && op_bits(Op::NONE) == 0
);
pub(super) const REC: usize = core::mem::size_of::<Rec>();
// The empty record a cursor without a chunk reads. Nothing writes it.
pub static NO_REC: Rec = Rec(UnsafeCell::new(core::mem::MaybeUninit::new(EMPTY)));

pub trait Record: sealed::Sealed + Copy + Sync + 'static {
    const TAG_OFFSET: usize;
    type Tag: Copy + Eq;
    const EMPTY_TAG: Self::Tag;
    const EMPTY_REC: &'static Rec<Self>;
    const POSITION_SHIFT: u32;
    fn read(rec: &Rec<Self>) -> Self::Tag;
}
impl Record for Insn {
    const TAG_OFFSET: usize = core::mem::offset_of!(Insn, op);
    type Tag = Op;
    const EMPTY_TAG: Op = Op::NONE;
    const EMPTY_REC: &'static Rec<Self> = &NO_REC;
    const POSITION_SHIFT: u32 = 2;
    #[inline(always)]
    fn read(rec: &Rec<Self>) -> Op {
        // SAFETY: The value of an Op: Pages::put stores nothing else, and the allocator gave zeros, which are Op::NONE.
        unsafe { core::mem::transmute::<u16, Op>(rec.op().load(Acquire)) }
    }
}
impl sealed::Sealed for Insn {
    #[inline(always)]
    fn publish(self, r: Open<'_, Self>) {
        // Every field is named, with no `..`: a field added to Insn is a compile error here, not a zero in a lazily filled record.
        let Insn { op, rd, rn, rm, ra, sf, a, b, c, imm, imm2 } = self;
        let rec = r.0;
        if op == Op::NONE || rec.op().load(Relaxed) != op_bits(Op::NONE) {
            return;
        }
        let p = rec.0.get().cast::<Insn>();
        // SAFETY: No reader looks behind an operation that is Op::NONE, and mu keeps other writers out: these fields are this thread's alone.
        unsafe {
            (&raw mut (*p).rd).write(rd);
            (&raw mut (*p).rn).write(rn);
            (&raw mut (*p).rm).write(rm);
            (&raw mut (*p).ra).write(ra);
            (&raw mut (*p).sf).write(sf);
            (&raw mut (*p).a).write(a);
            (&raw mut (*p).b).write(b);
            (&raw mut (*p).c).write(c);
            (&raw mut (*p).imm).write(imm);
            (&raw mut (*p).imm2).write(imm2);
        }
        rec.op().store(op_bits(op), Release);
    }
}

impl<I: Record> Rec<I> {
    // What the slabs and Rec::op assume of every record type: the size of the slab's records, and an alignment that holds the u16 tag.
    pub(super) const LAYOUT: () = assert!(
        I::TAG_OFFSET == 0
            && core::mem::size_of::<I::Tag>() == 2
            && core::mem::size_of::<I>() == REC
            && core::mem::align_of::<I>() >= 2
            && core::mem::align_of::<I>() <= 8
    );
    // The operation of the record, as an atomic: no reference to the record is made, a writer may be storing its other fields.
    #[inline(always)]
    pub(super) fn op(&self) -> &AtomicU16 {
        const { Self::LAYOUT };
        // SAFETY: LAYOUT checks alignment, tag width and offset. All tag writes are atomic.
        unsafe { AtomicU16::from_ptr(self.0.get().cast::<u16>()) }
    }
    // The operation of the record as it is now: Op::NONE while the record is empty. The run loop reads every instruction through this,
    // with one load.
    #[inline(always)]
    pub fn load(&self) -> Seen<'_, I> {
        Seen { op: I::read(self), rec: self }
    }
}

// What one load of a record's operation saw.
#[derive(Clone, Copy)]
pub struct Seen<'a, I: Record = Insn> {
    pub op: I::Tag,
    rec: &'a Rec<I>,
}
impl<'a, I: Record> Seen<'a, I> {
    // The instruction of the record, or None if the record was empty.
    #[inline(always)]
    pub fn insn(self) -> Option<&'a I> {
        if self.op == I::EMPTY_TAG {
            return None;
        }
        // SAFETY: The store that made the operation visible came after the stores of the other fields, and nothing writes the record again.
        Some(unsafe { &*self.rec.0.get().cast::<I>() })
    }
    #[inline(always)]
    pub fn is_empty(self) -> bool {
        self.op == I::EMPTY_TAG
    }
}

// A record of a page of the engine whose mu the maker holds (Pages::rec): what Pages::put may write.
#[derive(Clone, Copy)]
pub struct Open<'p, I: Record = Insn>(pub(super) &'p Rec<I>);
impl<'p, I: Record> Open<'p, I> {
    #[inline(always)]
    pub fn load(self) -> Seen<'p, I> {
        self.0.load()
    }
}
