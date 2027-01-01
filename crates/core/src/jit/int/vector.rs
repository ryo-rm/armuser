#![forbid(unsafe_code)]
use super::*;
use crate::classes::{sha512_sha3 as sha, vec_fp_compare, vec_fp_unary};
use crate::jit::simd::{vector_offset, Lane};
use crate::simd_int::{Different, Integer, Length, Misc, Mode, Same, Shift as VectorShift, Size, Variant};
use crate::simd_lanes::{Extract, Permute};
use crate::simd_operands::Registers;

pub(in crate::jit) fn permute_order(kind: u32, part: u32, size: u32, shape: Shape) -> [u8; 16] {
    use crate::simd_lanes as lanes;
    lanes::join(lanes::permute(kind, part, size, shape == Shape::Q128, FIRST, SECOND))
}

const FIRST: (u64, u64) = (0x0706_0504_0302_0100, 0x0f0e_0d0c_0b0a_0908);
const SECOND: (u64, u64) = (0x1716_1514_1312_1110, 0x1f1e_1d1c_1b1a_1918);

fn vector_or_element<K>(e: &mut E, x: &Integer<K>, op: Op) {
    if matches!(op, Op::VELEM | Op::VELEML) {
        let lane = Lane::new(x.size, x.immediate);
        e.get(ST);
        e.vmem(V128_LOAD8_SPLAT + u32::from(x.size.code()), lane.at(x.regs.rm));
    } else {
        e.vget(x.regs.rm.number());
    }
}

// Widen the low or high half with the source signedness. Each group of
// Wasm integer SIMD operators repeats at intervals of 32 for wider lanes.
fn widen(e: &mut E, x: Integer<u8>, op: Op) {
    let size = u32::from(x.size.code());
    let stride = 32 * size;
    let extend = I16X8_EXTEND_LOW_I8X16_S + stride + 2 * u32::from(x.variant == Variant::Alternate) + u32::from(x.length == Length::Q128);
    e.get(ST);
    if matches!(x.kind, 5 | 8 | 10) {
        e.vget(x.regs.rd.number());
    }
    e.vget(x.regs.rn.number());
    if !matches!(x.kind, 1 | 3) {
        e.simd(extend);
    }
    if matches!(op, Op::VSHIFT | Op::V2M) {
        e.i32c(if op == Op::V2M { 8 << size } else { i64::from(x.immediate) });
        e.simd(I16X8_SHL + stride);
    } else {
        vector_or_element(e, &x, op);
        e.simd(extend);
        match x.kind {
            0 | 1 => e.simd(I16X8_ADD + stride),
            2 | 3 => e.simd(I16X8_SUB + stride),
            5 | 7 => {
                e.simd(I16X8_SUB + stride);
                e.simd(I16X8_ABS + stride);
            }
            _ => e.simd(I16X8_MUL + stride),
        }
        if matches!(x.kind, 5 | 8 | 10) {
            e.simd(if x.kind == 10 { I16X8_SUB } else { I16X8_ADD } + stride);
        }
    }
    e.store_vector(x.regs.rd.number(), Shape::Q128);
}

fn double_shift(v: &Integer<Same>) -> bool {
    v.variant == Variant::Alternate && v.size == Size::Double && (v.mode == Mode::Scalar || v.length == Length::Q128)
}

pub(super) fn preserves_flags(x: &Insn) -> bool {
    if x.op == Op::VBIN {
        return Logical::of(x).is_some();
    }
    if x.op != Op::V3S {
        return false;
    }
    let v = Integer::of(x, Same::new);
    v.kind == Same::SHIFT && double_shift(&v)
}

fn sha3(e: &mut E, x: sha::Sha512Sha3) -> bool {
    use sha::Kind;
    let regs = x.regs;
    match x.kind {
        Kind::Eor3(ra) | Kind::Bcax(ra) => {
            e.get(ST);
            e.vget(regs.rn.number());
            e.vget(regs.rm.number());
            e.vget(ra.number());
            e.simd(if matches!(x.kind, Kind::Eor3(_)) { V128_XOR } else { V128_ANDNOT });
            e.simd(V128_XOR);
            e.store_vector(regs.rd.number(), Shape::Q128);
        }
        Kind::Rax1 | Kind::Xar(_) => {
            for off in [0, 8] {
                e.get(ST);
                for r in [regs.rn, regs.rm] {
                    e.get(ST);
                    e.mem(I64_LOAD, V_OFF + 16 * u32::from(r.number()) + off);
                }
                if let Kind::Xar(amount) = x.kind {
                    e.op(I64_XOR);
                    e.i64c(i64::from(amount));
                    e.op(I64_ROTR);
                } else {
                    e.i64c(1);
                    e.op(I64_ROTL);
                    e.op(I64_XOR);
                }
                e.mem(I64_STORE, V_OFF + 16 * u32::from(regs.rd.number()) + off);
            }
        }
        Kind::Hash | Kind::Hash2 | Kind::Schedule0 | Kind::Schedule1 => return false,
    }
    true
}

pub(super) fn emit(e: &mut E, x: &Insn) -> bool {
    match x {
        Insn { op: Op::SHA512_SHA3, .. } => return sha3(e, sha::Sha512Sha3::of(x)),
        Insn { op: Op::V2M, .. } => return miscellaneous(e, x),
        Insn { op: Op::VSHIFT, .. } => return shifts(e, x),
        Insn { op: Op::VDIFF | Op::VELEML, .. } => return different(e, x),
        Insn { op: Op::V3S | Op::VELEM, .. } => return same(e, Integer::of(x, Same::new), x.op),
        Insn { op: Op::VEXT, .. } => extract(e, Extract::of(x)),
        Insn { op: Op::VPERM, .. } => permute(e, Permute::of(x)),
        Insn { op: Op::VEC_FP_UNARY, .. } => return float_sign(e, vec_fp_unary::Unary::of(x)),
        Insn { op: Op::VBIT, c, .. } => {
            let regs = Registers::of(x);
            select(e, regs.rd, [regs.rn, regs.rd, regs.rm], Shape::vector(*c));
        }
        Insn { op: Op::VEC_FP_COMPARE, .. } => {
            let Some(selection) = vec_fp_compare::Compare::selection(x) else { return false };
            let regs = selection.regs;
            let order = match selection.action {
                vec_fp_compare::Action::Select => [regs.rn, regs.rm, regs.rd],
                vec_fp_compare::Action::Insert => [regs.rd, regs.rn, regs.rm],
                vec_fp_compare::Action::Compare(_) => return false,
            };
            select(e, regs.rd, order, selection.shape);
        }
        Insn { op: Op::VBIN, .. } => {
            let Some(logic) = Logical::of(x) else { return false };
            logical(e, logic);
        }
        Insn { op: Op::VMOVI | Op::VLOGI, .. } => immediate(e, Immediate::of(x)),
        _ => return false,
    }
    true
}

fn shifts(e: &mut E, x: &Insn) -> bool {
    let v = Integer::of(x, VectorShift::new);
    if matches!(v.kind, VectorShift::Right | VectorShift::Accumulate | VectorShift::Left) {
        shift(e, v);
    } else if v.kind == VectorShift::Long {
        widen(e, v.map_code(VectorShift::code), x.op);
    } else if v.kind == VectorShift::Narrow {
        // The shuffle selects the low bytes after the wide lanes have shifted.
        let Some(order) = crate::simd_lanes::shift_imm(Integer { immediate: 0, ..v }, FIRST, SECOND) else { return false };
        e.get(ST);
        e.vget(v.regs.rn.number());
        e.i32c(i64::from(v.immediate));
        e.simd(I16X8_SHL + 2 + 32 * u32::from(v.size.code()));
        e.vget(v.regs.rd.number());
        e.shuffle(crate::simd_lanes::join(order));
        e.store_vector(v.regs.rd.number(), Shape::vector(v.length.code()));
    } else {
        return false;
    }
    true
}
fn different(e: &mut E, x: &Insn) -> bool {
    let v = Integer::of(x, Different::new);
    if !matches!(
        v.kind,
        Different::AddLong
            | Different::AddWide
            | Different::SubLong
            | Different::SubWide
            | Different::AccumulateDiff
            | Different::AbsDiff
            | Different::MultiplyAdd
            | Different::MultiplySub
            | Different::Multiply
    ) {
        return false;
    }
    widen(e, v.map_code(Different::code), x.op);
    true
}
impl<K> Integer<K> {
    fn map_code(self, code: impl FnOnce(K) -> u8) -> Integer<u8> {
        let Self { regs, kind, size, length, mode, variant, immediate } = self;
        Integer { regs, kind: code(kind), size, length, mode, variant, immediate }
    }
}
fn same(e: &mut E, v: Integer<Same>, op: Op) -> bool {
    match v.kind {
        Same::ACCUMULATE_PRODUCT | Same::MULTIPLY if v.size != Size::Byte => product(e, v, op),
        _ if op == Op::VELEM => return false,
        Same::GREATER | Same::GREATER_EQUAL | Same::TEST_EQUAL => compare(e, v.map_code(Same::code), op),
        Same::ADD_SUB if v.mode == Mode::Scalar && v.size == Size::Double && v.variant == Variant::Base => scalar_add(e, v.regs),
        Same::MAX | Same::MIN | Same::ADD_SUB | Same::PAIR_MAX | Same::PAIR_MIN | Same::PAIR_ADD => arithmetic(e, v),
        Same::SHIFT if double_shift(&v) => shift_double(e, v),
        _ => return false,
    }
    true
}

fn scalar_add(e: &mut E, regs: Registers) {
    e.get(ST);
    e.get(ST);
    e.mem(I64_LOAD, vector_offset(regs.rn));
    e.get(ST);
    e.mem(I64_LOAD, vector_offset(regs.rm));
    e.op(I64_ADD);
    e.store_scalar(regs.rd.number());
}
fn miscellaneous(e: &mut E, x: &Insn) -> bool {
    let v = Integer::of(x, Misc::new);
    match v.kind {
        Misc::COUNT_BITS if v.immediate != 0 => reverse_bits(e, v),
        Misc::COUNT_BITS => count_bits(e, v),
        Misc::ABS_NEG => abs_neg(e, v),
        Misc::SHIFT_LONG => widen(e, v.map_code(Misc::code), x.op),
        Misc::GREATER_ZERO | Misc::EQUAL_ZERO | Misc::LESS_ZERO => compare(e, v.map_code(Misc::code), x.op),
        Misc::REVERSE | Misc::REVERSE16 => return shuffle_misc(e, x, v),
        Misc::NARROW if v.variant == Variant::Base && v.mode == Mode::Vector => return shuffle_misc(e, x, v),
        _ => return false,
    }
    true
}
fn reverse_bits(e: &mut E, x: Integer<Misc>) {
    e.get(ST);
    for offset in [0, 8] {
        e.get(ST);
        e.mem(I64_LOAD, V_OFF + 16 * u32::from(x.regs.rn.number() & 31) + offset);
        let wide = Width::X64;
        wide.swap(e, 1, 0x5555_5555_5555_5555);
        wide.swap(e, 2, 0x3333_3333_3333_3333);
        wide.swap(e, 4, 0x0f0f_0f0f_0f0f_0f0f);
        if offset == 0 {
            e.simd(I64X2_SPLAT);
        } else {
            e.simd(I64X2_REPLACE_LANE);
            e.byte(HIGH_LANE);
        }
    }
    e.store_vector(x.regs.rd.number(), Shape::vector(x.length.code()));
}
fn abs_neg(e: &mut E, x: Integer<Misc>) {
    let sf = x.variant == Variant::Alternate;
    e.get(ST);
    e.vget(x.regs.rn.number());
    e.simd(I8X16_ABS + 32 * u32::from(x.size.code()) + u32::from(sf)); // abs or neg
    e.store_vector(x.regs.rd.number(), Shape::vector(x.length.code()));
}
fn count_bits(e: &mut E, x: Integer<Misc>) {
    let sf = x.variant == Variant::Alternate;
    e.get(ST);
    e.vget(x.regs.rn.number());
    e.simd(if sf { V128_NOT } else { I8X16_POPCNT }); // NOT or CNT
    e.store_vector(x.regs.rd.number(), Shape::vector(x.length.code()));
}
fn shift(e: &mut E, x: Integer<VectorShift>) {
    let sf = x.variant == Variant::Alternate;
    let size = u32::from(x.size.code());
    let width = 8 << size;
    e.get(ST);
    if x.kind == VectorShift::Accumulate {
        e.vget(x.regs.rd.number());
    }
    // Wasm reduces shift counts modulo width. A full right shift
    // instead produces zero or copies the sign to every bit.
    if sf && i64::from(x.immediate) == width {
        e.vconst(0, 0);
    } else {
        e.vget(x.regs.rn.number());
        e.i32c(i64::from(x.immediate).min(width - 1));
        e.simd(I8X16_SHL + 32 * size + if x.kind == VectorShift::Left { 0 } else { 1 + u32::from(sf) });
    }
    if x.kind == VectorShift::Accumulate {
        e.simd(I8X16_ADD + 32 * size);
    }
    e.store_vector(x.regs.rd.number(), Shape::vector(x.length.code()));
}
fn product(e: &mut E, x: Integer<Same>, op: Op) {
    let sf = x.variant == Variant::Alternate;
    let stride = 32 * u32::from(x.size.code());
    e.get(ST);
    if x.kind == Same::ACCUMULATE_PRODUCT {
        e.vget(x.regs.rd.number());
    }
    e.vget(x.regs.rn.number());
    vector_or_element(e, &x, op);
    e.simd(I16X8_MUL + stride - 32); // mul
    if x.kind == Same::ACCUMULATE_PRODUCT {
        e.simd(if sf { I8X16_SUB } else { I8X16_ADD } + stride);
    }
    e.store_vector(x.regs.rd.number(), Shape::vector(x.length.code()));
}
fn compare(e: &mut E, x: Integer<u8>, op: Op) {
    let sf = x.variant == Variant::Alternate;
    let size = u32::from(x.size.code());
    let eq = if size == 3 { I64X2_EQ } else { I8X16_EQ + 10 * size };
    e.get(ST);
    // i64x2 has signed comparisons only. Bias both unsigned
    // operands by the sign bit before comparing them.
    for (second, reg) in [(false, x.regs.rn.number()), (true, x.regs.rm.number())] {
        if second && op == Op::V2M {
            e.vconst(0, 0);
        } else {
            e.vget(reg);
            if size == 3 && sf && x.kind <= 7 {
                e.splat64(1 << 63);
                e.simd(V128_XOR);
            }
        }
    }
    let step = if size == 3 { 1 } else { 2 };
    let comparison = match x.kind {
        6 | 7 => 2 + (if x.kind == 6 { 1 } else { 3 }) * step + u32::from(sf && size != 3),
        8 => 2 + (if sf { 3 } else { 1 }) * step,
        9 if sf => 2 + 2 * step,
        10 => 2,
        17 if !sf => {
            e.simd(V128_AND);
            e.vconst(0, 0);
            1
        }
        _ => 0,
    };
    e.simd(eq + comparison);
    e.store_vector(x.regs.rd.number(), Shape::vector(x.length.code()));
}
fn arithmetic(e: &mut E, x: Integer<Same>) {
    let sf = x.variant == Variant::Alternate;
    e.get(ST);
    let size = x.size.code();

    if matches!(x.kind, Same::PAIR_MAX | Same::PAIR_MIN | Same::PAIR_ADD) {
        for odd in [0, 1] {
            e.vget(x.regs.rn.number());
            e.vget(x.regs.rm.number());
            e.shuffle(permute_order(1, odd, u32::from(size), Shape::vector(x.length.code())));
        }
    } else {
        e.vget(x.regs.rn.number());
        e.vget(x.regs.rm.number());
    }
    let op = match x.kind {
        Same::MAX | Same::PAIR_MAX => I8X16_MAX_S + u32::from(sf), // max
        Same::MIN | Same::PAIR_MIN => I8X16_MIN_S + u32::from(sf), // min
        Same::ADD_SUB if sf => I8X16_SUB,                          // sub
        _ => I8X16_ADD,                                            // add
    };
    e.simd(op + 32 * u32::from(size));
    e.store_vector(x.regs.rd.number(), Shape::vector(x.length.code()));
}

fn extract(e: &mut E, x: Extract) {
    use crate::simd_lanes as lanes;
    let order = lanes::join(lanes::ext(x.offset, x.length == Length::Q128, FIRST, SECOND));
    shuffle(e, x.regs, Shape::vector(x.length.code()), order);
}

fn permute(e: &mut E, x: Permute) {
    let shape = Shape::vector(x.length.code());
    let order = permute_order(u32::from(x.kind.code()), u32::from(x.part.code()), u32::from(x.size.code()), shape);
    shuffle(e, x.regs, shape, order);
}

fn shuffle_misc(e: &mut E, i: &Insn, x: Integer<Misc>) -> bool {
    use crate::simd_lanes as lanes;
    let Some((order, _)) = lanes::two_reg(i, FIRST, SECOND) else { return false };
    let regs = Registers { rm: x.regs.rd, ..x.regs };
    shuffle(e, regs, Shape::vector(x.length.code()), lanes::join(order));
    true
}

fn shuffle(e: &mut E, regs: Registers, shape: Shape, order: [u8; 16]) {
    e.get(ST);
    e.vget(regs.rn.number());
    e.vget(regs.rm.number());
    e.shuffle(order);
    e.store_vector(regs.rd.number(), shape);
}

fn float_sign(e: &mut E, x: vec_fp_unary::Unary) -> bool {
    let op = match x.kind.code() {
        vec_fp_unary::FABS => V128_ANDNOT,
        vec_fp_unary::FNEG => V128_XOR,
        _ => return false,
    };
    e.get(ST);
    e.vget(x.rn.number());
    e.mask_fpsr();
    e.splat64(if x.precision == crate::fp::Precision::Single { 0x8000_0000_8000_0000 } else { 1 << 63 });
    e.simd(op);
    e.store_vector(x.rd.number(), x.shape);
    true
}

fn select(e: &mut E, rd: Reg, order: [Reg; 3], shape: Shape) {
    e.get(ST);
    for r in order {
        e.vget(r.number());
    }
    e.simd(V128_BITSELECT);
    e.store_vector(rd.number(), shape);
}

enum Logic {
    And,
    Bic,
    Orr,
    Orn,
    Eor,
}
struct Logical {
    regs: Registers,
    shape: Shape,
    logic: Logic,
}

impl Logical {
    fn of(i: &Insn) -> Option<Self> {
        let logic = match i.a {
            2 => Logic::And,
            3 => Logic::Bic,
            4 => Logic::Orr,
            5 => Logic::Orn,
            6 => Logic::Eor,
            _ => return None,
        };
        Some(Self { regs: Registers::of(i), shape: Shape::vector(i.c), logic })
    }
}

fn logical(e: &mut E, x: Logical) {
    e.get(ST);
    e.vget(x.regs.rn.number());
    e.vget(x.regs.rm.number());
    match x.logic {
        Logic::And => e.simd(V128_AND),
        Logic::Bic => e.simd(V128_ANDNOT),
        Logic::Orr => e.simd(V128_OR),
        Logic::Orn => {
            e.simd(V128_NOT);
            e.simd(V128_OR);
        }
        Logic::Eor => e.simd(V128_XOR),
    }
    e.store_vector(x.regs.rd.number(), x.shape);
}

enum Update {
    Replace,
    Or,
    Clear,
}
struct Immediate {
    rd: Reg,
    shape: Shape,
    value: i64,
    update: Update,
}
impl Immediate {
    fn of(i: &Insn) -> Self {
        let update = match (i.op, i.b) {
            (Op::VLOGI, 0) => Update::Clear,
            (Op::VLOGI, _) => Update::Or,
            _ => Update::Replace,
        };
        Self { rd: Reg::new(i.rd), shape: Shape::vector(i.a), value: i.imm, update }
    }
}

fn immediate(e: &mut E, x: Immediate) {
    e.get(ST);
    match x.update {
        Update::Replace => {
            let at = vector_offset(x.rd);
            e.i64c(x.value);
            e.mem(I64_STORE, at);
            e.get(ST);
            e.i64c(if x.shape == Shape::Q128 { x.value } else { 0 });
            e.mem(I64_STORE, at + 8);
        }
        Update::Or | Update::Clear => {
            e.vget(x.rd.number());
            e.splat64(x.value.cast_unsigned());
            e.simd(if matches!(x.update, Update::Or) { V128_OR } else { V128_ANDNOT });
            e.store_vector(x.rd.number(), x.shape);
        }
    }
}

fn shift_lanes(e: &mut E, (n, m, d): (u32, u32, u32), lanes: u32) {
    for l in 0..lanes {
        e.get(ST);
        e.mem(I64_LOAD, n + 8 * l);
        e.set(A);
        e.get(ST);
        e.mem(I64_LOAD8_S, m + 8 * l);
        e.set(B);
        e.get(ST);
        e.get(A);
        e.get(B);
        e.op(I64_SHL);
        e.i64c(0);
        e.get(B);
        e.i64c(64);
        e.op(I64_LT_U);
        e.op(SELECT);
        e.get(A);
        e.i64c(0);
        e.get(B);
        e.op(I64_SUB);
        e.tee(B);
        e.op(I64_SHR_U);
        e.i64c(0);
        e.get(B);
        e.i64c(64);
        e.op(I64_LT_U);
        e.op(SELECT);
        // B is the negated amount here: a left shift when it is at most 0
        e.get(B);
        e.i64c(0);
        e.op(I64_LE_S);
        e.op(SELECT);
        e.mem(I64_STORE, d + 8 * l);
    }
}
fn shift_double(e: &mut E, x: Integer<Same>) {
    let (n, m, d) = (
        V_OFF + 16 * (u32::from(x.regs.rn.number()) & 31),
        V_OFF + 16 * (u32::from(x.regs.rm.number()) & 31),
        V_OFF + 16 * (u32::from(x.regs.rd.number()) & 31),
    );
    let lanes = if x.mode == Mode::Scalar { 1 } else { 2 };
    shift_lanes(e, (n, m, d), lanes);
    if lanes == 1 {
        e.get(ST);
        e.i64c(0);
        e.mem(I64_STORE, d + 8);
    }
}
