#![forbid(unsafe_code)]

use super::*;
use crate::bits::{index, low32, low8, Reg};

fn random(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn initial_bank(seed: &mut u64, trial: usize) -> TestResult<[u64; 32]> {
    let edge =
        [0, 1, u64::MAX, 0x8080808080808080, 0x7fff7fff80008000, 0x7fc000017f800001, 0x7f800000ff800000, 0x0080000080000001, 0x800000007fffffff];
    let mut bank = [0; 32];
    for (i, x) in bank.iter_mut().enumerate() {
        let value = random(seed);
        *x = if trial < edge.len() { *edge.get((i + trial) % edge.len()).ok_or("edge value")? } else { value };
    }
    Ok(bank)
}

fn words(text: &str) -> TestResult<[u32; 4]> {
    let mut parts = text.split_whitespace();
    let mut fields = [0; 4];
    for field in &mut fields {
        *field = u32::from_str_radix(parts.next().ok_or("missing NEON field")?, 16)?;
    }
    Ok(fields)
}

// Independently assembled A32 / A64 words, optional second result,
// bit 0 for a Q result, bit 1 for a permutation, and the mnemonic.
// D0:D1, D2:D3, D4:D5 correspond to V0, V1, V2.
#[test]
fn counterparts() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    let a = crate::Engine::new()?;
    a.map(4096, 4096, Prot::R | Prot::X)?;
    let mut cpu = a.new_cpu()?;
    let mut seed = 0x92c7_e3a1_76d4_3019u64;
    for text in include_str!("../../difftest/a32/neon-d.txt").lines().chain(include_str!("../../difftest/a32/neon-q.txt").lines()) {
        let [word, target, second, mode] = words(text)?;
        let thumb = 0xef000000 | (word & 0xffffff) | ((word & 0x1000000) << 4);
        for trial in 0..24 {
            let bank = initial_bank(&mut seed, trial)?;
            let initial = (u32::try_from(trial)? & 7) << 22;
            for code in [target, second].into_iter().filter(|x| *x != 0) {
                a.write(4096, &code.to_le_bytes())?;
                let st = cpu.state();
                st.pc = 4096;
                st.fpcr = 0x03000000;
                st.fpsr = 0;
                for (i, &[lo, hi]) in (0..3).zip(bank.as_chunks::<2>().0) {
                    let hi = if mode == 0 && (target >> 30) & 1 != 0 { 0 } else { hi };
                    st.set_v_pair(Reg::new(i), (lo, hi));
                }
                assert!(matches!(cpu.run(1, crate::RunFlags::EXACT)?, crate::Event::Yield(crate::YieldReason::Budget)), "{text}");
                let reg = if code == target { 0 } else { 3 };
                let (lo, hi) = cpu.state().v_pair(Reg::new(reg));
                for t in [false, true] {
                    c.thumb = t;
                    assert_eq!(c.restore_vfp(bank, initial), Ok(()));
                    assert_eq!(one(&mut c, if t { thumb.rotate_left(16) } else { word })?, Stop::Budget, "{text}");
                    let (actual, saved) = if reg == 0 { ((c.d[0], c.d[1]), bank[1]) } else { ((c.d[4], c.d[5]), bank[5]) };
                    assert_eq!(actual, (lo, if mode & 1 != 0 { hi } else { saved }), "{text} trial {trial}");
                    assert_eq!(c.fpscr(), initial | cpu.state().fpsr, "{text}");
                }
            }
        }
    }
    Ok(())
}

#[test]
fn half_step_fz16() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    let mut bank = [0; 32];
    bank[2] = 0xfc00_7c00_8001_0001;
    bank[4] = 0x8001_0001_fc00_7c00;
    for (word, expected) in [(0xf2120f14, 0x4000_4000_4000_4000), (0xf2320f14, 0x3e00_3e00_3e00_3e00)] {
        assert_eq!(c.restore_vfp(bank, 1 << 19), Ok(()));
        assert_eq!(one(&mut c, word)?, Stop::Budget);
        assert_eq!((c.d[0], c.fpscr()), (expected, 1 << 19));
    }
    Ok(())
}

#[test]
fn exclusive_sequences() -> TestResult {
    for (load, store, clear, t, size) in [
        (0xe1910f9fu32, 0xe1813f92u32, 0xf57ff01fu32, false, 4),
        (0xe1d10f9f, 0xe1c13f92, 0xf57ff01f, false, 1),
        (0xe1f10f9f, 0xe1e13f92, 0xf57ff01f, false, 2),
        (0xe1b14f9f, 0xe1a13f96, 0xf57ff01f, false, 8),
        (0xe8510f01, 0xe8412301, 0xf3bf8f2f, true, 4),
        (0xe8d10f4f, 0xe8c12f43, 0xf3bf8f2f, true, 1),
        (0xe8d10f5f, 0xe8c12f53, 0xf3bf8f2f, true, 2),
        (0xe8d1457f, 0xe8c16773, 0xf3bf8f2f, true, 8),
    ] {
        let m = fixture()?;
        let mut c = m.new_a32_cpu()?;
        let code = |x: u32| if t { x.rotate_left(16) } else { x };
        c.thumb = t;
        c.r[1] = 0x2000;
        c.r[2] = 0x12345678;
        c.r[6] = c.r[2];
        c.r[7] = 0x9abcdef0;
        for event in [0, 1, 2, 3] {
            assert_eq!(one(&mut c, code(load))?, Stop::Budget);
            match event {
                1 => assert_eq!(one(&mut c, code(clear))?, Stop::Budget),
                2 => assert_eq!(one(&mut c, if t { 0xdf00 } else { 0xef000000 })?, Stop::Svc(0)),
                3 => {
                    let state = c.r;
                    let psr = c.cpsr();
                    assert_eq!(c.restore(state, psr), Ok(()));
                }
                _ => (),
            }
            assert_eq!(one(&mut c, code(store))?, Stop::Budget);
            assert_eq!(c.r[3], u32::from(event != 0));
            assert_eq!(one(&mut c, code(store))?, Stop::Budget);
            assert_eq!(c.r[3], 1);
        }
        let mut value = [0; 8];
        m.read(if t && size == 4 { 0x2004 } else { 0x2000 }, &mut value)?;
        assert_eq!(value.get(..size).ok_or("store size")?, 0x9abcdef012345678u64.to_le_bytes().get(..size).ok_or("store size")?);
    }
    Ok(())
}

fn reference_step(a: &crate::Engine, cpu: &mut crate::Cpu<'_>, word: u32) -> TestResult {
    a.write(4096, &word.to_le_bytes())?;
    cpu.state().pc = 4096;
    assert!(matches!(cpu.run(1, crate::RunFlags::EXACT)?, crate::Event::Yield(crate::YieldReason::Budget)), "{word:08x}");
    Ok(())
}

struct Structure {
    arm: u32,
    target: u32,
    regs: u8,
    stride: usize,
    wide: bool,
}

fn structures(load: u32, mut compare: impl FnMut(Structure) -> TestResult) -> TestResult {
    let multiple = [(0, 4, 1), (0, 4, 2), (2, 4, 1), (8, 2, 2), (4, 3, 1), (4, 3, 2), (6, 3, 1), (7, 1, 1), (8, 2, 1), (8, 2, 2), (10, 2, 1)];
    for (ty, (op, regs, stride)) in (0u32..).zip(multiple) {
        for size in 0..if matches!(op, 2 | 6 | 7 | 10) { 4 } else { 3 } {
            let wide = ty == 3;
            let arm = 0xf4000000 | ty << 8 | size << 6;
            let target = 0x0c000000 | op << 12 | size << 10 | u32::from(wide) << 30;
            compare(Structure { arm, target, regs, stride, wide })?;
        }
    }
    for size in 0..3 {
        for n in 0..4 {
            let regs = u8::try_from(n + 1)?;
            let base = 0x0d000000 | (n & 1) << 21 | (n & 2) << 12;
            for lane in 0..(8 >> size) {
                let arm = 0xf4800000 | n << 8 | size << 10 | lane << (size + 5);
                let target = base | size << 14 | lane << (size + 10);
                compare(Structure { arm, target, regs, stride: 1, wide: false })?;
            }
            if load == 1 {
                for spaced in [0, 1] {
                    let wide = n == 0 && spaced == 1;
                    let arm = 0xf4800c00 | n << 8 | size << 6 | spaced << 5;
                    let target = base | 0xc000 | size << 10 | u32::from(wide) << 30;
                    compare(Structure { arm, target, regs, stride: 1 + index(spaced), wide })?;
                }
            }
        }
    }
    Ok(())
}

// A64 has contiguous lists only. Map spaced D registers into
// consecutive V registers, packing two D registers for VLD2.4D.
impl Structure {
    fn compare(&self, c: &mut GuestCpu<'_>, (a, cpu): (&crate::Engine, &mut crate::Cpu<'_>), seed: &mut u64) -> TestResult {
        let (arm, target) = (self.arm, self.target);
        for trial in 0..5 {
            let mut data = [0; 32];
            for (k, byte) in (0u8..).zip(&mut data) {
                *byte = if trial == 0 { k } else { low8(random(seed)) };
            }
            a.write(8192, &data)?;
            c.engine.write(8192, &data)?;
            c.d = core::array::from_fn(|_| random(seed));
            c.r[1] = 8192;
            c.r[2] = 37;
            cpu.state().x[1] = 8192;
            cpu.state().x[2] = 37;
            let mut expected = c.d;
            for j in 0..self.regs {
                let k = 16 + usize::from(j) * self.stride;
                let &[lo, hi] = c.d.get(k..).and_then(|d| d.first_chunk()).ok_or("source pair")?;
                cpu.state().set_v_pair(Reg::new(j), (lo, hi));
            }
            reference_step(a, cpu, target)?;
            assert_eq!(one(c, arm)?, Stop::Budget, "{arm:08x}");
            for j in 0..self.regs {
                let k = 16 + usize::from(j) * self.stride;
                let (lo, hi) = cpu.state().v_pair(Reg::new(j));
                let [first, second] = expected.get_mut(k..).and_then(|d| d.first_chunk_mut()).ok_or("destination pair")?;
                *first = lo;
                if self.wide {
                    *second = hi;
                }
            }
            assert_eq!(c.d, expected, "{arm:08x} {target:08x}");
            assert_eq!(u64::from(c.r[1]), cpu.state().x[1]);
            let mut buf = [0; 32];
            let mut other = [0; 32];
            a.read(8192, &mut buf)?;
            c.engine.read(8192, &mut other)?;
            assert_eq!(buf, other, "{arm:08x} {target:08x}");
        }
        Ok(())
    }
}

#[test]
fn structure_counterparts() -> TestResult {
    let a = crate::Engine::new()?;
    a.map(4096, 4096, Prot::R | Prot::X)?;
    a.map(8192, 4096, Prot::R | Prot::W)?;
    let mut cpu = a.new_cpu()?;
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    let mut seed = 0x87d6e011ca0b17u64;
    for t in [true, false] {
        c.thumb = t;
        for load in [0u32, 1] {
            for (post, wb) in [(2, 0x820000), (13, 0x9f0000), (15, 0)] {
                structures(load, |mut form| {
                    form.arm |= load << 21 | 0x00410000 | post;
                    if t {
                        form.arm = (form.arm ^ 0x0d000000).rotate_left(16);
                    }
                    form.target |= load << 22 | wb | 32;
                    form.compare(&mut c, (&a, &mut cpu), &mut seed)
                })?;
            }
        }
    }
    Ok(())
}

fn lanes(a: &crate::Engine, cpu: &mut crate::Cpu<'_>, c: &mut GuestCpu<'_>, value: u64) -> TestResult {
    let t = c.thumb;
    let code = |x: u32| if t { x.rotate_left(16) } else { x };
    for (size, sz) in (0..).zip([0x400000, 32, 0]) {
        for q in 0..2 {
            c.r[0] = low32(value);
            cpu.state().x[0] = value;
            reference_step(a, cpu, 0x0e000c00 | q << 30 | 1 << (16 + size))?;
            assert_eq!(one(c, code(0xee800b10 | sz | q << 21))?, Stop::Budget);
            let (lo, hi) = cpu.state().v_pair(Reg::new(0));
            assert_eq!(c.d[0], lo);
            if q == 1 {
                assert_eq!(c.d[1], hi);
            }
        }
        for index in 0..(8 >> size) {
            let byte = index << size;
            let offset = (byte & 4) << 19 | (byte & 3) << 5;
            let lane = (2 * index + 1) << (16 + size);
            for (op, target) in [(0, 0x4e001c00), (0x100000, if size == 2 { 0x0e003c00 } else { 0x0e002c00 }), (0x900000, 0x0e003c00)] {
                if size == 2 && op == 0x900000 {
                    continue;
                }
                c.d[0] = value;
                c.r[0] = !low32(value);
                cpu.state().x[0] = !value;
                cpu.state().set_v_pair(Reg::new(0), (value, 0));
                reference_step(a, cpu, target | lane)?;
                assert_eq!(one(c, code(0xee000b10 | sz | op | offset))?, Stop::Budget);
                assert_eq!(c.d[0], cpu.state().v_pair(Reg::new(0)).0);
                assert_eq!(c.r[0], low32(cpu.state().x[0]));
            }
        }
    }
    Ok(())
}

fn tables(a: &crate::Engine, cpu: &mut crate::Cpu<'_>, c: &mut GuestCpu<'_>, (value, trial): (u64, u32)) -> TestResult {
    let t = c.thumb;
    let code = |x: u32| if t { x.rotate_left(16) } else { x };
    for ext in 0..2 {
        for len in 1..=4 {
            let index = if trial < 4 { 0x07080f1017181f20 } else { value & 0x3f3f3f3f3f3f3f3f };
            c.d[0] = value;
            c.d[6] = index;
            cpu.state().set_v_pair(Reg::new(0), (value, 0));
            cpu.state().set_v_pair(Reg::new(3), (index, 0));
            for (k, d) in (0..4).zip(&mut c.d[2..6]) {
                *d = value.rotate_left(7 * k);
            }
            // A64 tables are whole Q registers. Force indices in the
            // unused half of a final Q out of range for odd lengths.
            let indices = index.to_le_bytes().map(|i| if u32::from(i) >= 8 * len { 255 } else { i });
            cpu.state().set_v_pair(Reg::new(3), (u64::from_le_bytes(indices), 0));
            cpu.state().set_v_pair(Reg::new(1), (c.d[2], c.d[3]));
            cpu.state().set_v_pair(Reg::new(2), (c.d[4], c.d[5]));
            reference_step(a, cpu, 0x0e030020 | ((len - 1) / 2) << 13 | ext << 12)?;
            let w = 0xf3b20806 | (len - 1) << 8 | ext << 6;
            assert_eq!(one(c, code(if t { w | 0x0c000000 } else { w }))?, Stop::Budget);
            assert_eq!(c.d[0], cpu.state().v_pair(Reg::new(0)).0);
        }
    }
    Ok(())
}

#[test]
fn transfer_counterparts() -> TestResult {
    let a = crate::Engine::new()?;
    a.map(4096, 4096, Prot::R | Prot::X)?;
    let mut cpu = a.new_cpu()?;
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    let mut seed = 0x203040506070809u64;
    for trial in 0..24 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let value = match trial {
            0 => 0,
            1 => u64::MAX,
            2 => 0x8000800080008000,
            _ => seed,
        };
        for t in [false, true] {
            c.thumb = t;
            lanes(&a, &mut cpu, &mut c, value)?;
            tables(&a, &mut cpu, &mut c, (value, trial))?;
        }
    }
    Ok(())
}

#[test]
fn vector_controls_and_it_restart() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    // A separately rounded product of (1 + 2^-23) and (1 - 2^-23)
    // cancels -1 exactly. Fusing retains the negative residual.
    c.fpscr = FPCR_RMODE;
    c.d[0] = 0xbf800000;
    c.d[2] = 0x3f800001;
    c.d[4] = 0x3f7ffffe;
    assert_eq!(one(&mut c, 0xf2020d14)?, Stop::Budget);
    assert_eq!((c.d[0], c.fpscr()), (0, FPCR_RMODE | FPSR_IXC));
    c.d[0] = 0xbf800000;
    assert_eq!(one(&mut c, 0xf2020c14)?, Stop::Budget);
    assert_eq!(c.d[0], 0xa8800000);
    c.d[2] = 0x7f80000000000001;
    c.d[4] = 0x000000007f800000;
    assert_eq!(one(&mut c, 0xf2020f14)?, Stop::Budget);
    assert_eq!(c.d[0], 0x4000000040000000);
    assert_eq!(c.fpscr(), FPCR_RMODE | FPSR_IXC | FPSR_IDC);
    assert_eq!(one(&mut c, 0xf2220f14)?, Stop::Budget);
    assert_eq!(c.d[0], 0x3fc000003fc00000);

    // Failed IT predicate, then a data abort in a live slot and its retry.
    c.thumb = true;
    c.it = 8;
    c.r[1] = 0x2ff0;
    let before = c.d;
    let load = 0x020df921; // VLD1.8 {D0-D3}, [R1]!
    assert_eq!(one(&mut c, load)?, Stop::Budget);
    assert_eq!((c.it, c.d, c.r[1]), (0, before, 0x2ff0));
    c.it = 8;
    c.apsr = 1 << 30;
    assert_eq!(one(&mut c, load)?, Stop::fault(0x3000, Access::Read, Cause::Translation));
    assert_eq!((c.it, c.d, c.r[1]), (8, before, 0x2ff0));
    m.map(0x3000, 4096, Prot::R | Prot::W)?;
    m.write(0x2ff0, &[0xa5; 32])?;
    assert_eq!(super::observed(&mut c, 1)?, Stop::Budget);
    assert_eq!((c.it, c.r[1]), (0, 0x3010));
    assert_eq!(&c.d[..4], &[0xa5a5a5a5a5a5a5a5; 4]);
    Ok(())
}

#[test]
fn monitor_scope_and_abort() -> TestResult {
    let m = fixture()?;
    let mut first = m.new_a32_cpu()?;
    let mut other = m.new_a32_cpu()?;
    first.r[1] = 0x2000;
    other.r[1] = 0x2000;
    first.r[2] = 17;
    let (load, store) = (0xe1910f9f, 0xe1813f92);
    assert_eq!(one(&mut first, load)?, Stop::Budget);
    assert_eq!(one(&mut other, store)?, Stop::Budget);
    assert_eq!(other.r[3], 1);
    assert_eq!(one(&mut first, 0xf57ff05f)?, Stop::Budget);
    assert_eq!(one(&mut first, store)?, Stop::Budget);
    assert_eq!(first.r[3], 0);
    assert_eq!(one(&mut first, load)?, Stop::Budget);
    assert_eq!(one(&mut first, 0xe1c13f92)?, Stop::Budget); // STREXB of the same value
    assert_eq!(first.r[3], 0);
    assert_eq!(one(&mut first, store)?, Stop::Budget);
    assert_eq!(first.r[3], 1);
    assert_eq!(one(&mut first, 0xe1d10f9f)?, Stop::Budget); // LDREXB
    first.r[2] = 0x12345678;
    assert_eq!(one(&mut first, store)?, Stop::Budget);
    assert_eq!(first.r[3], 0);
    assert_eq!(one(&mut first, 0xe1d10f9f)?, Stop::Budget);
    assert_eq!(one(&mut first, store)?, Stop::Budget); // upper bytes are nonzero
    assert_eq!(first.r[3], 0);
    assert_eq!(one(&mut first, load)?, Stop::Budget);
    assert_eq!(one(&mut first, 0xe5810000)?, Stop::Budget); // STR of the loaded word
    assert_eq!(one(&mut first, store)?, Stop::Budget);
    assert_eq!(first.r[3], 1);
    assert_eq!(one(&mut first, load)?, Stop::Budget);
    first.r[1] = 0x3000;
    assert_eq!(one(&mut first, load)?, Stop::fault(0x3000, Access::Read, Cause::Translation));
    first.r[1] = 0x2000;
    assert_eq!(one(&mut first, store)?, Stop::Budget);
    assert_eq!(first.r[3], 1);
    assert_eq!(one(&mut first, load)?, Stop::Budget);
    m.write(0x2000, &12u32.to_le_bytes())?;
    assert_eq!(one(&mut first, store)?, Stop::Budget);
    assert_eq!(first.r[3], 1);
    Ok(())
}

#[test]
fn modified_immediate_counterparts() -> TestResult {
    let a = crate::Engine::new()?;
    a.map(4096, 4096, Prot::R | Prot::X)?;
    let mut cpu = a.new_cpu()?;
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for cmode in 0..16 {
        for op in 0..=1 {
            if cmode == 15 && op == 1 {
                continue;
            }
            for q in 0..=1 {
                for byte in 0u32..256 {
                    let arm = 0xf2800010 | q << 6 | op << 5 | cmode << 8 | (byte & 128) << 17 | (byte & 112) << 12 | byte & 15;
                    let target = 0x0f000400 | q << 30 | op << 29 | cmode << 12 | (byte >> 5) << 16 | (byte & 31) << 5;
                    c.d[0] = 0x129134abeefa0103;
                    c.d[1] = !c.d[0];
                    cpu.state().set_v_pair(Reg::new(0), (c.d[0], c.d[1]));
                    reference_step(&a, &mut cpu, target)?;
                    let (lo, hi) = cpu.state().v_pair(Reg::new(0));
                    c.thumb = byte & 1 != 0;
                    let encoding = if c.thumb { (0xef000000 | (arm & 0xffffff) | (arm & 0x1000000) << 4).rotate_left(16) } else { arm };
                    assert_eq!(one(&mut c, encoding)?, Stop::Budget);
                    assert_eq!((c.d[0], c.d[1]), (lo, if q == 1 { hi } else { !0x129134abeefa0103 }), "{arm:08x}");
                }
            }
        }
    }
    Ok(())
}

#[test]
fn armv8_simd_it_placement() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.thumb = true;
    for word in [0xff020f14u32, 0xff220f54, 0xffba0504, 0xffbb03c4] {
        for it in [1, 8] {
            for flags in [0, 1 << 30] {
                c.it = it;
                c.apsr = flags;
                c.d[0] = u64::MAX;
                let before = (c.d, c.fpscr());
                assert_eq!(one(&mut c, word.rotate_left(16))?, Stop::Undefined);
                assert_eq!((c.it, c.r[15], c.d, c.fpscr()), (it, 0x1000, before.0, before.1));
            }
        }
        c.it = 0;
        assert_eq!(one(&mut c, word.rotate_left(16))?, Stop::Budget);
    }
    Ok(())
}

#[test]
fn armv8_simd_store_beats() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.d.fill(u64::MAX);
    for t in [false, true] {
        c.thumb = t;
        for (ty, len, first) in [(2, 3, 2), (6, 6, 4), (10, 12, 8), (11, 16, 16)] {
            let word = 0xf4c1000du32 | ty << 8;
            for cut in 1..len {
                m.write(0x2ff0, &[0; 16])?;
                c.r[1] = 0x3000 - cut;
                let insn = if t { (word ^ 0x0d000000).rotate_left(16) } else { word };
                assert_eq!(one(&mut c, insn)?, Stop::fault(0x3000, Access::Write, Cause::Translation));
                assert_eq!(c.r[1], 0x3000 - cut);
                let mut actual = [0; 16];
                m.read(0x2ff0, &mut actual)?;
                let mut expected = [0; 16];
                if cut >= first {
                    let start = 16 - index(cut);
                    expected.get_mut(start..start + index(first)).ok_or("store prefix")?.fill(255);
                }
                assert_eq!(actual, expected);
            }
        }
    }
    Ok(())
}
