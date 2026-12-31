#![forbid(unsafe_code)]

// The architecture features of the core, in one table: the scope of the decoder (tools/gen_a64_encodings.ts reads the names: an instruction of a feature that is
// not here stops as outside the feature list), the ID register fields a guest mrs reads (sys.rs), the Linux hwcap bits (armu_engine_hwcaps, which the Linux layer
// puts in AT_HWCAP and AT_HWCAP2) and the identifiers an embedder selects features by (armu_config.features, cpu.h).
//
// A feature is complete when a class of crate::classes names it in REPORTS: every instruction form of the feature is implemented and has been compared with
// hardware. Only then can an engine report it. Until then its instructions stop with the name of their form, and a guest that asks first never runs them.
// FEAT_FP and FEAT_AdvSIMD are reported always: AArch64 Linux user space has no ABI without them, so their unimplemented forms stop by name instead.
//
// ID register fields are cumulative (a value means everything a smaller value means), so a feature is reported only together with the features that have a
// smaller value in the same field: FEAT_PMULL (AES = 2) needs FEAT_AES (AES = 1). The core reports a feature only when those are complete too, and an engine
// may select it only together with them (requires).
//
// A set of features is a u64 with one bit per feature: the bit column of the table. A bit belongs to its feature for good: a new feature takes the next free
// bit wherever its line goes, and a bit is never reused, so the table may be reordered and a set stored by an old caller keeps its meaning.
use crate::bits::{field, index};
use crate::classes;
use crate::generated::a64_encodings::{FEATURE_ENCODINGS, FEATURE_ENCODINGS_START};

// The ID registers that hold a field of the table, and their (CRm, op2) in the ID space (op0 = 3, op1 = 0, CRn = 0).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum IdReg {
    Pfr0,
    Isar0,
    Isar1,
    Isar2,
    Mmfr1,
}
impl IdReg {
    pub fn of(crm: u32, op2: u32) -> Option<IdReg> {
        match (crm, op2) {
            (4, 0) => Some(IdReg::Pfr0),
            (6, 0) => Some(IdReg::Isar0),
            (6, 1) => Some(IdReg::Isar1),
            (6, 2) => Some(IdReg::Isar2),
            (7, 1) => Some(IdReg::Mmfr1),
            _ => None,
        }
    }
}

pub struct Feature {
    pub name: &'static str,                   // the Arm name, NUL-terminated for C
    pub bit: u32,                             // the feature's bit in a set
    pub off: &'static str,                    // the text of the fault its instructions give in an engine without it, NUL-terminated
    pub base: bool,                           // reported whatever the classes say, and part of every set
    pub fields: &'static [(IdReg, u32, u64)], // (register, least significant bit of the 4-bit field, value)
    pub hwcap: u64,                           // AT_HWCAP bits (arch/arm64/include/uapi/asm/hwcap.h values)
    pub hwcap2: u64,                          // AT_HWCAP2 bits
    pub need: Ver,                            // the level that makes it mandatory for an implementation with FP and AdvSIMD, or Never
}

// A level of the Arm architecture where a feature becomes allowed or mandatory. v8.n is implied by v9.(n-5) (the Arm feature description states it:
// v9.0 implies v8.5, v9.1 v8.6 and so on), so a v9 level holds the features of its v8 level and those that v9 itself makes mandatory.
#[derive(Clone, Copy)]
pub enum Ver {
    V8(u8),
    V9(u8),
    Never,
}
pub const fn v8(n: u8) -> Ver {
    Ver::V8(n)
}
pub const fn v9(n: u8) -> Ver {
    Ver::V9(n)
}
pub const fn never(_: u8) -> Ver {
    Ver::Never
}

macro_rules! features {
    ($($id:ident $bit:literal $name:literal $base:literal [$(($reg:ident, $lsb:literal, $val:literal)),*] $hwcap:expr, $hwcap2:expr, $nv:ident $nn:literal;)*) => {
        // A feature of the table, as a class names it in REPORTS.
        #[derive(Clone, Copy, PartialEq, Eq)]
        pub enum Feat { $($id,)* }
        pub static FEATURES: &[Feature] = &[$(Feature { name: concat!($name, "\0"), bit: $bit, off: concat!($name, " is disabled for this engine\0"), base: $base, fields: &[$((IdReg::$reg, $lsb, $val)),*], hwcap: $hwcap, hwcap2: $hwcap2, need: $nv($nn) },)*];
        const IDS: &[Feat] = &[$(Feat::$id,)*];
        impl Feat {
            // The feature's bit in a set.
            pub const fn id(self) -> u64 {
                match self { $(Feat::$id => 1u64 << $bit,)* }
            }
        }
        // No two features share a bit, and every bit fits the set below bit 63, which AotHeader::features keeps for ARMU_AOT_RELAXED_MADD (jit/key.rs).
        const _: () = {
            let mut rows = IDS;
            let mut seen = 0u64;
            while let [id, rest @ ..] = rows {
                let mask = id.id();
                assert!(mask < 1 << 63 && seen & mask == 0);
                seen |= mask;
                rows = rest;
            }
        };
    };
}
// id, bit in a set, Arm name, base, ID register fields, AT_HWCAP bits, AT_HWCAP2 bits (the values of the Linux arm64 uapi, asm/hwcap.h), the level that
// makes it mandatory (Arm's feature descriptions, Features.json of tests/e2e/inputs.cmake; packages/core/test/levels.test.ts compares it with the file). A feature mandatory only together with another optional feature is Never for an implementation of that level alone: FEAT_DotProd is
// mandatory from v8.4 with AdvSIMD (always here), FEAT_FHM from v8.4 only with FEAT_FP16, which v8.4 makes impossible without FEAT_FHM, so a v8 level has
// neither unless the caller adds both; v9.0 makes FEAT_FP16 and FEAT_FHM mandatory.
features! {
    FP      0  "FEAT_FP"      true  [(Pfr0, 16, 0)]                 1 << 0, 0, v8 0;
    AdvSIMD 1  "FEAT_AdvSIMD" true  [(Pfr0, 20, 0)]                 1 << 1, 0, v8 0;
    LSE     2  "FEAT_LSE"     false [(Isar0, 20, 2)]                1 << 8, 0, v8 1;
    CRC32   3  "FEAT_CRC32"   false [(Isar0, 16, 1)]                1 << 7, 0, v8 1;
    AES     4  "FEAT_AES"     false [(Isar0, 4, 1)]                 1 << 3, 0, never 0;
    PMULL   5  "FEAT_PMULL"   false [(Isar0, 4, 2)]                 1 << 4, 0, never 0;
    SHA1    6  "FEAT_SHA1"    false [(Isar0, 8, 1)]                 1 << 5, 0, never 0;
    SHA256  7  "FEAT_SHA256"  false [(Isar0, 12, 1)]                1 << 6, 0, never 0;
    SHA512  8  "FEAT_SHA512"  false [(Isar0, 12, 2)]                1 << 21, 0, never 0;
    SHA3    9  "FEAT_SHA3"    false [(Isar0, 32, 1)]                1 << 17, 0, never 0;
    RDM     10 "FEAT_RDM"     false [(Isar0, 28, 1)]                1 << 12, 0, v8 1;
    DotProd 11 "FEAT_DotProd" false [(Isar0, 44, 1)]                1 << 20, 0, v8 4;
    FP16    12 "FEAT_FP16"    false [(Pfr0, 16, 1), (Pfr0, 20, 1)]  1 << 9 | 1 << 10, 0, v9 0;
    FHM     13 "FEAT_FHM"     false [(Isar0, 48, 1)]                1 << 23, 0, v9 0;
    JSCVT   14 "FEAT_JSCVT"   false [(Isar1, 12, 1)]                1 << 13, 0, v8 3;
    FCMA    15 "FEAT_FCMA"    false [(Isar1, 16, 1)]                1 << 14, 0, v8 3;
    LRCPC   16 "FEAT_LRCPC"   false [(Isar1, 20, 1)]                1 << 15, 0, v8 3;
    LRCPC2  17 "FEAT_LRCPC2"  false [(Isar1, 20, 2)]                1 << 26, 0, v8 4;
    FlagM   18 "FEAT_FlagM"   false [(Isar0, 52, 1)]                1 << 27, 0, v8 4;
    FlagM2  19 "FEAT_FlagM2"  false [(Isar0, 52, 2)]                0, 1 << 7, v8 5;
    FRINTTS 20 "FEAT_FRINTTS" false [(Isar1, 32, 1)]                0, 1 << 8, v8 5;
    BF16    21 "FEAT_BF16"    false [(Isar1, 44, 1)]                0, 1 << 14, v8 6;
    I8MM    22 "FEAT_I8MM"    false [(Isar1, 52, 1)]                0, 1 << 13, v8 6;
    DIT     23 "FEAT_DIT"     false [(Pfr0, 48, 1)]                 1 << 24, 0, v8 4;
    SB      24 "FEAT_SB"      false [(Isar1, 36, 1)]                1 << 29, 0, v8 5;
    DPB     25 "FEAT_DPB"     false [(Isar1, 0, 1)]                 1 << 16, 0, v8 2;
    DPB2    26 "FEAT_DPB2"    false [(Isar1, 0, 2)]                 0, 1 << 0, v8 5;
    // The core is not limited by the release the Linux layer reports in uname: WFxT is newer than it, and the core stays independent of the operating system.
    WFxT    27 "FEAT_WFxT"    false [(Isar2, 0, 2)]                 0, 1 << 31, v8 7;
    // The three that follow have no AT_HWCAP bit: Linux does not publish them, and the ID register field is the guest's only way to ask.
    LOR     28 "FEAT_LOR"     false [(Mmfr1, 16, 1)]                0, 0, v8 1;
    XS      29 "FEAT_XS"      false [(Isar1, 56, 1)]                0, 0, v8 7;
    CLRBHB  30 "FEAT_CLRBHB"  false [(Isar2, 28, 1)]                0, 0, v8 9;
}

fn complete(k: usize) -> bool {
    match (FEATURES.get(k), IDS.get(k)) {
        (Some(f), Some(&id)) => f.base || classes::reports(id),
        _ => false,
    }
}

// The features with a smaller value in an ID register field of feature k, as a set: what k cannot be reported without.
pub fn requires(k: usize) -> u64 {
    let Some(f) = FEATURES.get(k) else { return 0 };
    let mut set = 0;
    for g in FEATURES {
        if f.fields.iter().any(|&(reg, lsb, val)| g.fields.iter().any(|&(r, l, v)| r == reg && l == lsb && v < val)) {
            set |= 1 << g.bit;
        }
    }
    set
}

// Whether the core reports feature k of the table: it is complete, and so is everything it requires.
fn reported(k: usize) -> bool {
    if !complete(k) {
        return false;
    }
    let need = requires(k); // once, not for every feature of the walk below: an engine is made with a walk of the table for each feature
    FEATURES.iter().enumerate().all(|(j, g)| need & (1 << g.bit) == 0 || complete(j))
}

// The set of every feature the core reports: what an engine has when its configuration names none.
pub fn all() -> u64 {
    let mut set = 0;
    for (k, f) in FEATURES.iter().enumerate() {
        if reported(k) {
            set |= 1 << f.bit;
        }
    }
    set
}

// The set of the features no engine is without.
pub fn floor() -> u64 {
    FEATURES.iter().filter(|f| f.base).fold(0, |set, f| set | 1 << f.bit)
}

// The set of an engine for the words of armu_config.features. Err(true): the set names a feature the core does not report (or a bit of no
// feature). Err(false): it leaves out a base feature, or a feature that one of its features requires.
macro_rules! select_from {
    ($config:ident, $table:expr, $available:expr, $base:expr, $requires:expr) => {{
        if $config & !$available != 0 {
            return Err(true);
        }
        let closed = $table.iter().enumerate().all(|(k, f)| $config & (1 << f.bit) == 0 || $requires(k) & !$config == 0);
        if $config & $base != $base || !closed {
            return Err(false);
        }
        Ok($config)
    }};
}
#[cfg(feature = "aarch32")]
pub(super) use select_from;

pub fn select(config: u64) -> Result<u64, bool> {
    select_from!(config, FEATURES, all(), floor(), requires)
}

// The fields of one ID register that the features of the set give it.
pub fn id_fields(reg: IdReg, set: u64) -> u64 {
    let mut out = 0u64;
    for f in FEATURES {
        if set & (1 << f.bit) == 0 {
            continue;
        }
        for &(r, lsb, val) in f.fields {
            if r == reg && (out >> lsb) & 15 < val {
                out = (out & !(15 << lsb)) | (val << lsb);
            }
        }
    }
    out
}

// (AT_HWCAP, AT_HWCAP2) bits of the features of the set.
macro_rules! hwcaps_from {
    ($set:ident, $table:expr) => {{
        let (mut h, mut h2) = (0u64, 0u64);
        for f in $table {
            if $set & (1 << f.bit) != 0 {
                h |= f.hwcap;
                h2 |= f.hwcap2;
            }
        }
        (h, h2)
    }};
}
#[cfg(feature = "aarch32")]
pub(super) use hwcaps_from;

pub fn hwcaps(set: u64) -> (u64, u64) {
    hwcaps_from!(set, FEATURES)
}

// The features, as a set, that the word w needs beyond ARMv8.0 with FP and AdvSIMD: the table tools/gen_a64_encodings.ts derives from the Arm JSON by taking each
// feature out of the scope in turn. A word of several features needs all of them.
pub fn needs(w: u32) -> u64 {
    let b = index(field(w, 25, 4));
    let at = |i: usize| index(FEATURE_ENCODINGS_START.get(i).copied().unwrap_or_default());
    let (s, e) = (at(b), at(b + 1));
    let table = FEATURE_ENCODINGS.get(s..e).unwrap_or(&[]);
    table.iter().chain(EXTRA).filter(|&&(mask, value, _)| w & mask == value).fold(0, |set, &(_, _, f)| set | f.id())
}
// The words of the features that the Arm JSON marks in no encoding condition (the generated table names them in its header), from the instruction
// descriptions: PMULL and PMULL2 of doublewords (the form of bytes is FEAT_AdvSIMD), the three ways to PSTATE.DIT (msr DIT, #imm; mrs and msr of DIT), and DC CVAP
// and DC CVADP (aliases of SYS, which the JSON marks with no feature). CLRBHB has no row: it is a HINT, a NOP on a CPU without the feature.
static EXTRA: &[(u32, u32, Feat)] = &[
    // Fixed-point SCVTF/UCVTF and FCVTZS/FCVTZU select half precision with immh = 0001.
    (0x9ff0_fc00, 0x0f10_e400, Feat::FP16),
    (0x9ff0_fc00, 0x0f10_fc00, Feat::FP16),
    (0xdff0_fc00, 0x5f10_e400, Feat::FP16),
    (0xdff0_fc00, 0x5f10_fc00, Feat::FP16),
    (0xbfe0_fc00, 0x0ee0_e000, Feat::PMULL),
    (0xffff_f0ff, 0xd503_405f, Feat::DIT),
    (0xffdf_ffe0, 0xd51b_42a0, Feat::DIT),
    (0xffff_ffe0, 0xd50b_7c20, Feat::DPB),
    (0xffff_ffe0, 0xd50b_7d20, Feat::DPB2),
];

// The fault text for the word w in an engine that leaves out the features of the set off, or None when the word needs none of them.
pub fn disabled(w: u32, off: u64) -> Option<&'static str> {
    let missing = needs(w) & off;
    // Skipping the name lookup for an enabled word took 0.95x on native and 0.96x on wasm32 with selected features.
    if missing == 0 {
        return None;
    }
    FEATURES.iter().find(|f| missing & (1 << f.bit) != 0).map(|f| f.off)
}

// A word that needs feature k and that the decoder accepts, for the tests: the fixed bits of a row of the table, with one of a few fillings of the size
// field and Q (a row may hold words that the instruction reserves by the value of a field). None for a feature no word needs (the base).
#[cfg(armuser_test_entries)]
pub fn sample_word(k: usize) -> Option<u32> {
    let id = IDS.get(k)?.id();
    let rows = FEATURE_ENCODINGS.iter().chain(EXTRA).filter(|&&(_, _, f)| f.id() == id);
    let fill = [0u32, 1 << 22, 1 << 23, 3 << 22, 1 << 30, 1 << 30 | 1 << 22, 1 << 30 | 1 << 23, 1 << 30 | 3 << 22];
    rows.flat_map(|&(mask, value, _)| fill.iter().map(move |&bits| value | (bits & !mask))).find(|&w| crate::decode::decode(w, 0).is_ok())
}

// ---- levels of the architecture (cpu.h) ----

pub struct Level {
    pub name: &'static str, // NUL-terminated for C
    v8: u8,
    v9: Option<u8>,
}
// The levels an embedder can name. v9.n implies v8.(n + 5) up to v9.4 (v8.9), which v9.5 keeps.
pub static LEVELS: &[Level] = &[
    Level { name: "v8.0\0", v8: 0, v9: None },
    Level { name: "v8.1\0", v8: 1, v9: None },
    Level { name: "v8.2\0", v8: 2, v9: None },
    Level { name: "v8.3\0", v8: 3, v9: None },
    Level { name: "v8.4\0", v8: 4, v9: None },
    Level { name: "v8.5\0", v8: 5, v9: None },
    Level { name: "v8.6\0", v8: 6, v9: None },
    Level { name: "v8.7\0", v8: 7, v9: None },
    Level { name: "v8.8\0", v8: 8, v9: None },
    Level { name: "v8.9\0", v8: 9, v9: None },
    Level { name: "v9.0\0", v8: 5, v9: Some(0) },
    Level { name: "v9.1\0", v8: 6, v9: Some(1) },
    Level { name: "v9.2\0", v8: 7, v9: Some(2) },
    Level { name: "v9.3\0", v8: 8, v9: Some(3) },
    Level { name: "v9.4\0", v8: 9, v9: Some(4) },
    Level { name: "v9.5\0", v8: 9, v9: Some(5) },
];

impl Level {
    // Whether a feature that becomes mandatory at v is mandatory at this level.
    fn requires(&self, v: Ver) -> bool {
        match v {
            Ver::V8(n) => self.v8 >= n,
            Ver::V9(n) => self.v9.is_some_and(|m| m >= n),
            Ver::Never => false,
        }
    }
}

// The features that a level makes mandatory, EL0-visible (an instruction, a hwcap, an ID register field or a bit of a register that EL0 reads) and not in
// the table: the core does not implement them, and a level that requires one reports it by name. EL0 visibility is judged from Features.json;
// packages/core/test/levels.test.ts compares the level of each name with that file. A feature that only EL1 and above can see (FEAT_PAN, FEAT_VHE, FEAT_UAO,
// FEAT_RAS, FEAT_NMI, the debug and trace features and the like) is not here, and neither are the speculation reports FEAT_CSV2 and FEAT_CSV3: they
// describe the CPU, and no EL0 instruction or register depends on them. A feature mandatory only with an optional feature (FEAT_SVE, FEAT_SME,
// FEAT_MTE) is not here either. Sorted by level.
static ABSENT: &[(&str, Ver)] = &[
    ("FEAT_PAuth\0", v8(3)),    // pointer authentication instructions
    ("FEAT_LSE2\0", v8(4)),     // unaligned atomics and single-copy atomicity of 16 bytes
    ("FEAT_BTI\0", v8(5)),      // BTI and the guarded pages
    ("FEAT_SPECRES\0", v8(5)),  // CFP, DVP and CPP RCTX
    ("FEAT_PAuth2\0", v8(6)),   // the pointer authentication code of v8.6
    ("FEAT_ECV\0", v8(6)),      // CNTVCTSS_EL0 and CNTPCTSS_EL0
    ("FEAT_AFP\0", v8(7)),      // FPCR.AH, NEP and FIZ
    ("FEAT_HBC\0", v8(8)),      // BC.cond
    ("FEAT_MOPS\0", v8(8)),     // CPY* and SET*
    ("FEAT_CSSC\0", v8(9)),     // ABS, CNT, CTZ, SMAX, SMIN, UMAX and UMIN
    ("FEAT_SPECRES2\0", v8(9)), // COSP RCTX
    ("FEAT_CPA\0", v9(5)),      // ADDPT, SUBPT and the like
    ("FEAT_LUT\0", v9(5)),      // LUTI2 and LUTI4
    ("FEAT_FAMINMAX\0", v9(5)), // FAMAX and FAMIN
];

// The set of a level: the features of the base, and those of the table that the level makes mandatory and that the core reports. The caller adds the
// optional features (the cryptographic ones, FEAT_FP16 below v9.0, FEAT_SHA512 and so on): CPUs of one level differ in them.
pub fn level_set(l: &Level) -> u64 {
    let mut set = floor();
    for (k, f) in FEATURES.iter().enumerate() {
        if l.requires(f.need) && reported(k) {
            set |= 1 << f.bit;
        }
    }
    set
}

// The i-th feature that the level makes mandatory and that no engine of this core has: a feature of the table that the core does not report, then those of ABSENT.
pub fn level_missing(l: &Level, i: usize) -> Option<&'static str> {
    let table = FEATURES.iter().enumerate().filter(|&(k, f)| l.requires(f.need) && !reported(k)).map(|(_, f)| f.name);
    table.chain(ABSENT.iter().filter(|&&(_, v)| l.requires(v)).map(|&(name, _)| name)).nth(i)
}
