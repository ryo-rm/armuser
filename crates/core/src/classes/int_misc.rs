#![forbid(unsafe_code)]

// CRC32 and CRC32C (FEAT_CRC32), the condition-flag instructions CFINV, RMIF, SETF8 and SETF16 (FEAT_FlagM) and XAFLAG and AXFLAG (FEAT_FlagM2), the data-independent
// timing state DIT (FEAT_DIT: PSTATE.DIT, msr dit and mrs dit) and the speculation barrier SB (FEAT_SB), and mrs and msr of the registers of sys.rs.
// DIT has no effect on this core, whose timing depends on the data anyway: the bit is kept so that a guest reads back what it wrote. PSTATE.DIT is bit 24 of pstate,
// the SPSR layout, and so is the bit of the DIT register. SB is a full fence, as the other barriers are.
// msr (immediate) of a PSTATE field other than DIT stops with its name: Linux does not let user mode write them.
use crate::bits::{bit, byte, field, low32, low8, operand, Nzcv, Reg};
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::mem_ops::Size;
use crate::state::*;
use crate::sys::{enc_of_word, sysreg_read, sysreg_readable, sysreg_writable, sysreg_write, ENC_DIT, PSTATE_DIT};
use crate::vmem::Mem;

pub const REPORTS: &[Feat] = &[Feat::CRC32, Feat::FlagM, Feat::FlagM2, Feat::DIT, Feat::SB];
// mrs and msr, msr DIT, #imm among them, can be refused (ARMU_RUN_TRAP_SYSREG, a value the core does not implement).
pub const ENDS_BLOCK: bool = true;
pub const TOP: u32 = super::top(&[0x15, 0x1a]);

const CRC: u8 = 0;
const CFINV: u8 = 1;
const XAFLAG: u8 = 2;
const AXFLAG: u8 = 3;
const RMIF: u8 = 4;
const SETF: u8 = 5;
const SB: u8 = 6;
pub(crate) const MRS: u8 = 7;
const MSR: u8 = 8;
const MSR_DIT_IMM: u8 = 9;

operand!(Polynomial, 1, Ieee = 0, Castagnoli = 1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Crc(Size, Polynomial),
    InvertCarry,
    FromExternal,
    ToExternal,
    Insert { rotate: u8, mask: u8 },
    SetFlags { sign: u8 },
    Barrier,
    Read(u32),
    Write(u32),
    SetDit(u32),
    Undefined,
}

impl Action {
    fn decode(word: u32) -> Option<Result<Self, &'static str>> {
        let action = if word & 0x5fe0_e000 == 0x1ac0_4000 {
            let size = Size::new(byte(word, 10, 2));
            if bit(word, 31) != (size == Size::DOUBLE) {
                return None;
            }
            Self::Crc(size, Polynomial::new(byte(word, 12, 1)))
        } else if word & 0xffe0_0410 == 0xba00_0400 {
            Self::Insert { rotate: byte(word, 15, 6), mask: byte(word, 0, 4) }
        } else if word & 0xffff_bc1f == 0x3a00_080d {
            Self::SetFlags { sign: if bit(word, 14) { 15 } else { 7 } }
        } else if word == 0xd503_30ff {
            Self::Barrier
        } else if word & 0xfff8_f01f == 0xd500_401f {
            match (field(word, 16, 3), field(word, 5, 3)) {
                (0, 0) => Self::InvertCarry,
                (0, 1) => Self::FromExternal,
                (0, 2) => Self::ToExternal,
                (3, 2) => Self::SetDit(field(word, 8, 1)),
                _ => return Some(Err("MSR (immediate) to a PSTATE field outside user mode\0")),
            }
        } else if word & 0xffd0_0000 == 0xd510_0000 {
            return Some(Self::system(word));
        } else {
            return None;
        };
        Some(Ok(action))
    }

    fn system(word: u32) -> Result<Self, &'static str> {
        let enc = enc_of_word(word);
        if bit(word, 21) {
            if enc != ENC_DIT && !sysreg_readable(enc) {
                return Err("mrs of a system register outside the EL0 table (ID registers: only those Linux emulates for EL0)\0");
            }
            Ok(Self::Read(enc))
        } else if enc == ENC_DIT || sysreg_writable(enc) {
            Ok(Self::Write(enc))
        } else {
            Err("msr to a system register outside the EL0 table\0")
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Misc {
    pub(crate) action: Action,
    pub(crate) rd: Reg,
    pub(crate) rn: Reg,
    pub(crate) rm: Reg,
}

impl Misc {
    fn decode(word: u32) -> Option<Result<Self, &'static str>> {
        Some(Action::decode(word)?.map(|action| Self {
            action,
            rd: Reg::new(byte(word, 0, 5)),
            rn: Reg::new(byte(word, 5, 5)),
            rm: Reg::new(byte(word, 16, 5)),
        }))
    }

    fn store(self) -> Insn {
        let (b, a, c, imm) = match self.action {
            Action::Crc(size, poly) => (CRC, size.code(), poly.code(), 0),
            Action::InvertCarry => (CFINV, 0, 0, 0),
            Action::FromExternal => (XAFLAG, 0, 0, 0),
            Action::ToExternal => (AXFLAG, 0, 0, 0),
            Action::Insert { rotate, mask } => (RMIF, rotate, mask, 0),
            Action::SetFlags { sign } => (SETF, sign, 0, 0),
            Action::Barrier => (SB, 0, 0, 0),
            Action::Read(enc) => (MRS, 0, 0, enc),
            Action::Write(enc) => (MSR, 0, 0, enc),
            Action::SetDit(value) => (MSR_DIT_IMM, 0, 0, value),
            Action::Undefined => return EMPTY,
        };
        Insn { op: Op::INT_MISC, rd: self.rd.number(), rn: self.rn.number(), rm: self.rm.number(), a, b, c, imm: i64::from(imm), ..EMPTY }
    }

    #[inline(always)]
    pub(crate) fn of(i: &Insn) -> Self {
        // SETF is faster on wasm32 when it bypasses the jump table.
        #[cfg(target_arch = "wasm32")]
        if i.b == SETF {
            return Self { action: Action::SetFlags { sign: i.a & 15 }, rd: Reg::new(i.rd), rn: Reg::new(i.rn), rm: Reg::new(i.rm) };
        }
        let imm = low32(i.imm.cast_unsigned());
        let action = match i.b {
            CRC => Action::Crc(Size::new(i.a & 3), Polynomial::new(i.c)),
            CFINV => Action::InvertCarry,
            XAFLAG => Action::FromExternal,
            AXFLAG => Action::ToExternal,
            RMIF => Action::Insert { rotate: i.a, mask: i.c & 15 },
            #[cfg(not(target_arch = "wasm32"))]
            SETF => Action::SetFlags { sign: i.a & 15 },
            SB => Action::Barrier,
            MRS => Action::Read(imm),
            MSR => Action::Write(imm),
            MSR_DIT_IMM => Action::SetDit(imm),
            // A separate invalid arm keeps the shared NOP and fence dispatch short (0.76x on wasm32).
            #[cfg(target_arch = "wasm32")]
            _ => return Self { action: Action::Undefined, rd: Reg::new(31), rn: Reg::new(31), rm: Reg::new(31) },
            #[cfg(not(target_arch = "wasm32"))]
            _ => Action::Undefined,
        };
        Self { action, rd: Reg::new(i.rd), rn: Reg::new(i.rn), rm: Reg::new(i.rm) }
    }
}

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    Some(Misc::decode(w)?.map(Misc::store))
}

const fn reduce(mut value: u32, poly: u32) -> u32 {
    let mut remaining = 8;
    while remaining != 0 {
        value = if value & 1 != 0 { (value >> 1) ^ poly } else { value >> 1 };
        remaining -= 1;
    }
    value
}

// Byte lookup took 0.14x on native CRC32X compared with reducing eight bits per byte.
const fn table(poly: u32) -> [u32; 256] {
    let mut values = [0; 256];
    let mut entries = values.as_mut_slice();
    let mut index = 0;
    while let Some((entry, tail)) = entries.split_first_mut() {
        *entry = reduce(index, poly);
        index += 1;
        entries = tail;
    }
    values
}

static IEEE: [u32; 256] = table(0xedb8_8320);
static CASTAGNOLI: [u32; 256] = table(0x82f6_3b78);

impl Polynomial {
    #[inline]
    pub(crate) fn apply(self, size: Size, mut crc: u32, mut data: u64) -> u64 {
        let values = match self {
            Self::Ieee => &IEEE,
            Self::Castagnoli => &CASTAGNOLI,
        };
        // Folding complete words took 0.91x on wasm32 CRC32W and 0.69x on CRC32X.
        #[cfg(target_arch = "wasm32")]
        if matches!(size, Size::WORD | Size::DOUBLE) {
            let fold = |v: u32| (v >> 8) ^ values.get(usize::from(low8(u64::from(v)))).copied().unwrap_or_default();
            let word = |v| fold(fold(fold(fold(v))));
            let low = word(crc ^ low32(data));
            return u64::from(if size == Size::WORD { low } else { word(low ^ crate::bits::high32(data)) });
        }
        let mut remaining = size.bytes();
        while remaining != 0 {
            let index = usize::from(low8(u64::from(crc ^ low32(data))));
            crc = (crc >> 8) ^ values.get(index).copied().unwrap_or_default();
            data >>= 8;
            remaining -= 1;
        }
        u64::from(crc)
    }
}

#[inline]
fn flags(st: &CpuState) -> u8 {
    low8(u64::from(st.pstate >> 28))
}

// XAFLAG reconstructs N and V from the external Z and C. AXFLAG clears both.
#[inline]
fn from_external(f: u8) -> Nzcv {
    let (z, c) = ((f >> 2) & 1, (f >> 1) & 1);
    Nzcv::new(((!c & !z & 1) << 3) | ((z & c) << 2) | ((c | z) << 1) | (!c & z))
}

#[inline]
fn to_external(f: u8) -> Nzcv {
    let (z, c, v) = ((f >> 2) & 1, (f >> 1) & 1, f & 1);
    Nzcv::new(((z | v) << 2) | ((c & !v) << 1))
}

// SETF preserves C. V records whether the bit above the sign differs from it.
#[inline]
fn field_flags(st: &CpuState, reg: Reg, sign: u8) -> Nzcv {
    let value = low32(st.x_or_zero(reg));
    let n = value.wrapping_shr(u32::from(sign));
    let zero = value & (2u32.wrapping_shl(u32::from(sign)).wrapping_sub(1)) == 0;
    let overflow = (n ^ (n >> 1)) & 1;
    Nzcv::new((low8(u64::from(n & 1)) << 3) | (u8::from(zero) << 2) | (flags(st) & 2) | low8(u64::from(overflow)))
}

#[inline]
fn read(st: &mut CpuState, m: &Mem, rd: Reg, enc: u32) -> Flow {
    if m.cx.flags & ARMU_RUN_TRAP_SYSREG != 0 {
        return Flow::SysregTrap;
    }
    let v = match enc {
        ENC_DIT => u64::from(st.pstate & PSTATE_DIT),
        // Reading NZCV directly took 0.72x on native MRS.
        #[cfg(not(target_arch = "wasm32"))]
        crate::sys::ENC_NZCV => u64::from(st.pstate & 0xf000_0000),
        // Direct TPIDR reads took 0.51x on native and 0.53x on wasm32. Avoiding the shared write took another 0.84x on native.
        crate::sys::ENC_TPIDR_EL0 => {
            crate::int::moves::write(st, rd, st.tpidr_el0);
            return Flow::Next;
        }
        _ => sysreg_read(st, enc, m.engine().features()).unwrap_or_default(),
    };
    st.set_x_or_zero(rd, v);
    Flow::Next
}

#[inline]
fn write(st: &mut CpuState, m: &Mem, enc: u32, value: u64) -> Flow {
    if m.cx.flags & ARMU_RUN_TRAP_SYSREG != 0 {
        return Flow::SysregTrap;
    }
    if enc == ENC_DIT {
        st.pstate = (st.pstate & !PSTATE_DIT) | (low32(value) & PSTATE_DIT);
    } else if !sysreg_write(st, enc, value, m.engine().features()) {
        return Flow::Undefined;
    }
    Flow::Next
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let Misc { action, rd, rn, rm } = Misc::of(i);
    match action {
        Action::Crc(size, poly) => {
            let crc = poly.apply(size, low32(st.x_or_zero(rn)), st.x_or_zero(rm));
            st.set_x_or_zero(rd, crc);
        }
        Action::InvertCarry => st.set_flags(Nzcv::new(flags(st) ^ 2)),
        Action::FromExternal => st.set_flags(from_external(flags(st))),
        Action::ToExternal => st.set_flags(to_external(flags(st))),
        Action::Insert { rotate, mask } => {
            let bits = low8(st.x_or_zero(rn).rotate_right(u32::from(rotate)));
            st.set_flags(Nzcv::new((flags(st) & !mask) | (bits & mask)));
        }
        Action::SetFlags { sign } => st.set_flags(field_flags(st, rn, sign)),
        Action::Barrier => return crate::sys::fence_op(),
        Action::Read(enc) => return read(st, m, rd, enc),
        Action::Write(enc) => return write(st, m, enc, st.x_or_zero(rd)),
        Action::Undefined => return Flow::Undefined,
        Action::SetDit(value) => return write(st, m, ENC_DIT, u64::from(value) << 24),
    }
    Flow::Next
}

#[test]
fn stored_operands() -> Result<(), &'static str> {
    for word in [0x9adf_5fff, 0xd500_401f, 0xba00_87ef, 0x3a00_4bed, 0xd503_30ff, 0xd53b_42bf, 0xd51b_42bf, 0xd503_415f] {
        let op = Misc::decode(word).ok_or("integer class")??;
        assert_eq!(Misc::of(&op.store()), op);
    }
    Ok(())
}

#[test]
fn crc_widths() {
    for (poly, divisor) in [(Polynomial::Ieee, 0xedb8_8320), (Polynomial::Castagnoli, 0x82f6_3b78)] {
        for size in [Size::BYTE, Size::HALF, Size::WORD, Size::DOUBLE] {
            let data = 0xfedc_ba98_7654_3210u64;
            let seed = 0x3210_fedc;
            let mut expected = seed;
            for byte in data.to_le_bytes().into_iter().take(crate::bits::index(size.bytes())) {
                expected = reduce(expected ^ u32::from(byte), divisor);
            }
            assert_eq!(poly.apply(size, seed, data), u64::from(expected));
        }
    }
}
