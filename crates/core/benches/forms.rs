// Run with cargo bench -p armuser-core --bench forms
#![forbid(unsafe_code)]
#![deny(
    clippy::as_conversions,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::fn_params_excessive_bools,
    clippy::wildcard_enum_match_arm
)]

#[path = "../src/bits.rs"]
pub mod bits;

use armuser_core::{Engine, Error, Event, Prot, RunFlags};
use std::hint::black_box;
use std::time::Instant;

fn measure(f: fn(u64, u64, u64) -> u64, inputs: &[(u64, u64, u64)]) -> f64 {
    let start = Instant::now();
    let mut checksum = 0u64;
    for _ in 0..256 {
        for &(a, b, c) in inputs {
            checksum = checksum.wrapping_add(f(a, b, c));
        }
    }
    black_box(checksum);
    start.elapsed().as_secs_f64() * 1e9 / (256.0 * f64::from(u32::try_from(inputs.len()).unwrap_or_default()))
}

fn run_form(name: &str, words: impl Iterator<Item = u32>) -> Result<(), Error> {
    const PC: u64 = 0x10000;
    const LOOPS: u32 = 20_000;
    let engine = Engine::new()?;
    engine.map(PC, 4096, Prot::R | Prot::X)?;
    // Set X28, execute 1,000 instructions, decrement X28 and loop until zero.
    let setup = [0xd280_001c | (LOOPS << 5)];
    let end = [0xd100_079c, 0xb500_001c | ((1001u32.wrapping_neg() & 0x7ffff) << 5), 0xd400_0001];
    let code: Vec<_> = setup.into_iter().chain(words.take(1000)).chain(end).flat_map(u32::to_le_bytes).collect();
    engine.write(PC, &code)?;
    let mut cpu = engine.new_cpu()?;
    for (r, value) in cpu.state().x.iter_mut().enumerate() {
        *value = u64::try_from(r + 1).unwrap_or_default().wrapping_mul(0x1234_5678_9abc_def0);
    }
    let [_, base, ..] = &mut cpu.state().x;
    *base = PC;
    cpu.state().pc = PC;
    let start = Instant::now();
    let event = cpu.run(0, RunFlags::NONE)?;
    let ns = start.elapsed().as_secs_f64() * 1e9 / (1000.0 * f64::from(LOOPS));
    assert!(matches!(event, Event::Syscall { imm: 0, .. }));
    assert_eq!(cpu.state().pc, PC + 4016);
    black_box(cpu.state());
    println!("{name}: {ns:.3} ns/instruction");
    Ok(())
}

fn executors() -> Result<(), Error> {
    for (name, word) in [
        ("ADDI X", 0x9100_0400),
        ("CMP immediate", 0xf100_141f),
        ("ADDR X", 0x8b02_0020),
        ("SUB W", 0x4b02_0020),
        ("ADDX SXTW", 0x8b22_cc20),
        ("ADC X", 0x9a02_0020),
        ("ADCS X", 0xba02_0020),
        ("CCMP register", 0xfa42_0020),
        ("CCMP immediate", 0xfa45_0820),
        ("UMULH", 0x9bc2_7c20),
        ("SMULH", 0x9b42_7c20),
        ("MUL", 0x9b02_7c20),
        ("LDR post-index", 0xf840_0420),
    ] {
        run_form(name, std::iter::repeat(word))?;
    }
    for (name, base, mask) in
        [("ADDR random", 0x0b00_0000, 0xe0df_7fff), ("ADDX random", 0x0b20_0000, 0xe01f_efff), ("CCMP random", 0x3a40_0000, 0xe01f_fbef)]
    {
        let mut seed = 881726454u32;
        let words = std::iter::repeat_with(|| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            base | (seed & mask)
        })
        .filter(|w| w & 31 != 28 && (w >> 22) & 3 != 3);
        run_form(name, words)?;
    }
    Ok(())
}

fn main() -> Result<(), Error> {
    let mut seed = 88172645463325252u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let predictable: Vec<_> = (0..65536).map(|i| (i, 1, 31)).collect();
    let random: Vec<_> = (0..65536).map(|_| (next(), next(), next())).collect();
    for pair in bits::PAIRS {
        for (mix, inputs) in [("predictable", &predictable), ("random", &random)] {
            let fast = measure(black_box(pair.fast), inputs);
            let plain = measure(black_box(pair.plain), inputs);
            println!("{} {mix}: fast {fast:.2} ns, plain {plain:.2} ns", pair.name);
        }
    }
    executors()
}
