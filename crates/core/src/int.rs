// Integer data processing. Nothing here touches memory or can fault.
use crate::decode::{ones, ror_w, Insn};
use crate::state::*;

// High 64 bits of the 128-bit product, without a 128-bit multiply (which wasm32 lowers to a library call).
#[inline(always)]
pub fn umulh(a: u64, b: u64) -> u64 {
    let (al, ah, bl, bh) = (a & M32, a >> 32, b & M32, b >> 32);
    let (ll, lh, hl, hh) = (al * bl, al * bh, ah * bl, ah * bh);
    let mid = (ll >> 32) + (lh & M32) + (hl & M32);
    hh + (lh >> 32) + (hl >> 32) + (mid >> 32)
}
#[inline(always)]
pub fn smulh(a: u64, b: u64) -> u64 {
    umulh(a, b).wrapping_sub(if (a as i64) < 0 { b } else { 0 }).wrapping_sub(if (b as i64) < 0 { a } else { 0 })
}

// a + b + cin. Returns the result and NZCV in bits 31:28.
#[inline(always)]
pub fn addc(a: u64, b: u64, cin: u64, sf: bool) -> (u64, u32) {
    let (res, c, v, n);
    if sf {
        let (r1, c1) = a.overflowing_add(b);
        let (r, c2) = r1.overflowing_add(cin);
        res = r;
        c = (c1 | c2) as u32;
        v = (((a ^ r) & (b ^ r)) >> 63) as u32;
        n = (r >> 63) as u32;
    } else {
        let (a, b) = (a & M32, b & M32);
        let s = a + b + cin;
        res = s & M32;
        c = ((s >> 32) & 1) as u32;
        v = ((((a ^ res) & (b ^ res)) >> 31) & 1) as u32;
        n = (res >> 31) as u32;
    }
    let z = (res == 0) as u32;
    (res, (n << 31) | (z << 30) | (c << 29) | (v << 28))
}
// a + b, or a - b as a + !b + 1.
#[inline(always)]
pub fn addsub(a: u64, b: u64, sub: bool, sf: bool) -> (u64, u32) {
    if sub {
        addc(a, !b, 1, sf)
    } else {
        addc(a, b, 0, sf)
    }
}

// LSL, LSR, ASR or ROR of a W or X value by a decoded amount below the register width.
#[inline(always)]
pub fn shift_val(v: u64, ty: u8, amt: u32, sf: bool) -> u64 {
    let v = if sf { v } else { v & M32 };
    let v = match ty {
        0 => v.wrapping_shl(amt),
        1 => v.wrapping_shr(amt),
        2 => {
            if sf {
                (v as i64).wrapping_shr(amt) as u64
            } else {
                (v as u32 as i32).wrapping_shr(amt) as u32 as u64
            }
        }
        _ => ror_w(v, amt, if sf { 64 } else { 32 }),
    };
    if sf {
        v
    } else {
        v & M32
    }
}

// The extend of an extended-register operand: UXTB..UXTX (0-3), SXTB..SXTX (4-7), then a left shift.
#[inline(always)]
pub fn extend_val(v: u64, opt: u8, sh: u32) -> u64 {
    let v = match opt {
        0 => v as u8 as u64,
        1 => v as u16 as u64,
        2 => v as u32 as u64,
        4 => v as i8 as i64 as u64,
        5 => v as i16 as i64 as u64,
        6 => v as i32 as i64 as u64,
        _ => v,
    };
    v.wrapping_shl(sh)
}

// N and Z of a logical result; C and V are 0.
#[inline(always)]
pub(crate) fn nz(r: u64, sf: bool) -> u32 {
    ((((r >> (if sf { 63 } else { 31 })) & 1) as u32) << 31) | (((r == 0) as u32) << 30)
}

// rd = rn + (sub ? ~rm : rm) + C
#[inline(always)]
pub fn adc(i: &Insn, st: &mut CpuState) -> Flow {
    let sf = i.sf != 0;
    let (a, mut b) = (rz(st, i.rn), rz(st, i.rm));
    let cin = ((st.pstate >> 29) & 1) as u64;
    if i.a & 1 != 0 {
        b = !b;
    }
    let (res, f) = addc(a, b, cin, sf);
    if i.a & 2 != 0 {
        set_nzcv(st, f);
    }
    wz(st, i.rd, res);
    Flow::Next
}
// rbit, clz, cls
#[inline(always)]
pub fn bits(i: &Insn, st: &mut CpuState) -> Flow {
    let sf = i.sf != 0;
    let mut a = rz(st, i.rn);
    let w: u32 = if sf { 64 } else { 32 };
    if !sf {
        a &= M32;
    }
    let r = if i.a == 0 {
        if sf {
            a.reverse_bits()
        } else {
            (a as u32).reverse_bits() as u64
        }
    } else {
        if i.a == 2 {
            // the bits that differ from the sign, with a stop bit; clz of it counts the sign copies
            let sign = if sf { ((a as i64) >> 63) as u64 } else { ((a as u32 as i32) >> 31) as u32 as u64 };
            a = ((a ^ sign) << 1) | 1;
        }
        if a != 0 {
            (a.leading_zeros() - (64 - w)) as u64
        } else {
            w as u64
        }
    };
    wz(st, i.rd, r);
    Flow::Next
}
#[inline(always)]
pub fn movi(i: &Insn, st: &mut CpuState) -> Flow {
    wz(st, i.rd, i.imm as u64);
    Flow::Next
}
#[inline(always)]
pub fn movk(i: &Insn, st: &mut CpuState) -> Flow {
    let v = rz(st, i.rd);
    let v = (v & !(0xffffu64 << (i.a & 63))) | ((i.imm as u64) << (i.a & 63));
    wz(st, i.rd, if i.sf != 0 { v } else { v & M32 });
    Flow::Next
}
#[inline(always)]
pub fn addi(i: &Insn, st: &mut CpuState) -> Flow {
    let (r, f) = addsub(rs(st, i.rn), i.imm as u64, i.a & 1 != 0, i.sf != 0);
    if i.a & 2 != 0 {
        set_nzcv(st, f);
        wz(st, i.rd, r);
    } else {
        ws(st, i.rd, r);
    }
    Flow::Next
}
#[inline(always)]
pub fn logi(i: &Insn, st: &mut CpuState) -> Flow {
    let sf = i.sf != 0;
    let (a, imm) = (rz(st, i.rn), i.imm as u64);
    let mut r = match i.a {
        1 => a | imm,
        2 => a ^ imm,
        _ => a & imm,
    };
    if !sf {
        r &= M32;
    }
    if i.a == 3 {
        set_nzcv(st, nz(r, sf));
        wz(st, i.rd, r);
    } else {
        ws(st, i.rd, r);
    }
    Flow::Next
}
#[inline(always)]
pub fn bfm(i: &Insn, st: &mut CpuState) -> Flow {
    let sf = i.sf != 0;
    let (immr, imms) = (i.rm as u32, i.ra as u32);
    let w: u32 = if sf { 64 } else { 32 };
    let (mut src, wm, tm) = (rz(st, i.rn), i.imm as u64, i.imm2 as u64);
    let mut dst = if i.a == 1 { rz(st, i.rd) } else { 0 };
    if !sf {
        src &= M32;
        dst &= M32;
    }
    let bot = (dst & !wm) | (ror_w(src, immr, w) & wm);
    let top = if i.a == 0 {
        if (src >> (imms & 63)) & 1 != 0 {
            ones(w)
        } else {
            0
        }
    } else if i.a == 1 {
        dst
    } else {
        0
    };
    let r = (top & !tm) | (bot & tm);
    wz(st, i.rd, if sf { r } else { r & M32 });
    Flow::Next
}
#[inline(always)]
pub fn extr(i: &Insn, st: &mut CpuState) -> Flow {
    let lsb = i.ra as u32;
    let (mut hi, mut lo) = (rz(st, i.rn), rz(st, i.rm));
    let r = if i.sf != 0 {
        if lsb != 0 {
            (lo >> (lsb & 63)) | (hi << ((64 - lsb) & 63))
        } else {
            lo
        }
    } else {
        lo &= M32;
        hi &= M32;
        if lsb != 0 {
            ((lo >> (lsb & 63)) | (hi << (32u32.wrapping_sub(lsb) & 63))) & M32
        } else {
            lo
        }
    };
    wz(st, i.rd, r);
    Flow::Next
}
#[inline(always)]
pub fn addr(i: &Insn, st: &mut CpuState) -> Flow {
    let sf = i.sf != 0;
    let b = shift_val(rz(st, i.rm), i.c, i.imm as u32, sf);
    let (r, f) = addsub(rz(st, i.rn), b, i.a & 1 != 0, sf);
    if i.a & 2 != 0 {
        set_nzcv(st, f);
    }
    wz(st, i.rd, r);
    Flow::Next
}
#[inline(always)]
pub fn addx(i: &Insn, st: &mut CpuState) -> Flow {
    let b = extend_val(rz(st, i.rm), i.b, i.imm as u32);
    let (r, f) = addsub(rs(st, i.rn), b, i.a & 1 != 0, i.sf != 0);
    if i.a & 2 != 0 {
        set_nzcv(st, f);
        wz(st, i.rd, r);
    } else {
        ws(st, i.rd, r);
    }
    Flow::Next
}
#[inline(always)]
pub fn logr(i: &Insn, st: &mut CpuState) -> Flow {
    let sf = i.sf != 0;
    let (mut a, mut b) = (rz(st, i.rn), shift_val(rz(st, i.rm), i.c, i.imm as u32, sf));
    if i.b != 0 {
        b = !b;
    }
    if !sf {
        a &= M32;
        b &= M32;
    }
    let mut r = match i.a {
        1 => a | b,
        2 => a ^ b,
        _ => a & b,
    };
    if !sf {
        r &= M32;
    }
    if i.a == 3 {
        set_nzcv(st, nz(r, sf));
    }
    wz(st, i.rd, r);
    Flow::Next
}
#[inline(always)]
pub fn ccmp(i: &Insn, st: &mut CpuState) -> Flow {
    if cond_holds(st.pstate, i.a) {
        let b = if i.c & 2 != 0 { i.imm as u64 } else { rz(st, i.rm) };
        let (_, f) = addsub(rz(st, i.rn), b, i.c & 1 != 0, i.sf != 0);
        set_nzcv(st, f);
    } else {
        set_nzcv(st, (i.b as u32) << 28);
    }
    Flow::Next
}
#[inline(always)]
pub fn csel(i: &Insn, st: &mut CpuState) -> Flow {
    let r = if cond_holds(st.pstate, i.a) {
        rz(st, i.rn)
    } else {
        let mut r = rz(st, i.rm);
        if i.b != 0 {
            r = !r;
        }
        if i.c != 0 {
            r = r.wrapping_add(1);
        }
        r
    };
    wz(st, i.rd, if i.sf != 0 { r } else { r & M32 });
    Flow::Next
}
#[inline(always)]
pub fn madd(i: &Insn, st: &mut CpuState) -> Flow {
    let acc = rz(st, i.ra);
    let r = if i.b == 0 {
        let p = rz(st, i.rn).wrapping_mul(rz(st, i.rm));
        let r = if i.a != 0 { acc.wrapping_sub(p) } else { acc.wrapping_add(p) };
        if i.sf != 0 {
            r
        } else {
            r & M32
        }
    } else {
        let p = if i.b == 1 {
            ((rz(st, i.rn) as i32 as i64).wrapping_mul(rz(st, i.rm) as i32 as i64)) as u64
        } else {
            (rz(st, i.rn) & M32).wrapping_mul(rz(st, i.rm) & M32)
        };
        if i.a != 0 {
            acc.wrapping_sub(p)
        } else {
            acc.wrapping_add(p)
        }
    };
    wz(st, i.rd, r);
    Flow::Next
}
#[inline(always)]
pub fn mulh(i: &Insn, st: &mut CpuState) -> Flow {
    let (a, b) = (rz(st, i.rn), rz(st, i.rm));
    wz(st, i.rd, if i.a != 0 { smulh(a, b) } else { umulh(a, b) });
    Flow::Next
}
// A zero divisor gives 0, and the most negative value divided by -1 gives itself: the instruction does not trap.
#[inline(always)]
pub fn div(i: &Insn, st: &mut CpuState) -> Flow {
    let (a, b) = (rz(st, i.rn), rz(st, i.rm));
    let r = if i.sf != 0 {
        if i.a != 0 {
            (a as i64).checked_div(b as i64).unwrap_or(if b == 0 { 0 } else { a as i64 }) as u64
        } else {
            a.checked_div(b).unwrap_or(0)
        }
    } else {
        let (x, y) = (a as u32, b as u32);
        if i.a != 0 {
            (x as i32).checked_div(y as i32).unwrap_or(if y == 0 { 0 } else { x as i32 }) as u32 as u64
        } else {
            x.checked_div(y).unwrap_or(0) as u64
        }
    };
    wz(st, i.rd, r);
    Flow::Next
}
#[inline(always)]
pub fn shv(i: &Insn, st: &mut CpuState) -> Flow {
    let sf = i.sf != 0;
    let amt = (rz(st, i.rm) & (if sf { 63 } else { 31 })) as u32;
    wz(st, i.rd, shift_val(rz(st, i.rn), i.a, amt, sf));
    Flow::Next
}
#[inline(always)]
pub fn rev(i: &Insn, st: &mut CpuState) -> Flow {
    let sf = i.sf != 0;
    let a = rz(st, i.rn);
    let r = if i.a == 16 {
        let r = ((a & 0x00ff_00ff_00ff_00ff) << 8) | ((a >> 8) & 0x00ff_00ff_00ff_00ff);
        if sf {
            r
        } else {
            r & M32
        }
    } else if i.a == 32 {
        if sf {
            ((((a >> 32) as u32).swap_bytes() as u64) << 32) | (a as u32).swap_bytes() as u64
        } else {
            (a as u32).swap_bytes() as u64
        }
    } else {
        a.swap_bytes()
    };
    wz(st, i.rd, r);
    Flow::Next
}
