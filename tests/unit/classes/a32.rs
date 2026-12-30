#![forbid(unsafe_code)]

use super::*;

pub(super) fn fixture() -> TestResult<Engine> {
    let m = Engine::new_a32()?;
    m.map(0x1000, 4096, Prot::R | Prot::X)?;
    m.map(0x2000, 4096, Prot::R | Prot::W)?;
    Ok(m)
}

pub(super) fn one(cpu: &mut GuestCpu<'_>, word: u32) -> TestResult<Stop> {
    cpu.r[15] = 0x1000;
    cpu.engine.write(0x1000, &word.to_le_bytes())?;
    observed(cpu, 1)
}

#[test]
fn conditions() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for flags in 0..16 {
        let [n, z, carry, v] = [8, 4, 2, 1].map(|bit| flags & bit != 0);
        for (cond, pass) in
            [z, !z, carry, !carry, n, !n, v, !v, carry && !z, !carry || z, n == v, n != v, !z && n == v, z || n != v, true].into_iter().enumerate()
        {
            c.apsr = flags << 28;
            c.r[0] = 0;
            assert_eq!(one(&mut c, (u32::try_from(cond)?) << 28 | 0x03a00001)?, Stop::Budget);
            assert_eq!(c.r[0], u32::from(pass));
        }
    }
    assert_eq!(one(&mut c, 0xf3a00001)?, Stop::Budget);
    c.apsr = 0;
    assert_eq!(one(&mut c, 0x07f000f0)?, Stop::Budget); // UDFEQ with Z clear
    Ok(())
}

#[test]
fn arithmetic_and_pc() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.r[1] = 0x7fff_ffff;
    c.apsr = 0x080f0000;
    assert_eq!(one(&mut c, 0xe2910001)?, Stop::Budget); // adds r0,r1,#1
    assert_eq!((c.r[0], c.apsr), (1 << 31, 0x980f0000));
    c.r[1] = u32::MAX;
    assert_eq!(one(&mut c, 0xe2910001)?, Stop::Budget);
    assert_eq!((c.r[0], c.apsr), (0, 0x680f0000));
    assert_eq!(one(&mut c, 0xe1a0000f)?, Stop::Budget);
    assert_eq!(c.r[0], 0x1008);
    assert_eq!(one(&mut c, 0xe1a0f000)?, Stop::Budget);
    assert_eq!(c.r[15], 0x1008);
    assert_eq!(one(&mut c, 0xe1b0f000)?, Stop::Unpredictable);
    Ok(())
}

#[test]
fn shifter() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.r[1] = 0x80000001;
    for (kind, cases) in [
        [(0x80000001, 1), (2, 1), (0, 1), (0, 0)],
        [(0x80000001, 1), (0x40000000, 1), (0, 1), (0, 0)],
        [(0x80000001, 1), (0xc0000000, 1), (u32::MAX, 1), (u32::MAX, 1)],
        [(0x80000001, 1), (0xc0000000, 1), (0x80000001, 1), (0xc0000000, 1)],
    ]
    .into_iter()
    .enumerate()
    {
        for (n, (val, carry)) in [0, 1, 32, 33].into_iter().zip(cases) {
            c.r[2] = n;
            c.apsr = 1 << 29;
            assert_eq!(one(&mut c, 0xe1b00211 | (u32::try_from(kind)?) << 5)?, Stop::Budget);
            assert_eq!((c.r[0], c.apsr >> 29 & 1), (val, carry));
        }
    }
    for (word, val) in [(0xe1b00021, 0), (0xe1b00041, u32::MAX), (0xe1b00061, 0x40000000)] {
        c.apsr = 0;
        assert_eq!(one(&mut c, word)?, Stop::Budget);
        assert_eq!((c.r[0], c.apsr >> 29 & 1), (val, 1));
    }
    Ok(())
}

#[test]
fn wide_and_multiply() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for word in [0xe30a0bcd, 0xe3410234] {
        assert_eq!(one(&mut c, word)?, Stop::Budget);
    }
    assert_eq!(c.r[0], 0x1234abcd);
    c.r[2] = u32::MAX;
    c.r[3] = 2;
    for (word, hi) in [(0xe0810392, 1), (0xe0c10392, u32::MAX)] {
        assert_eq!(one(&mut c, word)?, Stop::Budget);
        assert_eq!((c.r[1], c.r[0]), (hi, u32::MAX - 1));
    }
    c.r[1] = 3;
    assert_eq!(one(&mut c, 0xe0201392)?, Stop::Budget);
    assert_eq!(c.r[0], 1);
    assert_eq!(one(&mut c, 0xe0100392)?, Stop::Budget);
    assert_eq!(c.apsr >> 28, 8);
    Ok(())
}

#[test]
fn branches_and_svc() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    assert_eq!(one(&mut c, 0xebfffffd)?, Stop::Budget);
    assert_eq!((c.r[15], c.r[14]), (0xffc, 0x1004));
    assert_eq!(one(&mut c, 0xef123456)?, Stop::Svc(0x123456));
    assert_eq!(c.r[15], 0x1004);
    for word in [0xe12fff10, 0xe12fff30, 0xfb000000] {
        c.thumb = false;
        c.r[0] = 0x100b;
        assert_eq!(one(&mut c, word)?, Stop::Budget);
        assert_eq!(c.r[15], 0x100a);
        assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    }
    Ok(())
}

#[test]
fn transfers() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.r[1] = 0x2000;
    c.r[0] = 0x80ff;
    assert_eq!(one(&mut c, 0xe1e100b2)?, Stop::Budget); // strh r0,[r1,#2]!
    assert_eq!(c.r[1], 0x2002);
    for (word, val) in [(0xe1d100d0, u32::MAX), (0xe1d100f0, 0xffff80ff), (0xe5d10001, 0x80), (0xe4910004, 0x80ff)] {
        assert_eq!(one(&mut c, word)?, Stop::Budget);
        assert_eq!(c.r[0], val);
    }
    assert_eq!(c.r[1], 0x2006);
    assert_eq!(one(&mut c, 0xe4911004)?, Stop::Unpredictable);
    c.r[1] = 0x2fff;
    assert_eq!(one(&mut c, 0xe4810004)?, Stop::fault(0x3000, Access::Write, Cause::Translation));
    assert_eq!(c.r[1], 0x2fff);
    let mut last = [1];
    m.read(0x2fff, &mut last)?;
    assert_eq!(last, [0]);
    c.r[15] = 0x2000;
    assert_eq!(observed(&mut c, 1)?, Stop::fault(0x2000, Access::Fetch, Cause::Permission));
    Ok(())
}

#[test]
fn multiple() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for (mode, first, end) in [(0, 0x200c, 0x2008), (1, 0x2010, 0x2018), (2, 0x2008, 0x2008), (3, 0x2014, 0x2018)] {
        c.r[13] = 0x2010;
        c.r[0] = 3;
        c.r[3] = 7;
        assert_eq!(one(&mut c, 0xe82d0009 | mode << 23)?, Stop::Budget);
        assert_eq!(c.r[13], end);
        let mut data = [0; 8];
        m.read(first, &mut data)?;
        assert_eq!(data, [3, 0, 0, 0, 7, 0, 0, 0]);
        c.r[13] = 0x2010;
        assert_eq!(one(&mut c, 0xe83d0006 | mode << 23)?, Stop::Budget);
        assert_eq!((c.r[1], c.r[2], c.r[13]), (3, 7, end));
    }
    assert_eq!(one(&mut c, 0xe8bd2001)?, Stop::Unpredictable);
    assert_eq!(one(&mut c, 0xe92d0000)?, Stop::Unpredictable);
    Ok(())
}

#[test]
fn data_processing_register_forms() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    // R1 = 6, R2 = 3, carry clear. Logical forms preserve V and take C from the shifter.
    let results = [
        (2, 1),
        (5, 1),
        (3, 2),
        (0xffff_fffd, 8),
        (9, 0),
        (9, 0),
        (2, 2),
        (0xffff_fffc, 8),
        (2, 1),
        (5, 1),
        (3, 2),
        (9, 0),
        (7, 1),
        (3, 1),
        (4, 1),
        (!3u32, 9),
    ];
    for (op, (result, nzcv)) in results.into_iter().enumerate() {
        for sets_flags in [false, true] {
            let test = (8..12).contains(&op);
            if test && !sets_flags {
                continue;
            }
            c.apsr = 0x180a0000;
            c.r[..3].copy_from_slice(&[0xdead, 6, 3]);
            let rn = if matches!(op, 13 | 15) { 0 } else { 1 };
            let insn = 0xe0000002 | (u32::try_from(op)?) << 21 | u32::from(sets_flags) << 20 | rn << 16;
            assert_eq!(one(&mut c, insn)?, Stop::Budget);
            assert_eq!(c.r[0], if test { 0xdead } else { result });
            assert_eq!(c.apsr, if sets_flags { nzcv << 28 | 0x080a0000 } else { 0x180a0000 }, "opcode {op}");
        }
    }
    // TEQ with a rotated immediate: the rotation supplies C, and V stays set.
    c.apsr = 0x10000000;
    assert_eq!(one(&mut c, 0xe3310102)?, Stop::Budget);
    assert_eq!(c.apsr >> 28, 11);
    Ok(())
}

#[test]
fn register_offset_and_transfer_overlap() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.r[..3].copy_from_slice(&[0xfe, 0x2010, 4]);
    assert_eq!(one(&mut c, 0xe7610082)?, Stop::Budget); // strb r0,[r1,-r2,lsl #1]!
    assert_eq!(c.r[1], 0x2008);
    assert_eq!(one(&mut c, 0xe19100d2)?, Stop::Budget); // ldrsb r0,[r1,r2]
    assert_eq!(c.r[0], 0);
    c.r[2] = 0;
    assert_eq!(one(&mut c, 0xe19100d2)?, Stop::Budget);
    assert_eq!(c.r[0], 0xffff_fffe);
    c.r[1] = 0x2020;
    assert_eq!(one(&mut c, 0xe8a1000a)?, Stop::Budget);
    let mut data = [0; 4];
    m.read(0x2020, &mut data)?;
    assert_eq!(u32::from_le_bytes(data), 0x2020);
    assert_eq!(c.r[1], 0x2028);
    for word in [0xe8a10003, 0xe8bd8000 | 1 << 13, 0xe1e110b2, 0xe7a1000f, 0xe5dff000, 0xe12fff3f] {
        assert_eq!(one(&mut c, word)?, Stop::Unpredictable, "{word:08x}");
    }
    Ok(())
}

#[test]
fn pc_load_and_budget() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for (i, word) in [0xe320f000u32, 0xe28f0008, 0xeafffffc].into_iter().enumerate() {
        m.write(u64::from(0x1000 + 4 * u32::try_from(i)?), &word.to_le_bytes())?;
    }
    c.r[15] = 0x1000;
    c.request_stop();
    assert_eq!(c.run(0, 0)?.code, ARMU_YIELD_STOP_REQUEST);
    assert_eq!(observed(&mut c, 7)?, Stop::Budget);
    assert_eq!((c.r[0], c.r[15]), (0x1014, 0x1004));
    m.write(0x2000, &0x1013u32.to_le_bytes())?;
    c.r[13] = 0x2000;
    assert_eq!(one(&mut c, 0xe8bd8000)?, Stop::Budget);
    assert_eq!((c.r[15], c.r[13]), (0x1012, 0x2004));
    c.thumb = false;
    c.r[1] = 0x2001;
    assert_eq!(one(&mut c, 0xe591f000)?, Stop::fault(0x2001, Access::Read, Cause::Alignment));
    c.r[1] = 0x1000;
    assert_eq!(one(&mut c, 0xe5810000)?, Stop::fault(0x1000, Access::Write, Cause::Permission));
    Ok(())
}

#[test]
fn address_wrap_and_fetch_permissions() -> TestResult {
    let m = Engine::new_a32()?;
    m.map(0xfffff000, 4096, Prot::X)?;
    m.map(0, 4096, Prot::R | Prot::W)?;
    let mut c = m.new_a32_cpu()?;
    m.write(0xfffffffc, &0xe59f0000u32.to_le_bytes())?;
    m.write(4, &0xaabbccddu32.to_le_bytes())?;
    c.r[15] = 0xfffffffc;
    assert_eq!(observed(&mut c, 1)?, Stop::Unpredictable);
    assert_eq!((c.r[0], c.r[15]), (0, 0xfffffffc));
    c.r[15] = 0;
    assert_eq!(observed(&mut c, 1)?, Stop::fault(0, Access::Fetch, Cause::Permission));
    // A privileged host read may inspect the image, a guest load may not.
    assert!(m.read(0xfffffffc, &mut [0; 4]).is_ok());
    m.map(0x1000, 4096, Prot::X)?;
    c.r[1] = 0xfffffffc;
    assert_eq!(one(&mut c, 0xe5910000)?, Stop::fault(0xfffffffc, Access::Read, Cause::Permission));
    assert!(m.write(u64::from(u32::MAX), &[1, 2]).is_err());
    assert!(m.map(0xfffff000, 8192, Prot::R).is_err());
    Ok(())
}

#[test]
fn ldm_base_survives_abort_and_retry() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.r[0] = 0x2ffc;
    m.write(0x2ffc, &0x1234u32.to_le_bytes())?;
    let stop = one(&mut c, 0xe8900003)?;
    assert_eq!((c.r[0], c.r[15]), (0x2ffc, 0x1000));
    assert_eq!(stop, Stop::fault(0x3000, Access::Read, Cause::Translation));
    m.map(0x3000, 4096, Prot::R)?;
    m.write(0x3000, &0x5678u32.to_le_bytes())?;
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!(&c.r[..2], &[0x1234, 0x5678]);
    Ok(())
}

#[test]
fn multiple_cannot_span_zero() -> TestResult {
    let m = fixture()?;
    for addr in [0, 0xfffff000] {
        m.map(addr, 4096, Prot::R | Prot::W)?;
    }
    let mut c = m.new_a32_cpu()?;
    for (mode, base) in [(0, 0), (1, 0xfffffffc), (2, 4), (3, 0xfffffff8)] {
        c.r[..3].copy_from_slice(&[base, 1, 2]);
        assert_eq!(one(&mut c, 0xe8200006 | mode << 23)?, Stop::Unpredictable);
        let mut bytes = [1; 4];
        m.read(0xfffffffc, &mut bytes)?;
        assert_eq!(bytes, [0; 4]);
        assert_eq!(c.r[0], base);
    }
    Ok(())
}

#[test]
fn sequential_overflow_and_explicit_zero_target() -> TestResult {
    let m = fixture()?;
    m.map(0xfffff000, 4096, Prot::X)?;
    let mut c = m.new_a32_cpu()?;
    for word in [0xe320f000u32, 0x0320f000] {
        m.write(0xfffffffc, &word.to_le_bytes())?;
        c.r[15] = 0xfffffffc;
        assert_eq!(observed(&mut c, 1)?, Stop::Unpredictable);
    }
    for word in [0xeaffffffu32, 0xe12fff10, 0xe1a0f000] {
        m.write(0xfffffffc, &word.to_le_bytes())?;
        c.r[15] = 0xfffffffc;
        assert_eq!(observed(&mut c, 1)?, Stop::Budget);
        assert_eq!(c.r[15], 0);
    }
    Ok(())
}

#[test]
fn hints_and_rejection_reasons() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for imm in (0..256).filter(|&imm| imm != 3) {
        assert_eq!(one(&mut c, 0xe320f000 | imm)?, Stop::Budget);
    }
    assert_eq!(one(&mut c, 0xe320f003)?, Stop::Undefined);
    for word in [0xf7f000f0, 0xffffffff, 0xec000000] {
        assert_eq!(one(&mut c, word)?, Stop::Undefined);
    }
    let undefined = one(&mut c, 0xe7f000f0)?;
    assert_eq!(one(&mut c, 0xf101_0000)?, Stop::Budget);
    let unsupported = one(&mut c, 0xf101_0200)?;
    let unpredictable = one(&mut c, 0xe0800392)?;
    assert_eq!(undefined, Stop::Undefined);
    assert_eq!(unsupported, Stop::Unsupported);
    assert_eq!(unpredictable, Stop::Unpredictable);
    assert_ne!(unpredictable, unsupported);
    assert_ne!(unpredictable, undefined);
    for word in [0xe12fff3f, 0xe1a00f11, 0xe8a10003, 0xe4911004] {
        assert_eq!(one(&mut c, word)?, unpredictable);
    }
    Ok(())
}

// A kernel with abi.swp = 1 executes SWP and SWPB. The rows are what a Raspberry Pi 5 does with them: the word, the address in r3,
// then r1, r2, r3, the word at 0x2000 and r15 afterwards. r1, r2 and r3 start as 0x11111111, 0x22222222 and the address; the word starts as 0xaabbccdd.
#[test]
fn swap_matches_a_kernel_that_emulates_swp() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    let rows = [
        (0xe1032091u32, 0x2000u32, [0x11111111u32, 0xaabbccdd, 0x2000], 0x11111111u32, 0x1004u32),
        (0xe1432091, 0x2000, [0x11111111, 0xdd, 0x2000], 0xaabbcc11, 0x1004),
        (0xe1432091, 0x2001, [0x11111111, 0xcc, 0x2001], 0xaabb11dd, 0x1004),
        (0xe1033091, 0x2000, [0x11111111, 0x22222222, 0xaabbccdd], 0x11111111, 0x1004),
        (0xe1031091, 0x2000, [0xaabbccdd, 0x22222222, 0x2000], 0x11111111, 0x1004),
        (0xe1032093, 0x2000, [0x11111111, 0xaabbccdd, 0x2000], 0x2000, 0x1004),
        (0xe103f091, 0x2000, [0x11111111, 0x22222222, 0x2000], 0x11111111, 0x1004),
        (0xe103209f, 0x2000, [0x11111111, 0xaabbccdd, 0x2000], 0, 0x1004),
        (0x01032091, 0x2000, [0x11111111, 0x22222222, 0x2000], 0xaabbccdd, 0x1004),
    ];
    for (word, address, regs, cell, pc) in rows {
        m.write(0x2000, &0xaabbccddu32.to_le_bytes())?;
        (c.r[1], c.r[2], c.r[3], c.apsr) = (0x11111111, 0x22222222, address, 0);
        assert_eq!(one(&mut c, word)?, Stop::Budget, "{word:08x}");
        let mut now = [0; 4];
        m.read(0x2000, &mut now)?;
        assert_eq!(([c.r[1], c.r[2], c.r[3]], u32::from_le_bytes(now), c.r[15]), (regs, cell, pc), "{word:08x} at {address:x}");
    }
    Ok(())
}

// The faults of SWP and SWPB leave registers and memory as they were. A page that is protected and an address that is not aligned are permission
// faults, as the kernel's emulation signals SEGV_ACCERR. An address that is not mapped is a translation fault, so that the
// layer can give a lazy page its memory and run the instruction again.
#[test]
fn swap_faults_leave_registers_and_memory() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    let rows = [
        (0xe1032091u32, 0x2002u32, Access::Read, 0x2002u32, Cause::Permission),
        (0xe1032091, 0x3000, Access::Read, 0x3000, Cause::Translation),
        (0xe1032091, 0x1000, Access::Write, 0x1000, Cause::Permission),
        (0xe1432091, 0x3000, Access::Read, 0x3000, Cause::Translation),
        (0xe1432091, 0x1000, Access::Write, 0x1000, Cause::Permission),
        (0xe10f2091, 0x2000, Access::Read, 0, Cause::Translation),
    ];
    for (word, address, access, at, cause) in rows {
        m.write(0x2000, &0xaabbccddu32.to_le_bytes())?;
        (c.r[1], c.r[2], c.r[3], c.apsr) = (0x11111111, 0x22222222, address, 0);
        assert_eq!(one(&mut c, word)?, Stop::fault(at, access, cause), "{word:08x} at {address:x}");
        let mut now = [0; 4];
        m.read(0x2000, &mut now)?;
        assert_eq!(
            ([c.r[1], c.r[2], c.r[3]], u32::from_le_bytes(now), c.r[15]),
            ([0x11111111, 0x22222222, address], 0xaabbccdd, 0x1000),
            "{word:08x}"
        );
    }
    for word in [0xe1032190, 0xe1032f92, 0xe1432a90] {
        assert_eq!(one(&mut c, word)?, Stop::Undefined, "{word:08x}");
    }
    Ok(())
}

#[test]
fn fault_kinds_and_addresses() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.r[1] = 0x3000;
    let read = one(&mut c, 0xe5910000)?;
    let write = one(&mut c, 0xe5810000)?;
    c.r[1] = 0x2001;
    let unaligned = one(&mut c, 0xe8910003)?;
    assert_eq!(read, Stop::fault(0x3000, Access::Read, Cause::Translation));
    assert_eq!(write, Stop::fault(0x3000, Access::Write, Cause::Translation));
    assert_eq!(unaligned, Stop::fault(0x2001, Access::Read, Cause::Alignment));
    Ok(())
}

#[test]
fn invalid_arm_it_state_refused() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    let mut r = [0; 16];
    r[15] = 0x1002;
    for it in [0x08u8, 0x15, 0xec, 0xf8, 0x10] {
        let psr = 0xf80f0030 | u32::from(it & 3) << 25 | u32::from(it & 0xfc) << 8;
        if matches!(it, 0x08 | 0x15) {
            assert_eq!(c.restore(r, psr), Ok(()));
            assert_eq!(c.cpsr(), psr);
            assert_eq!(observed(&mut c, 1)?, Stop::Budget);
            assert_eq!(c.it, if it == 8 { 0 } else { 10 });
        } else {
            assert_eq!(c.restore(r, psr), Err(Stop::Unpredictable));
        }
    }
    let previous = c.cpsr();
    r[15] = 0x1000;
    assert_eq!(c.restore(r, 0x0810), Err(Stop::Unpredictable));
    assert_eq!(c.cpsr(), previous);
    assert_eq!(c.r[15], 0x1004);
    Ok(())
}

#[test]
fn decoded_operands_describe_the_step() -> TestResult {
    use super::{
        alu::{Count, Operand},
        classes::{Destination, Op},
        transfer::Direction,
    };
    let instruction = decode(0x1791f062); // ldrne pc,[r1,r2,rrx]
    assert_eq!(instruction.condition, 1);
    let Ok(Op::Transfer(t)) = instruction.op else {
        return Err("expected transfer".into());
    };
    assert_eq!(t.direction, Direction::Load(Destination::Exchange));
    assert_eq!((t.rn, t.size, t.pre, t.up, t.writeback), (1, 4, true, true, false));
    assert_eq!(t.offset, Operand::Shift { reg: 2, kind: 3, count: Count::Immediate(0) });
    let Ok(Op::Data(compare)) = decode(0xe1510312).op else {
        return Err("expected CMP".into());
    };
    assert_eq!((compare.op, compare.rn, compare.dst, compare.flags), (10, 1, None, true.into()));
    assert_eq!(compare.rhs, Operand::Shift { reg: 2, kind: 0, count: Count::Register(3) });
    Ok(())
}

#[test]
fn exact_and_unlimited_retirement() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for (i, w) in [0x03a00001u32, 0xe3a01002, 0xef000042].into_iter().enumerate() {
        m.write(0x1000 + 4 * u64::try_from(i)?, &w.to_le_bytes())?;
    }
    c.r[15] = 0x1000;
    let e = c.run(1, ARMU_RUN_EXACT)?;
    assert_eq!((e.kind, e.code, e.ran, c.r[15], c.r[0], c.r[1]), (ARMU_EV_YIELD, ARMU_YIELD_BUDGET, 1, 0x1004, 0, 0));
    let e = c.run(0, 0)?;
    assert_eq!((e.kind, e.code, e.ran, e.reserved[0], c.r[15], c.r[1]), (ARMU_EV_SYSCALL, 0x42, 2, 0x1008, 0x100c, 2));
    Ok(())
}

#[test]
fn breakpoint_before_unmapped_fetch_and_flag_errors() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    m.set_breakpoints(&[0x4000, 0x5002])?;
    for (pc, psr) in [(0x4000, 0x10), (0x5002, 0x30)] {
        let mut r = c.r;
        r[15] = pc;
        assert_eq!(c.restore(r, psr), Ok(()));
        let e = c.run(0, 0)?;
        assert_eq!((e.kind, e.ran, e.addr), (ARMU_EV_BREAKPOINT, 0, pc.into()));
    }
    for flag in [ARMU_RUN_BLOCK_EVENTS, ARMU_RUN_MEM_HOOK, ARMU_RUN_TRAP_SYSREG] {
        assert_eq!(c.run(1, flag).err().map(|e| e.code()), Some(ARMU_ERR_UNIMPL));
        assert!(c.event_text().contains("AArch32"));
    }
    Ok(())
}

#[test]
fn no_frame_in_ldm_restarts_at_instruction() -> TestResult {
    let table = crate::FrameTable::new(2)?;
    table.provide(0)?;
    let m = Engine::new_a32()?.map_frames(0x4000, &table, Prot::R | Prot::W)?;
    m.map(0x1000, 4096, Prot::X)?;
    m.write(0x1000, &0xe8b00006u32.to_le_bytes())?;
    m.write(0x4ffc, &11u32.to_le_bytes())?;
    let mut c = m.new_a32_cpu()?;
    c.r[15] = 0x1000;
    c.r[0] = 0x4ffc;
    let e = c.run(1, 0)?;
    assert_eq!((e.kind, e.ran, e.code, e.addr, e.size), (ARMU_EV_NO_FRAME, 0, ARMU_FAULT_READ, 0x5000, 4));
    assert_eq!((c.r[15], c.r[0]), (0x1000, 0x4ffc));
    table.provide(1)?;
    m.write(0x5000, &22u32.to_le_bytes())?;
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!(&c.r[..3], &[0x5004, 11, 22]);
    Ok(())
}

#[test]
fn guest_store_replaces_cached_arm_and_uncached_crossing_thumb() -> TestResult {
    for thumb in [false, true] {
        let m = Engine::new_a32()?;
        m.map(0x1000, 0x4000, Prot::R | Prot::W | Prot::X)?;
        m.write(0x4000, &0xe5810000u32.to_le_bytes())?;
        let (pc, psr, word, new) = if thumb { (0x1ffe, 0x30, 0x0101f240u32, 0x0102) } else { (0x2000, 0x10, 0xe3a01001, 0xe3a01002) };
        m.write(pc, &word.to_le_bytes())?;
        let mut c = m.new_a32_cpu()?;
        let mut regs = c.r;
        regs[15] = u32::try_from(pc)?;
        assert_eq!(c.restore(regs, psr), Ok(()));
        assert_eq!(observed(&mut c, 1)?, Stop::Budget);
        assert_eq!(c.r[1], 1);
        assert_eq!(m.raw().lock().table().ncode, u32::from(!thumb));
        let mut writer = m.new_a32_cpu()?;
        writer.r[15] = 0x4000;
        writer.r[0] = new;
        writer.r[1] = 0x2000;
        assert_eq!(observed(&mut writer, 1)?, Stop::Budget);
        assert_eq!(m.raw().lock().table().ncode, 1);
        c.r[15] = u32::try_from(pc)?;
        assert_eq!(observed(&mut c, 1)?, Stop::Budget);
        assert_eq!(c.r[1], 2);
        m.code_invalidate(0x2000, 2);
        assert_eq!(m.raw().lock().table().ncode, 1);
    }
    Ok(())
}

#[test]
fn stop_running_thumb() -> TestResult {
    let m = fixture()?;
    m.write(0x1000, &0xe7feu16.to_le_bytes())?;
    let mut cpu = m.new_a32_cpu()?;
    let mut r = cpu.r;
    r[15] = 0x1000;
    assert_eq!(cpu.restore(r, 0x30), Ok(()));
    let (mut run, stop) = cpu.split();
    std::thread::scope(|s| -> TestResult {
        s.spawn(|| {
            while m.code_cache_bytes() == 0 {
                std::thread::yield_now();
            }
            stop.request_stop();
        });
        let e = run(0, 0)?;
        assert_eq!((e.kind, e.code), (ARMU_EV_YIELD, ARMU_YIELD_STOP_REQUEST));
        assert!(e.ran > 0);
        Ok(())
    })
}

#[test]
fn same_address_in_both_modes_and_direct_execute_rights() -> TestResult {
    let m = Engine::new_a32()?;
    m.map_direct(0x1000, 4096, Prot::R | Prot::W)?;
    // ARM MOV r2,#7 and Thumb MOVS r0,#7 share these bytes.
    m.write(0x1000, &0xe3a02007u32.to_le_bytes())?;
    let mut cpu = m.new_a32_cpu()?;
    cpu.r[15] = 0x1000;
    assert_eq!(observed(&mut cpu, 1)?, Stop::fault(0x1000, Access::Fetch, Cause::Permission));
    assert_eq!(crate::memory::region_set_exec(m.raw(), 0x1000, 4096, true), ARMU_OK);
    for (psr, reg, len) in [(0x10, 2, 4), (0x30, 0, 2), (0x10, 2, 4)] {
        let mut r = [0; 16];
        r[15] = 0x1000;
        assert_eq!(cpu.restore(r, psr), Ok(()));
        assert_eq!(observed(&mut cpu, 1)?, Stop::Budget);
        assert_eq!((*cpu.r.get(reg).ok_or("destination register")?, cpu.r[15]), (7, 0x1000 + len));
    }
    assert_eq!(crate::memory::region_set_exec(m.raw(), 0x1000, 4096, false), ARMU_OK);
    cpu.r[15] = 0x1000;
    assert_eq!(observed(&mut cpu, 1)?, Stop::fault(0x1000, Access::Fetch, Cause::Permission));
    Ok(())
}

#[test]
fn thumb_frame_fetch_reports_both_addresses_and_bytes() -> TestResult {
    let table = crate::FrameTable::new(2)?;
    table.provide(0)?;
    let m = Engine::new_a32()?.map_frames(0x4000, &table, Prot::R | Prot::W | Prot::X)?;
    m.write(0x4ffe, &0xf240u16.to_le_bytes())?;
    let mut cpu = m.new_a32_cpu()?;
    let mut r = [0; 16];
    r[15] = 0x4ffe;
    assert_eq!(cpu.restore(r, 0x30), Ok(()));
    let ev = cpu.run(0, 0)?;
    assert_eq!((ev.kind, ev.code, ev.size, ev.ran), (ARMU_EV_NO_FRAME, ARMU_FAULT_FETCH, 2, 0));
    assert_eq!((ev.addr, ev.insn, ev.reserved[0], ev.reserved[1]), (0x5000, 0xf240, 0x4ffe, 4));
    table.provide(1)?;
    m.write(0x5000, &[1, 1, 42, 0xdf])?;
    let ev = cpu.run(0, 0)?;
    assert_eq!((ev.kind, ev.code, ev.insn, ev.ran), (ARMU_EV_SYSCALL, 42, 0xdf2a, 2));
    assert_eq!((cpu.r[1], ev.reserved[0], ev.reserved[1], cpu.r[15]), (1, 0x5002, 2, 0x5004));
    Ok(())
}

#[test]
fn selected_arm_features() -> TestResult {
    use crate::features::arm;
    assert!(Engine::with_arm_features(0).is_err());
    assert!(Engine::with_arm_features(1 << 63).is_err());
    assert!(Engine::with_arm_features(1 | arm::NEON).is_err());
    for bits in [1, 1 | arm::TLS, 1 | arm::VFP, arm::all()] {
        let m = Engine::with_arm_features(bits)?;
        let caps = m.hwcaps();
        let tls = bits & arm::TLS != 0;
        let neon = bits & arm::NEON != 0;
        let fp = if bits & arm::VFP != 0 { 0x92040 } else { 0 };
        let extensions = bits == arm::all();
        let crypto = if extensions { 0x1f } else { 0 };
        let dot = if extensions { 1 << 24 } else { 0 };
        let half = if extensions { 3 << 22 } else { 0 };
        assert_eq!((caps.hwcap, caps.hwcap2), (0x60096 | fp | dot | half | (u64::from(tls) << 15) | (u64::from(neon) << 12), crypto));
        m.map(0x1000, 4096, Prot::R | Prot::X)?;
        let mut c = m.new_a32_cpu()?;
        assert_eq!(one(&mut c, 0xf202_0844)?, if neon { Stop::Budget } else { Stop::Unsupported });
        assert_eq!(one(&mut c, 0xee1d_0f70)?, if tls { Stop::Budget } else { Stop::Unsupported });
        assert_eq!(one(&mut c, 0xee73_2aa4)?, if bits & arm::VFP != 0 { Stop::Budget } else { Stop::Unsupported });
        assert_eq!(one(&mut c, 0xee10_0f10)?, Stop::Undefined); // MIDR
    }
    Ok(())
}

#[cfg(feature = "aot")]
#[test]
fn clears_arm_aot_install() -> TestResult {
    let m = fixture()?;
    m.aot_install(&[])?;
    Ok(())
}

#[test]
fn alignment_widths() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    let lists = (1..=32u32).flat_map(|words| {
        let single = [(0xecb00a00 | words, words * 4, ARMU_FAULT_READ), (0xeca00a00 | words, words * 4, ARMU_FAULT_WRITE)];
        let double = [(0xecb00b00 | words, words * 4, ARMU_FAULT_READ), (0xeca00b00 | words, words * 4, ARMU_FAULT_WRITE)];
        single.into_iter().chain(double.into_iter().filter(move |_| words % 2 == 0))
    });
    let scalar = [
        (0xe590f000u32, 4, ARMU_FAULT_READ),
        (0xe8900006, 4, ARMU_FAULT_READ),
        (0xe8800006, 4, ARMU_FAULT_WRITE),
        (0xed900a00, 4, ARMU_FAULT_READ),
        (0xed800a00, 4, ARMU_FAULT_WRITE),
        (0xed900b00, 8, ARMU_FAULT_READ),
        (0xed800b00, 8, ARMU_FAULT_WRITE),
        (0xe1c020d0, 8, ARMU_FAULT_READ),
        (0xe1c020f0, 8, ARMU_FAULT_WRITE),
    ];
    for (word, size, access) in lists.chain(scalar) {
        m.write(0x1000, &word.to_le_bytes())?;
        c.r[0] = 0x3001;
        c.r[15] = 0x1000;
        let e = c.run(1, ARMU_RUN_EXACT)?;
        assert_eq!(
            (e.code, e.addr, e.size, e.reserved[3], e.reserved[0], e.ran, c.r[15]),
            (ARMU_FAULT_ALIGN, 0x3001, size, access.into(), 0x1000, 0, 0x1000),
            "{word:x}"
        );
    }
    Ok(())
}

#[test]
fn dsp_ignored_fields() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for (word, shift) in [(0xe6110f12, 8), (0xe6810fb2, 8), (0xe1420051, 8), (0xe6ef0f31, 8), (0xe1600281, 12), (0xe12002a1, 12)] {
        let mut run = |bits| -> TestResult<_> {
            c.apsr = 5 << 16;
            c.r[..4].copy_from_slice(&[99, 0x7fff8000, 0x40000003, 17]);
            assert_eq!(one(&mut c, bits)?, Stop::Budget);
            Ok((c.r, c.apsr))
        };
        let canonical = run(word)?;
        for field in 0..16 {
            assert_eq!(run(word & !(15 << shift) | field << shift)?, canonical);
        }
    }
    Ok(())
}

#[test]
fn dsp_counterparts() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    let q = 1 << 27;
    let ge = 5 << 16;
    // Fixed assembler witnesses with independent lane and flag results.
    for (arm, thumb, x, y, acc, expected, flags) in [
        (0xe6610ff2u32, 0xfac1f052u32, 0x01007fff, 0x02018001, 0, 0xfe, ge),       // UQSUB8
        (0xe6510f92, 0xfa81f042, 0xff008001, 0x010080ff, 0, 0, 11 << 16),          // UADD8
        (0xe6110f32, 0xfaa1f002, 0x7fff0001, 0x00020001, 0, 0x8000ffff, 12 << 16), // SASX
        (0xe6710ff2, 0xfac1f062, 0, 0x01030507, 0, 0xfffefdfc, ge),                // UHSUB8
        (0xe6810fb2, 0xfaa1f082, 0x12345678, 0xabcdef01, 0, 0xab34ef78, ge),
        (0xe6810052, 0xeac10022, 0x12345678, 0x80000000, 0, 0x1234ffff, ge),
        (0xe6ef0f31, 0xf3a1000f, 0xffff1234, 0, 0, 0x1234, q | ge),
        (0xe6a70011, 0xf3010007, 128, 0, 0, 127, q | ge),
        (0xe1420051, 0xfa82f091, 0xffffffff, 0x40000000, 0, 0x7ffffffe, q | ge),
        (0xe700f211, 0xfb21f002, 0x80008000, 0x80008000, 0, 0x80000000, q | ge),
        (0xe7003271, 0xfb413012, 0x20003, 0x40005, 7, 9, ge),
        (0xe7503231, 0xfb513012, 0x40000000, 2, 9, 10, ge),
        (0xe75032d1, 0xfb613002, 1, 1, 9, 8, ge),
        (0xe10032c1, 0xfb113012, 0x20003, 0x40005, 7, 19, ge),
        (0xe12032c1, 0xfb313012, 0xffff0000, 0x40005, 7, 3, ge),
        (0xe7803211, 0xfb713002, 0xff00ff00, 0x00ff00ff, 1, 1021, ge),
    ] {
        for (word, t) in [(arm, false), (thumb.rotate_left(16), true)] {
            c.thumb = t;
            c.apsr = 0xb0000000 | ge;
            c.r[1..4].copy_from_slice(&[x, y, acc]);
            assert_eq!(one(&mut c, word)?, Stop::Budget, "{word:08x}");
            assert_eq!((c.r[0], c.apsr), (expected, 0xb0000000 | flags), "{word:08x}");
        }
    }
    Ok(())
}

#[test]
fn dsp_long_alias_and_sticky_flags() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for (arm, thumb) in [(0xe7430211u32, 0xfbc103c2u32), (0xe14302c1, 0xfbc10392)] {
        for (word, t) in [(arm, false), (thumb.rotate_left(16), true)] {
            c.thumb = t;
            c.apsr = 0x080f0000;
            c.r[..4].copy_from_slice(&[u32::MAX, 1, 0x10001, 7]);
            assert_eq!(one(&mut c, word)?, Stop::Budget);
            assert_eq!((c.r[0], c.r[3], c.apsr), (0, 8, 0x080f0000));
        }
    }
    c.thumb = false;
    for word in [0xe7400211, 0xe61f0f12, 0xe681ffb2, 0xe750f2d1] {
        assert_eq!(one(&mut c, word)?, Stop::Unpredictable);
    }
    for op in [0xee070fba, 0xee070f9a, 0xee070f95] {
        assert_eq!(one(&mut c, op)?, Stop::Budget);
    }
    Ok(())
}

#[test]
fn dsp_lane_flags_feed_select() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.apsr = 0x880f0000;
    c.r[1] = 0x00ff0100;
    c.r[2] = 0x01010200;
    assert_eq!(one(&mut c, 0xe6510ff2)?, Stop::Budget); // USUB8
    assert_eq!((c.r[0], c.apsr), (0xfffeff00, 0x88050000));
    c.r[1] = 0x11223344;
    c.r[2] = 0x55667788;
    assert_eq!(one(&mut c, 0xe6811fb2)?, Stop::Budget); // SEL with Rd=Rn
    assert_eq!((c.r[1], c.apsr), (0x55227744, 0x88050000));
    c.r[12] = 0x00010001;
    assert_eq!(one(&mut c, 0xe66c2ff2)?, Stop::Budget); // UQSUB8 with Rd=Rm
    assert_eq!((c.r[2], c.apsr), (0, 0x88050000));
    assert_eq!(one(&mut c, 0x06110f12)?, Stop::Budget); // failed EQ preserves GE
    assert_eq!((c.r[0], c.apsr), (0xfffeff00, 0x88050000));
    Ok(())
}

#[test]
fn hostcall_interworking_and_resume() -> TestResult {
    for thumb in [false, true] {
        let m = fixture()?;
        m.set_hostcall_region(0x8000, 4)?;
        // BLX r4 to the opposite state, then SVC #7 in the caller.
        if thumb {
            m.write(0x1000, &0xdf0747a0u32.to_le_bytes())?;
        } else {
            m.write(0x1000, &0xe12fff34u32.to_le_bytes())?;
            m.write(0x1004, &0xef000007u32.to_le_bytes())?;
        }
        let mut c = m.new_a32_cpu()?;
        let mut r = [0; 16];
        r[..5].copy_from_slice(&[1, 2, 3, 4, if thumb { 0x8000 } else { 0x8003 }]);
        r[13] = 0x2000;
        r[15] = 0x1000;
        m.write(0x2000, &5u32.to_le_bytes())?;
        let psr = if thumb { 0x30 } else { 0x10 };
        assert_eq!(c.restore(r, psr), Ok(()));
        let e = c.run(0, 0)?;
        assert_eq!((e.kind, e.ran, e.addr), (ARMU_EV_HOSTCALL, 1, if thumb { 0x8000 } else { 0x8002 }));
        assert_eq!(c.cpsr(), psr);
        assert_eq!(c.r[15], if thumb { 0x1002 } else { 0x1004 });
        assert_eq!(c.r[14], c.r[15] | u32::from(thumb));
        assert_eq!(&c.r[..4], &r[..4]);
        let mut arg = [0; 4];
        m.read(c.r[13].into(), &mut arg)?;
        c.r[0] = c.r[..4].iter().sum::<u32>() + u32::from_le_bytes(arg);
        assert_eq!(observed(&mut c, 1)?, Stop::Svc(7));
        assert_eq!(c.r[0], 15);
    }
    Ok(())
}

#[test]
fn hostcall_fetch_priority_and_bounds() -> TestResult {
    let m = fixture()?;
    assert_eq!(m.set_hostcall_region(0xffff_fffc, 5).map_err(|e| e.code()), Err(ARMU_ERR_ARG));
    m.set_hostcall_region(0xffff_fffc, 4)?;
    m.set_hostcall_region(0x1004, 4)?;
    m.write(0x1000, &0xe320f000u32.to_le_bytes())?;
    m.write(0x1004, &0xef000001u32.to_le_bytes())?;
    let mut c = m.new_a32_cpu()?;
    c.r[15] = 0x1000;
    c.r[14] = 0x1002;
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    m.set_breakpoints(&[0x1004])?;
    assert_eq!(c.run(1, 0)?.kind, ARMU_EV_BREAKPOINT);
    m.set_breakpoints(&[])?;
    assert_eq!(observed(&mut c, 1)?, Stop::Unpredictable);
    assert_eq!(c.r[15], 0x1004);
    c.r[14] = 0x1008;
    let ev = c.run(1, 0)?;
    assert_eq!((ev.kind, ev.addr, ev.ran, c.r[15]), (ARMU_EV_HOSTCALL, 0x1004, 0, 0x1008));
    m.set_hostcall_region(0, 0)?;
    c.r[15] = 0x1004;
    assert_eq!(observed(&mut c, 1)?, Stop::Svc(1));
    Ok(())
}

#[test]
fn same_run_store_replaces_cached_instruction() -> TestResult {
    let m = Engine::new_a32()?;
    m.map(0x1000, 4096, Prot::R | Prot::W | Prot::X)?;
    // MOV r2,#1; STR r0,[r1]; B 0x1000. The second visit must see SVC #9.
    for (i, w) in [0xe3a02001u32, 0xe5810000, 0xeafffffc].iter().enumerate() {
        m.write(0x1000 + 4 * u64::try_from(i)?, &w.to_le_bytes())?;
    }
    let mut c = m.new_a32_cpu()?;
    c.r[15] = 0x1000;
    c.r[0] = 0xef000009;
    c.r[1] = 0x1000;
    assert_eq!(observed(&mut c, 4)?, Stop::Svc(9));
    assert_eq!(c.r[2], 1);
    Ok(())
}

#[test]
fn crossing_thumb_fault_then_retry_and_independent_entry() -> TestResult {
    let m = Engine::new_a32()?;
    m.map(0x1000, 4096, Prot::X)?;
    m.write(0x1ffe, &0xf240u16.to_le_bytes())?;
    let mut c = m.new_a32_cpu()?;
    let mut r = c.r;
    r[15] = 0x1ffe;
    assert_eq!(c.restore(r, 0x30), Ok(()));
    let e = c.run(1, 0)?;
    assert_eq!((e.kind, e.code, e.addr, e.size, e.insn, e.ran), (ARMU_EV_FAULT, ARMU_FAULT_FETCH, 0x2000, 2, 0xf240, 0));
    m.map(0x2000, 4096, Prot::X)?;
    m.write(0x2000, &0x2101u16.to_le_bytes())?;
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!(c.r[1], 0x201);
    assert_eq!(m.code_cache_bytes(), 0);
    c.r[15] = 0x2000;
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!(c.r[1], 1);
    Ok(())
}

#[test]
fn direct_arm_and_thumb_share_a_position() -> TestResult {
    let m = Engine::new_a32()?;
    m.map_direct(0x1000, 4096, Prot::R | Prot::W | Prot::X)?;
    m.write(0x1000, &0xe3a02007u32.to_le_bytes())?;
    let mut c = m.new_a32_cpu()?;
    let mut r = c.r;
    r[15] = 0x1000;
    assert_eq!(c.restore(r, 0x10), Ok(()));
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!((c.r[2], c.r[15]), (7, 0x1004));
    assert_eq!(m.raw().lock().table().ncode, 0);
    assert_eq!(c.restore(r, 0x30), Ok(()));
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!((c.r[0], c.r[15]), (7, 0x1002));
    assert_eq!(c.restore(r, 0x10), Ok(()));
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!((c.r[2], c.r[15]), (7, 0x1004));
    Ok(())
}

#[test]
fn thumb_entry_inside_cached_wide_instruction() -> TestResult {
    let m = fixture()?;
    m.write(0x1000, &0x2101f240u32.to_le_bytes())?;
    let mut c = m.new_a32_cpu()?;
    let mut r = c.r;
    r[15] = 0x1000;
    assert_eq!(c.restore(r, 0x30), Ok(()));
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!((c.r[1], c.r[15]), (0x201, 0x1004));
    c.r[15] = 0x1002;
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!((c.r[1], c.r[15]), (1, 0x1004));
    c.r[15] = 0x1000;
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!((c.r[1], c.r[15]), (0x201, 0x1004));
    Ok(())
}

#[test]
fn guest_store_retires_direct_code() -> TestResult {
    let m = Engine::new_a32()?;
    m.map_direct(0x1000, 4096, Prot::R | Prot::W | Prot::X)?;
    m.write(0x1000, &0xe3a02007u32.to_le_bytes())?;
    m.write(0x1004, &0xe5810000u32.to_le_bytes())?;
    let mut c = m.new_a32_cpu()?;
    c.r[15] = 0x1000;
    c.r[0] = 0xe3a02009;
    c.r[1] = 0x1000;
    assert_eq!(observed(&mut c, 2)?, Stop::Budget);
    assert_eq!(c.r[2], 7);
    c.r[15] = 0x1000;
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!(c.r[2], 9);
    Ok(())
}

#[test]
fn user_system_registers() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.r[1] = 0xfeed_0001;
    assert_eq!(one(&mut c, 0xee0d_1f50)?, Stop::Budget); // MCR TPIDRURW
    c.r[2] = 0;
    assert_eq!(one(&mut c, 0xee1d_2f50)?, Stop::Budget); // MRC TPIDRURW
    assert_eq!(c.r[2], 0xfeed_0001);
    assert_eq!(one(&mut c, 0xee19_3f1e)?, Stop::Budget); // PMUSERENR
    assert_eq!(c.r[3], 0);
    assert_eq!(one(&mut c, 0xee1e_4f10)?, Stop::Counter); // CNTFRQ
    assert_eq!(one(&mut c, 0xec51_4f1e)?, Stop::Counter); // CNTVCT
    assert_eq!(one(&mut c, 0xec51_1f1e)?, Stop::Undefined); // the two registers are the same
    assert_eq!(one(&mut c, 0xee0d_1f70)?, Stop::Undefined); // TPIDRURO is read only
    c.r[1] = 0xf80f_0000;
    assert_eq!(one(&mut c, 0xe128_f001)?, Stop::Budget); // MSR APSR_nzcvq, r1
    assert_eq!(one(&mut c, 0xe10f_2000)?, Stop::Budget); // MRS r2, APSR
    assert_eq!(c.r[2], 0xf800_0000);
    assert_eq!(one(&mut c, 0xe14f_2000)?, Stop::Undefined); // MRS of SPSR
    assert_eq!(one(&mut c, 0xe10f_f000)?, Stop::Unpredictable);
    Ok(())
}

pub(super) fn one_thumb(cpu: &mut GuestCpu<'_>, first: u16, second: u16) -> TestResult<Stop> {
    let mut r = cpu.r;
    r[15] = 0x1000;
    assert_eq!(cpu.restore(r, cpu.cpsr() | 0x20), Ok(()));
    cpu.engine.write(0x1000, &[first.to_le_bytes(), second.to_le_bytes()].concat())?;
    observed(cpu, 1)
}

#[test]
fn status_write_of_the_endianness_bit_is_unsupported() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.r[1] = 0x200;
    assert_eq!(one(&mut c, 0xe122_f001)?, Stop::Unsupported); // MSR CPSR_x, r1
    assert_eq!(one(&mut c, 0xe12e_f001)?, Stop::Unsupported); // MSR CPSR_fsx, r1
    assert_eq!(one(&mut c, 0xe322_ff80)?, Stop::Unsupported); // MSR CPSR_x, #0x200
    assert_eq!(one(&mut c, 0xe128_f001)?, Stop::Budget); // MSR CPSR_f, r1
    assert_eq!(one(&mut c, 0xe124_f001)?, Stop::Budget); // MSR CPSR_s, r1
    c.r[1] = 0x100;
    assert_eq!(one(&mut c, 0xe122_f001)?, Stop::Budget);
    c.r[1] = 0x200;
    assert_eq!(one_thumb(&mut c, 0xf381, 0x8200)?, Stop::Unsupported);
    assert_eq!(one_thumb(&mut c, 0xf381, 0x8800)?, Stop::Budget);
    Ok(())
}

#[test]
fn status_instructions_ignore_the_should_be_one_fields() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.r[1] = 0xa000_0000;
    assert_eq!(one(&mut c, 0xe128_0001)?, Stop::Budget); // MSR APSR_nzcvq, r1 with bits 15:12 clear
    assert_eq!(one(&mut c, 0xe100_2000)?, Stop::Budget); // MRS r2, APSR with bits 19:16 clear
    assert_eq!(c.r[2], 0xa000_0000);
    assert_eq!(one(&mut c, 0xe328_04a0)?, Stop::Budget); // MSR APSR_nzcvq, #0xa0000000 with bits 15:12 clear
    assert_eq!(one(&mut c, 0xe320_0000)?, Stop::Budget); // NOP with bits 15:12 clear
    assert_eq!(one(&mut c, 0xe320_0003)?, Stop::Undefined); // WFI with bits 15:12 clear
    assert_eq!(one(&mut c, 0xe140_2000)?, Stop::Undefined); // MRS of SPSR
    assert_eq!(one_thumb(&mut c, 0xf3e0, 0x8200)?, Stop::Budget); // MRS r2, APSR with bits 3:0 clear
    assert_eq!(c.r[2], 0xa000_0000);
    Ok(())
}

#[test]
fn refused_register_operands_that_the_hardware_raises_sigill_for() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for word in [0xee1e_ff10, 0xee19_ff1e, 0xee1d_ff70, 0xec53_ff1e, 0xec55_5f1e, 0xec5f_5f1e, 0xe12f_f00f, 0xe12c_f00f] {
        assert_eq!(one(&mut c, word)?, Stop::Undefined, "{word:08x}");
    }
    assert_eq!(one(&mut c, 0xee1d_ff50)?, Stop::Unpredictable);
    assert_eq!(one(&mut c, 0xee0d_ff50)?, Stop::Unpredictable);
    assert_eq!(one(&mut c, 0xe10f_f000)?, Stop::Unpredictable);
    assert_eq!(one_thumb(&mut c, 0xf38f, 0x8800)?, Stop::Unpredictable);
    Ok(())
}
