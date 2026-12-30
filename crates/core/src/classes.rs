// Instruction classes. A class is one file in classes/ that decodes and executes a set of instructions, and one line in the list below.
// The line gives the class its operation (an Op value, the name a stop message shows) and names its module, which must hold:
//   pub const REPORTS: &[Feat]   the features the class completes: every form implemented and compared with hardware (features.rs). Empty until then.
//   pub const ENDS_BLOCK: bool   an instruction of the class can fault, so it ends a block of ARMU_RUN_BLOCK_EVENTS
//   pub const TOP: u32           top(&[..]) of the values that bits 28:24 take in the words of the class. A word with another value is not shown to the
//                                class, so most words meet no class at all; the exhaustive test of the decoder fails on a value that is missing.
//   pub fn decode(w: u32, pc: u64) -> Option<Result<Insn, &'static str>>
//                                None: not a word of the class. Err: a word of the class that is reserved, with its name. Ok: the Insn, with op = the class's Op
//                                and the kind of instruction in the fields a, b, c, imm and imm2.
//   pub fn exec(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow
//                                #[inline(always)]: the body becomes one arm of the run loop's match. Safe code that cannot panic: the crate denies
//                                unsafe, and a panicking path fails the link. Registers go through the accessors of state.rs, which mask the number;
//                                index nothing else without `get`. Memory goes through m (vmem.rs), by value: ld and st for one integer, rdn and wrn
//                                for up to 16 bytes, probe for an address that is only checked, atom for the exclusive and atomic instructions (load,
//                                store, cas, rmw on the Atom, then m.wrote after a store). A failed access has set m.cx.fault: return Flow::MemFault
//                                at once, and access memory before any register is written. m.cx holds the exclusive monitor and the run flags.
// The classes decode before the rest of the decoder, in list order among those whose TOP has the word, and only words the encoding table has in
// scope reach them.
// The list fixes Op numbers and decoder priority. Append new classes to the marked block for their family.
macro_rules! classes {
    ($m:ident $($args:tt)*) => {
        $m! {
            $($args)*
            AESPMULL aes_pmull,
            LSE lse,
            BF16_FCMA bf16_fcma,
            FRINT frint,

            // Integer and memory
            RCPC rcpc,
            CACHE_WAIT cache_wait,
            LOR_XS_CLRBHB lor_xs_clrbhb,

            SHA sha1_sha256,
            SHA512_SHA3 sha512_sha3,
            FRCVT fp_round_convert,
            VEC_FP_UNARY vec_fp_unary,
            FP_MINMAX fp_minmax,
            VEC_FP_COMPARE vec_fp_compare,
            SAT_DOT sat_dot,
            VEC_FP_CONVERT vec_fp_convert,
            INT_MISC int_misc,
            VFPARITH vec_fp_arith,

            // Scalar floating point
            HALF_SCALAR half_scalar,
            HALF_CONVERT half_convert,

            // SIMD
            HALF_VEC_MISC half_vec_misc,
            HALF_VEC_ARITH half_vec_arith,
        }
    };
}

use crate::decode::{Insn, Op};
use crate::features::Feat;
#[cfg(any(feature = "aarch32", target_arch = "wasm32"))]
use crate::state::{CpuState, Flow};
#[cfg(any(feature = "aarch32", target_arch = "wasm32"))]
use crate::vmem::Mem;

// The set of the values of bits 28:24 in list, one bit each: the TOP of a class.
pub const fn top(list: &[u32]) -> u32 {
    let mut set = 0;
    let mut rest = list;
    while let Some((&word, tail)) = rest.split_first() {
        set |= 1 << (word & 31);
        rest = tail;
    }
    set
}

macro_rules! define {
    ($($op:ident $module:ident,)*) => {
        $(pub mod $module;)*

        // Every TOP together: a word outside it, which is most of integer code, leaves after one test.
        const ANY_TOP: u32 = 0 $(| $module::TOP)*;

        pub fn decode(w: u32, pc: u64) -> Option<Result<Insn, &'static str>> {
            let top = 1u32 << ((w >> 24) & 31);
            if ANY_TOP & top == 0 {
                return None;
            }
            $(if $module::TOP & top != 0 {
                if let Some(r) = $module::decode(w, pc) {
                    return Some(r);
                }
            })*
            None
        }

        // Shared NEON forms also reach this match from AArch32. Keep the large
        // handlers out of both copies of the wasm32 interpreter loop.
        #[cfg(any(feature = "aarch32", target_arch = "wasm32"))]
        #[cfg_attr(target_arch = "wasm32", inline(never))]
        #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
        pub fn exec(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
            match i.op {
                $(Op::$op => $module::exec(i, st, m),)*
                _ => Flow::Undefined,
            }
        }

        pub fn ends_block(op: Op) -> bool {
            match op {
                $(Op::$op => $module::ENDS_BLOCK,)*
                _ => false,
            }
        }

        pub fn reports(f: Feat) -> bool {
            false $(|| $module::REPORTS.contains(&f))*
        }
    };
}
classes!(define);
