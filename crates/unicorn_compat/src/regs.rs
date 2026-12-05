// The register ids of uc_arm64_reg, mapped onto armu_cpu_state. UC_ARM64_REG_CP_REG is not here: it goes through armu_sysreg_read and armu_sysreg_write.
use crate::consts::*;
use armuser_core::CpuState;

const NZCV_MASK: u32 = 0xf000_0000;
const DIT: u32 = 1 << 24;
const FPSR_MASK: u32 = 0x0800_009f; // the implemented bits (cpu.h, FP status)
const FPCR_MASK: u32 = 0x07c8_0000; // the implemented bits (cpu.h, FP control)

#[derive(Clone, Copy)]
pub enum Reg {
    X(usize), // index into CpuState::x: x0..x30, then sp
    W(usize),
    Zero(usize), // xzr or wzr, with its size
    Pc,
    Nzcv,
    Pstate,
    Fpcr,
    Fpsr,
    Tpidr,
    Tpidrro,
    V(usize, usize), // register, bytes
}

fn in_row(id: i32, first: i32, n: i32) -> Option<usize> {
    if id >= first && id < first + n {
        Some((id - first) as usize)
    } else {
        None
    }
}

pub fn lookup(id: i32) -> Option<Reg> {
    let rows = [(UC_ARM64_REG_B0, 1), (UC_ARM64_REG_H0, 2), (UC_ARM64_REG_S0, 4), (UC_ARM64_REG_D0, 8), (UC_ARM64_REG_Q0, 16), (UC_ARM64_REG_V0, 16)];
    for (first, bytes) in rows {
        if let Some(n) = in_row(id, first, 32) {
            return Some(Reg::V(n, bytes));
        }
    }
    if let Some(n) = in_row(id, UC_ARM64_REG_X0, 29) {
        return Some(Reg::X(n));
    }
    if let Some(n) = in_row(id, UC_ARM64_REG_W0, 31) {
        return Some(Reg::W(n));
    }
    Some(match id {
        UC_ARM64_REG_X29 => Reg::X(29),
        UC_ARM64_REG_X30 => Reg::X(30),
        UC_ARM64_REG_SP => Reg::X(31),
        UC_ARM64_REG_WSP => Reg::W(31),
        UC_ARM64_REG_XZR => Reg::Zero(8),
        UC_ARM64_REG_WZR => Reg::Zero(4),
        UC_ARM64_REG_PC => Reg::Pc,
        UC_ARM64_REG_NZCV => Reg::Nzcv,
        UC_ARM64_REG_PSTATE => Reg::Pstate,
        UC_ARM64_REG_FPCR => Reg::Fpcr,
        UC_ARM64_REG_FPSR => Reg::Fpsr,
        UC_ARM64_REG_TPIDR_EL0 => Reg::Tpidr,
        UC_ARM64_REG_TPIDRRO_EL0 => Reg::Tpidrro,
        _ => return None,
    })
}

// The id of the general register operand Rt of a system instruction; 31 is the zero register there.
pub fn id_of_rt(rt: u32) -> i32 {
    match rt {
        0..=28 => UC_ARM64_REG_X0 + rt as i32,
        29 => UC_ARM64_REG_X29,
        30 => UC_ARM64_REG_X30,
        _ => UC_ARM64_REG_XZR,
    }
}

pub fn size(r: Reg) -> usize {
    match r {
        Reg::X(_) | Reg::Pc | Reg::Tpidr | Reg::Tpidrro => 8,
        Reg::W(_) | Reg::Nzcv | Reg::Pstate | Reg::Fpcr | Reg::Fpsr => 4,
        Reg::Zero(n) | Reg::V(_, n) => n,
    }
}

fn put(out: &mut [u8], v: u64) {
    let n = out.len().min(8);
    out[..n].copy_from_slice(&v.to_le_bytes()[..n]);
}
fn get(val: &[u8]) -> u64 {
    let mut b = [0u8; 8];
    let n = val.len().min(8);
    b[..n].copy_from_slice(&val[..n]);
    u64::from_le_bytes(b)
}

// out has size(r) bytes.
pub fn read(st: &CpuState, r: Reg, out: &mut [u8]) {
    match r {
        Reg::X(n) | Reg::W(n) => put(out, st.x[n & 31]),
        Reg::Zero(_) => out.fill(0),
        Reg::Pc => put(out, st.pc),
        Reg::Nzcv => put(out, (st.pstate & NZCV_MASK) as u64),
        Reg::Pstate => put(out, st.pstate as u64),
        Reg::Fpcr => put(out, st.fpcr as u64),
        Reg::Fpsr => put(out, st.fpsr as u64),
        Reg::Tpidr => put(out, st.tpidr_el0),
        Reg::Tpidrro => put(out, st.tpidrro_el0),
        Reg::V(n, bytes) => out.copy_from_slice(&st.v[n & 31][..bytes.min(16)]),
    }
}

// val has size(r) bytes. false = the core cannot hold the value.
pub fn write(st: &mut CpuState, r: Reg, val: &[u8]) -> bool {
    let v = get(val);
    match r {
        Reg::X(n) => st.x[n & 31] = v,
        Reg::W(n) => st.x[n & 31] = v & 0xffff_ffff,
        Reg::Zero(_) => {}
        Reg::Pc => st.pc = v,
        Reg::Nzcv => st.pstate = (st.pstate & !NZCV_MASK) | (v as u32 & NZCV_MASK),
        Reg::Pstate => st.pstate = v as u32 & (NZCV_MASK | DIT),
        Reg::Fpcr => st.fpcr = v as u32 & FPCR_MASK,
        Reg::Fpsr => st.fpsr = v as u32 & FPSR_MASK,
        Reg::Tpidr => st.tpidr_el0 = v,
        Reg::Tpidrro => st.tpidrro_el0 = v,
        Reg::V(n, bytes) => st.v[n & 31][..bytes.min(16)].copy_from_slice(val),
    }
    true
}
