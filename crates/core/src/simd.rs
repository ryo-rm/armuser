// Advanced SIMD: moves, permutes, table lookups, the floating-point vector operations, and the structure loads and stores.
// The integer kernels (three-same, two-register, shifts, long and narrow forms, by element) are in simd_int.rs, the floating-point lane kernel in fp.rs.
// A vector is its 16 little-endian bytes. Each operation reads its sources before it writes the destination, so a destination may also be a source.
use crate::decode::Insn;
use crate::fp as fpl;
use crate::simd_int::{ldn, stn};
use crate::simd_lanes as lanes;
use crate::state::*;
use crate::vmem::Mem;

#[inline(always)]
pub(crate) fn lane32(b: &[u8; 16], k: usize) -> u64 {
    ldn(b, 4 * k, 4)
}
#[inline(always)]
pub(crate) fn put32(b: &mut [u8; 16], k: usize, v: u64) {
    stn(b, 4 * k, 4, v)
}
// dup Vd.T, Wn or Xn
#[inline(never)]
pub fn vdupg(i: &Insn, st: &mut CpuState) -> Flow {
    let r = lanes::rep(rz(st, i.rn), lanes::L::new((i.a & 3) as u32));
    vw2(st, i.rd, r, if i.b != 0 { r } else { 0 });
    Flow::Next
}

#[inline(never)]
pub fn vmovi(i: &Insn, st: &mut CpuState) -> Flow {
    let m = i.imm as u64;
    vw2(st, i.rd, m, if i.a != 0 { m } else { 0 });
    Flow::Next
}

// dup Vd.T, Vn.T[imm]
#[inline(never)]
pub fn vdupe(i: &Insn, st: &mut CpuState) -> Flow {
    let l = lanes::L::new((i.a & 3) as u32);
    let r = lanes::rep(lanes::lane_at(lanes::split(&vr(st, i.rn)), (i.imm as u32) << (i.a & 3), l), l);
    vw2(st, i.rd, r, if i.b != 0 { r } else { 0 });
    Flow::Next
}

#[inline(never)]
pub fn vext(i: &Insn, st: &mut CpuState) -> Flow {
    let r = lanes::ext(i.imm as u32, i.b != 0, lanes::split(&vr(st, i.rn)), lanes::split(&vr(st, i.rm)));
    vw2(st, i.rd, r.0, r.1);
    Flow::Next
}

// BIT, BIF, BSL: a bit select with the old destination
#[inline(never)]
pub fn vbit(i: &Insn, st: &mut CpuState) -> Flow {
    let (d0, d1) = vr2(st, i.rd);
    let (n0, n1) = vr2(st, i.rn);
    let (m0, m1) = vr2(st, i.rm);
    let r0 = (d0 & !m0) | (n0 & m0);
    let r1 = (d1 & !m1) | (n1 & m1);
    vw2(st, i.rd, r0, if i.c != 0 { r1 } else { 0 });
    Flow::Next
}

// AND, BIC, ORR, ORN, EOR (a = 2..6)
#[inline(never)]
pub fn vbin(i: &Insn, st: &mut CpuState) -> Flow {
    let (a0, a1) = vr2(st, i.rn);
    let (b0, b1) = vr2(st, i.rm);
    let f = |x: u64, y: u64| match i.a {
        2 => x & y,
        3 => x & !y,
        4 => x | y,
        5 => x | !y,
        _ => x ^ y,
    };
    vw2(st, i.rd, f(a0, b0), if i.c != 0 { f(a1, b1) } else { 0 });
    Flow::Next
}

// ORR (b = 1) or BIC (vector, immediate)
#[inline(never)]
pub fn vlogi(i: &Insn, st: &mut CpuState) -> Flow {
    let (d0, d1) = vr2(st, i.rd);
    let m = i.imm as u64;
    let f = |d: u64| if i.b != 0 { d | m } else { d & !m };
    vw2(st, i.rd, f(d0), if i.a != 0 { f(d1) } else { 0 });
    Flow::Next
}

// scalar DUP: the element goes to the low lane, the rest is zero
#[inline(never)]
pub fn vdups(i: &Insn, st: &mut CpuState) -> Flow {
    let s = vr(st, i.rn);
    let esz = (i.a & 3) as u32;
    let mut o = [0u8; 16];
    stn(&mut o, 0, 1 << esz, ldn(&s, (i.imm as usize) << esz, 1 << esz));
    vw(st, i.rd, o);
    Flow::Next
}

// INS Vd.T[imm], Vn.T[imm2]
#[inline(never)]
pub fn vinse(i: &Insn, st: &mut CpuState) -> Flow {
    let s = vr(st, i.rn);
    let esz = (i.a & 3) as u32;
    let mut d = vr(st, i.rd);
    stn(&mut d, (i.imm as usize) << esz, 1 << esz, ldn(&s, (i.imm2 as usize) << esz, 1 << esz));
    vw(st, i.rd, d);
    Flow::Next
}

// INS Vd.T[imm], Wn or Xn
#[inline(never)]
pub fn vinsg(i: &Insn, st: &mut CpuState) -> Flow {
    let v = rz(st, i.rn);
    let esz = (i.a & 3) as u32;
    let mut d = vr(st, i.rd);
    stn(&mut d, (i.imm as usize) << esz, 1 << esz, v);
    vw(st, i.rd, d);
    Flow::Next
}

// UMOV Wd or Xd, Vn.T[imm]
#[inline(never)]
pub fn vumov(i: &Insn, st: &mut CpuState) -> Flow {
    let esz = (i.a & 3) as u32;
    let v = ldn(&vr(st, i.rn), (i.imm as usize) << esz, 1 << esz);
    wz(st, i.rd, v);
    Flow::Next
}

// SMOV Wd or Xd (sf), Vn.T[imm]: a sign-extended element
#[inline(never)]
pub fn vsmov(i: &Insn, st: &mut CpuState) -> Flow {
    let eb = 1usize << (i.a & 3);
    let v = ldn(&vr(st, i.rn), i.imm as usize * eb, eb);
    let sh = 64 - 8 * eb as u32;
    let v = ((v.wrapping_shl(sh) as i64).wrapping_shr(sh)) as u64;
    wz(st, i.rd, if i.sf != 0 { v } else { v & 0xffff_ffff });
    Flow::Next
}

// ADDP Dd, Vn.2D
#[inline(never)]
pub fn vaddps(i: &Insn, st: &mut CpuState) -> Flow {
    let (n0, n1) = vr2(st, i.rn);
    vw2(st, i.rd, n0.wrapping_add(n1), 0);
    Flow::Next
}

// UZP, TRN, ZIP: a = opcode (bits 14:12)
#[inline(never)]
pub fn vperm(i: &Insn, st: &mut CpuState) -> Flow {
    let r = lanes::permute((i.a & 3) as u32, (i.a >> 2) as u32, (i.b & 3) as u32, i.c != 0, lanes::split(&vr(st, i.rn)), lanes::split(&vr(st, i.rm)));
    vw2(st, i.rd, r.0, r.1);
    Flow::Next
}

// TBL, TBX: a = registers in the table, b = 1 for TBX, c = Q
#[inline(never)]
pub fn vtbl(i: &Insn, st: &mut CpuState) -> Flow {
    let mut tab = [0u8; 64];
    for r in 0..i.a as usize {
        let reg = vr(st, i.rn.wrapping_add(r as u8) & 31);
        for k in 0..16 {
            tab[(16 * r + k) & 63] = reg[k];
        }
    }
    let idx = vr(st, i.rm);
    let d = vr(st, i.rd);
    let mut o = [0u8; 16];
    let limit = 16 * i.a as usize;
    let nb = if i.c != 0 { 16usize } else { 8 };
    for k in 0..nb {
        let x = idx[k] as usize;
        o[k] = if x < limit {
            tab[x & 63]
        } else if i.b != 0 {
            d[k]
        } else {
            0
        };
    }
    vw(st, i.rd, o);
    Flow::Next
}

// ---- floating-point vector operations

// kind: 0 FADD, 1 FSUB, 3 FCMLT #0.
// The comparison gives false on a NaN and is signaling (Invalid Operation on any NaN).
#[inline(never)]
pub(crate) fn vf_add_cmp(i: &Insn, st: &mut CpuState, kind: u32) -> Flow {
    let z = kind >= 3;
    let (n, m) = (vr(st, i.rn), vr(st, i.rm));
    let m = if z { [0u8; 16] } else { m };
    let mut o = [0u8; 16];
    let mut fl = fp_env(st);
    if i.b != 0 {
        // 2D
        for k in 0..(if i.c != 0 { 2usize } else { 1 }) {
            let (x, y) = (ldn(&n, 8 * k, 8), ldn(&m, 8 * k, 8));
            let (x, y) = (fpl::fz::<true>(x, &mut fl), fpl::fz::<true>(y, &mut fl));
            if kind < 2 {
                stn(&mut o, 8 * k, 8, fpl::arith::<true>(2 + kind as u8, x, y, &mut fl));
                continue;
            }
            if fpl::isnan::<true>(x) || fpl::isnan::<true>(y) {
                fl |= FPSR_IOC;
                continue;
            }
            stn(&mut o, 8 * k, 8, if fpl::cmp::<true>(x, y) < 0 { !0 } else { 0 });
        }
    } else {
        for k in 0..(if i.c != 0 { 4usize } else { 2 }) {
            let (x, y) = (lane32(&n, k), lane32(&m, k));
            let (x, y) = (fpl::fz::<false>(x, &mut fl), fpl::fz::<false>(y, &mut fl));
            let mut r = 0u64;
            if kind < 2 {
                r = fpl::arith::<false>(2 + kind as u8, x, y, &mut fl);
            } else if fpl::isnan::<false>(x) || fpl::isnan::<false>(y) {
                fl |= FPSR_IOC;
            } else if fpl::cmp::<false>(x, y) < 0 {
                r = 0xffff_ffff;
            }
            put32(&mut o, k, r);
        }
    }
    fp_done(st, fl);
    vw(st, i.rd, o);
    Flow::Next
}
#[inline(never)]
pub fn vfadd(i: &Insn, st: &mut CpuState) -> Flow {
    vf_add_cmp(i, st, 0)
}
#[inline(never)]
pub fn vfsub(i: &Insn, st: &mut CpuState) -> Flow {
    vf_add_cmp(i, st, 1)
}
#[inline(never)]
pub fn vfcmlt0(i: &Insn, st: &mut CpuState) -> Flow {
    vf_add_cmp(i, st, 3)
}

// FMUL by element (vector and scalar): a = scalar, b = 2D, imm = the element
#[inline(never)]
pub fn vfmule(i: &Insn, st: &mut CpuState) -> Flow {
    let (n, m) = (vr(st, i.rn), vr(st, i.rm));
    // a vector of singles: the lanes together, when every one is in the class of the fast paths
    if i.b == 0 && i.a == 0 && fpl::vector_singles(st, i.rd, i.rn, fpl::every_lane(ldn(&m, 4 * (i.imm as usize & 3), 4)), 0, i.c != 0, true) {
        return Flow::Next;
    }
    let mut o = [0u8; 16];
    let mut fl = fp_env(st);
    let idx = i.imm as usize;
    if i.b != 0 {
        let e = ldn(&m, 8 * idx, 8);
        for k in 0..(if i.a != 0 { 1usize } else { 2 }) {
            stn(&mut o, 8 * k, 8, fpl::arith::<true>(0, ldn(&n, 8 * k, 8), e, &mut fl));
        }
    } else {
        let e = ldn(&m, 4 * idx, 4);
        for k in 0..(if i.a != 0 {
            1usize
        } else if i.c != 0 {
            4
        } else {
            2
        }) {
            put32(&mut o, k, fpl::arith::<false>(0, lane32(&n, k), e, &mut fl));
        }
    }
    fp_done(st, fl);
    vw(st, i.rd, o);
    Flow::Next
}

// FMUL: b = 2D, c = Q
#[inline(never)]
pub fn vfmul(i: &Insn, st: &mut CpuState) -> Flow {
    // a vector of singles: the lanes together, when every one is in the class of the fast paths
    if i.b == 0 && fpl::vector_singles(st, i.rd, i.rn, vr2(st, i.rm), 0, i.c != 0, true) {
        return Flow::Next;
    }
    let (n, m) = (vr(st, i.rn), vr(st, i.rm));
    let mut o = [0u8; 16];
    let mut fl = fp_env(st);
    if i.b != 0 {
        for k in 0..(if i.c != 0 { 2usize } else { 1 }) {
            stn(&mut o, 8 * k, 8, fpl::arith::<true>(0, ldn(&n, 8 * k, 8), ldn(&m, 8 * k, 8), &mut fl));
        }
    } else {
        for k in 0..(if i.c != 0 { 4usize } else { 2 }) {
            put32(&mut o, k, fpl::arith::<false>(0, lane32(&n, k), lane32(&m, k), &mut fl));
        }
    }
    fp_done(st, fl);
    vw(st, i.rd, o);
    Flow::Next
}

// FMLA: d = d + n * m per lane, fused (FPMulAdd: the addend is the old destination)
#[inline(never)]
pub fn vfmla(i: &Insn, st: &mut CpuState) -> Flow {
    // a vector of singles: the lanes together, when every one is in the class of the fast paths
    if i.b == 0 && fpl::vector_singles(st, i.rd, i.rn, vr2(st, i.rm), 0, i.c != 0, false) {
        return Flow::Next;
    }
    let (n, m, d) = (vr(st, i.rn), vr(st, i.rm), vr(st, i.rd));
    let mut o = [0u8; 16];
    let mut fl = fp_env(st);
    if i.b != 0 {
        for k in 0..(if i.c != 0 { 2usize } else { 1 }) {
            stn(&mut o, 8 * k, 8, fpl::fma::<true>(ldn(&n, 8 * k, 8), ldn(&m, 8 * k, 8), ldn(&d, 8 * k, 8), &mut fl));
        }
    } else {
        for k in 0..(if i.c != 0 { 4usize } else { 2 }) {
            put32(&mut o, k, fpl::fma::<false>(lane32(&n, k), lane32(&m, k), lane32(&d, k), &mut fl));
        }
    }
    fp_done(st, fl);
    vw(st, i.rd, o);
    Flow::Next
}

// ---- structure loads and stores

// The address register writeback of the post-indexed forms: imm2 & 3 = 0 none, 1 an immediate (imm2 >> 8), else Xm.
#[inline(always)]
pub(crate) fn writeback(i: &Insn, st: &mut CpuState, addr: u64) {
    let mode = i.imm2 & 3;
    if mode != 0 {
        let inc = if mode == 1 { (i.imm2 >> 8) as u64 } else { rz(st, i.rm) };
        ws(st, i.rn, addr.wrapping_add(inc));
    }
}

// A structure load or store is made in pieces of 16 bytes and is one access: the fault of a piece is reported with the first address and the size of the whole
// access (cpu.h, ARMU_EV_FAULT). A page without a frame keeps the address of its piece, which is what the frame table is indexed by (ARMU_EV_NO_FRAME).
#[cold]
#[inline(never)]
fn whole_access(m: &mut Mem, addr: u64, total: usize) -> Flow {
    if m.cx.fault.code & FAULT_NO_FRAME == 0 {
        m.cx.fault.addr = addr;
    }
    m.cx.fault.size = total as u32;
    Flow::MemFault
}

// ld1-ld4 and st1-st4, multiple structures: a = registers, b = log2 element size, c = Q, sf = load, ra = interleaved (ld2-ld4). All memory is read before any
// register is written.
#[inline(never)]
pub fn vldst(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let nregs = (i.a & 7) as usize;
    let esz = (i.b & 3) as u32;
    let eb = 1usize << esz;
    let dbytes = if i.c != 0 { 16usize } else { 8 };
    let total = (nregs * dbytes).min(64);
    let addr = rs(st, i.rn);
    if i.ra == 0 {
        // ld1 and st1: the registers are the memory in order, a chunk of 16 bytes at a time
        let mut chunks = [0u128; 4];
        if i.sf != 0 {
            let mut o = 0usize;
            while o < total {
                match m.rdn(addr.wrapping_add(o as u64), (total - o).min(16) as u32) {
                    Some(b) => chunks[(o >> 4) & 3] = u128::from_le_bytes(b),
                    None => return whole_access(m, addr, total),
                }
                o += 16;
            }
            for r in 0..nregs {
                let c = chunks[((r * dbytes) >> 4) & 3];
                let v = if dbytes == 16 { c } else { (c >> (64 * (r & 1))) & 0xffff_ffff_ffff_ffff };
                vw(st, i.rd.wrapping_add(r as u8) & 31, v.to_le_bytes());
            }
        } else {
            for r in 0..nregs {
                let v = u128::from_le_bytes(vr(st, i.rd.wrapping_add(r as u8) & 31));
                let at = ((r * dbytes) >> 4) & 3;
                chunks[at] = if dbytes == 16 {
                    v
                } else {
                    (chunks[at] & !(0xffff_ffff_ffff_ffffu128 << (64 * (r & 1)))) | ((v & 0xffff_ffff_ffff_ffff) << (64 * (r & 1)))
                };
            }
            let mut o = 0usize;
            while o < total {
                if !m.wrn(addr.wrapping_add(o as u64), &chunks[(o >> 4) & 3].to_le_bytes(), (total - o).min(16) as u32) {
                    return whole_access(m, addr, total);
                }
                o += 16;
            }
        }
        writeback(i, st, addr);
        return Flow::Next;
    }
    let mut buf = [0u8; 64];
    if i.sf != 0 {
        let mut o = 0usize;
        while o < total {
            let n = (total - o).min(16);
            match m.rdn(addr.wrapping_add(o as u64), n as u32) {
                Some(b) => {
                    for k in 0..n {
                        buf[(o + k) & 63] = b[k & 15];
                    }
                }
                None => return whole_access(m, addr, total),
            }
            o += 16;
        }
        for r in 0..nregs {
            let mut reg = [0u8; 16];
            // element e of register r is the r-th member of structure e
            for e in 0..(dbytes >> esz) {
                let from = (e * nregs + r) * eb;
                for k in 0..eb {
                    reg[(e * eb + k) & 15] = buf[(from + k) & 63];
                }
            }
            vw(st, i.rd.wrapping_add(r as u8) & 31, reg);
        }
    } else {
        for r in 0..nregs {
            let reg = vr(st, i.rd.wrapping_add(r as u8) & 31);
            for e in 0..(dbytes >> esz) {
                let to = (e * nregs + r) * eb;
                for k in 0..eb {
                    buf[(to + k) & 63] = reg[(e * eb + k) & 15];
                }
            }
        }
        let mut o = 0usize;
        while o < total {
            let n = (total - o).min(16);
            let mut chunk = [0u8; 16];
            for k in 0..n {
                chunk[k & 15] = buf[(o + k) & 63];
            }
            if !m.wrn(addr.wrapping_add(o as u64), &chunk, n as u32) {
                return whole_access(m, addr, total);
            }
            o += 16;
        }
    }
    writeback(i, st, addr);
    Flow::Next
}

// ld1-ld4 and st1-st4 of one lane, and ld1r-ld4r (ra): a = selem, b = log2 element size, c = Q, sf = load, imm = the lane.
#[inline(never)]
pub fn vldsts(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let selem = (i.a & 7) as usize;
    let esz = (i.b & 3) as u32;
    let eb = 1usize << esz;
    let total = (selem * eb).min(32);
    let addr = rs(st, i.rn);
    let mut buf = [0u8; 32];
    if i.sf != 0 {
        let mut o = 0usize;
        while o < total {
            let n = (total - o).min(16);
            match m.rdn(addr.wrapping_add(o as u64), n as u32) {
                Some(b) => {
                    for k in 0..n {
                        buf[(o + k) & 31] = b[k & 15];
                    }
                }
                None => return whole_access(m, addr, total),
            }
            o += 16;
        }
        for r in 0..selem {
            let dst = i.rd.wrapping_add(r as u8) & 31;
            let mut e = 0u64;
            for k in 0..eb {
                e |= (buf[(r * eb + k) & 31] as u64) << (8 * k);
            }
            let reg = if i.ra != 0 {
                let mut reg = [0u8; 16];
                let mut o = 0usize;
                while o < (if i.c != 0 { 16 } else { 8 }) {
                    stn(&mut reg, o, eb, e);
                    o += eb;
                }
                reg
            } else {
                let mut reg = vr(st, dst);
                stn(&mut reg, i.imm as usize * eb, eb, e);
                reg
            };
            vw(st, dst, reg);
        }
    } else {
        for r in 0..selem {
            let reg = vr(st, i.rd.wrapping_add(r as u8) & 31);
            let e = ldn(&reg, i.imm as usize * eb, eb);
            for k in 0..eb {
                buf[(r * eb + k) & 31] = (e >> (8 * k)) as u8;
            }
        }
        let mut o = 0usize;
        while o < total {
            let n = (total - o).min(16);
            let mut chunk = [0u8; 16];
            for k in 0..n {
                chunk[k & 15] = buf[(o + k) & 31];
            }
            if !m.wrn(addr.wrapping_add(o as u64), &chunk, n as u32) {
                return whole_access(m, addr, total);
            }
            o += 16;
        }
    }
    writeback(i, st, addr);
    Flow::Next
}
