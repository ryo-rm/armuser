#![forbid(unsafe_code)]

use super::*;
use crate::report::{Seg, PROT_EXEC, PROT_WRITE};
use crate::table::Run;
use crate::{Proc, GUEST_LO, PAGE};
use alloc::collections::BTreeMap;
use alloc::collections::BTreeSet;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::byte_count;

const SIZE: u64 = 16 << 20;
const TOP: u64 = GUEST_LO + SIZE;
const WINDOWS: [u64; 4] = [4 << 20, 8 << 20, TOP + PAGE, 1 << 40];
const ANON: u64 = MAP_PRIVATE | MAP_ANONYMOUS;
const FIX: u64 = ANON | MAP_FIXED;
const MOVE: u64 = MREMAP_MAYMOVE | MREMAP_FIXED;

#[derive(Clone, Copy)]
struct Page {
    byte: u8,
    prot: u8,
    shared: bool,
    file: bool,
    held: bool,
}
type Model = BTreeMap<u64, Page>;

fn check(p: &Proc, model: &Model, seed: u64, step: usize) {
    assert!(p.stopped.is_none(), "{seed}:{step} stopped");
    for a in WINDOWS.into_iter().chain([p.brk_lo]).flat_map(|x| (0..12).map(move |i| offset(x, i))) {
        assert_eq!(p.mapped(a, a.strict_add(PAGE)), model.contains_key(&a), "{seed}:{step} map {a:x}");
    }
    for (&a, page) in model {
        assert!(p.mapped(a, a.strict_add(PAGE)), "{seed}:{step} missing {a:x}");
        assert_eq!(p.mem.permits(a, PAGE, 1), page.prot != 0, "{seed}:{step} read {a:x}");
        assert_eq!(p.mem.permits(a, PAGE, 2), page.prot & PROT_WRITE != 0, "{seed}:{step} write {a:x}");
        assert_eq!(p.mem.permits(a, PAGE, PROT_EXEC), page.prot & PROT_EXEC != 0, "{seed}:{step} exec {a:x}");
        assert_eq!(p.mem.is_shared(a), page.shared, "{seed}:{step} alias {a:x}");
        let mut bytes = [0; 8];
        assert_eq!(p.mem.read(a, &mut bytes).is_some(), page.prot != 0, "{seed}:{step} load {a:x}");
        if page.prot != 0 {
            assert_eq!(bytes, [page.byte; 8], "{seed}:{step} contents {a:x}");
        }
    }
    let expected = 3u64.strict_add(byte_count(model.values().filter(|page| page.held).count()));
    assert_eq!(p.mem.held_bytes() / PAGE, expected, "{seed}:{step} resident pages");
    let own = p.mem.taken_runs();
    let lent = p.mem.lent_pages();
    let mut frames = BTreeSet::new();
    for (v, f) in lent {
        assert!(p.mem.lazy_covers(offset(0, v), offset(0, v.strict_add(1))) && frames.insert(f), "{seed}:{step}");
    }
    let held = offset(own.iter().fold(0u64, |n, r| n.strict_add(r.1)), byte_count(frames.len()));
    assert_eq!(held, p.mem.held_bytes(), "{seed}:{step}");
    assert_eq!(held.strict_add(p.mem.free_bytes()), SIZE, "{seed}:{step}");
    if p.mem.paged() {
        assert!(own.is_empty() && p.maps.is_empty(), "{seed}:{step} mixed");
    } else {
        assert_eq!(p.mem.lazy_lo(), TOP + PAGE, "{seed}:{step} gap");
        assert!(p.mem.lazy_areas().iter().all(|r| r.0 >= TOP + PAGE));
    }
}

const BLANK: Page = Page { byte: 0, prot: 3, shared: false, file: false, held: false };

fn offset(base: u64, pages: u64) -> u64 {
    base.strict_add(pages.strict_mul(PAGE))
}

fn range(start: u64, end: u64) -> impl Iterator<Item = u64> + Clone {
    (start..end).step_by(usize::try_from(PAGE).unwrap())
}

struct Sequence {
    seed: u64,
    state: u64,
    step: usize,
    switch_at: usize,
    fd: u64,
    pages: Model,
    shared: u8,
    shared_resident: bool,
}

#[derive(Clone, Copy)]
struct Operation {
    op: u64,
    x: u64,
    y: u64,
    n: u64,
    prot: u64,
}

impl Sequence {
    fn draw(&mut self, n: u64) -> u64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        (self.state >> 11).checked_rem(n).unwrap()
    }

    fn start(&mut self, p: &mut Proc) {
        let seed = self.seed;
        // Start with adjacent direct pages and a high area, separated from the stack by one free page.
        let gap = TOP + PAGE;
        assert_eq!(Run(Proc::mmap).invoke(p, [gap, PAGE, 3, ANON, 0, 0]), gap.cast_signed());
        self.pages.insert(gap, BLANK);
        assert_eq!(p.mem.read(TOP - 1, &mut [0; 2]), None);
        for i in 0..4 {
            let a = offset(WINDOWS[0], i);
            let prot: u64 = if (seed >> i) & 1 == 0 { 1 } else { 3 };
            assert_eq!(Run(Proc::mmap).invoke(p, [a, PAGE, prot, ANON, 0, 0]), a.cast_signed());
            self.pages.insert(a, Page { prot: u8::try_from(prot).unwrap(), held: true, ..BLANK });
            check(p, &self.pages, seed, usize::try_from(i).unwrap());
        }
        let reservation: u64 = 10 << 20;
        assert_eq!(Run(Proc::mmap).invoke(p, [reservation, PAGE, 0, FIX | MAP_DENYWRITE, 0, 0]), reservation.cast_signed());
        self.pages.insert(reservation, Page { prot: 0, ..BLANK });
    }

    fn switch(&mut self, p: &mut Proc) {
        let (seed, step) = (self.seed, self.step);
        // Split a fresh range away from the random windows.
        let x = offset(2 << 20, self.draw(3));
        let y: u64 = 1 << 39;
        let k = self.draw(4).strict_add(1);
        let n = offset(0, k.strict_mul(2));
        let kind = self.draw(4);
        assert_eq!(Run(Proc::mmap).invoke(p, [x, n, 3, FIX, 0, 0]), x.cast_signed());
        if kind == 3 {
            assert_eq!(Run(Proc::mmap).invoke(p, [y, PAGE, 5, FIX, 0, 0]), y.cast_signed());
            assert_eq!(Run(Proc::mremap).invoke(p, [y, PAGE, PAGE, MOVE, x, 0]), x.cast_signed());
            self.pages.insert(x, Page { prot: 5, ..BLANK });
            for a in range(x.strict_add(PAGE), x.strict_add(n)) {
                self.pages.insert(a, Page { held: true, ..BLANK });
            }
        } else if kind == 0 {
            assert_eq!(Run(Proc::mmap).invoke(p, [x, PAGE, 3, MAP_FIXED | MAP_SHARED, self.fd, 0]), x.cast_signed());
            p.mem.user_write(x, &[7; 8]).unwrap();
            assert_eq!(Run(Proc::mremap).invoke(p, [x, n, PAGE, MOVE, y, 0]), y.cast_signed());
            self.shared = 7;
            self.shared_resident = true;
            assert_eq!(p.mem.read_u8(y), Some(self.shared), "seed {seed} shrink shared");
            self.pages.insert(y, Page { byte: self.shared, shared: true, file: true, ..BLANK });
        } else {
            self.split(p, (x, n), kind);
        }
        assert_eq!(Run(Proc::mmap).invoke(p, [TOP, PAGE, 3, ANON, 0, 0]), TOP.cast_signed());
        self.pages.insert(TOP, BLANK);
        assert!(p.mem.read(TOP - 1, &mut [0; 2]).is_some());
        check(p, &self.pages, seed, step);
    }

    fn split(&mut self, p: &mut Proc, (x, n): (u64, u64), kind: u64) {
        let seed = self.seed;
        let y: u64 = 1 << 39;
        assert_eq!(Run(Proc::mmap).invoke(p, [x.strict_add(n), PAGE, 1, FIX, 0, 0]), x.strict_add(n).cast_signed());
        self.pages.insert(x.strict_add(n), Page { prot: 1, held: true, ..BLANK });
        assert_eq!(Run(Proc::mremap).invoke(p, [x, n / 2, n / 2, MOVE | MREMAP_DONTUNMAP, y, 0]), y.cast_signed());
        for a in range(y, y.strict_add(n / 2)) {
            self.pages.insert(a, Page { held: true, ..BLANK });
        }
        for a in range(x, x.strict_add(n)) {
            p.mem.user_write(a, &[11; 8]).unwrap();
        }
        let mut at = x;
        if kind == 1 {
            at = Run(Proc::mremap).invoke(p, [x, n, n.strict_mul(2), MREMAP_MAYMOVE, 0, 0]).cast_unsigned();
            assert_eq!(p.mem.read_u8(at), Some(11), "seed {seed} grow split");
            for a in range(at.strict_add(n), at.strict_add(n.strict_mul(2))) {
                self.pages.insert(a, BLANK);
            }
        } else {
            let mut bytes = [0; 16];
            assert!(p.mem.read(x.strict_add(n / 2).strict_sub(8), &mut bytes).is_some(), "seed {seed} split buffer");
            assert_eq!(bytes[8..], [11; 8]);
        }
        for a in range(at, at.strict_add(n)) {
            self.pages.insert(a, Page { byte: 11, held: true, ..BLANK });
        }
    }

    fn operation(&mut self) -> Operation {
        let paged = self.step >= self.switch_at;
        let w = usize::try_from(self.draw(4)).unwrap();
        let x = offset(*WINDOWS.get(w).unwrap(), self.draw(9));
        let other = w.strict_add(1).strict_add(usize::try_from(self.draw(3)).unwrap()) % 4;
        let y = offset(*WINDOWS.get(other).unwrap(), self.draw(8));
        let n = offset(0, self.draw(4).strict_add(1));
        let direct = !paged && x < TOP;
        let prot = *[0, 1, 3, 5, 7].get(usize::try_from(self.draw(5)).unwrap()).unwrap();
        let op = self.draw(19);
        let op = match op {
            0..=4 if !paged => 5,
            9..=12 if !paged && !direct && y < TOP => 10,
            18 if !paged => 13,
            _ => op,
        };

        Operation { op, x, y, n, prot }
    }

    fn apply(&mut self, p: &mut Proc, q: Operation) {
        let Operation { op, x, n, prot, .. } = q;
        let (seed, step) = (self.seed, self.step);
        let direct = step < self.switch_at && x < TOP;
        let pages = range(x, x.strict_add(n));
        match op {
            0..=5 => self.map(p, q),
            6 => {
                assert_eq!(Run(Proc::munmap).invoke(p, [x, n, 0, 0, 0, 0]), 0);
                for a in pages {
                    self.pages.remove(&a);
                }
            }
            7 if pages.clone().all(|a| self.pages.contains_key(&a)) => self.protect(p, q),
            8 if pages.clone().all(|a| self.pages.get(&a).is_some_and(|v| !v.file)) => self.discard(p, q),
            9..=12 if direct && self.pages.contains_key(&x) => self.resize(p, q),
            9..=12 if self.pages.get(&x).is_some_and(|v| !v.file) => self.remap(p, q),
            17 => {
                assert_eq!(Run(Proc::mmap).invoke(p, [x.strict_add(1), n, prot, FIX, 0, 0]), Errno::EINVAL.negated());
                assert_eq!(Run(Proc::mremap).invoke(p, [x, PAGE, n, MOVE, x, 0]), Errno::EINVAL.negated());
            }
            18 => {
                let addr: u64 = 12 << 20;
                let size = 2 << 20;
                assert_eq!(Run(Proc::mmap).invoke(p, [addr, size, prot, ANON | MAP_NORESERVE, 0, 0]), addr.cast_signed());
                assert_eq!(Run(Proc::munmap).invoke(p, [addr, size, 0, 0, 0, 0]), 0);
            }

            13 => self.heap(p),
            14 if step.is_multiple_of(20) => check(&p.snapshot(true).unwrap(), &self.pages, seed, step),
            _ => self.access(p, x, n),
        }
    }

    fn protect(&mut self, p: &mut Proc, Operation { x, n, prot, .. }: Operation) {
        let direct = self.step < self.switch_at && x < TOP;
        let pages = range(x, x.strict_add(n));
        assert!(matches!(p.mprotect([x, n, prot, 0, 0, 0]), Ok(0)));
        for a in pages {
            let v = self.pages.get_mut(&a).unwrap();
            v.prot = u8::try_from(prot).unwrap();
            v.held |= direct && prot != 0;
        }
    }

    fn discard(&mut self, p: &mut Proc, Operation { x, n, .. }: Operation) {
        let direct = self.step < self.switch_at && x < TOP;
        let pages = range(x, x.strict_add(n));
        assert_eq!(Run(Proc::madvise).invoke(p, [x, n, MADV_DONTNEED, 0, 0, 0]), 0);
        for a in pages {
            let v = self.pages.get_mut(&a).unwrap();
            v.byte = 0;
            v.held &= direct;
        }
    }

    fn map(&mut self, p: &mut Proc, q: Operation) {
        let Operation { op, x, n, prot, .. } = q;
        let (seed, step) = (self.seed, self.step);
        let direct = step < self.switch_at && x < TOP;

        let flags = match op {
            0 => ANON,
            1 => FIX | MAP_NORESERVE,
            2 => ANON | MAP_GROWSDOWN,
            3 => MAP_SHARED | MAP_FIXED,
            4 => MAP_PRIVATE | MAP_FIXED,
            _ if direct && prot == 0 => FIX | MAP_DENYWRITE,
            _ => FIX,
        };
        let file = matches!(op, 3 | 4);
        let n = if file { PAGE } else { n };
        let hint = if op == 0 && self.draw(2) == 0 { 0 } else { x };
        let at = Run(Proc::mmap).invoke(p, [hint, n, prot, flags, self.fd, 0]);
        assert!(at > 0, "{seed}:{step} mmap {at}");
        let at = at.cast_unsigned();
        if flags & MAP_FIXED != 0 {
            assert_eq!(at, x);
        }
        for a in range(at, at.strict_add(n)) {
            let old = self.pages.insert(
                a,
                Page {
                    byte: if file { self.shared } else { 0 },
                    prot: u8::try_from(prot).unwrap(),
                    shared: op == 3,
                    file,
                    held: direct && prot != 0 || op == 4 && self.shared_resident,
                },
            );
            assert!(flags & MAP_FIXED != 0 || old.is_none());
        }
    }

    fn resize(&mut self, p: &mut Proc, q: Operation) {
        let Operation { op, x, n, .. } = q;
        let (seed, step) = (self.seed, self.step);

        let old = if op == 9 && self.pages.contains_key(&x.strict_add(PAGE)) { 2 * PAGE } else { PAGE };
        let new = if op == 9 { PAGE } else { n };
        let r = Run(Proc::mremap).invoke(p, [x, old, new, 0, 0, 0]);
        if range(x.strict_add(old), x.strict_add(new)).any(|a| self.pages.contains_key(&a)) {
            assert_eq!(r, Errno::ENOMEM.negated(), "{seed}:{step} blocked growth");
        } else {
            assert_eq!(r, x.cast_signed(), "{seed}:{step} resize");
            if old > new {
                self.pages.remove(&x.strict_add(PAGE));
            }
            for a in range(x.strict_add(old), x.strict_add(new)) {
                self.pages.insert(a, Page { byte: 0, ..*self.pages.get(&x).unwrap() });
            }
        }
    }

    fn remap(&mut self, p: &mut Proc, q: Operation) {
        let Operation { op, x, y, n, .. } = q;
        let (seed, step) = (self.seed, self.step);

        let old = if op == 9 && self.pages.get(&x.strict_add(PAGE)).is_some_and(|v| !v.file) { 2 * PAGE } else { PAGE };
        let new = if op == 10 { n } else { PAGE };
        let flags = if op == 10 {
            MREMAP_MAYMOVE
        } else if op == 11 {
            MOVE | MREMAP_DONTUNMAP
        } else {
            MOVE
        };
        let to = Run(Proc::mremap).invoke(p, [x, old, new, flags, y, 0]);
        assert!(to > 0, "{seed}:{step} move {to}");
        let to = to.cast_unsigned();
        if flags & MREMAP_FIXED != 0 {
            assert_eq!(to, y);
        }
        let v = self.pages.remove(&x).unwrap();
        if old > PAGE {
            self.pages.remove(&x.strict_add(PAGE));
        }
        if op == 11 {
            self.pages.insert(x, Page { byte: 0, held: false, ..v });
        }
        for a in range(to, to.strict_add(new)) {
            self.pages.insert(a, Page { byte: if a == to { v.byte } else { 0 }, held: a == to && v.held, ..v });
        }
    }

    fn heap(&mut self, p: &mut Proc) {
        let (seed, step) = (self.seed, self.step);
        let paged = step >= self.switch_at;

        let b = offset(p.brk_lo, self.draw(8));
        let old = p.brk;
        assert_eq!(Run(Proc::brk).invoke(p, [b, 0, 0, 0, 0, 0]), b.cast_signed());
        for a in range(b, old) {
            self.pages.remove(&a);
        }
        for a in range(old, b) {
            assert_eq!(p.mem.read_u8(a), Some(0), "{seed}:{step} fresh heap");
            self.pages.insert(a, Page { held: !paged, ..BLANK });
        }
        if b > p.brk_lo {
            let a = offset(p.brk_lo, self.draw(b.strict_sub(p.brk_lo) / PAGE));
            let byte = u8::try_from(self.draw(255).strict_add(1)).unwrap();
            p.mem.user_write(a, &[byte; 8]).unwrap();
            self.pages.insert(a, Page { byte, held: true, ..BLANK });
        }
    }

    fn access(&mut self, p: &mut Proc, x: u64, n: u64) {
        let (seed, step) = (self.seed, self.step);
        let pages = range(x, x.strict_add(n));
        let count = pages.take(3).take_while(|a| self.pages.contains_key(a)).count();
        if count != 0 {
            let end = offset(x, byte_count(count.strict_sub(1))).strict_add(8);
            let start = if count > 1 { x.strict_add(8).strict_add(self.draw(PAGE - 8)) } else { x };
            let mut buf = vec![0; usize::try_from(end.strict_sub(start)).unwrap()];
            let readable = self.pages.range(x..end).all(|(_, v)| v.prot != 0);
            let writable = self.pages.range(x..end).all(|(_, v)| v.prot & PROT_WRITE != 0);
            assert_eq!(p.mem.read(start, &mut buf).is_some(), readable, "{seed}:{step} buffer read");
            let byte = u8::try_from(self.draw(255).strict_add(1)).unwrap();
            buf.fill(byte);
            assert_eq!(p.mem.user_write(start, &buf).is_some(), writable, "{seed}:{step} buffer write");
            if writable {
                for (a, v) in self.pages.range_mut(x..end) {
                    if v.shared {
                        self.shared_resident = true;
                        if *a >= start {
                            self.shared = byte;
                        }
                    } else {
                        v.held = true;
                    }
                    if *a >= start {
                        v.byte = byte;
                    }
                }
                for v in self.pages.values_mut().filter(|v| v.shared) {
                    v.byte = self.shared;
                }
            }
        }
    }
}

enum Switch {
    Never,
    Random,
}

fn sequence(seed: u64, switch: Switch) {
    let h = crate::host::Shared::new(Default::default());
    let mut p = Proc::bare(h.host(), SIZE, 0, 0, 32).unwrap();
    assert!(p.mem.take(GUEST_LO, PAGE));
    p.image.lo = GUEST_LO;
    p.image.hi = GUEST_LO + PAGE;
    p.brk_lo = p.image.hi;
    p.brk = p.brk_lo;
    p.stack_lo = TOP - 2 * PAGE;
    assert!(p.mem.take(p.stack_lo, 2 * PAGE));

    let name = p.stack_lo;
    p.mem.write(name, b"f\0").unwrap();
    let fd = p.test_call(279, [name, 0, 0, 0, 0, 0]);
    assert!(fd >= 0);
    let fd = u64::try_from(fd).unwrap();
    assert_eq!(p.test_call(46, [fd, 8 * PAGE, 0, 0, 0, 0]), 0);

    let mut seq = Sequence {
        seed,
        state: seed.wrapping_mul(0x9e3779b97f4a7c15),
        step: 0,
        switch_at: 200,
        fd,
        pages: Model::new(),
        shared: 0,
        shared_resident: false,
    };
    if let Switch::Random = switch {
        seq.switch_at = usize::try_from(seq.draw(199).strict_add(1)).unwrap();
    }
    seq.start(&mut p);
    for step in 0..200 {
        seq.step = step;
        if step == seq.switch_at {
            seq.switch(&mut p);
        }
        let q = seq.operation();
        seq.apply(&mut p, q);
        assert_eq!(p.mem.paged(), step >= seq.switch_at, "{seed}:{step} mode");
        check(&p, &seq.pages, seed, step);
    }
}

#[test]
fn mappings_match_a_model() {
    for seed in 1..=300 {
        sequence(seed, Switch::Never);
    }
    for seed in 1..=300 {
        sequence(seed, Switch::Random);
    }
}

#[test]
fn moves_preserve_residency() {
    let h = crate::host::Shared::new(Default::default());
    let mut p = Proc::bare(h.host(), SIZE, 0, 0, 32).unwrap();
    p.stack_lo = TOP - 2 * PAGE;
    let mut at = WINDOWS[0];
    assert_eq!(Run(Proc::mmap).invoke(&mut p, [at, PAGE, 3, FIX, 0, 0]), at.cast_signed());
    p.mem.user_write(at, &[37]).unwrap();
    let counts = (p.mem.free_bytes(), p.mem.held_bytes(), p.mem.peak_bytes());
    for i in 1..=64 {
        let to = *WINDOWS.get(i % WINDOWS.len()).unwrap();
        let flags = if i % 2 == 0 { MOVE } else { MOVE | MREMAP_DONTUNMAP };
        assert_eq!(Run(Proc::mremap).invoke(&mut p, [at, PAGE, PAGE, flags, to, 0]), to.cast_signed());
        assert_eq!(p.mem.read_u8(to), Some(37));
        assert_eq!((p.mem.free_bytes(), p.mem.held_bytes(), p.mem.peak_bytes()), counts);
        at = to;
    }
}

#[test]
fn probes_leave_the_block_flat() {
    let h = crate::host::Shared::new(Default::default());
    let mut p = Proc::bare(h.host(), SIZE, 0, 0, 32).unwrap();
    let b = GUEST_LO + 4 * PAGE;
    p.image.lo = GUEST_LO;
    p.image.hi = b;
    p.filed.push((GUEST_LO, b));
    p.vm.map(GUEST_LO, GUEST_LO + 2 * PAGE, Seg::anonymous(3));
    p.brk_lo = b;
    p.brk = b;
    p.stack_lo = TOP - 2 * PAGE;
    assert!(p.mem.take(GUEST_LO, 4 * PAGE));
    assert!(p.mem.take(p.stack_lo, 2 * PAGE));
    assert_eq!(Run(Proc::brk).invoke(&mut p, [b.strict_add(2 * PAGE), 0, 0, 0, 0, 0]), b.strict_add(2 * PAGE).cast_signed());
    for a in [GUEST_LO, b, p.stack_lo] {
        assert_eq!(Run(Proc::mremap).invoke(&mut p, [a, PAGE, PAGE, 0, 0, 0]), a.cast_signed());
        assert_eq!(Run(Proc::mremap).invoke(&mut p, [a, PAGE, PAGE, MREMAP_MAYMOVE, 0, 0]), a.cast_signed());
        assert_eq!(Run(Proc::mremap).invoke(&mut p, [a, PAGE, 2 * PAGE, 0, 0, 0]), Errno::ENOMEM.negated());
    }
    for a in [b.strict_sub(PAGE), p.stack_lo.strict_sub(PAGE), TOP, WINDOWS[3]] {
        assert_eq!(Run(Proc::mremap).invoke(&mut p, [a, PAGE, 2 * PAGE, 0, 0, 0]), Errno::EFAULT.negated());
    }
    assert_eq!(Run(Proc::mremap).invoke(&mut p, [b.strict_add(PAGE), PAGE, 2 * PAGE, MREMAP_MAYMOVE, 0, 0]), b.strict_add(PAGE).cast_signed());
    assert_eq!(Run(Proc::brk).invoke(&mut p, [b.strict_add(3 * PAGE), 0, 0, 0, 0, 0]), b.strict_add(2 * PAGE).cast_signed());
    assert!(!p.mem.paged() && p.stopped.is_none());
    assert_eq!(Run(Proc::mmap).invoke(&mut p, [b, PAGE, 3, FIX | MAP_GROWSDOWN, 0, 0]), b.cast_signed());
    assert!(p.mem.paged());
}

#[test]
fn heap_room_below_hints() {
    let span = (4 << 20) + 4 * 65536;
    for mib in [64, 512, 1024, 4096] {
        let size: u64 = mib << 20;
        let end = crate::pie_base(size, (GUEST_LO, size.strict_sub(span)), span, 65536).strict_add(span);
        assert!(end.strict_add(21 << 20) <= 32 << 20);
        assert!(end.strict_add(48 << 20) <= 64 << 20);
    }
}
