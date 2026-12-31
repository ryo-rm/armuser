#![forbid(unsafe_code)]
use super::*;
// What armuJitWorker holds: the number, its token, and the range the worker reserved.
#[derive(Clone, Copy)]
pub(super) struct Mine {
    n: u32,
    lo: u32,
    hi: u32,
    first: u32,
    count: u32,
}

pub(super) struct Host {
    id: u32,
    claims: Cell<u32>,
    pub(super) mine: Cell<Option<Mine>>,
    pub(super) kept: Cell<Option<KeptWorker>>,
    len: Cell<u32>,
    pub(super) table: RefCell<BTreeMap<u32, u32>>,
}
pub(super) const PROGRAM: u32 = u32::MAX;
impl HostWorker for Host {
    fn ask(&self, slots: Reservation, numbers: &[AtomicU32], claim: Claim) -> u32 {
        self.worker(slots, numbers, claim)
    }
    fn kept(&self) -> Option<KeptWorker> {
        self.kept.get()
    }
    fn keep(&self, k: Option<KeptWorker>) {
        self.kept.set(k)
    }
}
impl Host {
    // A worker whose table has len entries: the first slot of the range on a worker that is not the main thread, which reserved none.
    pub(super) fn new(id: u32, len: u32) -> Host {
        Host { id, claims: Cell::new(0), mine: Cell::new(None), kept: Cell::new(None), len: Cell::new(len), table: RefCell::new(BTreeMap::new()) }
    }
    // armu_jit_worker.
    fn worker(&self, slots: Reservation, numbers: &[AtomicU32], claim: Claim) -> u32 {
        let Reservation { first, count } = slots;
        if let Some(m) = self.mine.get() {
            if matches!(numbers.as_chunks::<2>().0.get(index(m.n)), Some([lo,hi]) if lo.load(SeqCst) == m.lo && hi.load(SeqCst) == m.hi) {
                return m.n;
            }
            let len = self.len.get();
            self.table.borrow_mut().retain(|&k, _| k < m.first || k >= m.first + m.count || k >= len);
            self.mine.set(None);
        }
        if claim == Claim::Existing {
            return u32::MAX;
        }
        let have = self.len.get();
        if have == first {
            self.len.set(first + count);
        } else if have < first + count {
            return u32::MAX;
        }
        let c = self.claims.get();
        self.claims.set(c + 1);
        let (lo, hi) = (self.id << 16 | c << 1 | 1, self.id);
        for (k, pair) in (0u32..).zip(numbers.as_chunks::<2>().0) {
            let [low, high] = pair;
            if low.compare_exchange(0, lo, SeqCst, SeqCst).is_err() {
                continue;
            }
            high.store(hi, SeqCst);
            self.mine.set(Some(Mine { n: k, lo, hi, first, count }));
            return k;
        }
        u32::MAX
    }
    pub(super) fn number(&self, s: &Slots, claim: Claim) -> Option<u32> {
        s.worker(claim, self)
    }
    // armu_jit_load of the code of page into slot.
    pub(super) fn load(&self, slot: u32, page: u32) {
        assert!(slot < self.len.get(), "worker {}: slot {slot} past its table", self.id);
        let before = self.table.borrow_mut().insert(slot, page);
        assert_eq!(before, None, "worker {}: slot {slot} filled for page {page} holds {before:?}", self.id);
    }
    // armu_jit_release.
    pub(super) fn release(&self, slot: u32, n: u32) {
        for k in slot..slot + n {
            self.table.borrow_mut().remove(&k);
        }
    }
    pub(super) fn holds(&self, slot: u32) -> Option<u32> {
        self.table.borrow().get(&slot).copied()
    }
    // A call of the slot that page holds for this worker.
    pub(super) fn call(&self, slot: u32, page: u32) {
        let held = self.holds(slot);
        assert_eq!(held, Some(page), "worker {}: page {page} calls slot {slot}, which holds {held:?}", self.id);
    }
    // A page of this worker gets a slot of its own, as compile_page does (container.rs): taken, filled, and called.
    pub(super) fn compile(&self, s: &Slots, w: u32, page: u32) -> Option<u32> {
        let slot = s.take(1, w)?;
        self.load(slot, page);
        self.call(slot, page);
        Some(slot)
    }
    // Page went, and this thread frees its slot (mod.rs, freed).
    pub(super) fn free(&self, s: &Slots, slot: u32) {
        s.release(Reservation { first: slot, count: 1 }, self, |k, n| self.release(k, n));
    }
    // The entry of a worker into compiled code empties what others freed for it first (mod.rs, enter).
    pub(super) fn drain(&self, s: &Slots, w: u32) {
        s.drain(w, |k| self.release(k, 1));
    }
}
