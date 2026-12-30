#![forbid(unsafe_code)]

use crate::classes;
use crate::decode::Op;

// Instructions that end a block for ARMU_RUN_BLOCK_EVENTS: branches and everything that can fault (memory accesses, system instructions, undecodable words).
pub(crate) fn ends_block(op: Op) -> bool {
    matches!(
        op,
        Op::NONE
            | Op::BAD
            | Op::B
            | Op::BL
            | Op::BR
            | Op::BLR
            | Op::RET
            | Op::BCOND
            | Op::CBZ
            | Op::TBZ
            | Op::LDST
            | Op::LDRX_POST
            | Op::LDRX_PRE
            | Op::STRX_POST
            | ldst_offset_ops!()
            | Op::LDSTP
            | Op::LDLIT
            | Op::VLDST
            | Op::VLDSTS
            | Op::EXCL
            | Op::EXCLP
            | Op::DCCVAU
            | Op::ICIVAU
            | Op::SVC
            | Op::BRK
    ) || classes::ends_block(op)
}

macro_rules! a64_arms {
    ($op:ident, $ins:ident, $st:ident, $m:ident, $pc:ident, $next:ident) => {{
        classes!(a64_arms [$op, $ins, $st, $m, $pc, $next])
    }};
    ([$op:ident, $ins:ident, $st:ident, $m:ident, $pc:ident, $next:ident] $($class:ident $module:ident,)*) => {{
        use crate::{branch, classes, fp, int, mem_ops, simd, simd_int, sys};
        match $op {
            Op::NONE | Op::BAD => Flow::Undefined,
            // sys.rs
            Op::NOP => fast!(sys::nop()),
            Op::FENCE => fast!(sys::fence_op()),
            Op::CLREX => fast!(access!(sys::clrex($m))),
            Op::DCCVAU => fast!(access!(sys::dccvau($ins, $st, $m))),
            Op::ICIVAU => fast!(access!(sys::icivau($ins, $st, $m))),
            Op::SVC => Flow::Syscall,
            Op::BRK => Flow::Brk,
            // branch.rs
            Op::BCOND => fast!(branch::Relative::of($ins, branch::Form::Flags).execute($st, $next)),
            Op::B | Op::BL => fast!(branch::direct($ins, $st, $pc, $next)),
            Op::CBZ => fast!(branch::Relative::of($ins, branch::Form::Compare).execute($st, $next)),
            Op::TBZ => fast!(branch::Relative::of($ins, branch::Form::Test).execute($st, $next)),
            Op::BR | Op::BLR | Op::RET => fast!(branch::Register::of($ins).execute($st, $pc, $next)),
            // int.rs
            Op::ADC => fast!(int::arith::carry($ins, $st)),
            Op::BITS => fast!(int::unary::bits($ins, $st)),
            Op::MOVI => fast!(int::moves::replace($ins, $st)),
            Op::MOVK => fast!(int::moves::insert($ins, $st)),
            Op::ADD_IMM_X => fast!(int::arith::update($ins, $st, int::arith::Arith::Add)),
            Op::SUB_IMM_X => fast!(int::arith::update($ins, $st, int::arith::Arith::Sub)),
            Op::CMP_IMM => fast!(int::arith::compare($ins, $st)),
            Op::AND_IMM => fast!(int::logical::specialized($ins, $st, int::logical::Logic::And)),
            Op::ORR_IMM => fast!(int::logical::specialized($ins, $st, int::logical::Logic::Orr)),
            Op::EOR_IMM => fast!(int::logical::specialized($ins, $st, int::logical::Logic::Eor)),
            Op::ANDS_IMM => fast!(int::logical::specialized($ins, $st, int::logical::Logic::Ands)),
            Op::ADDI => fast!(int::arith::immediate($ins, $st)),
            Op::LOGI => fast!(int::logical::immediate($ins, $st)),
            Op::BFM => fast!(int::bitfield::execute($ins, $st)),
            Op::EXTR => fast!(int::bitfield::extract($ins, $st)),
            Op::ADDR => fast!(int::arith::shifted($ins, $st)),
            Op::ADDX => fast!(int::arith::extended($ins, $st)),
            Op::LOGR => fast!(int::logical::shifted($ins, $st)),
            Op::CCMP => fast!(int::arith::cond_compare($ins, $st)),
            Op::CSEL => fast!(int::select::execute($ins, $st)),
            Op::MADD => fast!(int::product::execute($ins, $st, Op::MADD)),
            Op::MULH => fast!(int::product::execute($ins, $st, Op::MULH)),
            Op::DIV => fast!(int::binary::execute($ins, $st, Op::DIV)),
            Op::SHV => fast!(int::binary::execute($ins, $st, Op::SHV)),
            Op::REV => fast!(int::unary::reverse($ins, $st)),
            // mem_ops.rs
            Op::EXCL => fast!(access!(mem_ops::excl($ins, $st, $m))),
            Op::EXCLP => fast!(access!(mem_ops::exclp($ins, $st, $m))),
            Op::LDLIT => fast!(access!(mem_ops::ldlit($ins, $st, $m))),
            Op::LDRX_POST => fast!(access!(crate::load_post::execute($ins, $st, $m))),
            Op::STRX_POST => fast!(access!(mem_ops::store_post($ins, $st, $m))),
            Op::LDRX_PRE => fast!(access!(mem_ops::load_pre($ins, $st, $m))),
            Op::LDST => fast!(access!(mem_ops::ldst($ins, $st, $m))),
            Op::LDRB_OFF => fast!(access!(mem_ops::load_offset::<u8>($ins, $st, $m))),
            Op::LDRH_OFF => fast!(access!(mem_ops::load_offset::<u16>($ins, $st, $m))),
            Op::LDRW_OFF => fast!(access!(mem_ops::load_offset::<u32>($ins, $st, $m))),
            Op::LDRX_OFF => fast!(access!(mem_ops::load_offset::<u64>($ins, $st, $m))),
            Op::STRB_OFF => fast!(access!(mem_ops::store_offset::<u8>($ins, $st, $m))),
            Op::STRH_OFF => fast!(access!(mem_ops::store_offset::<u16>($ins, $st, $m))),
            Op::STRW_OFF => fast!(access!(mem_ops::store_offset::<u32>($ins, $st, $m))),
            Op::STRX_OFF => fast!(access!(mem_ops::store_offset::<u64>($ins, $st, $m))),
            Op::LDSTP => fast!(access!(mem_ops::ldstp($ins, $st, $m))),
            // fp.rs
            Op::FMOVR => fast!(fp::scalar::execute(fp::scalar::Form::Move, $ins, $st)),
            Op::FMOVI => fast!(fp::scalar::execute(fp::scalar::Form::Immediate, $ins, $st)),
            Op::FMOV_FG => fast!(fp::scalar::execute(fp::scalar::Form::FromGeneral, $ins, $st)),
            Op::FMOV_GF => fast!(fp::scalar::execute(fp::scalar::Form::ToGeneral, $ins, $st)),
            Op::FMOV_TFG => fast!(fp::scalar::execute(fp::scalar::Form::InsertHigh, $ins, $st)),
            Op::FMOV_TGF => fast!(fp::scalar::execute(fp::scalar::Form::ExtractHigh, $ins, $st)),
            Op::FARITH => fast!(fp::scalar::execute(fp::scalar::Form::Binary, $ins, $st)),
            Op::FUN => fast!(fp::scalar::execute(fp::scalar::Form::Unary, $ins, $st)),
            Op::FCMP => fast!(fp::scalar::execute(fp::scalar::Form::Compare, $ins, $st)),
            Op::FCCMP => fast!(fp::scalar::execute(fp::scalar::Form::Conditional, $ins, $st)),
            Op::FCSEL => fast!(fp::scalar::execute(fp::scalar::Form::Select, $ins, $st)),
            Op::FMADD => fast!(fp::scalar::execute(fp::scalar::Form::Fused, $ins, $st)),
            Op::SCVTF => fast!(fp::scalar::execute(fp::scalar::Form::FromInt, $ins, $st)),
            Op::FCVTZ => fast!(fp::scalar::execute(fp::scalar::Form::ToInt, $ins, $st)),
            // simd.rs
            Op::VLDST => fast!(access!(simd::vldst($ins, $st, $m))),
            Op::VLDSTS => fast!(access!(simd::vldsts($ins, $st, $m))),
            Op::VMOVI => fast!(simd::vmovi($ins, $st)),
            Op::VLOGI => fast!(simd::vlogi($ins, $st)),
            Op::VDUPG => fast!(simd::vdupg($ins, $st)),
            Op::VDUPE => fast!(simd::vdupe($ins, $st)),
            Op::VDUPS => fast!(simd::vdups($ins, $st)),
            Op::VINSE => fast!(simd::vinse($ins, $st)),
            Op::VINSG => fast!(simd::vinsg($ins, $st)),
            Op::VUMOV => fast!(simd::vumov($ins, $st)),
            Op::VSMOV => fast!(simd::vsmov($ins, $st)),
            Op::VEXT => fast!(simd::vext($ins, $st)),
            Op::VPERM => fast!(simd::vperm($ins, $st)),
            Op::VTBL => fast!(simd::vtbl($ins, $st)),
            Op::VBIN => fast!(simd::vbin($ins, $st)),
            Op::VBIT => fast!(simd::vbit($ins, $st)),
            Op::VADDPS => fast!(simd::vaddps($ins, $st)),
            Op::VFADD => fast!(simd::vfadd($ins, $st)),
            Op::VFSUB => fast!(simd::vfsub($ins, $st)),
            Op::VFMUL => fast!(simd::vfmul($ins, $st)),
            Op::VFMLA => fast!(simd::vfmla($ins, $st)),
            Op::VFMULE => fast!(simd::vfmule($ins, $st)),
            Op::VFCMLT0 => fast!(simd::vfcmlt0($ins, $st)),
            // simd_int.rs
            Op::V3S => fast!(simd_int::v3s($ins, $st)),
            Op::V2M => fast!(simd_int::v2m($ins, $st)),
            Op::VSHIFT => fast!(simd_int::vshift($ins, $st)),
            Op::VACROSS => fast!(simd_int::vacross($ins, $st)),
            Op::VDIFF => fast!(simd_int::vdiff($ins, $st)),
            Op::VELEM => fast!(simd_int::velem($ins, $st)),
            Op::VELEML => fast!(simd_int::veleml($ins, $st)),
            // Bypassing class dispatch took 0.87x on wasm32 SHA1H and 0.88x on EOR3.
            #[cfg(target_arch = "wasm32")]
            Op::SHA if !classes::sha1_sha256::ENDS_BLOCK => fast!(classes::sha1_sha256::exec($ins, $st, $m)),
            #[cfg(target_arch = "wasm32")]
            Op::SHA512_SHA3 if !classes::sha512_sha3::ENDS_BLOCK => fast!(classes::sha512_sha3::exec($ins, $st, $m)),
            // Flattening the class arms took 0.94x on native CRC32X and 1.11x on wasm32 post-index LDR.
            #[cfg(target_arch = "wasm32")]
            $(Op::$class)|* => fast!(access!(classes::ends_block($op), classes::exec($ins, $st, $m))),
            $(#[cfg(not(target_arch = "wasm32"))]
            Op::$class => fast!(access!(classes::$module::ENDS_BLOCK, classes::$module::exec($ins, $st, $m))),)*
        }
    }};
}
