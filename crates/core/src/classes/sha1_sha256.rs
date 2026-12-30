//! SHA-1 and SHA-256 hash steps (FIPS 180-4). The two-register forms
//! preserve the encoded Rm field in the record and ignore its value.
#![forbid(unsafe_code)]

use crate::bits::byte;
use crate::decode::{Insn, Op};
use crate::features::Feat;
use crate::simd_operands::Registers;
use crate::state::{CpuState, Flow};
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[Feat::SHA1, Feat::SHA256];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x1e]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Round {
    Choose,
    Parity,
    Majority,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Choose,
    Parity,
    Majority,
    Sha1Su0,
    Sha256H,
    Sha256H2,
    Sha256Su1,
    Sha1H,
    Sha1Su1,
    Sha256Su0,
}

impl Kind {
    #[inline]
    fn new(code: u8) -> Self {
        match code {
            0 => Kind::Choose,
            1 => Kind::Parity,
            2 => Kind::Majority,
            3 => Kind::Sha1Su0,
            4 => Kind::Sha256H,
            5 => Kind::Sha256H2,
            6 => Kind::Sha256Su1,
            7 => Kind::Sha1H,
            8 => Kind::Sha1Su1,
            _ => Kind::Sha256Su0,
        }
    }
    fn code(self) -> u8 {
        match self {
            Self::Choose => 0,
            Self::Parity => 1,
            Self::Majority => 2,
            Self::Sha1Su0 => 3,
            Self::Sha256H => 4,
            Self::Sha256H2 => 5,
            Self::Sha256Su1 => 6,
            Self::Sha1H => 7,
            Self::Sha1Su1 => 8,
            Self::Sha256Su0 => 9,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Sha {
    pub(crate) regs: Registers,
    pub(crate) kind: Kind,
}

impl Sha {
    fn decode(word: u32) -> Option<Self> {
        let kind = if word & 0xffe0_8c00 == 0x5e00_0000 {
            let code = byte(word, 12, 3);
            if code == 7 {
                return None;
            }
            Kind::new(code)
        } else if word & 0xfffe_0c00 == 0x5e28_0800 {
            match byte(word, 12, 5) {
                0 => Kind::Sha1H,
                1 => Kind::Sha1Su1,
                2 => Kind::Sha256Su0,
                _ => return None,
            }
        } else {
            return None;
        };
        Some(Self { regs: Registers::decode(word), kind })
    }

    fn store(self) -> Insn {
        let mut i = self.regs.store(Op::SHA);
        i.a = self.kind.code();
        i
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        let kind = Kind::new(i.a);
        Self { regs: Registers::of(i), kind }
    }
}

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Sha::decode(w).map(|x| Ok(x.store()))
}

type Words = [u32; 4];

#[inline(always)]
fn first([w, ..]: Words) -> u32 {
    w
}

#[inline(always)]
fn words(q: [u8; 16]) -> Words {
    let [a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p] = q;
    [[a, b, c, d], [e, f, g, h], [i, j, k, l], [m, n, o, p]].map(u32::from_le_bytes)
}

#[inline(always)]
fn bytes(w: Words) -> [u8; 16] {
    let [[a, b, c, d], [e, f, g, h], [i, j, k, l], [m, n, o, p]] = w.map(u32::to_le_bytes);
    [a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p]
}

// Four rounds of SHA-1 on the state a, b, c, d (x) and e (y), the message words (with the round constant) in w.
#[inline(always)]
fn sha1_rounds(round: Round, x: Words, y: u32, w: Words) -> Words {
    let [mut a, mut b, mut c, mut d] = x;
    let mut e = y;
    for k in w {
        let f = match round {
            Round::Choose => d ^ (b & (c ^ d)),
            Round::Parity => b ^ c ^ d,
            Round::Majority => (b & c) | (b & d) | (c & d),
        };
        let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = t;
    }
    [a, b, c, d]
}

// Four rounds of SHA-256 on the state a..d (x) and e..h (y); returns the new (a..d, e..h).
#[inline(always)]
fn sha256_rounds(x: Words, y: Words, w: Words) -> (Words, Words) {
    let [mut a, mut b, mut c, mut d] = x;
    let [mut e, mut f, mut g, mut h] = y;
    for k in w {
        let t1 = h.wrapping_add(e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25)).wrapping_add((e & f) ^ (!e & g)).wrapping_add(k);
        let t2 = (a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22)).wrapping_add((a & b) ^ (a & c) ^ (b & c));
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    ([a, b, c, d], [e, f, g, h])
}

#[inline(always)]
fn small_sigma0(x: u32) -> u32 {
    x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3)
}
#[inline(always)]
fn small_sigma1(x: u32) -> u32 {
    x.rotate_right(17) ^ x.rotate_right(19) ^ (x >> 10)
}

#[inline(always)]
fn schedule1([m0, _, m2, m3]: Words, [_, n1, n2, n3]: Words, [a, b, c, d]: Words) -> Words {
    let w0 = a.wrapping_add(small_sigma1(m2)).wrapping_add(n1);
    let w1 = b.wrapping_add(small_sigma1(m3)).wrapping_add(n2);
    let w2 = c.wrapping_add(small_sigma1(w0)).wrapping_add(n3);
    let w3 = d.wrapping_add(small_sigma1(w1)).wrapping_add(m0);
    [w0, w1, w2, w3]
}

impl Sha {
    #[inline(always)]
    fn apply(self, st: &mut CpuState) {
        let d = || words(st.v(self.regs.rd));
        let n = || words(st.v(self.regs.rn));
        let m = || words(st.v(self.regs.rm));
        let result = match self.kind {
            Kind::Choose | Kind::Parity | Kind::Majority => {
                let round = match self.kind.code() {
                    0 => Round::Choose,
                    1 => Round::Parity,
                    _ => Round::Majority,
                };
                sha1_rounds(round, d(), first(n()), m())
            }
            Kind::Sha1Su0 => {
                let (lo, hi) = st.v_pair(self.regs.rd);
                let (x, y) = st.v_pair(self.regs.rm);
                let (z, _) = st.v_pair(self.regs.rn);
                return st.set_v_pair(self.regs.rd, (hi ^ lo ^ x, z ^ hi ^ y));
            }
            Kind::Sha256H => sha256_rounds(d(), n(), m()).0,
            Kind::Sha256H2 => sha256_rounds(n(), d(), m()).1,
            Kind::Sha256Su1 => schedule1(m(), n(), d()),
            Kind::Sha1H => return st.set_v_pair(self.regs.rd, (u64::from(first(n()).rotate_left(30)), 0)),
            Kind::Sha1Su1 => {
                let [a, b, c, d] = d();
                let [_, f, g, h] = n();
                let t = (a ^ f).rotate_left(1);
                [t, (b ^ g).rotate_left(1), (c ^ h).rotate_left(1), (d ^ t).rotate_left(1)]
            }
            Kind::Sha256Su0 => {
                let [a, b, c, d] = d();
                [
                    a.wrapping_add(small_sigma0(b)),
                    b.wrapping_add(small_sigma0(c)),
                    c.wrapping_add(small_sigma0(d)),
                    d.wrapping_add(small_sigma0(first(n()))),
                ]
            }
        };
        st.set_v(self.regs.rd, bytes(result));
    }
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    let x = Sha::of(i);
    x.apply(st);
    Flow::Next
}

#[test]
fn operands_round_trip() -> Result<(), &'static str> {
    for word in [0x5e1f_03ff, 0x5e02_1020, 0x5e02_2020, 0x5e02_3020, 0x5e02_4020, 0x5e02_5020, 0x5e02_6020, 0x5e28_0820, 0x5e28_1820, 0x5e28_2820] {
        let x = Sha::decode(word).ok_or("valid SHA form")?;
        assert_eq!(Sha::of(&x.store()), x);
    }
    Ok(())
}
