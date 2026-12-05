// Exhaustive check of the decoder: every one of the 2^32 instruction words, at two values of pc. Run by the `rust-proofs` job of `.github/workflows/ci.yml` (it takes minutes):
//   cargo test --release -p armuser-core -- --ignored --nocapture exhaustive
// That step builds it with overflow checks and debug assertions on, so an arithmetic overflow or a failed debug assertion in the decoder is a panic here.
//
// What it checks, for every word w:
//   1. decode(w, pc) returns (no panic), at both pcs.
//   2. At most one instruction class (classes.rs) claims w: the classes decode in list order, so a second claim would be shadowed without notice.
//      Every class is asked here, whatever its TOP says, and the TOP of the class that claims w has the bits 28:24 of w: decode, which asks only
//      the classes whose TOP has them, returns what a walk of the whole list returns.
//   3. A word a class claims that decode_rest (the decoder of everything else, which runs after the classes) would also accept is counted in SHADOWED
//      below. An unlisted pair, a changed count, or a listed pair that no longer occurs fails.
//   4. The class of w in the encoding table, recomputed here by a scan of every cube of the table without the bucket index of decode.rs, agrees with
//      the outcome: an accepted word is allocated and in scope; the reject "outside the feature list" is given to exactly the words of out-of-scope leaves
//      and "unallocated" to exactly the words no leaf matches. (That the table is the one tools/gen_a64_encodings.ts derives from the pinned Arm JSON is the
//      job `generated` of .github/workflows/ci.yml.)
//   5. decode is a function of (w, pc): a second call after 65535 other words, in the opposite order, returns the same value; whether a word is
//      accepted, its operation and its reject text do not depend on pc; and the decoded fields depend on pc only for the operations of PC_RELATIVE.
//   6. No word of the feature list is rejected with a text that says "unclassified", "undecodable" or "not implemented": those are the texts of a
//      gap of the decoder, which an embedder treats as a defect of the core (the Linux layer stops the run by name), where every other reject
//      of such a word is a reserved encoding, undefined on every CPU (SIGILL).
// Not checked here: that an accepted word executes as the architecture says (the differential test against hardware does that).
extern crate std;
use crate::classes;
use crate::decode::{decode, decode_rest, Insn, Op};
use crate::generated::a64_encodings::{ENCODINGS, MID, START};
use std::collections::BTreeMap;
use std::string::String;
use std::vec::Vec;

type ClassDecode = fn(u32, u64) -> Option<Result<Insn, &'static str>>;
macro_rules! class_table {
    ($($op:ident $module:ident,)*) => {
        // name, decode, TOP. The decoders are called here whatever TOP says: this is the walk of the whole list that decode is compared with.
        const CLASSES: &[(&str, ClassDecode, u32)] = &[$((stringify!($module), classes::$module::decode, classes::$module::TOP),)*];
    };
}
classes!(class_table);

// (class, operation of decode_rest, words): the words of the class that decode_rest on its own would also accept. decode never reaches those arms of
// decode_rest for these words, so each row is dead code there, and the order "classes first" is what gives the words their meaning.
// Every word of a row lies in the leaves of the Arm JSON (tools/a64spec.ts) named on the row, which are the instructions the class implements; this
// test does not check that. For every row but the lse one the arm of decode_rest covers the same leaves. The lse row is different: the arm for LDXP, LDAXP, STXP and STLXP tests too few bits and would take the CAS and CASP
// words (among them the CASP words with an odd register, which the class rejects as reserved), so there the class order decides the instruction.
// A changed count or a new pair fails the test until the row is looked up in the Arm JSON in the same way.
const SHADOWED: &[(&str, &str, u64)] = &[
    ("lor_xs_clrbhb", "EXCL", 8192), // LDLAR and STLLR, the four sizes
    ("lor_xs_clrbhb", "NOP", 1),     // CLRBHB, a hint
    ("lse", "EXCLP", 786432),        // CAS, CASB, CASH, CASP and their acquire and release forms: not the instruction of the arm
];

// The operations whose decoded fields hold an address computed from pc.
const PC_RELATIVE: &[Op] = &[Op::B, Op::BL, Op::BCOND, Op::CBZ, Op::TBZ, Op::MOVI, Op::LDLIT];

const PC_A: u64 = 0x0000_0000_0040_1000;
const PC_B: u64 = 0x0000_7fff_1234_5ffc;

fn fields(i: &Insn) -> (u16, [u8; 8], i64, i64) {
    (i.op as u16, [i.rd, i.rn, i.rm, i.ra, i.sf, i.a, i.b, i.c], i.imm, i.imm2)
}
fn same(a: &Result<Insn, &'static str>, b: &Result<Insn, &'static str>) -> bool {
    match (a, b) {
        (Ok(x), Ok(y)) => fields(x) == fields(y),
        (Err(x), Err(y)) => x == y,
        _ => false,
    }
}

// 0 allocated in scope, -2 only leaves outside the scope, -1 unallocated: the meaning of spec_class in decode.rs, computed from the cubes in `inside`
// and `outside` (indices into ENCODINGS).
fn class_of(w: u32, inside: &[usize], outside: &[usize]) -> i32 {
    let hit = |list: &[usize]| list.iter().any(|&k| w & ENCODINGS[k].0 == ENCODINGS[k].1);
    if hit(inside) {
        0
    } else if hit(outside) {
        -2
    } else {
        -1
    }
}

#[derive(Default)]
struct Tally {
    words: u64,
    accepted: u64,
    out_of_scope: u64,
    unallocated: u64,
    rejected_in_scope: u64,
    by_class: BTreeMap<&'static str, u64>,
    shadowed: BTreeMap<(&'static str, &'static str), (u64, u32, u32)>, // count, first word, last word
    errors: Vec<String>,
    nerrors: u64,
}
impl Tally {
    fn error(&mut self, text: String) {
        self.nerrors += 1;
        if self.errors.len() < 20 {
            self.errors.push(text);
        }
    }
    fn merge(&mut self, o: Tally) {
        self.words += o.words;
        self.accepted += o.accepted;
        self.out_of_scope += o.out_of_scope;
        self.unallocated += o.unallocated;
        self.rejected_in_scope += o.rejected_in_scope;
        for (k, v) in o.by_class {
            *self.by_class.entry(k).or_default() += v;
        }
        for (k, (n, lo, hi)) in o.shadowed {
            let e = self.shadowed.entry(k).or_insert((0, lo, hi));
            *e = (e.0 + n, e.1.min(lo), e.2.max(hi));
        }
        self.nerrors += o.nerrors;
        for e in o.errors {
            if self.errors.len() < 20 {
                self.errors.push(e);
            }
        }
    }
}

// The words hi << 16 | 0..=0xffff.
fn block(hi: u32, inside_all: &[usize], outside_all: &[usize], t: &mut Tally, first: &mut Vec<Result<Insn, &'static str>>) {
    // The cubes that can match a word with these upper 16 bits. A different route to the same answer as the bucket index of spec_class.
    let fits = |k: &usize| ((hi << 16) ^ ENCODINGS[*k].1) & ENCODINGS[*k].0 & 0xffff_0000 == 0;
    let inside: Vec<usize> = inside_all.iter().copied().filter(fits).collect();
    let outside: Vec<usize> = outside_all.iter().copied().filter(fits).collect();
    first.clear();
    for lo in 0..=0xffffu32 {
        let w = (hi << 16) | lo;
        let r = decode(w, PC_A);
        t.words += 1;
        let class = class_of(w, &inside, &outside);
        match (&r, class) {
            (Ok(_), 0) => t.accepted += 1,
            (Err(e), -2) if e.starts_with("outside the feature list") => t.out_of_scope += 1,
            (Err(e), -1) if e.starts_with("unallocated") => t.unallocated += 1,
            (Err(e), 0) if e.contains("unclassified") || e.contains("undecodable") || e.contains("not implemented") => {
                t.error(std::format!("{w:08x}: a word of the feature list that the decoder has no case for: {e}"))
            }
            (Err(e), 0) if !e.starts_with("outside the feature list") && !e.starts_with("unallocated") => t.rejected_in_scope += 1,
            _ => t.error(std::format!("{w:08x}: table class {class} but decode gives {:?}", r.as_ref().map(|i| i.op.name()))),
        }
        // pc
        let rb = decode(w, PC_B);
        match (&r, &rb) {
            (Ok(x), Ok(y)) if x.op == y.op => {
                if fields(x) != fields(y) && !PC_RELATIVE.contains(&x.op) {
                    t.error(std::format!("{w:08x}: {} depends on pc", x.op.name()));
                }
            }
            (Err(x), Err(y)) if x == y => {}
            _ => t.error(std::format!("{w:08x}: acceptance, operation or reject text depends on pc")),
        }
        // classes
        if class == 0 {
            let mut owner: Option<&'static str> = None;
            for &(name, f, top) in CLASSES {
                let c = f(w, PC_A);
                if c.is_none() {
                    continue;
                }
                if top >> ((w >> 24) & 31) & 1 == 0 {
                    t.error(std::format!("{w:08x}: the class {name} claims it, and its TOP leaves out {:#04x}", (w >> 24) & 31));
                }
                if let Some(o) = owner {
                    t.error(std::format!("{w:08x}: claimed by the classes {o} and {name}"));
                    continue;
                }
                owner = Some(name);
                *t.by_class.entry(name).or_default() += 1;
                if !same(c.as_ref().unwrap(), &r) {
                    t.error(std::format!("{w:08x}: decode does not return what its class {name} returns"));
                }
                if let Ok(old) = decode_rest(w, PC_A) {
                    let e = t.shadowed.entry((name, old.op.name())).or_insert((0, w, w));
                    *e = (e.0 + 1, e.1.min(w), e.2.max(w));
                }
            }
            if owner.is_none() && !same(&decode_rest(w, PC_A), &r) {
                t.error(std::format!("{w:08x}: no class claims it, yet decode differs from decode_rest"));
            }
        }
        first.push(r);
    }
    // Again, last word first.
    for lo in (0..=0xffffu32).rev() {
        let w = (hi << 16) | lo;
        if !same(&decode(w, PC_A), &first[lo as usize]) {
            t.error(std::format!("{w:08x}: a second decode gives a different result"));
        }
    }
}

#[test]
#[ignore = "minutes: run by the rust-proofs job"]
fn exhaustive() {
    // Every cube once, whatever bucket holds it.
    let (mut inside, mut outside): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
    for b in 0..16 {
        let (s, m, e) = (START[b] as usize, MID[b] as usize, START[b + 1] as usize);
        assert!(s <= m && m <= e && e <= ENCODINGS.len(), "bucket {b} of the encoding table is out of order");
        inside.extend(s..m);
        outside.extend(m..e);
    }
    assert!(START[16] as usize == ENCODINGS.len());
    let halves: Vec<Tally> = std::thread::scope(|s| {
        let (inside, outside) = (&inside, &outside);
        let hs: Vec<_> = (0..2u32)
            .map(|half| {
                s.spawn(move || {
                    let mut t = Tally::default();
                    let mut first = Vec::with_capacity(0x10000);
                    for hi in (half << 15)..((half + 1) << 15) {
                        block(hi, inside, outside, &mut t, &mut first);
                    }
                    t
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().expect("a decode panicked")).collect()
    });
    let mut t = Tally::default();
    for h in halves {
        t.merge(h);
    }
    for (&(class, old), &(n, lo, hi)) in &t.shadowed.clone() {
        std::println!("shadowed: {n} words of class {class} that decode_rest accepts as {old} ({lo:08x}..={hi:08x})");
        if !SHADOWED.contains(&(class, old, n)) {
            t.error(std::format!("class {class} takes {n} words decode_rest accepts as {old}, and SHADOWED does not list that"));
        }
    }
    for &(class, old, _) in SHADOWED {
        if !t.shadowed.contains_key(&(class, old)) {
            t.error(std::format!("SHADOWED lists {class} over {old}, which does not occur"));
        }
    }
    for (class, n) in &t.by_class {
        std::println!("class {class}: {n} words");
    }
    for e in &t.errors {
        std::println!("error: {e}");
    }
    std::println!(
        "decoder: {} words checked at 2 pcs; accepted {}, rejected in scope {}, outside the feature list {}, unallocated {}; {} errors",
        t.words,
        t.accepted,
        t.rejected_in_scope,
        t.out_of_scope,
        t.unallocated,
        t.nerrors
    );
    assert!(t.words == 1 << 32, "not every word was checked");
    assert!(t.nerrors == 0, "{} errors", t.nerrors);
}
