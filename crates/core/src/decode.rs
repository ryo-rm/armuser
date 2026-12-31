#![forbid(unsafe_code)]

// The decoder: one instruction word to one Insn, or the name of the form it rejects.
use crate::classes;
use crate::generated::a64_encodings::{ENCODINGS, MID, START};

// The interpreter specializes hot immediate forms at decode time. The emitter uses the same operands for the whole group.
#[cfg(feature = "jit")]
macro_rules! add_immediate_ops {
    () => {
        Op::ADDI | Op::ADD_IMM_X | Op::SUB_IMM_X | Op::CMP_IMM
    };
}
#[cfg(feature = "jit")]
macro_rules! logical_immediate_ops {
    () => {
        Op::LOGI | Op::ORR_IMM | Op::AND_IMM | Op::EOR_IMM | Op::ANDS_IMM
    };
}

macro_rules! ldst_offset_ops {
    () => {
        Op::LDRB_OFF | Op::LDRH_OFF | Op::LDRW_OFF | Op::LDRX_OFF | Op::STRB_OFF | Op::STRH_OFF | Op::STRW_OFF | Op::STRX_OFF
    };
}

macro_rules! ops {
    ([$($class:ident $module:ident,)*] $($v:ident $name:literal,)*) => {
        // NONE and BAD must stay the two smallest values: the run loop tests `op <= BAD` once per instruction.
        // NONE is the empty cursor (no decoded page), BAD an undecodable word. The operations of the classes (classes.rs) follow the others.
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        #[allow(non_camel_case_types)] // The tags use instruction mnemonics.
        #[repr(u16)]
        pub enum Op {
            $($v,)* $($class,)*
            LDRB_OFF, LDRH_OFF, LDRW_OFF, LDRX_OFF, STRB_OFF, STRH_OFF, STRW_OFF, STRX_OFF,
            LDRX_POST,
            // Measured performance exception: separate tags fold constant operands and avoid a second dispatch.
            ADD_IMM_X, SUB_IMM_X, CMP_IMM, ORR_IMM, STRX_POST, LDRX_PRE, AND_IMM, EOR_IMM, ANDS_IMM,
        }
        impl Op {
            // The name a stop message gives the operation.
            pub fn name(self) -> &'static str {
                match self {
                    $(Op::$v => $name,)*
                    $(Op::$class => stringify!($class),)*
                    ldst_offset_ops!() | Op::LDRX_POST | Op::STRX_POST | Op::LDRX_PRE => "LDST",
                    Op::ADD_IMM_X | Op::SUB_IMM_X | Op::CMP_IMM => "ADDI",
                    Op::ORR_IMM | Op::AND_IMM | Op::EOR_IMM | Op::ANDS_IMM => "LOGI",
                }
            }
        }
    };
}
// The tag order is part of the stored record. Append forms to the marked block for their family.
macro_rules! all_ops {
    ($($classes:tt)*) => {
        ops! {
            [$($classes)*]
            NONE "NONE", BAD "BAD",

            // Integer, branch, system and memory
            MOVI "MOVI", MOVK "MOVK", ADDI "ADDI", LOGI "LOGI", BFM "BFM", EXTR "EXTR", ADDR "ADDR", ADDX "ADDX", LOGR "LOGR", CCMP "CCMP", CSEL "CSEL",
            MADD "MADD", MULH "MULH", DIV "DIV", SHV "SHV", REV "REV",
            B "B", BL "BL", BR "BR", BLR "BLR", RET "RET", BCOND "BCOND", CBZ "CBZ", TBZ "TBZ", NOP "NOP",
            LDST "LDST", LDSTP "LDSTP", LDLIT "LDLIT",

            // Advanced SIMD load/store structures: multiple (a = registers, b = log2 element size, c = Q, sf = load, ra = interleaved), single and replicate (a = elements)
            VLDST "VLDST", VLDSTS "VLDSTS",

            // Scalar floating point
            FMOVR "FMOVR", FMOVI "FMOVI", FMOV_FG "FMOV_FG", FMOV_GF "FMOV_GF", FARITH "FARITH", FUN "FUN", FCMP "FCMP", FCCMP "FCCMP", FCSEL "FCSEL", FMADD "FMADD",
            SCVTF "SCVTF", FCVTZ "FCVTZ",

            // SIMD arithmetic and moves
            VMOVI "VMOVI", VDUPE "VDUPE", VEXT "VEXT", VSHIFT "VSHIFT", V3S "V3S", V2M "V2M", VPERM "VPERM", VACROSS "VACROSS", VTBL "VTBL", VDIFF "VDIFF",
            VELEM "VELEM", VELEML "VELEML", VSMOV "VSMOV", VADDPS "VADDPS", VBIT "VBIT", VFCMLT0 "VFCMLT0",
            VFSUB "VFSUB",
            VBIN "VBIN", VFMUL "VFMUL", VDUPS "VDUPS", VINSE "VINSE", VINSG "VINSG", VUMOV "VUMOV", VLOGI "VLOGI",

            // Existing tags in stored order
            ADC "ADC",
            VDUPG "VDUPG",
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

impl Insn {
    #[inline]
    pub(crate) fn fields(word: u32) -> Self {
        use crate::bits::byte;
        Self { rd: byte(word, 0, 5), rn: byte(word, 5, 5), rm: byte(word, 16, 5), sf: byte(word, 31, 1), ..EMPTY }
    }
}

pub use crate::bits::{ones, ror_w};

// The class of a word in the A64 encoding table generated from the Arm AARCHMRS open JSON (tools/gen_a64_encodings.ts):
// 0 allocated in scope, -1 unallocated (no A64 leaf matches), -2 matches only a leaf of a feature outside the list of features.rs. The table fixes the
// should-be-zero and should-be-one bits of a leaf as it fixes its other bits, so -1 also holds an allocated word with such a bit off its value
// (CONSTRAINED UNPREDICTABLE, where UNDEFINED is permitted): the reject text says both.
fn spec_class(w: u32) -> i32 {
    use crate::bits::{field, index};
    let b = index(field(w, 25, 4));
    let at = |table: &[u32], n| index(table.get(n).copied().unwrap_or_default());
    let (s, m, e) = (at(&START, b), at(&MID, b), at(&START, b + 1));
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
    checked::<false>(w, pc)
}

// Inlining the family decoders avoids copying the returned Insn on wasm32. ADD, LDR and vector ADD decode took 0.73x, 0.85x and 0.88x.
#[cfg_attr(target_arch = "wasm32", inline(always))]
fn checked<const SPECIALIZE: bool>(w: u32, pc: u64) -> Result<Insn, &'static str> {
    match spec_class(w) {
        0 => {}
        -2 => rej!("outside the feature list of the core"),
        _ => rej!("unallocated, or a should-be-zero/one field off its value (Arm AARCHMRS JSON)"),
    }
    if let Some(r) = classes::decode(w, pc) {
        return r;
    }
    decode_rest::<SPECIALIZE>(w, pc)
}

// decode for an engine that leaves out the features of the set off (features.rs): a word that needs one of them is rejected with a text that names the
// feature. The decoder itself is the same for every engine, and an engine with every feature (off = 0) pays one test per word decoded.
pub fn decode_for(w: u32, pc: u64, off: u64) -> Result<Insn, &'static str> {
    if off != 0 {
        if let Some(text) = crate::features::disabled(w, off) {
            return Err(text);
        }
    }
    let mut i = checked::<true>(w, pc)?;
    if i.op == Op::LDST {
        i.op = crate::mem_ops::dispatch(&i);
    }
    Ok(i)
}

// The decoder of everything the classes leave. On its own it also knows some words a class takes first; decode_exhaustive.rs lists them.
#[cfg_attr(target_arch = "wasm32", inline(always))]
pub(crate) fn decode_rest<const SPECIALIZE: bool>(w: u32, pc: u64) -> Result<Insn, &'static str> {
    match crate::bits::field(w, 25, 4) {
        0x8 | 0x9 => crate::int::decode_immediate::<SPECIALIZE>(w, pc),
        0x5 | 0xd => crate::int::decode_register(w),
        0xa | 0xb => crate::branch::decode(w, pc),
        0x6 if w & 0xa000_0000 == 0 => crate::simd::decode_structure(w),
        0x4 | 0x6 | 0xc | 0xe => crate::mem_ops::decode(w, pc),
        0xf if !crate::bits::bit(w, 30) => crate::fp::decode(w),
        0x7 | 0xf => crate::simd::decode(w),
        _ if w & 0xffff_0000 == 0 => rej!("UDF (permanently undefined)"),
        _ => rej!("unclassified encoding"),
    }
}
