// Loads and stores of the general and SIMD&FP registers, and the exclusive and acquire/release accesses.
// Every access happens before any register is written, so a fault leaves the registers as they were. A pair store that faults on its second
// element has already written the first; a restart writes the same value again.
use crate::decode::Insn;
use crate::int::extend_val;
use crate::state::*;
use crate::vmem::{Mem, Scalar};

macro_rules! ld {
    ($t:ty, $m:expr, $a:expr) => {
        match $m.ld::<$t>($a) {
            Some(x) => x,
            None => return Flow::MemFault,
        }
    };
}
macro_rules! st {
    ($m:expr, $a:expr, $v:expr) => {
        if !$m.st($a, $v) {
            return Flow::MemFault;
        }
    };
}
macro_rules! rdn {
    ($m:expr, $a:expr, $n:expr) => {
        match $m.rdn($a, $n) {
            Some(x) => x,
            None => return Flow::MemFault,
        }
    };
}
macro_rules! wrn {
    ($m:expr, $a:expr, $src:expr, $n:expr) => {
        if !$m.wrn($a, $src, $n) {
            return Flow::MemFault;
        }
    };
}

// Pairs of doublewords (the exclusive pairs and CASP): there is no 128-bit atomic on WebAssembly, so one lock makes the two halves one step against other pairs.
pub static PAIR_LOCK: Lock = Lock::new();

// ldr (literal): a = log2 of the size, b bit 1 = SIMD&FP register, b bit 2 = sign-extend (ldrsw)
#[inline(always)]
pub fn ldlit(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let a = i.imm as u64;
    if i.b & 2 != 0 {
        let t = rdn!(m, a, 1u32 << (i.a & 7));
        vw(st, i.rd, t);
    } else if i.b & 4 != 0 {
        let x = ld!(i32, m, a);
        wz(st, i.rd, x as i64 as u64);
    } else if i.a == 2 {
        let x = ld!(u32, m, a);
        wz(st, i.rd, x as u64);
    } else {
        let x = ld!(u64, m, a);
        wz(st, i.rd, x);
    }
    Flow::Next
}

#[inline(always)]
pub fn load_offset<T: Scalar>(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let addr = rs(st, i.rn).wrapping_add(i.imm as u64);
    let value = ld!(T, m, addr);
    wz(st, i.rd, value.to_u64());
    Flow::Next
}

#[inline(always)]
pub fn store_offset<T: Scalar>(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let addr = rs(st, i.rn).wrapping_add(i.imm as u64);
    st!(m, addr, T::from_u64(rz(st, i.rd)));
    Flow::Next
}

// ldr/str and their byte, halfword, signed and unscaled forms: a = log2 of the size, b bit 0 = load, bit 1 = SIMD&FP register, bit 2 = sign-extend,
// bit 3 = into an X register; c = 0 offset, 1 pre-index, 2 post-index, 3 register offset (ra = extend option, sf = scaled)
#[inline(always)]
pub fn ldst(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let (size, flags) = (i.a, i.b);
    let base = rs(st, i.rn);
    let off = base.wrapping_add(i.imm as u64);
    let (addr, wb, wback) = match i.c {
        0 => (off, base, false),
        1 => (off, off, true),
        2 => (base, off, true),
        _ => (base.wrapping_add(extend_val(rz(st, i.rm), i.ra, if i.sf != 0 { size as u32 } else { 0 })), base, false),
    };
    if flags & 2 != 0 {
        let n = 1u32 << (size & 7);
        if flags & 1 != 0 {
            let t = rdn!(m, addr, n);
            vw(st, i.rd, t);
        } else {
            wrn!(m, addr, &vr(st, i.rd), n);
        }
        if wback {
            ws(st, i.rn, wb);
        }
    } else if flags & 1 != 0 {
        let sx = flags & 4 != 0;
        let mut v = match size {
            0 => {
                if sx {
                    ld!(i8, m, addr) as i64 as u64
                } else {
                    ld!(u8, m, addr) as u64
                }
            }
            1 => {
                if sx {
                    ld!(i16, m, addr) as i64 as u64
                } else {
                    ld!(u16, m, addr) as u64
                }
            }
            2 => {
                if sx {
                    ld!(i32, m, addr) as i64 as u64
                } else {
                    ld!(u32, m, addr) as u64
                }
            }
            _ => ld!(u64, m, addr),
        };
        if sx && (flags & 8) == 0 {
            v &= M32; // sign-extended into a W register
        }
        if wback {
            ws(st, i.rn, wb);
        }
        wz(st, i.rd, v);
    } else {
        let v = rz(st, i.rd);
        match size {
            0 => st!(m, addr, v as u8),
            1 => st!(m, addr, v as u16),
            2 => st!(m, addr, v as u32),
            _ => st!(m, addr, v),
        }
        if wback {
            ws(st, i.rn, wb);
        }
    }
    Flow::Next
}

// ldp/stp/ldpsw: a = log2 of the element size, b as for ldst, c = 0 offset, 1 pre-index, 2 post-index, ra = the second register
#[inline(always)]
pub fn ldstp(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let (size, flags) = (i.a, i.b);
    let base = rs(st, i.rn);
    let off = base.wrapping_add(i.imm as u64);
    let (addr, wb, wback) = match i.c {
        0 => (off, base, false),
        1 => (off, off, true),
        _ => (base, off, true),
    };
    let bytes = 1u32 << (size & 7);
    let second = addr.wrapping_add(bytes as u64);
    if flags & 2 != 0 {
        if flags & 1 != 0 {
            let t1 = rdn!(m, addr, bytes);
            let t2 = rdn!(m, second, bytes);
            vw(st, i.rd, t1);
            vw(st, i.ra, t2);
        } else {
            let (t1, t2) = (vr(st, i.rd), vr(st, i.ra));
            wrn!(m, addr, &t1, bytes);
            wrn!(m, second, &t2, bytes);
        }
        if wback {
            ws(st, i.rn, wb);
        }
    } else if flags & 1 != 0 {
        let (a, b);
        if flags & 4 != 0 {
            let Some((x, y)) = m.ld2::<i32>(addr) else { return Flow::MemFault };
            (a, b) = (x as i64 as u64, y as i64 as u64);
        } else if size == 2 {
            let Some((x, y)) = m.ld2::<u32>(addr) else { return Flow::MemFault };
            (a, b) = (x as u64, y as u64);
        } else {
            let Some(pair) = m.ld2::<u64>(addr) else { return Flow::MemFault };
            (a, b) = pair;
        }
        if wback {
            ws(st, i.rn, wb);
        }
        wz(st, i.rd, a);
        wz(st, i.ra, b);
    } else {
        let (a, b) = (rz(st, i.rd), rz(st, i.ra));
        let ok = if size == 2 { m.st2(addr, a as u32, b as u32) } else { m.st2(addr, a, b) };
        if !ok {
            return Flow::MemFault;
        }
        if wback {
            ws(st, i.rn, wb);
        }
    }
    Flow::Next
}

// ldar/stlr/ldxr/ldaxr/stxr/stlxr: a = log2 of the size, b bit 0 = load, bit 1 = exclusive. Sequentially consistent loads and stores; the exclusive
// monitor is (address, value seen) and a store-exclusive is a compare-and-swap against it.
#[inline(always)]
pub fn excl(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let (size, flags) = (i.a, i.b);
    let n = 1u32 << (size & 3);
    let addr = rs(st, i.rn);
    // ARMv8.0 without FEAT_LSE2: every exclusive and every acquire/release access must be aligned to its size, whatever SCTLR.A says (the alignment check
    // covers atomic and ordered accesses). A store-exclusive checks alignment before it looks at the monitor.
    if addr & (n as u64 - 1) != 0 {
        m.cx.fault = Fault { code: ARMU_FAULT_ALIGN, addr, size: n };
        return Flow::MemFault;
    }
    let nv = rz(st, i.rd); // the value a store writes, for the hook
    let (mon_ok, mon_addr, mon_val) = (m.cx.mon_ok, m.cx.mon_addr, m.cx.mon_val);
    if flags & 3 == 2 && !(mon_ok && mon_addr == addr) {
        // A store-exclusive without the monitor of its address stores nothing: it faults as the store would, and the memory hook
        // hears of no write.
        if !m.atom_unused(addr, n, ARMU_PROT_W) {
            return Flow::MemFault;
        }
        m.cx.mon_ok = false;
        wz(st, i.rm, 1); // Ws status
        return Flow::Next;
    }
    let Some(t) = m.atom(addr, n, if flags & 1 != 0 { ARMU_PROT_R } else { ARMU_PROT_W }, nv) else { return Flow::MemFault };
    if flags & 1 != 0 {
        let v = t.load();
        if flags & 2 != 0 {
            m.cx.mon_addr = addr;
            m.cx.mon_val = v;
            m.cx.mon_ok = true;
        }
        wz(st, i.rd, v);
        return Flow::Next;
    }
    if flags & 2 == 0 {
        // STLR
        t.store(nv);
        m.wrote(addr, n);
        return Flow::Next;
    }
    // The monitor holds the address: the store is a compare-and-swap against the value the load-exclusive saw.
    let ok = t.cas(mon_val, nv).1;
    m.wrote(addr, n);
    m.cx.mon_ok = false;
    wz(st, i.rm, if ok { 0 } else { 1 }); // Ws status
    Flow::Next
}

// ldxp, ldaxp, stxp, stlxp: a = 0 pair of words, 1 pair of doublewords; b bit 0 = load; ra = the second register. A pair of words is one 64-bit access.
// A pair of doublewords takes PAIR_LOCK (plain stores of other cpus to the same pair are not excluded).
#[inline(always)]
pub fn exclp(i: &Insn, st: &mut CpuState, m: &mut Mem) -> Flow {
    let n: u32 = if i.a != 0 { 16 } else { 8 };
    let addr = rs(st, i.rn);
    if addr & (n as u64 - 1) != 0 {
        m.cx.fault = Fault { code: ARMU_FAULT_ALIGN, addr, size: n }; // ARMv8.0: a pair must be aligned to its whole size
        return Flow::MemFault;
    }
    let nv = rz(st, i.rd);
    let (mon_ok, mon_addr, mon_val, mon_val2) = (m.cx.mon_ok, m.cx.mon_addr, m.cx.mon_val, m.cx.mon_val2);
    if i.b & 1 == 0 && !(mon_ok && mon_addr == addr) {
        // As the single store-exclusive (excl): nothing is stored, and the memory hook hears of no write.
        if !m.atom_unused(addr, n, ARMU_PROT_W) {
            return Flow::MemFault;
        }
        m.cx.mon_ok = false;
        wz(st, i.rm, 1);
        return Flow::Next;
    }
    let Some(t) = m.atom(addr, n, if i.b & 1 != 0 { ARMU_PROT_R } else { ARMU_PROT_W }, nv) else { return Flow::MemFault };
    let (lo, hi) = (t.half(0), t.half(1));
    if i.a == 0 {
        if i.b & 1 != 0 {
            let v0 = lo.load();
            m.cx.mon_addr = addr;
            m.cx.mon_val = v0;
            m.cx.mon_ok = true;
            wz(st, i.rd, v0 & M32);
            wz(st, i.ra, v0 >> 32);
            return Flow::Next;
        }
        let nw = (nv & M32) | ((rz(st, i.ra) & M32) << 32);
        let ok = lo.cas(mon_val, nw).1;
        m.wrote(addr, n);
        m.cx.mon_ok = false;
        wz(st, i.rm, if ok { 0 } else { 1 });
        return Flow::Next;
    }
    if i.b & 1 != 0 {
        let (v0, v1) = {
            let _g = PAIR_LOCK.lock();
            (lo.load(), hi.load())
        };
        m.cx.mon_addr = addr;
        m.cx.mon_val = v0;
        m.cx.mon_val2 = v1;
        m.cx.mon_ok = true;
        wz(st, i.rd, v0);
        wz(st, i.ra, v1);
        return Flow::Next;
    }
    let ok = {
        // Nothing in the critical section can fault or return: the target was validated above.
        let _g = PAIR_LOCK.lock();
        let ok = lo.load() == mon_val && hi.load() == mon_val2;
        if ok {
            lo.store(nv);
            hi.store(rz(st, i.ra));
        }
        ok
    };
    m.wrote(addr, n);
    m.cx.mon_ok = false;
    wz(st, i.rm, if ok { 0 } else { 1 });
    Flow::Next
}
