#[cfg(compiled)]
mod differential;
use armuser_core::{__private::a32, ffi::ARMU_EV_SYSCALL, Engine, Event, Prot, RunFlags};
use std::time::Instant;

const N: u32 = 100_000;
const CODE: u64 = 0x10000;
const ARM: &[u8] = include_bytes!("../../build/loops/arm.bin");
const A64: &[u8] = include_bytes!("../../build/loops/arm64.bin");

fn measure(i: usize, arm: bool) -> (u128, u64) {
    let pc = CODE + 64 * i as u64;
    let regs = [7, 19, 0, N, 0x20000, 0x21000];
    let data = [0x57; 4096];
    let mut copy = [0; 4096];
    // Use the same finite operands for the integer floating-point kernels.
    let mut d = [0u64; 32];
    d[0] = 3f64.to_bits();
    d[if i == 4 { 2 } else { 1 }] = 1f64.to_bits();
    if arm || cfg!(compiled) {
        let e = a32::Engine::new_a32().unwrap();
        e.map(CODE, 4096, Prot::R | Prot::X).unwrap();
        e.map(0x20000, 8192, Prot::R | Prot::W).unwrap();
        e.write(CODE, ARM).unwrap();
        e.write(0x20000, &data).unwrap();
        #[cfg(compiled)]
        if !arm {
            let mut config = armuser_core::JitConfig::default();
            config.threshold = 0;
            e.jit_enable(&config).unwrap();
        }
        let mut c = e.new_a32_cpu().unwrap();
        let mut r = [0; 16];
        r[..6].copy_from_slice(&regs);
        r[15] = pc as u32;
        #[cfg(compiled)]
        {
            c.restore(r, if i == 2 { 0x30 } else { 0x10 }).unwrap();
            c.restore_vfp(d, 0).unwrap();
            assert_eq!(c.run(0, 0).unwrap().kind, ARMU_EV_SYSCALL);
            e.write(0x21000, &[0; 4096]).unwrap();
        }
        c.restore(r, if i == 2 { 0x30 } else { 0x10 }).unwrap();
        c.restore_vfp(d, 0).unwrap();
        let start = Instant::now();
        let ev = c.run(0, 0).unwrap();
        let ns = start.elapsed().as_nanos();
        assert_eq!(ev.kind, ARMU_EV_SYSCALL, "{:x} {:x}", c.r[15], ev.insn);
        assert_eq!(ev.ran, 6 * N as u64 + 1);
        #[cfg(compiled)]
        if !arm {
            assert_eq!(e.jit_stats().insns, if i >= 3 { 0 } else { 2 * ev.ran });
        }
        if i == 1 {
            e.read(0x21000, &mut copy).unwrap();
            assert_eq!(data, copy);
        }
        (ns, if i >= 3 { c.d[0] } else { c.r[0] as u64 })
    } else {
        let e = Engine::new().unwrap();
        e.map(CODE, 4096, Prot::R | Prot::X).unwrap();
        e.map(0x20000, 8192, Prot::R | Prot::W).unwrap();
        e.write(CODE, A64).unwrap();
        e.write(0x20000, &data).unwrap();
        let mut c = e.new_cpu().unwrap();
        c.state().x[..6].copy_from_slice(&regs.map(u64::from));
        c.state().pc = pc;
        for j in 0..3 {
            c.state().v[j][..8].copy_from_slice(&d[if i == 4 { 2 * j } else { j }].to_le_bytes());
        }
        let start = Instant::now();
        let ev = c.run(0, RunFlags::NONE).unwrap();
        let ns = start.elapsed().as_nanos();
        assert!(matches!(ev, Event::Syscall { .. }));
        if i == 1 {
            e.read(0x21000, &mut copy).unwrap();
            assert_eq!(data, copy);
        }
        (ns, if i >= 3 { u64::from_le_bytes(c.state().v[0][..8].try_into().unwrap()) } else { c.state().x[0] })
    }
}
fn main() {
    #[cfg(compiled)]
    differential::check();
    #[cfg(compiled)]
    println!("wasm32 ARM (interpreter, JIT enabled, speedup; VFP and NEON interpreted)");
    for (i, name) in ["integer", "copy", "mix", "vfp", "neon"].iter().enumerate() {
        let mut samples = [[0; 7]; 2];
        for k in 0..9 {
            let a = measure(i, k % 2 == 0);
            let b = measure(i, k % 2 != 0);
            assert_eq!(a.1, b.1);
            if k >= 2 {
                samples[k % 2][k - 2] = a.0;
                samples[1 - k % 2][k - 2] = b.0;
            }
        }
        let [arm, a64] = samples.map(|mut s| {
            s.sort();
            s[3] as f64 / f64::from(6 * N + 1)
        });
        println!("{name} {arm:.3} {a64:.3} {:.2}x", arm / a64);
    }
}
