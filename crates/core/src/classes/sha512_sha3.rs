//! SHA-512 hash steps and Keccak helpers (FIPS 180-4 and FIPS 202).
//! Each instruction updates two 64-bit lanes without affecting flags or FPSR.
#![forbid(unsafe_code)]

use crate::bits::{byte, field, low32, Reg};
use crate::decode::{Insn, Op};
use crate::features::Feat;
use crate::simd_lanes::W;
use crate::simd_operands::Registers;
use crate::state::{CpuState, Flow};
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[Feat::SHA512, Feat::SHA3];
pub const ENDS_BLOCK: bool = false;
pub const TOP: u32 = super::top(&[0x0e]);

// The emitter also reads these stored codes.
pub(crate) const EOR3: u8 = 4;
pub(crate) const BCAX: u8 = 5;
pub(crate) const RAX1: u8 = 6;
pub(crate) const XAR: u8 = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Hash,
    Hash2,
    Schedule0,
    Schedule1,
    Eor3(Reg),
    Bcax(Reg),
    Rax1,
    Xar(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Sha512Sha3 {
    pub(crate) regs: Registers,
    pub(crate) kind: Kind,
}

impl Sha512Sha3 {
    fn decode(word: u32) -> Option<Self> {
        let kind = match word & 0xffe0_fc00 {
            0xce60_8000 => Kind::Hash,
            0xce60_8400 => Kind::Hash2,
            0xce60_8800 => Kind::Schedule1,
            0xce60_8c00 => Kind::Rax1,
            _ if word & 0xffff_fc00 == 0xcec0_8000 => Kind::Schedule0,
            _ if word & 0xffe0_8000 == 0xce00_0000 => Kind::Eor3(Reg::new(byte(word, 10, 5))),
            _ if word & 0xffe0_8000 == 0xce20_0000 => Kind::Bcax(Reg::new(byte(word, 10, 5))),
            _ if word & 0xffe0_0000 == 0xce80_0000 => Kind::Xar(field(word, 10, 6)),
            _ => return None,
        };
        Some(Self { regs: Registers::decode(word), kind })
    }

    fn store(self) -> Insn {
        let mut i = self.regs.store(Op::SHA512_SHA3);
        i.b = match self.kind {
            Kind::Hash => 0,
            Kind::Hash2 => 1,
            Kind::Schedule0 => 2,
            Kind::Schedule1 => 3,
            Kind::Rax1 => RAX1,
            Kind::Xar(r) => {
                i.imm = i64::from(r);
                XAR
            }
            Kind::Eor3(ra) => {
                i.ra = ra.number();
                EOR3
            }
            Kind::Bcax(ra) => {
                i.ra = ra.number();
                BCAX
            }
        };
        i
    }

    #[inline]
    pub(crate) fn of(i: &Insn) -> Self {
        let kind = match i.b {
            0 => Kind::Hash,
            1 => Kind::Hash2,
            2 => Kind::Schedule0,
            3 => Kind::Schedule1,
            RAX1 => Kind::Rax1,
            XAR => Kind::Xar(low32(i.imm.cast_unsigned())),
            EOR3 => Kind::Eor3(Reg::new(i.ra)),
            _ => Kind::Bcax(Reg::new(i.ra)),
        };
        Self { regs: Registers::of(i), kind }
    }
}

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Sha512Sha3::decode(w).map(|x| Ok(x.store()))
}

#[inline(always)]
fn big_sigma1(x: u64) -> u64 {
    x.rotate_right(14) ^ x.rotate_right(18) ^ x.rotate_right(41)
}
#[inline(always)]
fn big_sigma0(x: u64) -> u64 {
    x.rotate_right(28) ^ x.rotate_right(34) ^ x.rotate_right(39)
}
#[inline(always)]
fn small_sigma0(x: u64) -> u64 {
    x.rotate_right(1) ^ x.rotate_right(8) ^ (x >> 7)
}
#[inline(always)]
fn small_sigma1(x: u64) -> u64 {
    x.rotate_right(19) ^ x.rotate_right(61) ^ (x >> 6)
}

#[inline(always)]
fn hash((m0, m1): W, (n0, n1): W, (d0, d1): W) -> W {
    let t1 = ((m1 & n0) ^ (!m1 & n1)).wrapping_add(big_sigma1(m1)).wrapping_add(d1);
    let t = t1.wrapping_add(m0);
    let t0 = ((t & m1) ^ (!t & n0)).wrapping_add(big_sigma1(t)).wrapping_add(d0);
    (t0, t1)
}

#[inline(always)]
fn hash2((m0, m1): W, (n0, _): W, (d0, d1): W) -> W {
    let t1 = ((n0 & m1) ^ (n0 & m0) ^ (m1 & m0)).wrapping_add(big_sigma0(m0)).wrapping_add(d1);
    let t0 = ((t1 & m0) ^ (t1 & m1) ^ (m1 & m0)).wrapping_add(big_sigma0(t1)).wrapping_add(d0);
    (t0, t1)
}

impl Sha512Sha3 {
    #[inline(always)]
    fn result(self, st: &CpuState) -> W {
        let regs = self.regs;
        let n = || st.v_pair(regs.rn);
        let m = || st.v_pair(regs.rm);
        let d = || st.v_pair(regs.rd);

        match self.kind {
            Kind::Hash => hash(m(), n(), d()),
            Kind::Hash2 => hash2(m(), n(), d()),
            Kind::Schedule0 => {
                let (d0, d1) = d();
                (d0.wrapping_add(small_sigma0(d1)), d1.wrapping_add(small_sigma0(n().0)))
            }
            Kind::Schedule1 => {
                let (n0, n1) = n();
                let (d0, d1) = d();
                let (m0, m1) = m();
                (d0.wrapping_add(small_sigma1(n0)).wrapping_add(m0), d1.wrapping_add(small_sigma1(n1)).wrapping_add(m1))
            }
            Kind::Rax1 => {
                let (n0, n1) = n();
                let (m0, m1) = m();
                (n0 ^ m0.rotate_left(1), n1 ^ m1.rotate_left(1))
            }
            Kind::Xar(r) => {
                let (n0, n1) = n();
                let (m0, m1) = m();
                ((n0 ^ m0).rotate_right(r), (n1 ^ m1).rotate_right(r))
            }
            Kind::Eor3(ra) => {
                let (n0, n1) = n();
                let (m0, m1) = m();
                let (a0, a1) = st.v_pair(ra);
                (n0 ^ m0 ^ a0, n1 ^ m1 ^ a1)
            }
            Kind::Bcax(ra) => {
                let (n0, n1) = n();
                let (m0, m1) = m();
                let (a0, a1) = st.v_pair(ra);
                (n0 ^ (m0 & !a0), n1 ^ (m1 & !a1))
            }
        }
    }
}
#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, _m: &mut Mem) -> Flow {
    let op = Sha512Sha3::of(i);
    st.set_v_pair(op.regs.rd, op.result(st));
    Flow::Next
}

#[test]
fn operands_round_trip() -> Result<(), &'static str> {
    for word in [0xce62_8020, 0xce62_8420, 0xcec0_8020, 0xce62_8820, 0xce1f_7fff, 0xce3f_7fff, 0xce62_8c20, 0xce82_fc20] {
        let x = Sha512Sha3::decode(word).ok_or("valid SHA512/SHA3 form")?;
        assert_eq!(Sha512Sha3::of(&x.store()), x);
    }
    Ok(())
}
