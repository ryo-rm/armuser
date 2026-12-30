use armuser_core::ffi::*;
// Expected outcomes in the hardware oracle. The engine always returns a RawEvent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    Budget,
    Undefined,
    Unpredictable,
    Unsupported,
    Breakpoint,
    Counter,
    Fault { address: u32, access: Access, cause: Cause },
    Svc(u32),
}
#[path = "../../../tests/unit/classes/a32_event.rs"]
mod event;
use event::{observed, TestResult};
#[path = "a32_replay/readings.rs"]
mod readings;
#[path = "../src/a32/vfp/reference.rs"]
mod reference;
#[path = "../src/a32/thumb/simd_it.rs"]
mod simd_it;
#[path = "../src/a32/vfp/oracle.rs"]
mod vfp_oracle;
use armuser_core::{
    __private::{
        a32::{Access, Cause, Engine, GuestCpu, State},
        index,
    },
    Prot,
};
use std::{collections::BTreeMap, env, fs, path::PathBuf};

// The recorder cannot see SSBS in the status register; the reads that follow a write show it.
const SSBS: u32 = 1 << 23;
const PC: u32 = 0x30000100;
const FETCH: u32 = 0x32000ffe;
const DATA: u32 = 0x31000f80;

const INTEGER_INPUT: usize = 204;
const INTEGER_OUTPUT: usize = 212;
const VFP_BYTES: usize = 32 * 8 + 4;

fn vfp_regset(extension: &[u8]) -> Option<([u64; 32], u32)> {
    // The v4 record ends after its integer fields.
    if extension.is_empty() {
        return None;
    }
    let (regs, status) = extension.split_at(256);
    let regs: &[[u8; 8]; 32] = regs.as_chunks::<8>().0.try_into().unwrap();
    Some((regs.map(u64::from_le_bytes), u32::from_le_bytes(status.try_into().unwrap())))
}

// Linux NT_ARM_VFP reads bit 19 as zero on the Pi, including between VMSR and
// a guest VMRS that returns it set. Compare the latter through the full GPR.
const NT_ARM_VFP_MASK: u32 = !(1 << 19);

fn vfp_difference(state: &State, extension: &[u8], mask: u32) -> Option<String> {
    let (bank, fpscr) = vfp_regset(extension)?;
    for (reg, (&value, expected)) in state.d.iter().zip(bank).enumerate() {
        if value != expected {
            return Some(format!("d{reg} {value:#018x}, Pi {expected:#018x}"));
        }
    }
    (state.fpscr() & mask != fpscr).then(|| format!("FPSCR {:#010x}, Pi {fpscr:#010x}", state.fpscr()))
}

fn words(record: &[u8]) -> Vec<u32> {
    record.as_chunks::<4>().0.iter().copied().map(u32::from_le_bytes).collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Format {
    V4,
    V5,
    V6,
    V7,
    V8, // v9 changes only the ITSTATE inputs, with the same forms and row layout.
    V10,
    V11,
    V12,
    V13, // v13 widens a row to seven successor words and adds sequences.
    V14, // v14 keeps the v13 rows and adds the cryptographic and CRC32 instructions.
    V15, // v15 keeps the v14 rows and adds half-precision floating point.
    V16, // v16 keeps the v15 rows and adds scalar floating point in IT blocks and status words with should-be-one fields that are not one.
}

impl Format {
    fn input(self) -> usize {
        match self {
            Self::V4 => INTEGER_INPUT,
            Self::V5 => 464,
            Self::V6 | Self::V7 | Self::V8 | Self::V10 | Self::V11 | Self::V12 => 480,
            Self::V13 | Self::V14 | Self::V15 | Self::V16 => 496,
        }
    }
    fn output(self) -> usize {
        match self {
            Self::V4 => INTEGER_OUTPUT,
            Self::V5 => 472,
            Self::V6 | Self::V7 | Self::V8 | Self::V10 | Self::V11 | Self::V12 | Self::V13 | Self::V14 | Self::V15 | Self::V16 => 600,
        }
    }
    fn bank(self, row: &[u8], offset: usize) -> &[u8] {
        &row[offset..offset + if self == Self::V4 { 0 } else { VFP_BYTES }]
    }
}

fn check_coverage(forms: &str, format: Format) {
    let mut counts = BTreeMap::new();
    for form in forms.lines() {
        *counts.entry(form).or_insert(0usize) += 1;
    }
    let baseline = match format {
        Format::V4 => include_str!("../../../tests/difftest/a32/coverage-v4.txt"),
        Format::V5 => include_str!("../../../tests/difftest/a32/coverage-v5.txt"),
        Format::V6 | Format::V7 | Format::V8 | Format::V10 | Format::V11 | Format::V12 | Format::V13 | Format::V14 | Format::V15 | Format::V16 => {
            include_str!("../../../tests/difftest/a32/coverage-v6.txt")
        }
    };
    let extra = if matches!(
        format,
        Format::V7 | Format::V8 | Format::V10 | Format::V11 | Format::V12 | Format::V13 | Format::V14 | Format::V15 | Format::V16
    ) {
        include_str!("../../../tests/difftest/a32/coverage-v7-extra.txt")
    } else {
        ""
    };
    for row in baseline.lines().chain(extra.lines()) {
        let (form, expected) = row.split_once(' ').unwrap();
        assert_eq!(counts.remove(form), Some(expected.parse().unwrap()), "A32 per-form coverage changed for {form}");
    }
    if matches!(format, Format::V8 | Format::V10 | Format::V11 | Format::V12 | Format::V13 | Format::V14 | Format::V15 | Format::V16) {
        let mut groups = BTreeMap::new();
        for (id, n) in counts {
            *groups.entry(id.split(['/', '.']).next().unwrap()).or_insert(0usize) += n;
        }
        let dsp = if matches!(format, Format::V10 | Format::V11 | Format::V12 | Format::V13 | Format::V14 | Format::V15 | Format::V16) {
            include_str!("../../../tests/difftest/a32/coverage-v10-extra.txt")
        } else {
            ""
        };
        let extra = if matches!(format, Format::V11 | Format::V12 | Format::V13 | Format::V14 | Format::V15 | Format::V16) {
            include_str!("../../../tests/difftest/a32/coverage-v11-extra.txt")
        } else {
            ""
        };
        let observed = if matches!(format, Format::V12 | Format::V13 | Format::V14 | Format::V15 | Format::V16) {
            include_str!("../../../tests/difftest/a32/coverage-v12-extra.txt")
        } else {
            ""
        };
        let sequences = if matches!(format, Format::V13 | Format::V14 | Format::V15 | Format::V16) {
            include_str!("../../../tests/difftest/a32/coverage-v13-extra.txt")
        } else {
            ""
        };
        let crypto = if matches!(format, Format::V14 | Format::V15 | Format::V16) {
            include_str!("../../../tests/difftest/a32/coverage-v14-extra.txt")
        } else {
            ""
        };
        let system =
            if matches!(format, Format::V15 | Format::V16) { include_str!("../../../tests/difftest/a32/coverage-v15-extra.txt") } else { "" };
        let status = if format == Format::V16 { include_str!("../../../tests/difftest/a32/coverage-v16-extra.txt") } else { "" };
        for row in include_str!("../../../tests/difftest/a32/coverage-v8-extra.txt")
            .lines()
            .chain(dsp.lines())
            .chain(extra.lines())
            .chain(observed.lines())
            .chain(sequences.lines())
            .chain(crypto.lines())
            .chain(system.lines())
            .chain(status.lines())
        {
            let (class, expected) = row.split_once(' ').unwrap();
            assert_eq!(groups.remove(class), Some(expected.parse().unwrap()), "{class}");
        }
        assert!(groups.is_empty());
        return;
    }
    assert!(counts.is_empty(), "Unexpected A32 forms: {counts:?}");
}

type Witnesses = BTreeMap<&'static str, std::collections::BTreeSet<u32>>;

fn witness(witnesses: &mut Witnesses, input: &[u32], retired: bool) -> bool {
    if !retired || !predicate(input) {
        return false;
    }
    let w = input[0];
    let (isa, word) = if input[17] & 32 == 0 {
        ("A32", w)
    } else if w & 0xffff >= 0xe800 {
        ("T32", w.rotate_left(16))
    } else {
        ("T16", w & 65535)
    };
    // A constrained word can retire on this Pi. Check the encoding oracle's operand rules
    // independently of the emulator and of the generator's positive/negative labels.
    let thumb = isa == "T32";
    if let Some(class) = vfp_oracle::classify(word, thumb) {
        if class.is_err() || thumb && word >> 28 == 15 && itstate(input[17]) != 0 {
            return false;
        }
    }
    witnesses.entry(isa).or_default().insert(word);
    true
}

fn check_inventory(witnesses: &Witnesses, format: Format) {
    let integer = include_str!("../../../tests/difftest/a32/encoding-forms.txt");
    let scalar = if format == Format::V4 { "" } else { include_str!("../../../tests/difftest/a32/vfp-forms.txt") };
    for row in integer.lines().chain(scalar.lines()).filter(|r| !r.starts_with("//")) {
        let mut fields = row.split_whitespace();
        let isa = fields.next().unwrap();
        let form = fields.next().unwrap();
        assert!(
            fields.any(|cube| {
                let (mask, value) = cube.split_once('/').unwrap();
                let hex = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).unwrap();
                let (mask, value) = (hex(mask), hex(value));
                witnesses.get(isa).is_some_and(|words| words.iter().any(|w| w & mask == value))
            }),
            "no legal retired {isa} witness for {form}"
        );
    }
}

#[test]
fn generated_coverage() -> TestResult {
    use std::process::Command;
    let dir = env::temp_dir().join(format!("armuser-a32-coverage-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let generator = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/difftest/a32/gen.ts");
    let status = Command::new("node").arg(generator).arg(&dir).arg("--v16").status().expect("run the corpus generator");
    assert!(status.success());
    assert_eq!(fs::read_to_string(dir.join("corpus.inputs")).unwrap(), include_str!("../../../tests/difftest/a32/inputs-v16.sha256"));
    let result = replay(&dir, Format::V16, Oracle::Coverage);
    fs::remove_dir_all(dir)?;
    result
}

#[test]
#[should_panic(expected = "A32 per-form coverage changed")]
fn rejects_reduced_coverage() {
    check_coverage("nop/e320f000\n", Format::V6);
}

#[cfg(all(target_os = "wasi", feature = "jit", not(armuser_a32_replay)))]
#[path = "a32_replay/differential.rs"]
mod differential;

#[test]
#[ignore = "requires the ARM host recording"]
fn pi_vectors() -> TestResult {
    let dir = PathBuf::from(env::var_os("ARMUSER_A32_RECORDING").expect("set ARMUSER_A32_RECORDING to the Pi recording directory"));
    let inputs = PathBuf::from(env::var_os("ARMUSER_A32_CORPUS").expect("use the CTest replay fixture"));
    let format = match env::var("ARMUSER_A32_FORMAT").unwrap().as_str() {
        "v4" => Format::V4,
        "v5" => Format::V5,
        "v6" => Format::V6,
        "v7" => Format::V7,
        "v16" => Format::V16,
        "v15" => Format::V15,
        "v14" => Format::V14,
        "v13" => Format::V13,
        "v12" => Format::V12,
        "v11" => Format::V11,
        "v10" => Format::V10,
        "v8" | "v9" => Format::V8,
        other => panic!("unknown format {other}"),
    };
    let result = fs::read(dir.join("vectors.bin")).expect("missing A32 Pi recording");
    replay(&inputs, format, Oracle::Compare(&result))
}

#[test]
#[ignore = "emulator-generated smoke only"]
fn emulator_smoke() -> TestResult {
    let inputs = PathBuf::from(env::var_os("ARMUSER_A32_CORPUS").unwrap());
    let manifest = fs::read_to_string(inputs.join("corpus.inputs")).unwrap();
    let format = if manifest == include_str!("../../../tests/difftest/a32/inputs-v16.sha256") {
        Format::V16
    } else if manifest == include_str!("../../../tests/difftest/a32/inputs-v15.sha256") {
        Format::V15
    } else if manifest == include_str!("../../../tests/difftest/a32/inputs-v14.sha256") {
        Format::V14
    } else if manifest == include_str!("../../../tests/difftest/a32/inputs-v13.sha256") {
        Format::V13
    } else if manifest == include_str!("../../../tests/difftest/a32/inputs-v12.sha256") {
        Format::V12
    } else if manifest == include_str!("../../../tests/difftest/a32/inputs-v11.sha256") {
        Format::V11
    } else if manifest == include_str!("../../../tests/difftest/a32/inputs-v10.sha256") {
        Format::V10
    } else if manifest == include_str!("../../../tests/difftest/a32/inputs-v8.sha256")
        || manifest == include_str!("../../../tests/difftest/a32/inputs-v9.sha256")
    {
        Format::V8
    } else if manifest == include_str!("../../../tests/difftest/a32/inputs-v7.sha256") {
        Format::V7
    } else {
        Format::V6
    };
    let mut frames = Vec::new();
    replay(&inputs, format, Oracle::Generate(&mut frames))?;
    replay(&inputs, format, Oracle::Compare(&frames))
}

#[cfg_attr(armuser_a32_replay, allow(dead_code))]
enum Oracle<'a> {
    Coverage,
    Generate(&'a mut Vec<u8>),
    Compare(&'a [u8]),
}

fn replay(inputs: &std::path::Path, format: Format, mut source: Oracle<'_>) -> TestResult {
    let result = match source {
        Oracle::Compare(bytes) => bytes,
        _ => &[],
    };
    let corpus = fs::read(inputs.join("corpus.bin")).expect("missing A32 corpus");
    let forms = fs::read_to_string(inputs.join("forms.txt")).expect("missing A32 form index");
    let stride = format.input();
    let output_size = format.output();
    check_coverage(&forms, format);
    assert_eq!(corpus.len(), forms.lines().count() * stride);
    assert!(result.len().is_multiple_of(output_size), "partial step record");
    let mut frames = result.chunks_exact(output_size);
    let mut witnesses = Witnesses::new();
    let mut predicates = BTreeMap::new();
    let mut positive = BTreeMap::new();
    let m = Engine::new_a32().unwrap();
    m.map(u64::from((PC & !4095) - 4096), 12288, Prot::R | Prot::X).unwrap();
    m.map(u64::from(FETCH & !4095), 4096, Prot::R | Prot::X).unwrap();
    m.map(u64::from(DATA & !4095), 4096, Prot::R | Prot::W).unwrap();
    #[cfg(all(armuser_a32_replay, feature = "jit"))]
    {
        let mut config = armuser_core::JitConfig::default();
        config.threshold = 0;
        m.jit_enable(&config).unwrap();
    }
    let diagnose = env::var_os("ARMUSER_A32_DIAGNOSE").is_some();
    let mut readings = readings::Readings::default();
    #[cfg(all(armuser_a32_replay, feature = "jit"))]
    let mut coverage = BTreeMap::new();
    let mut mismatches = BTreeMap::new();
    m.write(u64::from(PC + 8), &[3, 0, 7, 0, 5, 0, 11, 0]).unwrap();
    for (i, (src, id)) in corpus.chunks_exact(stride).zip(forms.lines()).enumerate() {
        let input = words(src);
        let follow = input[50];
        let page = if follow == 2 { FETCH + 2 } else { DATA + 128 };
        let successors = if matches!(
            format,
            Format::V6 | Format::V7 | Format::V8 | Format::V10 | Format::V11 | Format::V12 | Format::V13 | Format::V14 | Format::V15 | Format::V16
        ) {
            &input[117..117 + index(input[116])]
        } else {
            &[]
        };
        install_code(&m, &input, successors);
        if follow == 5 {
            m.map(u64::from(page), 4096, Prot::NONE).unwrap();
        }
        if follow == 7 {
            m.map(u64::from(page), 4096, Prot::R).unwrap();
            for j in 0..32 {
                m.write(u64::from(page + j * 4), &(0x76543210u32 ^ (j * 0x01010101)).to_le_bytes()).unwrap();
            }
        }
        m.write(u64::from(DATA), &src[72..200]).unwrap();
        let pass = predicate(&input);
        *predicates.entry(id).or_insert(0usize) += usize::from(pass);
        let form = id.split_once('/').unwrap().0;
        let name = form.strip_prefix("t-").unwrap_or(form);
        let mut cpu = m.new_a32_cpu().unwrap();
        cpu.restore(input[1..17].try_into().unwrap(), input[17]).unwrap();
        if let Some((bank, fpscr)) = vfp_regset(format.bank(src, INTEGER_INPUT)) {
            cpu.restore_vfp(bank, fpscr).unwrap();
        }
        let uninterrupted = follow == 6;
        let last = if uninterrupted || follow == 7 { 0 } else { usize::from(follow != 0) + successors.len() };
        let mut final_row = None;
        for step in 0..=last {
            if step == 1 && matches!(follow, 1 | 2 | 5) {
                if follow == 5 {
                    m.unmap(u64::from(page), 4096).unwrap();
                }
                let (prot, value) = if follow != 2 { (Prot::R | Prot::W, 0x76543210) } else { (Prot::R | Prot::X, input[0] >> 16) };
                m.map(u64::from(page), 4096, prot).unwrap();
                m.write(u64::from(page), &value.to_le_bytes()).unwrap();
                if matches!(
                    format,
                    Format::V6
                        | Format::V7
                        | Format::V8
                        | Format::V10
                        | Format::V11
                        | Format::V12
                        | Format::V13
                        | Format::V14
                        | Format::V15
                        | Format::V16
                ) && follow != 2
                {
                    for j in 1..32 {
                        m.write(u64::from(page + j * 4), &(value ^ (j * 0x01010101)).to_le_bytes()).unwrap();
                    }
                }
            }
            let expected = if step == 0 { expected_stop(name, &input, format) } else { Stop::Budget };
            #[cfg(all(armuser_a32_replay, feature = "jit"))]
            let before = m.jit_stats();
            let budget = if uninterrupted { 1 + u64::try_from(successors.len())? } else { 1 };
            let stop = observed(&mut cpu, budget)?;
            #[cfg(all(armuser_a32_replay, feature = "jit"))]
            {
                let after = m.jit_stats();
                let (calls, helpers, first) = armuser_core::__private::a32::replay::take();
                let inline = (after.insns - before.insns).checked_sub(u64::from(helpers)).unwrap();
                let row = coverage.entry(form).or_insert([0u64; 6]);
                if step == 0 {
                    row[0] += 1;
                    row[1] += u64::from(!first && inline != 0);
                    row[2] += u64::from(!first && inline != 0 && pass);
                    row[3] += u64::from(first);
                }
                row[4] += inline;
                row[5] += u64::from(calls);
                assert!(after.entries > before.entries, "{id} case {i} step {step}");
                let retired = match stop {
                    Stop::Budget if uninterrupted => budget,
                    Stop::Budget | Stop::Svc(_) => 1,
                    _ => 0,
                };
                assert_eq!(after.insns - before.insns, retired, "{id} case {i} step {step}");
            }
            let repaired = follow == 7 || step == 1 && matches!(follow, 1 | 5);
            let dst = match &mut source {
                Oracle::Compare(_) => Some(frames.next().expect("missing recorded step")),
                _ => None,
            };
            if step == 0 && pass && matches!(expected, Stop::Budget | Stop::Svc(_)) {
                let trap = dst.is_none_or(|row| row[..4] == 5u32.to_le_bytes());
                let retired = witness(&mut witnesses, &input, trap && stop == expected);
                *positive.entry(id).or_insert(0usize) += usize::from(retired);
            }
            if step == last {
                final_row = dst;
            }
            let Some(dst) = dst else {
                assert_eq!(stop, expected, "{id} case {i} step {step}");
                if let Oracle::Generate(out) = &mut source {
                    smoke_frame(out, &cpu, &m, stop, repaired, uninterrupted);
                }
                if expected == Stop::Unsupported {
                    break;
                }
                continue;
            };
            let oracle = words(dst);
            if diagnose
                && matches!(
                    format,
                    Format::V6
                        | Format::V7
                        | Format::V8
                        | Format::V10
                        | Format::V11
                        | Format::V12
                        | Format::V13
                        | Format::V14
                        | Format::V15
                        | Format::V16
                )
            {
                readings.observe(name, step, &input, &oracle);
            }
            let detail = difference(&m, &mut cpu, name, &input, &oracle, &dst[72..200], (stop, expected));
            let refused = matches!(expected, Stop::Unpredictable | Stop::Unsupported);
            let extension = if refused { format.bank(src, INTEGER_INPUT) } else { format.bank(dst, INTEGER_OUTPUT) };
            let mask = if refused { u32::MAX } else { NT_ARM_VFP_MASK };
            let detail = detail.or_else(|| vfp_difference(&cpu, extension, mask));
            let detail = detail.or_else(|| {
                if !repaired {
                    return None;
                }
                let mut after = [0; 128];
                m.read(u64::from(page), &mut after).unwrap();
                if matches!(
                    format,
                    Format::V6
                        | Format::V7
                        | Format::V8
                        | Format::V10
                        | Format::V11
                        | Format::V12
                        | Format::V13
                        | Format::V14
                        | Format::V15
                        | Format::V16
                ) && after != dst[472..]
                {
                    return Some("repaired page differs".to_owned());
                }
                (after[..4] != oracle[52].to_le_bytes()).then(|| "repaired word differs".to_owned())
            });
            if let Some(detail) = detail {
                let example = format!("case {i} step {step} instruction {:08x}: {detail}", input[0]);
                if diagnose {
                    eprintln!("{id}: {example}");
                }
                let (count, _) = mismatches
                    .entry(
                        if matches!(
                            format,
                            Format::V8 | Format::V10 | Format::V11 | Format::V12 | Format::V13 | Format::V14 | Format::V15 | Format::V16
                        ) {
                            form
                        } else {
                            id
                        },
                    )
                    .or_insert((0usize, example));
                *count += 1;
            }
            // The run stopped at the first instruction: the recorded steps after it are not replayed.
            if expected == Stop::Unsupported {
                frames.by_ref().take(last - step).for_each(drop);
                break;
            }
        }
        if matches!(format, Format::V13 | Format::V14 | Format::V15 | Format::V16) && form.contains("-seq-") {
            // The same instructions in one run, against the state the last single step recorded.
            let count = 1 + u64::try_from(successors.len())?;
            m.write(u64::from(DATA), &src[72..200]).unwrap();
            cpu.restore(input[1..17].try_into().unwrap(), input[17]).unwrap();
            if let Some((bank, fpscr)) = vfp_regset(format.bank(src, INTEGER_INPUT)) {
                cpu.restore_vfp(bank, fpscr).unwrap();
            }
            #[cfg(all(armuser_a32_replay, feature = "jit"))]
            let before = m.jit_stats();
            let stop = observed(&mut cpu, count)?;
            #[cfg(all(armuser_a32_replay, feature = "jit"))]
            {
                let after = m.jit_stats();
                armuser_core::__private::a32::replay::take();
                assert_eq!(after.insns - before.insns, count, "{id} case {i} run");
            }
            if let Some(row) = final_row {
                let oracle = words(row);
                let detail = difference(&m, &mut cpu, name, &input, &oracle, &row[72..200], (stop, Stop::Budget));
                let detail = detail.or_else(|| vfp_difference(&cpu, format.bank(row, INTEGER_OUTPUT), NT_ARM_VFP_MASK));
                if let Some(detail) = detail {
                    let example = format!("case {i} run of {count} instructions {:08x}: {detail}", input[0]);
                    if diagnose {
                        eprintln!("{id}: {example}");
                    }
                    mismatches.entry(form).or_insert((0usize, example)).0 += 1;
                }
            } else {
                assert_eq!(stop, Stop::Budget, "{id} case {i} run");
            }
        }
        if matches!(follow, 1 | 2 | 5 | 7) {
            m.unmap(u64::from(page), 4096).unwrap();
        }
    }
    assert!(frames.next().is_none(), "extra recorded step");
    #[cfg(all(armuser_a32_replay, feature = "jit"))]
    for (form, [cases, inline, passed, helper, instructions, calls]) in &coverage {
        println!("inline {form} {cases} {inline} {passed} {helper} {instructions} {calls}");
    }
    #[cfg(all(armuser_a32_replay, feature = "jit"))]
    if matches!(format, Format::V11 | Format::V12 | Format::V13 | Format::V14 | Format::V15 | Format::V16) {
        let pins = fs::read_to_string(inputs.join("inline.txt")).unwrap();
        assert!(!pins.is_empty());
        for row in pins.lines() {
            let (form, count) = row.split_once(' ').unwrap();
            let actual = coverage.remove(form).expect("unknown or duplicate inline form")[1];
            assert_eq!(actual, count.parse::<u64>().unwrap(), "inline coverage changed for {form}");
        }
        for (form, v) in &coverage {
            assert_eq!(v[1], 0, "unpinned inline coverage for {form}");
        }
    }
    readings.report();
    if !mismatches.is_empty() {
        let total: usize = mismatches.values().map(|(count, _)| count).sum();
        for (id, (count, first)) in &mismatches {
            eprintln!("{id}: {count} mismatches, first {first}");
        }
        panic!("{total} mismatching cases across {} forms", mismatches.len());
    }
    check_executed(predicates);
    check_executed(positive);
    check_inventory(&witnesses, format);
    if matches!(source, Oracle::Compare(_)) {
        eprintln!("{} cases, zero mismatches", corpus.len() / stride);
    }
    Ok(())
}

fn expected_stop(name: &str, input: &[u32], format: Format) -> Stop {
    // Narrow UDF and IT placement checks take priority over the predicate.
    let psr = input[17];
    let thumb = psr & 32 != 0;
    if !thumb && ["hlt", "hvc", "smc", "eret"].iter().any(|trap| name.starts_with(&format!("extra-undefined-{trap}"))) {
        return Stop::Undefined;
    }
    if name.starts_with("extra-breakpoint-") {
        return Stop::Breakpoint;
    }
    if thumb && (input[0] & 0xff00 == 0xde00 && input[0] & 0xffff != 0xde01 || input[0] == 0x8010_f3af && itstate(psr) != 0) {
        return Stop::Undefined;
    }
    let narrow = input[0] & 0xffff;
    if thumb && (0xb640..=0xb65f).contains(&narrow) {
        return if narrow & 8 == 0 { Stop::Budget } else { Stop::Unsupported };
    }
    if !thumb && input[0] & 0xfff1_00f0 == 0xf101_0000 {
        return if input[0] & 512 == 0 { Stop::Budget } else { Stop::Unsupported };
    }
    let word = input[0].rotate_left(16);
    let wide_trap = word & 0xfff0_f000 == 0xf7f0_a000 && word != 0xf7f0_a000;
    if thumb && itstate(psr) != 0 && input[0] >> 16 != 0 && vfp_oracle::refused_in_it(word) {
        return Stop::Undefined;
    }
    if thumb && itstate(psr) != 0 && (narrow & 0xff00 == 0xb600 || (0xba80..=0xbabf).contains(&narrow) || wide_trap) {
        return Stop::Undefined;
    }
    if thumb && itstate(psr) != 0 && name.starts_with("extra-undefined-") && name != "extra-undefined-wfi" {
        return Stop::Undefined;
    }
    if thumb
        && itstate(psr) != 0
        && (simd_it::forbidden(input[0].rotate_left(16))
            || simd_it::extension(input[0].rotate_left(16))
            || simd_it::crc_forbidden(input[0].rotate_left(16)))
    {
        return Stop::Undefined;
    }
    if name == "v-refused-it" {
        return Stop::Unpredictable;
    }
    // Control flow is refused anywhere but last in a block, and the IT-excluded forms in any slot, passing or not.
    if let Some(kind) = name.strip_prefix("extra-refusal-it-") {
        let it = itstate(psr);
        if if kind == "outside" { it != 0 } else { it & 7 != 0 } {
            return Stop::Unpredictable;
        }
    }
    if !predicate(input) {
        return Stop::Budget;
    }
    if (name.starts_with("extra-sys-msr") || name.starts_with("extra-sys-sbo-msr")) && writes_endianness(input) {
        return Stop::Unsupported;
    }
    let bits = if thumb { input[0].rotate_left(16) } else { input[0] };
    let access = if bits & (1 << 20) != 0 { Access::Read } else { Access::Write };
    if name.ends_with("plain-store-align") {
        return Stop::Fault { address: DATA + 1, access: Access::Write, cause: Cause::Alignment };
    }
    if name.starts_with("neon-") || name.starts_with("sync-") {
        let access = if name.starts_with("neon-vst") { Access::Write } else { Access::Read };
        if name.ends_with("-align") {
            return Stop::Fault { address: DATA + 1, access, cause: Cause::Alignment };
        }
        if name.ends_with("-page") {
            return Stop::Fault { address: DATA + 128, access, cause: if input[50] == 5 { Cause::Permission } else { Cause::Translation } };
        }
    }
    match name {
        n if n.ends_with("-align") && n.starts_with("extra-half-") => Stop::Fault { address: DATA + 1, access, cause: Cause::Alignment },
        n if n.ends_with("-fault") && n.starts_with("extra-half-") => {
            Stop::Fault { address: DATA + 128, access, cause: if input[50] == 5 { Cause::Permission } else { Cause::Translation } }
        }
        // The hardware raises SIGILL for these in every trial; the thread register that user mode writes is the exception, and so is Thumb MSR.
        "extra-refused-msr-pc" if !thumb => Stop::Undefined,
        "extra-refused-cp15-pc" if (if thumb { word } else { input[0] }) & 0x0fef_0fff != 0x0e0d_0f50 => Stop::Undefined,
        n if n.starts_with("extra-refused-") || n == "extra-dsp-pc" => Stop::Unpredictable,
        "extra-odd-q" => Stop::Undefined,
        n if n.starts_with("extra-breakpoint-") => Stop::Breakpoint,
        n if n.starts_with("extra-undefined-") => Stop::Undefined,
        "extra-sys-sbo-hint" if input[0] & 0xff == 3 => Stop::Undefined, // WFI
        "extra-ro-store" => Stop::Fault { address: DATA + 128, access: Access::Write, cause: Cause::Permission },
        n if n.starts_with("v-refused-") => Stop::Unpredictable,
        "v-x-padding-ia" | "v-x-padding-db" | "v-multiple-x" if format == Format::V5 && bits & (1 << 22) != 0 => Stop::Unpredictable,
        n if n.starts_with("v-list-fault-") => {
            Stop::Fault { address: DATA + 128, access, cause: if input[50] == 5 { Cause::Permission } else { Cause::Translation } }
        }
        "v-unaligned-list" | "v-unaligned-scalar" => {
            let base = input[1 + index(bits >> 16 & 15)];
            let db = bits >> 24 & 1 != 0 && bits >> 23 & 1 == 0;
            Stop::Fault { address: base - if db { (bits & 255) * 4 } else { 0 }, access, cause: Cause::Alignment }
        }
        "v-mem-fault" | "v-scalar-guard" | "v-multiple-fault" | "v-mem-alignment" | "v-mem-cross" => {
            if name == "v-mem-alignment" {
                Stop::Fault { address: DATA + 1, access, cause: Cause::Alignment }
            } else {
                Stop::Fault { address: DATA + 128, access, cause: Cause::Translation }
            }
        }
        "v-pc-store" | "v-pc-multiple" | "extra-half-vstr-pc" if thumb => Stop::Undefined,
        "v-pc-store" | "v-pc-multiple" | "extra-half-vstr-pc" if input[0] & (1 << 20) == 0 => {
            Stop::Fault { address: (input[16] + 8) & !3, access: Access::Write, cause: Cause::Permission }
        }
        "bx-pc" if input[16] & 2 != 0 => Stop::Unpredictable,
        "load-target" if input[18] & 3 == 2 => Stop::Unpredictable,
        "dual-retry" => {
            Stop::Fault { address: DATA + 128, access: if input[0] & 16 == 0 { Access::Write } else { Access::Read }, cause: Cause::Translation }
        }
        "fetch-retry" => Stop::Fault { address: FETCH + 2, access: Access::Fetch, cause: Cause::Translation },
        "predicated-fault" => Stop::Fault { address: 0, access: Access::Read, cause: Cause::Translation },
        "undefined" | "v-unallocated" | "v-id" => Stop::Undefined,
        "data-fault" => Stop::Fault { address: 0, access: Access::Read, cause: Cause::Translation },
        "store-fault" => Stop::Fault { address: 0, access: Access::Write, cause: Cause::Translation },
        "unaligned-pc" | "alignment-fault" => Stop::Fault { address: DATA + 1, access: Access::Read, cause: Cause::Alignment },
        "second-word-fault" => Stop::Fault { address: DATA + 128, access: Access::Read, cause: Cause::Translation },
        "svc" => Stop::Svc(0),
        n if n.starts_with("extra-svc-") => Stop::Svc(if thumb { input[0] & 0xff } else { input[0] & 0xff_ffff }),
        _ => Stop::Budget,
    }
}

// An MSR from a register whose x field is written with E set: the engine stops, where the hardware turns to big-endian data.
fn writes_endianness(input: &[u32]) -> bool {
    let word = if input[17] & 32 != 0 { input[0].rotate_left(16) } else { input[0] };
    let (mask, register) = if input[17] & 32 != 0 { (word >> 8 & 15, word >> 16 & 15) } else { (word >> 16 & 15, word & 15) };
    let register_form = input[17] & 32 != 0 || word & 0x0200_0000 == 0;
    register_form && mask & 2 != 0 && input[1 + index(register)] & 0x200 != 0
}

fn difference(
    m: &Engine,
    cpu: &mut GuestCpu<'_>,
    name: &str,
    input: &[u32],
    oracle: &[u32],
    recorded_memory: &[u8],
    (stop, expected): (Stop, Stop),
) -> Option<String> {
    if stop != expected {
        return Some(format!("stop {stop:?}, expected {expected:?}"));
    }
    // UNPREDICTABLE operands and the E bit are local refusals. Keep the raw implementation
    // outcome visible in diagnose mode and verify the local stop is restartable.
    if matches!(expected, Stop::Unpredictable | Stop::Unsupported) {
        if env::var_os("ARMUSER_A32_DIAGNOSE").is_some() {
            eprintln!(
                "{name}: refused locally (ARMv8-A UNPREDICTABLE), Pi signal {} code {} address {:#x} PC {:#x}",
                oracle[0], oracle[51], oracle[50], oracle[16]
            );
        }
        let mut mem = [0; 128];
        m.read(u64::from(DATA), &mut mem).unwrap();
        return (words(&mem) != input[18..50] || cpu.r != input[1..17] || cpu.cpsr() != input[17]).then(|| "refusal changed guest state".into());
    }
    // Linux ARM SIGBUS/BUS_ADRALN and SIGSEGV/SEGV_MAPERR both use si_code 1.
    let (signal, addr, code) = match stop {
        Stop::Undefined | Stop::Unsupported => (4, input[16], 1), // SIGILL/ILL_ILLOPC
        Stop::Fault { address, cause: Cause::Alignment, .. } => (7, address, 1),
        Stop::Fault { address, cause: Cause::Translation, .. } => (11, address, 1),
        Stop::Fault { address, cause: Cause::Permission, .. } => (11, address, 2),
        Stop::Svc(_) if oracle[51] == 0 => (5, oracle[50], 0),
        Stop::Breakpoint => (5, input[16], 1),
        _ if input[50] == 6 => (5, oracle[50], 1),
        _ => (5, oracle[50], 2), // SIGTRAP/TRAP_TRACE; si_addr retained verbatim.
    };
    let pi_signal = (oracle[0], oracle[50], oracle[51]);
    if name == "v-id" && oracle[0] == 5 {
        return Some(format!("VMRS retired on the Pi: r1={:#010x}, expected an EL0 undefined instruction", oracle[2]));
    }
    if (signal, addr, code) != pi_signal {
        return Some(format!("signal {signal}/{addr:#x}/{code}, Pi {}/{:#x}/{}", pi_signal.0, pi_signal.1, pi_signal.2));
    }
    // The Pi returns from close(-1) before the single-step trap.
    if matches!(stop, Stop::Svc(_)) {
        if (cpu.r[7], cpu.r[0]) != (6, u32::MAX) {
            return Some("expected close(-1)".into());
        }
        cpu.r[0] = (-9i32).cast_unsigned();
    }
    for (r, &value) in cpu.r.iter().enumerate() {
        // The loaded non-base destinations are UNKNOWN on Data Abort. Check our retry policy locally.
        if name == "dual-retry" && matches!(stop, Stop::Fault { access: Access::Read, .. }) && matches!(r, 0 | 3) {
            continue;
        }
        let expected =
            if (name == "second-word-fault" && r == 1) || (name == "alignment-fault" && matches!(r, 0 | 2)) { input[1 + r] } else { oracle[1 + r] };
        if value != expected {
            return Some(format!("r{r} {value:#010x}, expected {expected:#010x}"));
        }
    }
    if cpu.cpsr() & !SSBS != oracle[17] {
        return Some(format!("CPSR {:#010x}, Pi {:#010x}", cpu.cpsr(), oracle[17]));
    }
    let mut memory = [0; 128];
    m.read(u64::from(DATA), &mut memory).unwrap();
    let unknown = unknown_stm_word(input);
    if let Some((addr, i)) =
        (DATA..).zip(0..128).find(|&(addr, i)| memory[i] != recorded_memory[i] && unknown.is_none_or(|word| addr.wrapping_sub(word) >= 4))
    {
        return Some(format!("memory at {:#x}: {:#04x}, Pi {:#04x}", addr, memory[i], recorded_memory[i]));
    }
    None
}

// In narrow STM, only the word for a non-first base in the list is UNKNOWN.
fn unknown_stm_word(input: &[u32]) -> Option<u32> {
    let h = input[0];
    if input[17] & 32 == 0 || h & 0xf800 != 0xc000 || !predicate(input) {
        return None;
    }
    let rn = h >> 8 & 7;
    let lower = h & ((1 << rn) - 1);
    (lower != 0 && h & (1 << rn) != 0).then(|| input[1 + index(rn)].wrapping_add(lower.count_ones() * 4))
}

#[test]
#[should_panic(expected = "zero executed cases")]
fn rejects_skipped_form() {
    check_executed(BTreeMap::from([("move-eq", 0)]));
}

fn check_executed(executed: BTreeMap<&str, usize>) {
    for (form, count) in executed {
        assert!(count > 0, "zero executed cases for {form}");
    }
}

fn itstate(psr: u32) -> u32 {
    (psr >> 25 & 3) | (psr >> 8 & 252)
}

// Count cases whose predicate passed independently of the emulator's result.
fn predicate(input: &[u32]) -> bool {
    let psr = input[17];
    let word = input[0];
    let first = word & 65535;
    let it = itstate(psr);
    let cond = if psr & 32 == 0 {
        word >> 28
    } else if it != 0 {
        it >> 4
    } else if (0xd000..0xde00).contains(&first) {
        first >> 8 & 15
    } else if first & 0xf800 == 0xf000 && word >> 16 & 0xd000 == 0x8000 && first >> 6 & 15 < 14 {
        first >> 6 & 15
    } else {
        14
    };
    let [n, z, c, v] = [31, 30, 29, 28].map(|i| psr >> i & 1u32 != 0);
    (match cond >> 1 {
        0 => z,
        1 => c,
        2 => n,
        3 => v,
        4 => c && !z,
        5 => n == v,
        6 => !z && n == v,
        _ => return true,
    }) != (cond & 1 != 0)
}

#[test]
fn checks_last_d_register_and_fpscr_separately() {
    let state = State::default();
    let mut extension = [0; VFP_BYTES];
    extension[255] = 0x80;
    extension[256] = 1;
    assert!(vfp_difference(&state, &extension, NT_ARM_VFP_MASK).unwrap().starts_with("d31 "));
    extension[255] = 0;
    assert!(vfp_difference(&state, &extension, NT_ARM_VFP_MASK).unwrap().starts_with("FPSCR "));
}

fn install_code(m: &Engine, input: &[u32], next: &[u32]) {
    let (pc, thumb, follow) = (input[16], input[17] & 32 != 0, input[50]);
    if follow == 2 {
        m.write(u64::from(pc), &input[0].to_le_bytes()[..2]).unwrap();
        return;
    }
    let start = pc & !3;
    let mut code = [0u8; 48];
    code[8..16].copy_from_slice(&[3, 0, 7, 0, 5, 0, 11, 0]);
    if start != PC {
        let word = if thumb { input[0].rotate_left(16) } else { input[0] };
        let base = (pc + if thumb { 4 } else { 8 }) & !3;
        let off = (word & 255) * 4;
        let target = if word >> 23 & 1 != 0 { base + off } else { base - off };
        for j in 0..4 {
            let addr = target - 4 + 4 * j;
            let bytes = input[18 + index(j)].to_le_bytes();
            if (start..start + 24).contains(&addr) {
                let i = index(addr - start);
                code[i..i + 4].copy_from_slice(&bytes);
            } else {
                m.write(u64::from(addr), &bytes).unwrap();
            }
        }
    }
    let implicit = match follow {
        3 => Some(0x2107),
        4 if thumb => Some(0x2ba4ee73),
        4 => Some(0xee732ba4),
        _ => None,
    };
    let mut i = index(pc - start);
    for w in [input[0]].iter().chain(next).copied().chain(implicit) {
        let len = if thumb && w & 0xffff < 0xe800 { 2 } else { 4 };
        code[i..i + len].copy_from_slice(&w.to_le_bytes()[..len]);
        i += len;
    }
    // A sequence that does not fit in six words replaces twelve; the word at PC + 32 then belongs to it.
    let extent = i + if follow == 6 { 4 } else { 0 };
    if extent > 24 {
        assert!(start == PC && extent <= 48);
        if extent <= 32 {
            code[32..36].copy_from_slice(&input[18].to_le_bytes());
        }
        m.write(u64::from(start), &code).unwrap();
    } else {
        m.write(u64::from(start), &code[..24]).unwrap();
        m.write(u64::from(PC + 32), &input[18].to_le_bytes()).unwrap();
    }
}

// This stream stays in memory in the explicitly named smoke test.
fn smoke_frame(out: &mut Vec<u8>, cpu: &GuestCpu<'_>, m: &Engine, stop: Stop, repaired: bool, uninterrupted: bool) {
    let mut row = [0u32; 150];
    row[1..17].copy_from_slice(&cpu.r);
    row[17] = cpu.cpsr();
    let (sig, addr, code) = match stop {
        Stop::Undefined | Stop::Unsupported => (4, cpu.r[15], 1),
        Stop::Fault { address, cause: Cause::Alignment, .. } => (7, address, 1),
        Stop::Fault { address, cause: Cause::Permission, .. } => (11, address, 2),
        Stop::Fault { address, .. } => (11, address, 1),
        Stop::Svc(_) => {
            row[1] = (-9i32).cast_unsigned();
            (5, 0, 0)
        }
        _ if uninterrupted => (5, 0, 1),
        _ => (5, 0, 2),
    };
    (row[0], row[50], row[51]) = (sig, addr, code);
    let mut mem = [0; 128];
    m.read(u64::from(DATA), &mut mem).unwrap();
    row[18..50].copy_from_slice(&words(&mem));
    for (pair, d) in row[53..117].as_chunks_mut::<2>().0.iter_mut().zip(cpu.d) {
        let [a, b, c, d, e, f, g, h] = d.to_le_bytes();
        *pair = [u32::from_le_bytes([a, b, c, d]), u32::from_le_bytes([e, f, g, h])];
    }
    row[117] = cpu.fpscr() & NT_ARM_VFP_MASK;
    if repaired {
        m.read(u64::from(DATA + 128), &mut mem).unwrap();
        row[118..].copy_from_slice(&words(&mem));
        row[52] = row[118];
    }
    for w in row {
        out.extend_from_slice(&w.to_le_bytes());
    }
}

#[test]
fn faults_and_out_of_bank_x_lists_cannot_witness_a_form() {
    let mut found = Witnesses::new();
    let mut input = [0; 18];
    for word in [0xeca1fb05, 0xeca10b22, 0xec511b12, 0xeefa2a4f] {
        input[0] = word;
        witness(&mut found, &input, true);
    }
    input[0] = 0xeca1eb05;
    witness(&mut found, &input, false);
    assert!(found.is_empty());
    witness(&mut found, &input, true);
    assert!(found["A32"].contains(&input[0]));
}

#[test]
fn checked_register_banks() {
    let a64 = armuser_core::Engine::new().unwrap();
    let native = a64.new_cpu().unwrap();
    // The stopped native CPU must reject a read through the other register bank.
    unsafe {
        assert!(Engine::arm_regs(native.as_raw()).is_none());
    }
    let arm = Engine::new_a32().unwrap();
    // The typed ARM handle exposes only the ARM CPU constructor.
    let mut cpu = arm.new_a32_cpu().unwrap();
    // The stopped handle is alive and exclusively held here.
    unsafe {
        assert!(armu_cpu_state_ptr(cpu.as_raw()).is_null());
        assert_eq!(armu_sysreg_write(cpu.as_raw(), 0, 0), ARMU_ERR_ARG);
    }
    cpu.r[15] = 1;
    assert!(cpu.run(1, 0).is_err());
}

#[test]
fn no_a64_feature_bits() {
    let arm = Engine::new_a32().unwrap();
    let mut bits = [u64::MAX];
    // The stopped engine and output buffer live throughout the query.
    unsafe {
        assert_eq!(armu_engine_features(arm.as_raw(), bits.as_mut_ptr(), 1), ARMU_OK);
    }
    assert_eq!(bits, [0]);
}
