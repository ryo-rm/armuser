// CRC32 and CRC32C (FEAT_CRC32), the condition-flag instructions CFINV, RMIF, SETF8 and SETF16 (FEAT_FlagM) and XAFLAG and AXFLAG (FEAT_FlagM2), the data-independent
// timing state DIT (FEAT_DIT: PSTATE.DIT, msr dit and mrs dit) and the speculation barrier SB (FEAT_SB), and mrs and msr of the registers of sys.rs.
// DIT has no effect on this core, whose timing depends on the data anyway: the bit is kept so that a guest reads back what it wrote. PSTATE.DIT is bit 24 of pstate,
// the SPSR layout, and so is the bit of the DIT register. SB is a full fence, as the other barriers are.
// msr (immediate) of a PSTATE field other than DIT stops with its name: Linux does not let user mode write them.
use crate::vmem::Mem;
use crate::decode::{Insn, Op, EMPTY};
use crate::features::Feat;
use crate::state::*;
use crate::sys::{enc_of_word, sysreg_read, sysreg_readable, sysreg_write, sysreg_writable, ENC_DIT, PSTATE_DIT};
use core::sync::atomic::{fence, Ordering::SeqCst};

pub const REPORTS: &[Feat] = &[Feat::CRC32, Feat::FlagM, Feat::FlagM2, Feat::DIT, Feat::SB];
// mrs and msr, msr DIT, #imm among them, can be refused (ARMU_RUN_TRAP_SYSREG, a value the core does not implement).
pub const ENDS_BLOCK: bool = true;
pub const TOP: u32 = super::top(&[0x15, 0x1a]);

// Insn: b = the kind below.
// CRC: rd = Wd, rn = Wn (the accumulator), rm = the data register, a = log2 of the bytes of data, c = 1 for CRC32C (Castagnoli polynomial).
const CRC: u8 = 0;
const CFINV: u8 = 1;
const XAFLAG: u8 = 2;
const AXFLAG: u8 = 3;
// RMIF: rn = Xn, a = the rotation, c = the mask. SETF: rn = Wn, a = the bit of the sign, 7 or 15.
const RMIF: u8 = 4;
const SETF: u8 = 5;
const SB: u8 = 6;
// MRS and MSR (register): rd = Xt, imm = the encoding of sys.rs. MSR DIT (immediate): imm = the new bit.
pub(crate) const MRS: u8 = 7;
const MSR: u8 = 8;
const MSR_DIT_IMM: u8 = 9;

const DIT: u32 = PSTATE_DIT;

pub fn decode(w: u32, _pc: u64) -> Option<Result<Insn, &'static str>> {
    let mut i = Insn { op: Op::INT_MISC, rd: (w & 31) as u8, rn: ((w >> 5) & 31) as u8, rm: ((w >> 16) & 31) as u8, ..EMPTY };
    // crc32 and crc32c: sf = 1 only with the doubleword form
    if (w & 0x5fe0_e000) == 0x1ac0_4000 {
        let sz = (w >> 10) & 3;
        if (w >> 31) != (sz == 3) as u32 {
            return None;
        }
        i.b = CRC;
        i.a = sz as u8;
        i.c = ((w >> 12) & 1) as u8;
        return Some(Ok(i));
    }
    // rmif and setf8, setf16
    if (w & 0xffe0_0410) == 0xba00_0400 {
        i.b = RMIF;
        i.a = ((w >> 15) & 63) as u8;
        i.c = (w & 15) as u8;
        return Some(Ok(i));
    }
    if (w & 0xffff_bc1f) == 0x3a00_080d {
        i.b = SETF;
        i.a = if w & 0x4000 != 0 { 15 } else { 7 };
        return Some(Ok(i));
    }
    if w == 0xd503_30ff {
        i.b = SB;
        return Some(Ok(i));
    }
    // msr (immediate): CFINV, XAFLAG and AXFLAG are op1 = 0, op2 = 0 to 2, and CRm is ignored; DIT is op1 = 3, op2 = 2, and its bit is CRm<0>
    if (w & 0xfff8_f01f) == 0xd500_401f {
        let (op1, op2) = ((w >> 16) & 7, (w >> 5) & 7);
        match (op1, op2) {
            (0, 0) => i.b = CFINV,
            (0, 1) => i.b = XAFLAG,
            (0, 2) => i.b = AXFLAG,
            (3, 2) => {
                i.b = MSR_DIT_IMM;
                i.imm = ((w >> 8) & 1) as i64;
            }
            _ => return Some(Err("MSR (immediate) to a PSTATE field outside user mode\0")),
        }
        return Some(Ok(i));
    }
    // mrs and msr (register)
    if (w & 0xffd0_0000) == 0xd510_0000 {
        let enc = enc_of_word(w);
        i.imm = enc as i64;
        if w & (1 << 21) != 0 {
            if enc != ENC_DIT && !sysreg_readable(enc) {
                return Some(Err("mrs of a system register outside the EL0 table (ID registers: only those Linux emulates for EL0)\0"));
            }
            i.b = MRS;
            return Some(Ok(i));
        }
        if enc != ENC_DIT && !sysreg_writable(enc) {
            return Some(Err("msr to a system register outside the EL0 table\0"));
        }
        i.b = MSR;
        return Some(Ok(i));
    }
    None
}

// The table of a CRC with the reflected polynomial: the register after one byte of input is (crc >> 8) ^ TABLE[(crc ^ byte) & 255] (Sarwate, Computation of cyclic redundancy checks via table look-up, CACM 31(8), 1988).
const fn table(poly: u32) -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { (c >> 1) ^ poly } else { c >> 1 };
            k += 1;
        }
        t[n] = c;
        n += 1;
    }
    t
}
static CRC32: [u32; 256] = table(0xedb8_8320);
static CRC32C: [u32; 256] = table(0x82f6_3b78);

// NZCV as a number with N in bit 3.
#[inline(always)]
fn flags(st: &CpuState) -> u32 {
    st.pstate >> 28
}
#[inline(always)]
fn set_flags(st: &mut CpuState, f: u32) {
    set_nzcv(st, f << 28);
}

#[inline(always)]
pub fn exec(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    match i.b {
        CRC => {
            let t = if i.c != 0 { &CRC32C } else { &CRC32 };
            let (mut crc, mut data) = (rz(st, i.rn) as u32, rz(st, i.rm));
            let mut n = 1u32 << (i.a & 3);
            while n != 0 {
                crc = (crc >> 8) ^ t[((crc ^ data as u32) & 255) as usize];
                data >>= 8;
                n -= 1;
            }
            wz(st, i.rd, crc as u64);
        }
        CFINV => {
            let f = flags(st);
            set_flags(st, f ^ 2);
        }
        XAFLAG | AXFLAG => {
            let f = flags(st);
            let (z, c, v) = ((f >> 2) & 1, (f >> 1) & 1, f & 1);
            let out = if i.b == XAFLAG {
                // from the external format: N = !C & !Z, Z = Z & C, C = C | Z, V = !C & Z
                ((!c & !z & 1) << 3) | ((z & c) << 2) | ((c | z) << 1) | (!c & z & 1)
            } else {
                // to the external format: N = 0, Z = Z | V, C = C & !V, V = 0
                ((z | v) << 2) | ((c & !v & 1) << 1)
            };
            set_flags(st, out);
        }
        RMIF => {
            let tmp = (rz(st, i.rn).rotate_right((i.a & 63) as u32) & 15) as u32;
            let mask = (i.c & 15) as u32;
            let f = flags(st);
            set_flags(st, (f & !mask) | (tmp & mask));
        }
        SETF => {
            // N = the sign bit, Z = the value below it is zero, V = the bit above the sign differs from the sign; C stays
            let s = (i.a & 15) as u32;
            let v = rz(st, i.rn) as u32;
            let (n, z, o) = ((v >> s) & 1, ((v & ((2u32 << s) - 1)) == 0) as u32, ((v >> s) ^ (v >> (s + 1))) & 1);
            let c = flags(st) & 2;
            set_flags(st, (n << 3) | (z << 2) | c | o);
        }
        SB => fence(SeqCst),
        // msr DIT, #imm writes the register the two forms below read and write, and is trapped with them.
        MSR_DIT_IMM => {
            if m.cx.flags & ARMU_RUN_TRAP_SYSREG != 0 {
                return Flow::SysregTrap;
            }
            st.pstate = (st.pstate & !DIT) | ((i.imm as u32) << 24)
        }
        MRS | MSR => {
            if m.cx.flags & ARMU_RUN_TRAP_SYSREG != 0 {
                return Flow::SysregTrap;
            }
            let enc = i.imm as u32;
            if i.b == MRS {
                let v = if enc == ENC_DIT { Some((st.pstate & DIT) as u64) } else { sysreg_read(st, enc, m.engine().features()) };
                wz(st, i.rd, v.unwrap_or(0)); // the decoder accepted the encoding
            } else {
                let v = rz(st, i.rd);
                if enc == ENC_DIT {
                    st.pstate = (st.pstate & !DIT) | (v as u32 & DIT);
                } else if !sysreg_write(st, enc, v, m.engine().features()) {
                    return Flow::Undefined; // a value the core does not implement: the named ARMU_FAULT_SYSREG, nothing stored
                }
            }
        }
        _ => return Flow::Undefined,
    }
    Flow::Next
}
