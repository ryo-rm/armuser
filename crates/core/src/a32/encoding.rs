#![forbid(unsafe_code)]
use super::operands::ThumbState;
use crate::bits::index;

// Independent classification for the two exhaustive instruction walks.
// Opcode bitmaps index the assembler witnesses in neon-d.txt and neon-q.txt,
// plus the A32-only separately rounded products, reciprocal steps and VSWP.
use super::Stop;
use Stop::{Undefined, Unpredictable};
type Check = Result<(), Stop>;

// VSDOT, VUDOT, VQRDMLAH and VQRDMLSH: the quadword forms need even registers, and the rounding doubling forms only halfword and word elements.
fn extension(w: u32, t: ThumbState) -> Option<Check> {
    let q = w & 64 != 0;
    let [d, n, m] = [w >> 12 & 15 | w >> 18 & 16, w >> 16 & 15 | w >> 3 & 16, w & 15 | w >> 1 & 16];
    let odd = |regs: &[u32]| q && regs.iter().any(|r| r & 1 != 0);
    let size = w >> 20 & 3;
    let a32_data = if t { 0xff } else { 0xf3 };
    let valid = if matches!(w & 0xffb0_0f00, 0xfc20_0d00 | 0xfe20_0d00) {
        !odd(&if w >> 24 == 0xfc { [d, n, m] } else { [d, n, 0] })
    } else if w >> 24 == a32_data && matches!(w & 0x0080_0f10, 0x0000_0b10 | 0x0000_0c10) {
        matches!(size, 1 | 2) && !odd(&[d, n, m])
    } else if (if t { matches!(w >> 24, 0xef | 0xff) } else { matches!(w >> 24, 0xf2 | 0xf3) })
        && matches!(w & 0x0080_0f50, 0x0080_0e40 | 0x0080_0f40)
        && size != 3
    {
        size != 0 && !(w & (1 << if t { 28 } else { 24 }) != 0 && (d | n) & 1 != 0)
    } else {
        return None;
    };
    Some(if valid { Ok(()) } else { Err(Undefined) })
}

// The half-precision forms of three registers of the same length, two registers with a scalar, two registers miscellaneous and fixed point conversion.
fn half(w: u32, t: ThumbState) -> Option<Check> {
    let u = if t { w >> 28 == 15 } else { w >> 24 == 0xf3 };
    let data = if t { matches!(w >> 24, 0xef | 0xff) } else { matches!(w >> 24, 0xf2 | 0xf3) };
    if !data {
        return None;
    }
    let [d, n, m] = [w >> 12 & 15 | w >> 18 & 16, w >> 16 & 15 | w >> 3 & 16, w & 15 | w >> 1 & 16];
    let q = w & 64 != 0;
    let (op, b4, a) = (w >> 8 & 15, w >> 4 & 1, w >> 21 & 1);
    let valid = if w & 0x0090_0000 == 0x0010_0000 && op >= 12 && !(op == 12 && b4 == 0) {
        let (defined, pairwise) = half_op((u, op, b4, a));
        defined && !(q && (pairwise || (d | n | m) & 1 != 0))
    } else if w & 0x0080_0000 != 0 && w & 0x0030_0000 == 0x0010_0000 && b4 == 0 && w & 0x40 != 0 && matches!(op, 1 | 5 | 9) {
        !(u && (d | n) & 1 != 0)
    } else if (u
        && w & 0x00bc_0810 == 0x00b4_0000
        && matches!((w >> 16 & 3, (((w >> 7 & 15) * 2) | (w >> 6 & 1))), (1, 16..=25 | 28..=31) | (2, 16..=23 | 26..=27 | 30..=31) | (3, 0..=15 | 20..=31)))
        || w & 0x0080_0010 == 0x0080_0010 && w & 0x0030_0000 == 0x0030_0000 && matches!(op, 12 | 13) && w & 0x80 == 0
    {
        !(q && (d | m) & 1 != 0)
    } else {
        return None;
    };
    Some(if valid { Ok(()) } else { Err(Undefined) })
}

pub(super) fn setend(w: u32) -> Option<Check> {
    (w & 0xfff1_00f0 == 0xf101_0000).then_some(if w & 512 == 0 { Ok(()) } else { Err(Stop::Unsupported) })
}

// MRS, MSR, MRC, MCR and MRRC of the registers that user mode reaches. The thread register that is read alone stays with its own class.
pub(super) fn system(w: u32, t: ThumbState) -> Option<Check> {
    let code = w & 0x0fff_ffff;
    let (rd, rn, rm) = (w >> 12 & 15, w >> 16 & 15, w & 15);
    let refuse_pc = |regs: &[u32]| if regs.contains(&15) { Err(Unpredictable) } else { Ok(()) };
    if t {
        if w & 0xfff0_f020 == 0xf3e0_8000 {
            return Some(refuse_pc(&[w >> 8 & 15]));
        }
        if w & 0xfff0_f020 == 0xf380_8000 {
            return Some(refuse_pc(&[rn]));
        }
        if w >> 28 != 14 {
            return None;
        }
    } else {
        if w >> 28 == 15 {
            return None;
        }
        if code & 0x0ff0_02f0 == 0x0100_0000 {
            return Some(refuse_pc(&[rd]));
        }
        if code & 0x0ff0_02f0 == 0x0120_0000 {
            return Some(if rm == 15 { Err(Undefined) } else { Ok(()) });
        }
        if code & 0x0ff0_0000 == 0x0320_0000 && rn != 0 {
            return Some(Ok(()));
        }
    }
    if code & 0x0f00_0f10 == 0x0e00_0f10 {
        let read = code >> 20 & 1 != 0;
        return match (read, (code >> 21 & 7, rn, rm, code >> 5 & 7)) {
            (true, (0, 13, 0, 3)) if rd != 15 => None,
            (_, (0, 13, 0, 2)) => Some(refuse_pc(&[rd])),
            (true, (0, 13, 0, 3) | (0, 14, 0, 0) | (0, 9, 14, 0)) => Some(if rd == 15 { Err(Undefined) } else { Ok(()) }),
            _ => None,
        };
    }
    (code & 0x0ff0_0fff == 0x0c50_0f1e).then_some(if rd == rn || rd == 15 || rn == 15 { Err(Undefined) } else { Ok(()) })
}

pub(super) fn vector(w: u32, t: ThumbState) -> Option<Check> {
    if let Some(check) = extension(w, t) {
        return Some(check);
    }
    if let Some(check) = half(w, t) {
        return Some(check);
    }
    match (t, w >> 24) {
        (false, 0xf2 | 0xf3) | (true, 0xef | 0xff) => Some(data(w, t)),
        (false, 0xf4) | (true, 0xf9) if w & 0x100000 == 0 => Some(memory(w)),
        _ if (!t && w >> 28 != 15 || t && w >> 28 == 14) && w & 0x0f000f1f == 0x0e000b10 && w & 0xc00060 != 0 => {
            let opc = w >> 20 & 15;
            let low = w >> 5 & 3;
            let valid = match opc {
                8 | 10 | 12 | 14 => low <= 1 && !(opc >= 12 && low == 1) && (opc & 2 == 0 || w & 65536 == 0),
                _ => opc & 4 != 0 || low & 1 != 0,
            };
            Some(if !valid {
                Err(Undefined)
            } else if w & 0xf000 == 0xf000 {
                Err(Unpredictable)
            } else {
                Ok(())
            })
        }
        _ => None,
    }
}
fn data(w: u32, t: ThumbState) -> Check {
    let u = if t { w >> 28 == 15 } else { w >> 24 == 0xf3 };
    let d = w >> 12 & 15 | w >> 18 & 16;
    let n = w >> 16 & 15 | w >> 3 & 16;
    let m = w & 15 | w >> 1 & 16;
    let q = w & 64 != 0;
    let size = index(w >> 20 & 3);
    let op = w >> 8 & 15;
    let allowed = if w & 0x800000 == 0 || w & 16 != 0 {
        same_or_shift(w, [d, n, m], t)?
    } else if size != 3 {
        match (q, op) {
            (false, 1 | 3) => (d | n) & 1 == 0,
            (false, 4 | 6) => (n | m) & 1 == 0,
            (false, 14) => !u && size & 1 == 0 && d & 1 == 0,
            (false, 15) => false,
            (_, 3 | 7 | 9 | 11 | 13) if !q && matches!(op, 9 | 11 | 13) || q && matches!(op, 3 | 7 | 11) => size != 0 && !u && d & 1 == 0,
            (false, _) => d & 1 == 0,
            (true, 2 | 6 | 10) => size != 0 && d & 1 == 0,
            (true, 0 | 4 | 8 | 12 | 13) => size != 0 && (!u || (d | n) & 1 == 0),
            (true, 1 | 5 | 9) => size == 2 && (!u || (d | n) & 1 == 0),
            _ => false,
        }
    } else if !u {
        if q {
            (d | n | m) & 1 == 0
        } else {
            op < 8
        }
    } else if op >= 8 {
        match op {
            8..=11 if n + op > 39 => return Err(Unpredictable),
            8..=11 => true,
            12 => n < 16 && n & 7 != 0 && (!q || d & 1 == 0),
            _ => false,
        }
    } else {
        misc(w, [d, n, m])?
    };
    allowed.then_some(()).ok_or(Undefined)
}

fn same_or_shift(w: u32, regs: [u32; 3], t: ThumbState) -> Result<bool, Stop> {
    let [d, n, m] = regs;
    let q = w & 64 != 0;
    let size = index(w >> 20 & 3);
    let op = w >> 8 & 15;
    let u = if t { w >> 28 == 15 } else { w >> 24 == 0xf3 };
    Ok(if w & 0x800000 == 0 {
        let mask: [u32; 4] = match (u, q) {
            (false, false) => [0xdebfffff, 0xffffff, 0xceffffff, 0x10f2a],
            (false, true) => [0xdf0fffff, 0x14fffff, 0xcf4fffff, 0x1010f2a],
            (true, false) => [0xfc3fffff, 0x77ffff, 0xf477ffff, 0x10f2a],
            (true, true) => [0xb90fffff, 0x147ffff, 0xb547ffff, 0x10f2a],
        };
        mask.get(size).copied().ok_or(Undefined)? & (1 << (2 * op + (w >> 4 & 1))) != 0 && (!q || (d | n | m) & 1 == 0)
    } else {
        let imm = w >> 16 & 63 | w >> 1 & 64;
        match (imm, op) {
            (0..=7, _) => w & 0xf20 != 0xf20 && (!q || d & 1 == 0),
            (_, 0..=7) => (u || op != 4 && op != 6) && (!q || (d | m) & 1 == 0),
            (8..=63, 8 | 9) => m & 1 == 0,
            (8..=63, 10) => !q && d & 1 == 0,
            (32..=63, 14 | 15) => !q || (d | m) & 1 == 0,
            _ => false,
        }
    })
}

fn misc(w: u32, [d, n, m]: [u32; 3]) -> Result<bool, Stop> {
    let q = w & 64 != 0;
    let op = w >> 8 & 15;
    let index = 2 * op + (n >> 4);
    let mask: [u32; 4] = match n & 3 {
        0 => [0xfff7, 0xf333, 0xf331, 0],
        1 => [0xdf, 0xdf, 0xdfff, 0],
        2 if q => [0x3f, 0x3e, 0xafbe, 0],
        2 => [0x7f, 0x507e, 0xaff2, 0],
        _ => [0, 0, 0xffff, 0],
    };
    if mask.get(crate::bits::index(n >> 2 & 3)).copied().ok_or(Undefined)? & (1 << index) == 0 {
        return Err(Undefined);
    }
    Ok(match (n & 3, index) {
        (0, 6 | 7) | (2, 7) => (d | m) & 1 == 0,
        (1, 5) => q && (d | m) & 1 == 0,
        (2, 4 | 5 | 12) => m & 1 == 0,
        (2, 6 | 14) => d & 1 == 0,
        _ if q && (d | m) & 1 != 0 => false,
        (2, 0..=3) if d == m => return Err(Unpredictable),
        _ => true,
    })
}

fn memory(w: u32) -> Check {
    let ty = index(w >> 8 & 15);
    let a = w >> 4 & 15;
    let count = if w & 0x800000 == 0 {
        let masks = [0xfff, 0xfff, 0xffff, 0xfff, 0x333, 0x333, 0x3333, 0x3333, 0x777, 0x777, 0x7777];
        if masks.get(ty).unwrap_or(&0u32) & (1 << a) == 0 {
            return Err(Undefined);
        }
        [4, 7, 4, 4, 3, 5, 3, 1, 2, 3, 2].get(ty).copied().ok_or(Undefined)?
    } else {
        let masks = [0x5555u32, 0xffff, 0x5555, 0xffff, 0x3333, 0xffff, 0x5555, 0xffff, 0x909, 0x3333, 0x1111, 0x7777, 0xff5, 0xfff, 0x555, 0xafff];
        if masks.get(ty).copied().ok_or(Undefined)? & (1 << a) == 0 || ty >= 12 && w & 0x200000 == 0 {
            return Err(Undefined);
        }
        let double = match ty {
            0..=3 => false,
            8..=11 => a & 4 != 0,
            _ => a & 2 != 0,
        };
        if ty == 12 && double {
            2
        } else {
            1 + (w >> 8 & 3) * if double { 2 } else { 1 }
        }
    };
    if w & 0xf0000 == 0xf0000 || (w >> 12 & 15 | w >> 18 & 16) + count > 32 {
        Err(Unpredictable)
    } else {
        Ok(())
    }
}

pub(super) fn sync(w: u32, t: ThumbState) -> Option<Check> {
    let [n, a, b, c] = [16, 12, 8, 0].map(|k| w >> k & 15u32);
    let load = w & 0x100000 != 0;
    if (if t { w >> 28 == 14 } else { w >> 28 != 15 }) && w >> 16 & 4095 == 0xe07 && matches!(w & 4095, 0xf95 | 0xf9a | 0xfba) {
        return Some(Ok(()));
    }
    let (rt, status, other) = if t {
        match w {
            0xf3bf8f2f | 0xf3bf8f40..=0xf3bf8f6f => return Some(Ok(())),
            0xe8400000..=0xe85fffff if !load || b == 15 => (a, b, None),
            0xe8c00000..=0xe8dfffff if matches!(w & 0xf0, 0x80 | 0x90 | 0xa0) => {
                return Some(if n == 15 || a == 15 { Err(Unpredictable) } else { Ok(()) })
            }
            0xe8c00000..=0xe8dfffff if !load || c == 15 => match w & 0xf0 {
                0x40 | 0x50 | 0xc0 | 0xd0 | 0xe0 if b == 15 => (a, c, None),
                0x70 | 0xf0 => (a, c, Some(b)),
                _ => return None,
            },
            _ => return None,
        }
    } else {
        match w {
            0xf57ff01f | 0xf57ff040..=0xf57ff06f => return Some(Ok(())),
            _ if w >> 28 < 15 && w & 0x0fb00ff0 == 0x01000090 => return Some(Ok(())),
            _ if w >> 28 < 15 && w & 0x0f800f00 == 0x01800c00 && w >> 21 & 3 != 1 && w & 0xf0 == 0x90 => {
                let r = if load { a } else { c };
                return Some(if n == 15 || r == 15 { Err(Unpredictable) } else { Ok(()) });
            }
            _ if w >> 28 < 15 && w & 0x0f800ef0 == 0x01800e90 && (!load || c == 15) => {
                let r = if load { a } else { c };
                (r, a, (w >> 21 & 3 == 1).then_some(r | 1))
            }
            _ => return None,
        }
    };
    Some(if n == 15 || rt == 15 || other == Some(15) || other == Some(rt) || !load && ([15, rt, n].contains(&status) || other == Some(status)) {
        Err(Unpredictable)
    } else {
        Ok(())
    })
}

// DSP placement from the instruction fields, independent of the operand constructors.
pub(super) fn dsp(w: u32, t: ThumbState) -> Option<Check> {
    let [n, a, d, m] = [16, 12, 8, 0].map(|k| w >> k & 15u32);
    let valid = |ok| Some(if ok { Ok(()) } else { Err(Unpredictable) });
    if t {
        thumb_dsp(w)
    } else if w >> 28 != 15 {
        let b = w >> 20 & 255;
        let low = w >> 4 & 15;
        let three = ![n, a, m].contains(&15);
        let mul = ![n, d, m].contains(&15);
        match (b, low) {
            (0x61..=0x63 | 0x65..=0x67, 1 | 3 | 5 | 7 | 9 | 15) | (0x68, 1 | 5 | 9 | 11 | 13) => valid(three),
            (0x6a | 0x6e, 3) => valid(a != 15 && m != 15),
            (0x6a | 0x6b | 0x6e | 0x6f, 1 | 5 | 9 | 13) => valid(a != 15 && m != 15),
            (0x10 | 0x12 | 0x14 | 0x16, 5) => valid(three),
            (0x10, 8 | 10 | 12 | 14) | (0x12, 8 | 12) | (0x75, 13 | 15) => valid(mul && a != 15),
            (0x14, 8 | 10 | 12 | 14) | (0x74, 1 | 3 | 5 | 7) => valid(mul && a != 15 && a != n),
            (0x12, 10 | 14) | (0x16, 8 | 10 | 12 | 14) => valid(mul),
            (0x70, 1 | 3 | 5 | 7) | (0x75, 1 | 3) | (0x78, 1) => valid(mul),
            _ => None,
        }
    } else {
        None
    }
}

fn half_op(key: (bool, u32, u32, u32)) -> (bool, bool) {
    let pairwise = matches!(key, (true, 13, 0, 0) | (true, 15, 0, 0 | 1));
    let defined = matches!(
        key,
        (false, 13, 0, _)
            | (true, 13, 0, _)
            | (false, 13, 1, _)
            | (true, 13, 1, 0)
            | (false, 14, 0, 0)
            | (true, 14, 0, _)
            | (true, 14, 1, _)
            | (false, 15, 0, _)
            | (true, 15, 0, _)
            | (false, 15, 1, _)
            | (true, 15, 1, _)
            | (false, 12, 1, _)
    );
    (defined, pairwise)
}

fn thumb_dsp(w: u32) -> Option<Check> {
    let [n, a, d, m] = [16, 12, 8, 0].map(|k| w >> k & 15u32);
    let valid = |ok| Some(if ok { Ok(()) } else { Err(Unpredictable) });
    let three = ![n, d, m].contains(&15);
    match w >> 24 {
        0xea if w & 0xf08010 == 0xc00000 => valid(three),
        0xf3 if matches!(w >> 20 & 15, 0 | 2 | 8 | 10) && w & 0x8020 == 0 && w & 0x2070d0 != 0x200010 => valid(n != 15 && d != 15),
        0xfa if a == 15 => {
            let op = w >> 20 & 15;
            let low = w >> 4 & 15;
            if matches!(op,8..=10|12..=14) && matches!(low,0..=2|4..=6) || op == 8 && (8..=11).contains(&low) || op == 10 && low == 8 {
                valid(three)
            } else {
                None
            }
        }
        0xfb => match (w >> 20 & 15, w >> 4 & 15) {
            (1, 0..=3) | (2..=5, 0..=1) | (7, 0) => valid(three),
            (6, 0..=1) => valid(three && a != 15),
            (12, 8..=13) | (13, 12..=13) => valid(three && a != 15 && a != d),
            _ => None,
        },
        _ => None,
    }
}
