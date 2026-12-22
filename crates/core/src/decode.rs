// The decoder: one instruction word to one Insn, or the name of the form it rejects.
use crate::classes;
use crate::generated::a64_encodings::{ENCODINGS, MID, START};

macro_rules! ldst_offset_ops {
    () => {
        Op::LDRB_OFF | Op::LDRH_OFF | Op::LDRW_OFF | Op::LDRX_OFF | Op::STRB_OFF | Op::STRH_OFF | Op::STRW_OFF | Op::STRX_OFF
    };
}

macro_rules! ops {
    ([$($class:ident $module:ident,)*] $($v:ident $name:literal,)*) => {
        // NONE and BAD must stay the two smallest values: the run loop tests `op <= BAD` once per instruction.
        // NONE is the empty cursor (no decoded page), BAD an undecodable word. The operations of the classes (classes.rs) follow the others.
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        #[repr(u16)]
        pub enum Op { $($v,)* $($class,)* LDRB_OFF, LDRH_OFF, LDRW_OFF, LDRX_OFF, STRB_OFF, STRH_OFF, STRW_OFF, STRX_OFF }
        impl Op {
            // The name a stop message gives the operation.
            pub fn name(self) -> &'static str {
                match self { $(Op::$v => $name,)* $(Op::$class => stringify!($class),)* ldst_offset_ops!() => "LDST" }
            }
        }
        // The operations of the classes, as a pattern for the run loop's match.
        macro_rules! class_ops {
            () => { $(Op::$class)|* };
        }
    };
}
macro_rules! all_ops {
    ($($classes:tt)*) => {
        ops! {
            [$($classes)*]
            NONE "NONE", BAD "BAD",
            MOVI "MOVI", MOVK "MOVK", ADDI "ADDI", LOGI "LOGI", BFM "BFM", EXTR "EXTR", ADDR "ADDR", ADDX "ADDX", LOGR "LOGR", CCMP "CCMP", CSEL "CSEL",
            MADD "MADD", MULH "MULH", DIV "DIV", SHV "SHV", REV "REV",
            B "B", BL "BL", BR "BR", BLR "BLR", RET "RET", BCOND "BCOND", CBZ "CBZ", TBZ "TBZ", NOP "NOP",
            LDST "LDST", LDSTP "LDSTP", LDLIT "LDLIT",
            // Advanced SIMD load/store structures: multiple (a = registers, b = log2 element size, c = Q, sf = load, ra = interleaved), single and replicate (a = elements)
            VLDST "VLDST", VLDSTS "VLDSTS",
            FMOVR "FMOVR", FMOVI "FMOVI", FMOV_FG "FMOV_FG", FMOV_GF "FMOV_GF", FARITH "FARITH", FUN "FUN", FCMP "FCMP", FCCMP "FCCMP", FCSEL "FCSEL", FMADD "FMADD",
            SCVTF "SCVTF", FCVTZ "FCVTZ",
            VMOVI "VMOVI", VDUPE "VDUPE", VEXT "VEXT", VSHIFT "VSHIFT", V3S "V3S", V2M "V2M", VPERM "VPERM", VACROSS "VACROSS", VTBL "VTBL", VDIFF "VDIFF",
            VELEM "VELEM", VELEML "VELEML", VSMOV "VSMOV", VADDPS "VADDPS", VBIT "VBIT", VFCMLT0 "VFCMLT0",
            VFSUB "VFSUB",
            VBIN "VBIN", VFMUL "VFMUL", VDUPS "VDUPS", VINSE "VINSE", VINSG "VINSG", VUMOV "VUMOV", VLOGI "VLOGI",
            ADC "ADC", VDUPG "VDUPG",
            FENCE "FENCE", CLREX "CLREX",
            DCCVAU "DCCVAU", // dc cvau, xt: the address must be readable
            ICIVAU "ICIVAU", // ic ivau, xt: the address must be readable
            EXCL "EXCL",     // ldar/stlr/ldxr/ldaxr/stxr/stlxr (byte..doubleword)
            VFADD "VFADD", VFMLA "VFMLA", VFMULE "VFMULE",
            SVC "SVC", BRK "BRK", // imm = the 16-bit immediate
            BITS "BITS",          // rbit (a = 0), clz (1), cls (2)
            EXCLP "EXCLP",        // ldxp/ldaxp/stxp/stlxp: a = 0 pair of words, 1 pair of doublewords; b bit 0 = load; ra = rt2
            FMOV_TFG "FMOV_TFG", FMOV_TGF "FMOV_TGF", // fmov Vd.D[1], Xn / fmov Xd, Vn.D[1]
        }
    };
}
classes!(all_ops);

// One decoded instruction, 32 bytes. What a, b, c, imm and imm2 mean is per operation and written where the decoder fills them.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct Insn {
    pub op: Op,
    pub rd: u8,
    pub rn: u8,
    pub rm: u8,
    pub ra: u8,
    pub sf: u8,
    pub a: u8,
    pub b: u8,
    pub c: u8,
    pub imm: i64,
    pub imm2: i64,
}
pub const EMPTY: Insn = Insn { op: Op::NONE, rd: 0, rn: 0, rm: 0, ra: 0, sf: 0, a: 0, b: 0, c: 0, imm: 0, imm2: 0 };
const _: () = assert!(core::mem::size_of::<Insn>() == 32);

#[inline(always)]
fn bits(w: u32, hi: u32, lo: u32) -> u32 {
    (w >> lo) & (((1u64 << (hi - lo + 1)) - 1) as u32)
}
#[inline(always)]
fn sext(v: u64, n: u32) -> i64 {
    ((v << (64 - n)) as i64) >> (64 - n)
}
#[inline(always)]
pub fn ones(n: u32) -> u64 {
    if n >= 64 {
        !0
    } else {
        (1u64 << n) - 1
    }
}
// Rotate the low w bits of v right by r. w is a power of two, at most 64.
#[inline(always)]
pub fn ror_w(v: u64, r: u32, w: u32) -> u64 {
    let r = r & (w.wrapping_sub(1));
    if r == 0 {
        return v & ones(w);
    }
    ((v >> r) | v.wrapping_shl(w - r)) & ones(w)
}

// The bit-mask immediate of the logical and bitfield instructions, from the fields N, imms and immr. None when the encoding is reserved.
// DecodeBitMasks (Arm DDI 0487). The highest set bit of N:~imms gives the element size 2^len (2 to 64 bits). The low len bits of imms hold the run length minus one, those of immr the
// rotation. The first mask is a run of ones rotated right inside the element; the second is the run of (imms - immr) mod esize, plus one, ones without a
// rotation, which the bitfield moves use. Both are repeated across m bits. For an immediate (as opposed to a bitfield) a run that fills the element is reserved.
fn decode_bitmasks(n: u32, imms: u32, immr: u32, immediate: bool, m: u32) -> Option<(u64, u64)> {
    let len = 31u32.checked_sub(((n << 6) | (!imms & 0x3f)).leading_zeros())?;
    if len < 1 {
        return None;
    }
    let esize = 1u32 << len;
    let low = esize - 1;
    let (run, rot) = ((imms & low) + 1, immr & low);
    if immediate && run == esize {
        return None;
    }
    let tail = (run - 1).wrapping_sub(rot) & low;
    let repeat = |mut p: u64| {
        let mut w = esize;
        while w < m {
            p |= p << w;
            w *= 2;
        }
        p & ones(m)
    };
    Some((repeat(ror_w(ones(run), rot, esize)), repeat(ones(tail + 1))))
}

pub(crate) fn vfp_expand(ftype: u32, imm8: u32) -> u64 {
    let (sign, b6, b54, frac) = (((imm8 >> 7) & 1) as u64, ((imm8 >> 6) & 1) as u64, ((imm8 >> 4) & 3) as u64, (imm8 & 15) as u64);
    if ftype == 1 {
        let exp = ((b6 ^ 1) << 10) | ((if b6 != 0 { 0xff } else { 0 }) << 2) | b54;
        return (sign << 63) | (exp << 52) | (frac << 48);
    }
    let exp = ((b6 ^ 1) << 7) | ((if b6 != 0 { 0x1f } else { 0 }) << 2) | b54;
    (sign << 31) | (exp << 23) | (frac << 19)
}

// The class of a word in the A64 encoding table generated from the Arm AARCHMRS open JSON (tools/gen_a64_encodings.ts):
// 0 allocated in scope, -1 unallocated (no A64 leaf matches), -2 matches only a leaf of a feature outside the list of features.rs. The table fixes the
// should-be-zero and should-be-one bits of a leaf as it fixes its other bits, so -1 also holds an allocated word with such a bit off its value
// (CONSTRAINED UNPREDICTABLE, where UNDEFINED is permitted): the reject text says both.
fn spec_class(w: u32) -> i32 {
    let b = ((w >> 25) & 15) as usize;
    let (s, m, e) = (START[b] as usize, MID[b] as usize, START[b + 1] as usize);
    if ENCODINGS.get(s..m).unwrap_or(&[]).iter().any(|&(mask, value)| w & mask == value) {
        return 0;
    }
    if ENCODINGS.get(m..e).unwrap_or(&[]).iter().any(|&(mask, value)| w & mask == value) {
        return -2;
    }
    -1
}

// A reject text carries a NUL so that it is also a C string (armu_core_decode).
macro_rules! rej {
    ($s:literal) => {
        return Err(concat!($s, "\0"))
    };
}
macro_rules! ok {
    ($i:ident, $op:ident) => {{
        $i.op = Op::$op;
        return Ok($i);
    }};
}

// Decode one instruction word at pc. Err is the name of the unsupported form. The first test is the encoding table: reserved encodings (fixed-bit
// classes) are rejected there. The classes (classes.rs) come next. What follows them rejects only allocated, in-scope encodings the interpreter does not
// implement or whose validity depends on field values.
pub fn decode(w: u32, pc: u64) -> Result<Insn, &'static str> {
    match spec_class(w) {
        0 => {}
        -2 => rej!("outside the feature list of the core"),
        _ => rej!("unallocated, or a should-be-zero/one field off its value (Arm AARCHMRS JSON)"),
    }
    if let Some(r) = classes::decode(w, pc) {
        return r;
    }
    decode_rest(w, pc)
}

// decode for an engine that leaves out the features of the set off (features.rs): a word that needs one of them is rejected with a text that names the
// feature. The decoder itself is the same for every engine, and an engine with every feature (off = 0) pays one test per word decoded.
pub fn decode_for(w: u32, pc: u64, off: u64) -> Result<Insn, &'static str> {
    if off != 0 {
        if let Some(text) = crate::features::disabled(w, off) {
            return Err(text);
        }
    }
    let mut i = decode(w, pc)?;
    if i.op == Op::LDST && i.c == 0 {
        i.op = match (i.b, i.a) {
            (1, 0) => Op::LDRB_OFF,
            (1, 1) => Op::LDRH_OFF,
            (1, 2) => Op::LDRW_OFF,
            (1, 3) => Op::LDRX_OFF,
            (0, 0) => Op::STRB_OFF,
            (0, 1) => Op::STRH_OFF,
            (0, 2) => Op::STRW_OFF,
            (0, 3) => Op::STRX_OFF,
            _ => Op::LDST,
        };
    }
    Ok(i)
}

// The decoder of everything the classes leave. On its own it also knows some words a class takes first; decode_exhaustive.rs lists them.
pub(crate) fn decode_rest(w: u32, pc: u64) -> Result<Insn, &'static str> {
    let (rd, rn, rm) = (w & 31, (w >> 5) & 31, (w >> 16) & 31);
    let sf = w >> 31;
    let mut i = Insn { rd: rd as u8, rn: rn as u8, rm: rm as u8, sf: sf as u8, ..EMPTY };
    // Every HINT that reaches this point is a NOP. NOP, YIELD, WFE, WFI, SEV, SEVL and CSDB: no other agent is scheduled or signalled here, and WFE and WFI may return at once.
    // BTI c/j/jc: landing pads, branch-target checks are not modelled. xpaclri, the 1716 forms, paciaz, paciasp, pacibz, pacibsp, autiaz, autiasp, autibz, autibsp: PAuth is not
    // modelled, lr stays unsigned (the behaviour of a CPU without FEAT_PAuth). The unallocated HINT numbers are NOPs by definition.
    if (w & 0xfffff01f) == 0xd503201f {
        ok!(i, NOP);
    }
    if (w & 0xfffff0ff) == 0xd503305f {
        ok!(i, CLREX); // clears the exclusive monitor
    }
    if (w & 0xfffff0ff) == 0xd50330bf {
        ok!(i, FENCE); // DMB: a full fence (guest threads run concurrently)
    }
    if (w & 0xfffff0ff) == 0xd503309f || (w & 0xfffff0ff) == 0xd50330df {
        ok!(i, FENCE); // DSB (any option), ISB (any option): full fences (no pipeline, no cache to synchronise)
    }
    // dc cvac, dc cvau, dc civac (SCTLR_EL1.UCI = 1 under Linux; dc cvap and dc cvadp are in classes/cache_wait.rs): no data cache to clean, but an unmapped address faults as on hardware
    if (w & 0xffffffe0) == 0xd50b7a20 || (w & 0xffffffe0) == 0xd50b7b20 || (w & 0xffffffe0) == 0xd50b7e20 {
        ok!(i, DCCVAU);
    }
    if (w & 0xffffffe0) == 0xd50b7520 {
        ok!(i, ICIVAU); // ic ivau, xt: code written by the guest becomes visible
    }
    // mrs and msr of a system register are the class int_misc, for every word.
    match (w >> 25) & 0xf {
        0x8 | 0x9 => {
            // data processing, immediate
            match bits(w, 25, 23) {
                0 | 1 => {
                    i.a = 1;
                    let imm = sext(((bits(w, 23, 5) << 2) | bits(w, 30, 29)) as u64, 21);
                    i.imm = if sf != 0 { (pc & !0xfff).wrapping_add((imm << 12) as u64) as i64 } else { pc.wrapping_add(imm as u64) as i64 };
                    ok!(i, MOVI);
                }
                2 | 3 => {
                    // ADD/SUB immediate
                    i.a = (bits(w, 30, 30) | (bits(w, 29, 29) << 1)) as u8;
                    i.imm = (bits(w, 21, 10) as i64) << (if bits(w, 22, 22) != 0 { 12 } else { 0 });
                    ok!(i, ADDI);
                }
                4 => {
                    // logical immediate
                    let Some((wm, _)) = decode_bitmasks(bits(w, 22, 22), bits(w, 15, 10), bits(w, 21, 16), true, if sf != 0 { 64 } else { 32 })
                    else {
                        rej!("logical immediate (reserved)")
                    };
                    i.a = bits(w, 30, 29) as u8;
                    i.imm = wm as i64;
                    ok!(i, LOGI);
                }
                5 => {
                    // move wide
                    let (opc, hw) = (bits(w, 30, 29), bits(w, 22, 21));
                    let v = (bits(w, 20, 5) as u64) << (16 * hw);
                    if opc == 0 {
                        i.imm = (if sf != 0 { !v } else { !v & 0xffff_ffff }) as i64;
                        ok!(i, MOVI);
                    } else if opc == 2 {
                        i.imm = v as i64;
                        ok!(i, MOVI);
                    }
                    i.imm = bits(w, 20, 5) as i64;
                    i.a = (16 * hw) as u8;
                    ok!(i, MOVK);
                }
                6 => {
                    // bitfield
                    let opc = bits(w, 30, 29);
                    if sf == 0 && (bits(w, 21, 21) != 0 || bits(w, 15, 15) != 0) {
                        rej!("bitfield (reserved immr/imms bit 5)");
                    }
                    let Some((wm, tm)) = decode_bitmasks(sf, bits(w, 15, 10), bits(w, 21, 16), false, if sf != 0 { 64 } else { 32 }) else {
                        rej!("bitfield (reserved)")
                    };
                    i.a = opc as u8;
                    i.rm = bits(w, 21, 16) as u8;
                    i.ra = bits(w, 15, 10) as u8;
                    i.imm = wm as i64;
                    i.imm2 = tm as i64;
                    ok!(i, BFM);
                }
                _ => {
                    // 7: extract
                    i.ra = bits(w, 15, 10) as u8;
                    ok!(i, EXTR);
                }
            }
        }
        0xa | 0xb => {
            // branches, system
            let t6 = bits(w, 30, 25);
            if (w & 0x7c000000) == 0x14000000 {
                // B / BL
                i.imm = (pc as i64).wrapping_add(sext(bits(w, 25, 0) as u64, 26) << 2);
                if sf != 0 {
                    ok!(i, BL);
                }
                ok!(i, B);
            }
            if t6 == 0x1a {
                // CBZ / CBNZ
                i.a = bits(w, 24, 24) as u8;
                i.imm = (pc as i64).wrapping_add(sext(bits(w, 23, 5) as u64, 19) << 2);
                ok!(i, CBZ);
            }
            if t6 == 0x1b {
                // TBZ / TBNZ
                i.a = ((bits(w, 31, 31) << 5) | bits(w, 23, 19)) as u8;
                i.b = bits(w, 24, 24) as u8;
                i.imm = (pc as i64).wrapping_add(sext(bits(w, 18, 5) as u64, 14) << 2);
                ok!(i, TBZ);
            }
            if (w & 0xff000010) == 0x54000000 {
                i.a = (w & 15) as u8;
                i.imm = (pc as i64).wrapping_add(sext(bits(w, 23, 5) as u64, 19) << 2);
                ok!(i, BCOND);
            }
            if (w & 0xfffffc1f) == 0xd61f0000 {
                ok!(i, BR);
            }
            if (w & 0xfffffc1f) == 0xd63f0000 {
                ok!(i, BLR);
            }
            if (w & 0xfffffc1f) == 0xd65f0000 {
                ok!(i, RET);
            }
            if (w & 0xffe0001f) == 0xd4000001 {
                i.imm = bits(w, 20, 5) as i64;
                ok!(i, SVC);
            }
            if (w & 0xffe0001f) == 0xd4200000 {
                i.imm = bits(w, 20, 5) as i64;
                ok!(i, BRK);
            }
            // What is left is UNDEFINED at EL0 in ARMv8.0: halting-debug instructions, MSR (immediate) to PSTATE (every field traps or is undefined for EL0), SYS and SYSL other than the cache operations above.
            if (w & 0xffe0001f) == 0xd4400000 {
                rej!("HLT (halting debug: UNDEFINED outside debug state)");
            }
            if (w & 0xffe0001c) == 0xd4a00000 {
                rej!("DCPS (debug state only)");
            }
            if (w & 0xfff8f01f) == 0xd500401f {
                rej!("MSR (immediate) to PSTATE (UNDEFINED at EL0)");
            }
            if (w & 0xfff80000) == 0xd5080000 {
                rej!("SYS (only dc cvac, dc cvau, dc civac, dc cvap, dc cvadp and ic ivau exist at EL0)");
            }
            if (w & 0xfff80000) == 0xd5280000 {
                rej!("SYSL (no EL0 form)");
            }
            if (w & 0xffe0001f) == 0xd4000002 {
                rej!("HVC (UNDEFINED at EL0)");
            }
            if (w & 0xffe0001f) == 0xd4000003 {
                rej!("SMC (UNDEFINED at EL0)");
            }
            if w == 0xd69f03e0 {
                rej!("ERET (UNDEFINED at EL0)");
            }
            if w == 0xd6bf03e0 {
                rej!("DRPS (UNDEFINED at EL0)");
            }
            // A word of the feature list that nothing above takes: a gap of this decoder, not a reserved encoding. No word gets here
            // (decode_exhaustive.rs), and an embedder tells the two apart by the word "unclassified".
            rej!("branch/system (unclassified)");
        }
        0x4 | 0x6 | 0xc | 0xe => {
            // loads and stores
            let v = bits(w, 26, 26);
            if (w & 0x3b000000) == 0x18000000 {
                // LDR literal
                let opc = bits(w, 31, 30);
                if v != 0 {
                    i.a = (2 + opc) as u8;
                    i.b = 2;
                } else {
                    if opc == 3 {
                        ok!(i, NOP); // PRFM (literal): a prefetch hint, no fault for any address
                    }
                    i.a = if opc == 0 { 2 } else { 3 };
                    i.b = if opc == 2 { 4 } else { 0 };
                }
                i.imm = (pc as i64).wrapping_add(sext(bits(w, 23, 5) as u64, 19) << 2);
                ok!(i, LDLIT);
            }
            if (w & 0x3a000000) == 0x28000000 {
                // load/store pair
                let (opc, ty, l) = (bits(w, 31, 30), bits(w, 24, 23), bits(w, 22, 22));
                i.ra = bits(w, 14, 10) as u8;
                // post-index, pre-index, signed offset (LDNP and STNP, type 0, are LDP and STP with a non-temporal hint)
                i.c = if ty == 1 {
                    2
                } else if ty == 3 {
                    1
                } else {
                    0
                };
                if v != 0 {
                    i.a = (2 + opc) as u8;
                    i.b = (l as u8) | 2;
                } else if opc == 1 {
                    i.a = 2;
                    i.b = 1 | 4;
                } else {
                    i.a = if opc == 0 { 2 } else { 3 };
                    i.b = l as u8;
                }
                i.imm = sext(bits(w, 21, 15) as u64, 7).wrapping_mul(1i64 << (i.a & 7));
                ok!(i, LDSTP);
            }
            if (w & 0x3b000000) == 0x39000000 || (w & 0x3b200000) == 0x38000000 || (w & 0x3b200c00) == 0x38200800 {
                let (size, opc) = (bits(w, 31, 30), bits(w, 23, 22));
                let mut prfm = false; // PRFM, PRFUM: prefetch hints, no fault for any address
                i.a = size as u8;
                if v != 0 {
                    if size == 0 && (opc & 2) != 0 {
                        i.a = 4;
                        i.b = 2 | (opc & 1) as u8;
                    } else {
                        i.b = 2 | (opc & 1) as u8;
                    }
                } else if opc == 0 {
                    i.b = 0;
                } else if opc == 1 {
                    i.b = 1;
                } else if opc == 2 {
                    if size == 3 {
                        prfm = true;
                    }
                    i.b = 1 | 4 | 8;
                } else {
                    i.b = 1 | 4;
                }
                i.op = if prfm { Op::NOP } else { Op::LDST };
                if bits(w, 24, 24) != 0 {
                    i.c = 0;
                    i.imm = (bits(w, 21, 10) as i64) << (i.a & 7);
                    return Ok(i);
                }
                if bits(w, 21, 21) == 0 {
                    let m = bits(w, 11, 10);
                    // unscaled, post-index, pre-index; LDTR and STTR (m = 2) access memory as the unprivileged LDR and STR do, which is what EL0 does
                    i.c = if m == 0 || m == 2 {
                        0
                    } else if m == 1 {
                        2
                    } else {
                        1
                    };
                    i.imm = sext(bits(w, 20, 12) as u64, 9);
                    return Ok(i);
                }
                i.c = 3;
                i.ra = bits(w, 15, 13) as u8;
                i.sf = bits(w, 12, 12) as u8;
                if i.ra != 2 && i.ra != 3 && i.ra != 6 && i.ra != 7 {
                    rej!("LDR/STR register offset (bad option)");
                }
                return Ok(i);
            }
            if (w & 0xbf200000) == 0x0c000000 {
                // Advanced SIMD load/store multiple structures: LD1-LD4, ST1-ST4, with an optional post-index
                let (post, l, opcode, size, q) = (bits(w, 23, 23), bits(w, 22, 22), bits(w, 15, 12), bits(w, 11, 10), bits(w, 30, 30));
                if post == 0 && bits(w, 20, 16) != 0 {
                    rej!("load/store multiple structures (Rm must be 0 without post-index)");
                }
                let (regs, interleave): (u32, u32) = match opcode {
                    0 => (4, 1),  // LD4, ST4
                    2 => (4, 0),  // LD1, ST1 (four registers)
                    4 => (3, 1),  // LD3, ST3
                    6 => (3, 0),  // LD1, ST1 (three)
                    7 => (1, 0),  // LD1, ST1 (one)
                    8 => (2, 1),  // LD2, ST2
                    10 => (2, 0), // LD1, ST1 (two)
                    _ => rej!("load/store multiple structures (reserved opcode)"),
                };
                if interleave != 0 && size == 3 && q == 0 {
                    rej!("LD2/LD3/LD4/ST2/ST3/ST4 (1D reserved)");
                }
                i.a = regs as u8;
                i.b = size as u8;
                i.c = q as u8;
                i.sf = l as u8;
                i.ra = interleave as u8;
                // writeback mode (1 immediate, 2 register) and the immediate: the bytes moved
                i.imm2 = if post != 0 { (if rm == 31 { 1 } else { 2 }) | (((regs * (if q != 0 { 16 } else { 8 })) as i64) << 8) } else { 0 };
                ok!(i, VLDST);
            }
            if (w & 0xbf000000) == 0x0d000000 {
                // Advanced SIMD load/store single structure and LD1R-LD4R, with an optional post-index
                let (post, l, r, opcode, s, size, q) =
                    (bits(w, 23, 23), bits(w, 22, 22), bits(w, 21, 21), bits(w, 15, 13), bits(w, 12, 12), bits(w, 11, 10), bits(w, 30, 30));
                if post == 0 && bits(w, 20, 16) != 0 {
                    rej!("load/store single structure (Rm must be 0 without post-index)");
                }
                let (selem, kind) = ((((opcode & 1) << 1) | r) + 1, opcode >> 1);
                let (esz, lane): (u32, u32);
                if kind == 3 {
                    // LD1R-LD4R
                    if l == 0 || s != 0 {
                        rej!("LDnR (reserved: store, or S set)");
                    }
                    (esz, lane) = (size, 0);
                } else if kind == 0 {
                    (esz, lane) = (0, (q << 3) | (s << 2) | size);
                } else if kind == 1 {
                    if size & 1 != 0 {
                        rej!("load/store single structure (halfword, reserved size)");
                    }
                    (esz, lane) = (1, (q << 2) | (s << 1) | (size >> 1));
                } else if size == 0 {
                    (esz, lane) = (2, (q << 1) | s);
                } else if size == 1 && s == 0 {
                    (esz, lane) = (3, q);
                } else {
                    rej!("load/store single structure (reserved size)");
                }
                i.a = selem as u8;
                i.b = esz as u8;
                i.c = q as u8;
                i.sf = l as u8;
                i.ra = (kind == 3) as u8;
                i.imm = lane as i64;
                i.imm2 = if post != 0 { (if rm == 31 { 1 } else { 2 }) | (((selem << esz) as i64) << 8) } else { 0 };
                ok!(i, VLDSTS);
            }
            if (w & 0x3f000000) == 0x08000000 {
                // load/store exclusive and acquire/release (not pairs, not LSE)
                let (o2, l, o1, o0) = (bits(w, 23, 23), bits(w, 22, 22), bits(w, 21, 21), bits(w, 15, 15));
                if o1 != 0 {
                    // LDXP, LDAXP, STXP, STLXP (CAS and CASP, which share these bits, are decoded by their class)
                    i.a = bits(w, 30, 30) as u8;
                    i.b = l as u8;
                    i.ra = bits(w, 14, 10) as u8;
                    ok!(i, EXCLP);
                }
                i.a = bits(w, 31, 30) as u8;
                if o2 != 0 {
                    // LDAR/STLR (o0=1); LDLAR/STLLR (o0=0) never get here: the class lor_xs_clrbhb decodes them first (decode_exhaustive.rs, SHADOWED)
                    i.b = l as u8;
                    ok!(i, EXCL);
                }
                i.b = (l as u8) | 2 | (if o0 != 0 { 4 } else { 0 }); // bit1 exclusive
                ok!(i, EXCL);
            }
            rej!("load/store (unclassified: atomic/ld1/st2/...)");
        }
        0x5 | 0xd => {
            // data processing, register
            if (w & 0x1f000000) == 0x0a000000 {
                // logical shifted register
                i.a = bits(w, 30, 29) as u8;
                i.b = bits(w, 21, 21) as u8;
                i.c = bits(w, 23, 22) as u8;
                i.imm = bits(w, 15, 10) as i64;
                i.op = Op::LOGR;
                if sf == 0 && i.imm >= 32 {
                    rej!("logical shifted register (reserved amount)");
                }
                return Ok(i);
            }
            if (w & 0x1f000000) == 0x0b000000 {
                // add/sub shifted / extended
                i.a = (bits(w, 30, 30) | (bits(w, 29, 29) << 1)) as u8;
                if bits(w, 21, 21) != 0 {
                    i.b = bits(w, 15, 13) as u8;
                    i.imm = bits(w, 12, 10) as i64;
                    if i.imm > 4 {
                        rej!("ADD/SUB extended (shift > 4)");
                    }
                    ok!(i, ADDX);
                }
                i.c = bits(w, 23, 22) as u8;
                i.imm = bits(w, 15, 10) as i64;
                if i.c == 3 {
                    rej!("ADD/SUB shifted (ROR reserved)");
                }
                if sf == 0 && i.imm >= 32 {
                    rej!("ADD/SUB shifted (reserved amount)");
                }
                ok!(i, ADDR);
            }
            if (w & 0x1fe0fc00) == 0x1a000000 {
                i.a = (bits(w, 30, 30) | (bits(w, 29, 29) << 1)) as u8; // adc/adcs/sbc/sbcs
                ok!(i, ADC);
            }
            if (w & 0x1fe00000) == 0x1a000000 {
                rej!("ADC/SBC");
            }
            if (w & 0x1fe00800) == 0x1a400800 || (w & 0x1fe00800) == 0x1a400000 {
                // conditional compare (imm: bit11=1, reg: bit11=0)
                i.a = bits(w, 15, 12) as u8;
                i.b = (w & 15) as u8;
                i.c = (bits(w, 30, 30) | (bits(w, 11, 11) << 1)) as u8;
                i.imm = bits(w, 20, 16) as i64;
                ok!(i, CCMP);
            }
            if (w & 0x1fe00000) == 0x1a800000 {
                // conditional select
                i.a = bits(w, 15, 12) as u8;
                i.b = bits(w, 30, 30) as u8;
                i.c = bits(w, 10, 10) as u8;
                ok!(i, CSEL);
            }
            if (w & 0x1f000000) == 0x1b000000 {
                // 3-source
                let (op31, o0) = (bits(w, 23, 21), bits(w, 15, 15));
                i.ra = bits(w, 14, 10) as u8;
                i.a = o0 as u8;
                match op31 {
                    0 => {
                        i.b = 0;
                        ok!(i, MADD);
                    }
                    1 => {
                        i.b = 1;
                        ok!(i, MADD);
                    }
                    5 => {
                        i.b = 2;
                        ok!(i, MADD);
                    }
                    2 => {
                        i.a = 1;
                        ok!(i, MULH);
                    }
                    6 => {
                        i.a = 0;
                        ok!(i, MULH);
                    }
                    _ => rej!("3-source (SMNEGL/MSUBL variants or reserved)"),
                }
            }
            if (w & 0x7fe00000) == 0x1ac00000 {
                // 2-source
                let opc = bits(w, 15, 10);
                if opc == 2 || opc == 3 {
                    i.a = (opc == 3) as u8;
                    ok!(i, DIV);
                }
                if (8..=11).contains(&opc) {
                    i.a = (opc - 8) as u8;
                    ok!(i, SHV);
                }
                rej!("2-source (crc/pacga/other)");
            }
            if (w & 0x7fe00000) == 0x5ac00000 {
                // 1-source
                let opc = bits(w, 15, 10);
                if opc == 0 || opc == 4 || opc == 5 {
                    i.a = if opc == 0 { 0 } else { (opc - 3) as u8 }; // RBIT, CLZ, CLS
                    ok!(i, BITS);
                }
                if opc == 1 {
                    i.a = 16;
                } else if opc == 2 {
                    i.a = 32; // REV (W) when sf=0, REV32 (X) when sf=1
                } else if opc == 3 && sf != 0 {
                    i.a = 64;
                } else {
                    rej!("1-source (reserved)");
                }
                ok!(i, REV);
            }
            rej!("data processing register (unclassified)");
        }
        _ => {}
    }
    // Scalar floating point and Advanced SIMD.
    if (w & 0x5f000000) == 0x1f000000 {
        // FP 3-source
        let (ftype, o1, o0) = (bits(w, 23, 22), bits(w, 21, 21), bits(w, 15, 15));
        if ftype > 1 {
            rej!("FP 3-source (half precision)");
        }
        i.a = ftype as u8;
        i.ra = bits(w, 14, 10) as u8;
        i.b = ((o1 << 1) | o0) as u8; // b: 0 fmadd, 1 fmsub, 2 fnmadd, 3 fnmsub
        ok!(i, FMADD);
    }
    if (w & 0xfffefc00) == 0x9eae0000 {
        // FMOV Vd.D[1], Xn / FMOV Xd, Vn.D[1]
        if w & 0x10000 != 0 {
            ok!(i, FMOV_TFG);
        }
        ok!(i, FMOV_TGF);
    }
    if (w & 0x5f000000) == 0x1e000000 {
        // scalar FP
        let ftype = bits(w, 23, 22);
        if ftype > 1 {
            rej!("scalar FP (half precision)");
        }
        i.a = ftype as u8;
        if bits(w, 21, 21) == 0 {
            // fixed-point conversion
            let (rmode, opcode, scale) = (bits(w, 20, 19), bits(w, 18, 16), bits(w, 15, 10));
            i.imm = 64 - scale as i64; // the number of fraction bits
            if sf == 0 && (scale & 32) == 0 {
                rej!("fixed-point conversion (reserved scale)");
            }
            if rmode == 3 && (opcode == 0 || opcode == 1) {
                i.b = opcode as u8;
                ok!(i, FCVTZ);
            }
            if rmode == 0 && (opcode == 2 || opcode == 3) {
                i.b = (opcode == 3) as u8;
                ok!(i, SCVTF);
            }
            rej!("fixed-point conversion (reserved rmode or opcode)");
        }
        if (w & 0xfc00) == 0 {
            // fp <-> int
            let (rmode, opcode) = (bits(w, 20, 19), bits(w, 18, 16));
            if rmode == 0 && (opcode == 2 || opcode == 3) {
                i.b = (opcode == 3) as u8;
                i.imm = 0;
                ok!(i, SCVTF);
            }
            if rmode == 3 && (opcode == 0 || opcode == 1) {
                i.b = opcode as u8;
                i.imm = 0;
                ok!(i, FCVTZ);
            }
            if rmode == 0 && opcode == 6 {
                ok!(i, FMOV_GF);
            }
            if rmode == 0 && opcode == 7 {
                ok!(i, FMOV_FG);
            }
            rej!("fp<->int conversion (fcvtas/fcvtms/fmov top half/...)");
        }
        if (w & 0x7c00) == 0x4000 {
            // 1-source
            match bits(w, 20, 15) {
                0 => ok!(i, FMOVR),
                1 => i.b = 0, // FABS
                2 => i.b = 1, // FNEG
                4 => i.b = 2, // FCVT Sd, Dn
                5 => i.b = 3, // FCVT Dd, Sn
                3 => i.b = 6, // FSQRT
                _ => rej!("FP 1-source (fsqrt/frint*/fcvt half/...)"),
            }
            ok!(i, FUN);
        }
        if (w & 0x3c00) == 0x2000 {
            // compare
            i.b = bits(w, 3, 3) as u8;
            i.c = bits(w, 4, 4) as u8; // c: FCMPE
            ok!(i, FCMP);
        }
        if (w & 0xc00) == 0x400 {
            // FCCMP / FCCMPE
            i.b = bits(w, 15, 12) as u8;
            i.c = (w & 15) as u8;
            i.imm = bits(w, 4, 4) as i64; // imm: FCCMPE
            ok!(i, FCCMP);
        }
        if (w & 0xc00) == 0x800 {
            // 2-source
            let opcode = bits(w, 15, 12);
            if opcode > 3 {
                rej!("FP 2-source (fmax/fmin/fnmul)");
            }
            i.b = opcode as u8;
            ok!(i, FARITH);
        }
        if (w & 0xc00) == 0xc00 {
            i.b = bits(w, 15, 12) as u8;
            ok!(i, FCSEL);
        }
        if (w & 0x1fe0) == 0x1000 {
            // FMOV immediate
            i.imm = vfp_expand(ftype, bits(w, 20, 13)) as i64;
            ok!(i, FMOVI);
        }
        rej!("scalar FP (unclassified)");
    }
    if (w & 0x80000000) == 0 {
        // Advanced SIMD (subset)
        let (q, u) = (bits(w, 30, 30), bits(w, 29, 29));
        if (w & 0x9ff80400) == 0x0f000400 {
            // modified immediate: MOVI, MVNI, ORR, BIC, FMOV
            let (cmode, op) = (bits(w, 15, 12), bits(w, 29, 29));
            let imm8 = ((bits(w, 18, 16) << 5) | bits(w, 9, 5)) as u64;
            i.a = q as u8;
            if cmode == 15 {
                // FMOV (vector, immediate): single (op 0), double (op 1, Q = 1)
                if bits(w, 11, 11) != 0 {
                    rej!("FMOV vector (half precision)");
                }
                if op != 0 && q == 0 {
                    rej!("FMOV vector 2D (Q=0 reserved)");
                }
                let b6 = (imm8 >> 6) & 1;
                let v = if op != 0 {
                    ((imm8 >> 7) & 1) << 63 | (b6 ^ 1) << 62 | (if b6 != 0 { 0xff << 54 } else { 0 }) | ((imm8 >> 4) & 3) << 52 | (imm8 & 15) << 48
                } else {
                    let e = ((imm8 >> 7) & 1) << 31
                        | (b6 ^ 1) << 30
                        | (if b6 != 0 { 0x1f << 25 } else { 0 })
                        | ((imm8 >> 4) & 3) << 23
                        | (imm8 & 15) << 19;
                    e | (e << 32)
                };
                i.imm = v as i64;
                ok!(i, VMOVI);
            }
            if cmode == 14 {
                // MOVI 8-bit (op 0) replicates the byte; MOVI 64-bit (op 1) expands each bit to a byte
                let mut v = 0u64;
                if op != 0 {
                    let mut k = 0;
                    while k < 8 {
                        if (imm8 >> k) & 1 != 0 {
                            v |= 0xff << (8 * k);
                        }
                        k += 1;
                    }
                } else {
                    v = imm8.wrapping_mul(0x0101_0101_0101_0101);
                }
                i.imm = v as i64;
                ok!(i, VMOVI);
            }
            let mut logic = false; // ORR, BIC: combine with the destination instead of replacing it
            let v;
            if (cmode & 8) == 0 {
                // 32-bit lanes, shifted
                let e = imm8 << (8 * ((cmode >> 1) & 3));
                v = e | (e << 32);
                logic = cmode & 1 != 0;
            } else if (cmode & 12) == 8 {
                // 16-bit lanes, shifted
                let e = imm8 << (8 * ((cmode >> 1) & 1));
                v = e | (e << 16) | (e << 32) | (e << 48);
                logic = cmode & 1 != 0;
            } else {
                // 32-bit lanes, ones shifted in (MSL)
                let sh = if cmode & 1 != 0 { 16 } else { 8 };
                let e = (imm8 << sh) | ((1u64 << sh) - 1);
                v = e | (e << 32);
            }
            if logic {
                i.b = (op == 0) as u8; // b = 1: ORR (op 0), 0: BIC (op 1)
                i.imm = v as i64;
                ok!(i, VLOGI);
            }
            i.imm = (if op != 0 { !v } else { v }) as i64;
            ok!(i, VMOVI);
        }
        if (w & 0x9f800400) == 0x0f000400 || (w & 0xdf800400) == 0x5f000400 {
            // shift by immediate, vector and scalar
            let scalar = bits(w, 28, 28) != 0;
            let (immh, immhb, opcode) = (bits(w, 22, 19), bits(w, 22, 16) as i64, bits(w, 15, 11));
            if immh == 0 {
                rej!("shift by immediate (immh=0)");
            }
            let esz = 31 - immh.leading_zeros(); // log2 of the element size in bytes
            let esize = 8i64 << esz;
            i.b = esz as u8;
            i.c = if scalar { 0 } else { q as u8 };
            i.sf = u as u8;
            i.ra = scalar as u8;
            // kinds, see the shift kernel: 0 shr, 1 sra, 2 rshr, 3 rsra, 4 sri, 5 shl, 6 sli, 7 sqshl/uqshl, 8 sqshlu, 9 shrn/sqshrun, 10 rshrn/sqrshrun, 11 sqshrn/uqshrn, 12 sqrshrn/uqrshrn, 13 sshll/ushll
            match opcode {
                0 | 2 | 4 | 6 => {
                    i.a = (opcode >> 1) as u8;
                    i.imm = 2 * esize - immhb;
                }
                8 => {
                    if u == 0 {
                        rej!("shift by immediate (SRI needs U)");
                    }
                    i.a = 4;
                    i.imm = 2 * esize - immhb;
                }
                10 => {
                    i.a = if u != 0 { 6 } else { 5 };
                    i.imm = immhb - esize;
                }
                12 => {
                    if u == 0 {
                        rej!("shift by immediate (SQSHLU needs U)");
                    }
                    i.a = 8;
                    i.imm = immhb - esize;
                }
                14 => {
                    i.a = 7;
                    i.imm = immhb - esize;
                }
                16..=19 => {
                    if esz == 3 {
                        rej!("shift by immediate (narrowing, immh = 1xxx reserved)");
                    }
                    i.a = (opcode - 7) as u8;
                    i.imm = 2 * esize - immhb;
                }
                20 => {
                    if scalar {
                        rej!("shift by immediate (scalar SSHLL)");
                    }
                    if esz == 3 {
                        rej!("shift by immediate (SSHLL reserved)");
                    }
                    i.a = 13;
                    i.imm = immhb - esize;
                }
                _ => rej!("shift by immediate (variant: fixed-point conversion)"),
            }
            i.op = Op::VSHIFT;
            if scalar && i.a <= 6 && esz != 3 {
                rej!("scalar shift by immediate (needs a doubleword)");
            }
            if !scalar && esz == 3 && q == 0 && i.a <= 8 {
                rej!("shift by immediate (1D reserved)");
            }
            if !scalar && i.a >= 9 && i.a <= 12 && esz == 3 {
                rej!("shift by immediate (reserved)");
            }
            return Ok(i);
        }
        if (w & 0x9f200400) == 0x0e200400 || (w & 0xdf200400) == 0x5e200400 {
            // three same, vector and scalar
            let scalar = bits(w, 28, 28) == 1;
            let (size, opcode) = (bits(w, 23, 22), bits(w, 15, 11));
            i.c = q as u8;
            i.b = size as u8;
            if opcode < 24 && opcode != 3 {
                // the integer instructions
                i.op = Op::V3S;
                i.a = opcode as u8;
                i.sf = u as u8;
                i.ra = scalar as u8;
                i.c = if scalar { 0 } else { q as u8 };
                if scalar {
                    let d_only = matches!(opcode, 6 | 7 | 8 | 10 | 16 | 17);
                    let any = matches!(opcode, 1 | 5 | 9 | 11);
                    if d_only {
                        if size == 3 {
                            return Ok(i);
                        }
                        rej!("scalar three-same (needs a doubleword)");
                    }
                    if any {
                        return Ok(i);
                    }
                    if opcode == 22 {
                        if size == 1 || size == 2 {
                            return Ok(i);
                        }
                        rej!("SQDMULH scalar (reserved size)");
                    }
                    rej!("scalar three-same (no scalar form)");
                }
                if size == 3 && q == 0 {
                    rej!("three-same (1D reserved)");
                }
                let no_d = opcode == 0
                    || opcode == 2
                    || opcode == 4
                    || (12..=15).contains(&opcode)
                    || opcode == 18
                    || (opcode == 19 && u == 0)
                    || opcode == 20
                    || opcode == 21;
                if no_d && size == 3 {
                    rej!("three-same (doubleword reserved)");
                }
                if opcode == 19 && u != 0 && size != 0 {
                    rej!("PMUL (only bytes)");
                }
                if opcode == 22 && (size == 0 || size == 3) {
                    rej!("SQDMULH (reserved size)");
                }
                if opcode == 23 && u != 0 {
                    rej!("three-same (reserved)");
                }
                return Ok(i);
            }
            if scalar {
                rej!("scalar three-same (floating point)");
            }
            if opcode == 3 && (size != 2 || u == 0) && !(u != 0 && size > 0) {
                // AND BIC ORR ORN / EOR
                i.a = if u != 0 { 6 } else { (2 + size) as u8 };
                i.b = 0;
                ok!(i, VBIN);
            }
            if (opcode == 27 || opcode == 26 || opcode == 28 || opcode == 25) && (size & 1) != 0 && q == 0 {
                rej!("vector FP three-same (2D with Q=0 reserved)");
            }
            if u != 0 && opcode == 27 && (size & 2) == 0 {
                i.b = (size & 1) as u8;
                ok!(i, VFMUL);
            }
            if u != 0 && opcode == 3 && size == 2 {
                ok!(i, VBIT);
            }
            if u == 0 && opcode == 26 && (size & 2) != 0 {
                i.b = (size & 1) as u8;
                ok!(i, VFSUB);
            }
            if u == 0 && opcode == 26 && (size & 2) == 0 {
                i.b = (size & 1) as u8;
                ok!(i, VFADD);
            }
            if u == 0 && opcode == 25 && (size & 2) == 0 {
                i.b = (size & 1) as u8; // fused multiply-accumulate into the destination
                ok!(i, VFMLA);
            }
            rej!("vector three-same (variant)");
        }
        if (w & 0x9f3e0c00) == 0x0e200800 {
            // two-reg misc
            let (size, opcode) = (bits(w, 23, 22), bits(w, 16, 12));
            i.c = q as u8;
            i.b = size as u8;
            if opcode <= 11 || opcode == 18 || opcode == 19 || opcode == 20 {
                // the integer instructions
                i.op = Op::V2M;
                i.a = opcode as u8;
                i.sf = u as u8;
                i.ra = 0;
                if size == 3 && q == 0 {
                    rej!("two-reg misc (1D reserved)");
                }
                let no_d = matches!(opcode, 0 | 1 | 2 | 4 | 5 | 6) || opcode >= 18;
                if no_d && size == 3 {
                    rej!("two-reg misc (doubleword reserved)");
                }
                if opcode == 0 && u != 0 && size == 2 {
                    rej!("REV32 (reserved size)");
                }
                if opcode == 1 && (u != 0 || size != 0) {
                    rej!("REV16 (reserved)");
                }
                if opcode == 5 && !(size == 0 || (u != 0 && size == 1)) {
                    rej!("CNT/NOT/RBIT (reserved size)");
                }
                if opcode == 5 && u == 0 && size != 0 {
                    rej!("CNT (reserved size)");
                }
                if opcode == 5 && u != 0 && size == 1 {
                    i.b = 0; // RBIT: size 1 is part of the encoding, the elements are bytes
                    i.imm = 1;
                }
                if opcode == 10 && u != 0 {
                    rej!("two-reg misc (CMLT has no U form)");
                }
                if opcode == 19 && u == 0 {
                    rej!("two-reg misc (SHLL needs U)");
                }
                return Ok(i);
            }
            // The conversions (FCVTN, FCVTL, SCVTF, FCVTZS) and FCMEQ with zero are classes (vec_fp_convert, vec_fp_compare), for every
            // word they accept: what reaches this point of those forms is reserved.
            if u == 0 && opcode == 14 && (size & 2) != 0 {
                if (size & 1) != 0 && q == 0 {
                    rej!("FCMLT0 (2D with Q=0 reserved)");
                }
                i.b = (size & 1) as u8;
                ok!(i, VFCMLT0);
            }
            rej!("vector two-reg misc (variant)");
        }
        if (w & 0xdf3e0c00) == 0x5e200800 {
            // scalar two-reg misc (D only)
            let (size, opcode) = (bits(w, 23, 22), bits(w, 16, 12));
            i.c = 0;
            if opcode == 3 || opcode == 7 || ((8..=11).contains(&opcode) && size == 3) || opcode == 18 || opcode == 20 {
                // the integer instructions on one element
                if opcode == 10 && u != 0 {
                    rej!("scalar two-reg misc (CMLT has no U form)");
                }
                if (opcode == 18 && u == 0) || ((opcode == 18 || opcode == 20) && size == 3) {
                    rej!("scalar two-reg misc (reserved)");
                }
                i.a = opcode as u8;
                i.sf = u as u8;
                i.b = size as u8;
                i.ra = 1;
                ok!(i, V2M);
            }
            rej!("scalar two-reg misc (variant)");
        }
        if (w & 0xbf208c00) == 0x0e000800 {
            // UZP1, UZP2, TRN1, TRN2, ZIP1, ZIP2
            let (size, opcode) = (bits(w, 23, 22), bits(w, 14, 12));
            if (opcode & 3) == 0 {
                rej!("permute (reserved opcode)");
            }
            if size == 3 && q == 0 {
                rej!("permute (1D reserved)");
            }
            i.a = opcode as u8;
            i.b = size as u8;
            i.c = q as u8;
            ok!(i, VPERM);
        }
        if (w & 0x9f3e0c00) == 0x0e300800 {
            // across lanes: ADDV, SADDLV, UADDLV, SMAXV, UMAXV, SMINV, UMINV
            let (size, opcode) = (bits(w, 23, 22), bits(w, 16, 12));
            if opcode != 3 && opcode != 10 && opcode != 26 && opcode != 27 {
                rej!("across lanes (floating point)");
            }
            if opcode == 27 && u != 0 {
                rej!("across lanes (reserved)");
            }
            if size == 3 || (size == 2 && q == 0) {
                rej!("across lanes (reserved size)");
            }
            i.a = if opcode == 27 { 0 } else { opcode as u8 };
            i.b = size as u8;
            i.c = q as u8;
            i.sf = u as u8;
            ok!(i, VACROSS);
        }
        if (w & 0xbf208c00) == 0x0e000000 {
            // TBL, TBX
            i.a = (bits(w, 14, 13) + 1) as u8;
            i.b = bits(w, 12, 12) as u8;
            i.c = q as u8;
            ok!(i, VTBL);
        }
        if (w & 0x9f200c00) == 0x0e200000 {
            // three different: long, wide and narrowing
            let (size, opcode) = (bits(w, 23, 22), bits(w, 15, 12));
            if size == 3 && opcode == 14 && u == 0 {
                rej!("PMULL of 64-bit elements (FEAT_PMULL)");
            }
            if size == 3 {
                rej!("three different (reserved size)");
            }
            if (opcode == 9 || opcode == 11 || opcode == 13) && (u != 0 || size == 0) {
                rej!("SQDMLAL/SQDMLSL/SQDMULL (reserved)");
            }
            if opcode == 14 {
                rej!("PMULL (only bytes)"); // the byte form is the class aes_pmull's
            }
            if opcode > 14 {
                rej!("three different (reserved opcode)");
            }
            i.a = opcode as u8;
            i.b = size as u8;
            i.c = q as u8;
            i.sf = u as u8;
            ok!(i, VDIFF);
        }
        if (w & 0x9f000400) == 0x0f000000 || (w & 0xdf000400) == 0x5f000000 {
            // integer instructions by element (the floating-point ones follow)
            let scalar = bits(w, 28, 28) == 1;
            let (size, l, m, h, opcode) = (bits(w, 23, 22), bits(w, 21, 21), bits(w, 20, 20), bits(w, 11, 11), bits(w, 15, 12));
            let fp = opcode == 1 || opcode == 5 || opcode == 9;
            if !fp {
                if size != 1 && size != 2 {
                    rej!("by element (reserved size)");
                }
                let idx = if size == 1 { (h << 2) | (l << 1) | m } else { (h << 1) | l };
                let (kernel, longform): (u32, bool) = match opcode {
                    0 | 4 => {
                        // MLA, MLS
                        if u == 0 {
                            rej!("by element (reserved)");
                        }
                        (18, false)
                    }
                    8 => {
                        // MUL
                        if u != 0 {
                            rej!("by element (reserved)");
                        }
                        (19, false)
                    }
                    12 | 13 => {
                        // SQDMULH, SQRDMULH
                        if u != 0 {
                            rej!("by element (reserved)");
                        }
                        (22, false)
                    }
                    2 => (8, true),   // SMLAL, UMLAL
                    6 => (10, true),  // SMLSL, UMLSL
                    10 => (12, true), // SMULL, UMULL
                    3 | 7 | 11 => {
                        // SQDMLAL (9), SQDMLSL (11), SQDMULL (13)
                        if u != 0 {
                            rej!("by element (reserved)");
                        }
                        (
                            if opcode == 3 {
                                9
                            } else if opcode == 7 {
                                11
                            } else {
                                13
                            },
                            true,
                        )
                    }
                    _ => rej!("by element (reserved opcode)"),
                };
                if scalar && kernel != 22 {
                    rej!("scalar by element (long form not implemented)");
                }
                i.a = kernel as u8;
                i.b = size as u8;
                i.c = if scalar { 0 } else { q as u8 };
                i.ra = scalar as u8;
                i.imm = idx as i64;
                // MLS is the subtracting form of kernel 18, SQRDMULH the rounding form of 22
                i.sf = if opcode == 4 || opcode == 13 {
                    1
                } else if longform {
                    u as u8
                } else {
                    0
                };
                i.rm = if size == 1 { bits(w, 19, 16) as u8 } else { bits(w, 20, 16) as u8 };
                if longform {
                    ok!(i, VELEML);
                }
                ok!(i, VELEM);
            }
        }
        if (w & 0xbfe0fc00) == 0x0e002c00 {
            // SMOV
            let imm5 = bits(w, 20, 16);
            if imm5 == 0 {
                rej!("SMOV (reserved)");
            }
            let esz = imm5.trailing_zeros();
            if esz > 2 || (esz == 2 && q == 0) {
                rej!("SMOV (reserved size)");
            }
            i.a = esz as u8;
            i.imm = (imm5 >> (esz + 1)) as i64;
            i.sf = q as u8;
            ok!(i, VSMOV);
        }
        if (w & 0xfffffc00) == 0x5ef1b800 {
            ok!(i, VADDPS); // ADDP Dd, Vn.2D
        }
        if (w & 0xffe0fc00) == 0x5e000400 {
            // DUP scalar (element)
            let imm5 = bits(w, 20, 16);
            if imm5 == 0 {
                rej!("DUP scalar (reserved)");
            }
            let esz = imm5.trailing_zeros();
            if esz > 3 {
                rej!("DUP scalar (reserved)");
            }
            i.a = esz as u8;
            i.imm = (imm5 >> (esz + 1)) as i64;
            ok!(i, VDUPS);
        }
        if (w & 0xffe08400) == 0x6e000400 {
            // INS (element)
            let imm5 = bits(w, 20, 16);
            if imm5 == 0 {
                rej!("INS element (reserved)");
            }
            let esz = imm5.trailing_zeros();
            if esz > 3 {
                rej!("INS element (reserved)");
            }
            i.a = esz as u8;
            i.imm = (imm5 >> (esz + 1)) as i64;
            i.imm2 = (bits(w, 14, 11) >> esz) as i64;
            ok!(i, VINSE);
        }
        if (w & 0xffe0fc00) == 0x4e001c00 {
            // INS (general)
            let imm5 = bits(w, 20, 16);
            if imm5 == 0 {
                rej!("INS general (reserved)");
            }
            let esz = imm5.trailing_zeros();
            if esz > 3 {
                rej!("INS general (reserved)");
            }
            i.a = esz as u8;
            i.imm = (imm5 >> (esz + 1)) as i64;
            ok!(i, VINSG);
        }
        if (w & 0xbfe0fc00) == 0x0e003c00 {
            // UMOV
            let imm5 = bits(w, 20, 16);
            if imm5 == 0 {
                rej!("UMOV (reserved)");
            }
            let esz = imm5.trailing_zeros();
            if esz > 3 || ((q != 0) != (esz == 3)) {
                rej!("UMOV (reserved size)");
            }
            i.a = esz as u8;
            i.imm = (imm5 >> (esz + 1)) as i64;
            i.sf = q as u8;
            ok!(i, VUMOV);
        }
        if (w & 0xbfe0fc00) == 0x0e000c00 {
            // DUP (general)
            let imm5 = bits(w, 20, 16);
            let esz = if imm5 != 0 { imm5.trailing_zeros() } else { 4 };
            if esz > 3 || (esz == 3 && q == 0) {
                rej!("DUP general (reserved)");
            }
            i.a = esz as u8;
            i.b = q as u8;
            ok!(i, VDUPG);
        }
        if (w & 0xbfe08400) == 0x0e000400 {
            // DUP (element)
            let imm5 = bits(w, 20, 16);
            if bits(w, 14, 11) != 0 || imm5 == 0 {
                rej!("DUP element/general (variant)");
            }
            let esz = imm5.trailing_zeros();
            if esz > 3 || (esz == 3 && q == 0) {
                rej!("DUP (reserved)");
            }
            i.a = esz as u8;
            i.b = q as u8;
            i.imm = (imm5 >> (esz + 1)) as i64;
            ok!(i, VDUPE);
        }
        if (w & 0xbfe08400) == 0x2e000000 {
            // EXT
            i.b = q as u8;
            i.imm = bits(w, 14, 11) as i64;
            if q == 0 && i.imm >= 8 {
                rej!("EXT (reserved)");
            }
            ok!(i, VEXT);
        }
    }
    if (w & 0xbf00f400) == 0x0f009000 || (w & 0xff00f400) == 0x5f009000 {
        // FMUL by element (vector / scalar), single and double
        let scalar = bits(w, 30, 30) == 1 && (w & 0xff000000) == 0x5f000000;
        let (sz, l, h) = (bits(w, 22, 22), bits(w, 21, 21), bits(w, 11, 11));
        if bits(w, 23, 23) == 0 {
            rej!("FMUL by element (half precision)");
        }
        if sz != 0 && l != 0 {
            rej!("FMUL by element (reserved L)");
        }
        if sz != 0 && !scalar && bits(w, 30, 30) == 0 {
            rej!("FMUL by element 2D (Q=0 reserved)");
        }
        i.a = scalar as u8;
        i.b = sz as u8;
        i.c = if scalar { 0 } else { bits(w, 30, 30) as u8 };
        i.imm = (if sz != 0 { h } else { (h << 1) | l }) as i64;
        ok!(i, VFMULE);
    }
    if (w & 0xffff0000) == 0 {
        rej!("UDF (permanently undefined)");
    }
    // As above: a gap of this decoder, which no word reaches.
    rej!("unclassified encoding")
}
