#![forbid(unsafe_code)]

use super::*;

fn enter(cpu: &mut GuestCpu<'_>, pc: u32, cpsr: u32) {
    let mut regs = cpu.r;
    regs[15] = pc;
    assert_eq!(cpu.restore(regs, cpsr), Ok(()));
}

fn code(m: &Engine, addr: u32, words: &[u16]) -> TestResult {
    for (i, h) in words.iter().enumerate() {
        m.write(u64::from(addr + 2 * u32::try_from(i)?), &h.to_le_bytes())?;
    }
    Ok(())
}

#[test]
fn interworking_calls_and_pc_writes() -> TestResult {
    let m = fixture()?;
    // BLX from ARM, Thumb BLX r2 back to ARM, ARM BX lr returns to Thumb.
    m.write(0x1000, &0xfb000000u32.to_le_bytes())?;
    code(&m, 0x100a, &[0x4790, 0x469f])?;
    m.write(0x1020, &0xe12fff1eu32.to_le_bytes())?;
    let mut c = m.new_a32_cpu()?;
    c.r[2] = 0x1020;
    c.r[3] = 0x1030;
    enter(&mut c, 0x1000, 0x10);
    for (pc, lr, thumb) in [(0x100a, 0x1004, true), (0x1020, 0x100d, false), (0x100c, 0x100d, true), (0x1030, 0x100d, true)] {
        assert_eq!(observed(&mut c, 1)?, Stop::Budget);
        assert_eq!((c.r[15], c.r[14], c.thumb), (pc, lr, thumb));
    }
    Ok(())
}

#[test]
fn wide_blx_and_literal_alignment() -> TestResult {
    let m = fixture()?;
    code(&m, 0x1002, &[0xf000, 0xe802])?;
    let mut c = m.new_a32_cpu()?;
    enter(&mut c, 0x1002, 0x30);
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!((c.r[14], c.r[15], c.thumb), (0x1007, 0x1008, false));
    code(&m, 0x1002, &[0x4801, 0xa101, 0x467a, 0x5678, 0x1234])?;
    enter(&mut c, 0x1002, 0x30);
    assert_eq!(observed(&mut c, 3)?, Stop::Budget);
    assert_eq!(&c.r[..3], &[0x12345678, 0x100c, 0x100a]);
    Ok(())
}

#[test]
fn it_predicates_flags_and_restart() -> TestResult {
    let m = fixture()?;
    code(&m, 0x1000, &[0xbf06, 0x2001, 0x680a, 0x2003, 0x2004])?; // ITTE EQ
    let mut c = m.new_a32_cpu()?;
    c.r[1] = 0x3000;
    enter(&mut c, 0x1000, 0x40000030);
    assert_eq!(observed(&mut c, 2)?, Stop::Budget);
    assert_eq!((c.r[0], c.it, c.apsr), (1, 0x0c, 1 << 30));
    let psr = c.cpsr();
    assert_eq!(observed(&mut c, 1)?, Stop::fault(0x3000, Access::Read, Cause::Translation));
    assert_eq!((c.r[15], c.cpsr()), (0x1004, psr));
    m.map(0x3000, 4096, Prot::R)?;
    m.write(0x3000, &7u32.to_le_bytes())?;
    assert_eq!(observed(&mut c, 2)?, Stop::Budget);
    assert_eq!((c.r[0], c.r[2], c.it), (1, 7, 0));
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!((c.r[0], c.apsr), (4, 0));
    Ok(())
}

#[test]
fn fetch_only_required_halfwords() -> TestResult {
    let mut m = Engine::new_a32()?;
    m.map(0x1000, 4096, Prot::X)?;
    code(&m, 0x1ffe, &[0xbf00])?;
    let mut c = m.new_a32_cpu()?;
    enter(&mut c, 0x1ffe, 0x30);
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    code(&m, 0x1ffe, &[0xf240])?;
    enter(&mut c, 0x1ffe, 0x830); // last EQ, false
    assert_eq!(observed(&mut c, 1)?, Stop::fault(0x2000, Access::Fetch, Cause::Translation));
    assert_eq!((c.r[15], c.cpsr()), (0x1ffe, 0x830));
    drop(c);
    m.map_vacant(0x2000, 4096, Prot::X)?;
    code(&m, 0x2000, &[0x1123])?;
    let mut c = m.new_a32_cpu()?;
    enter(&mut c, 0x1ffe, 0x30);
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!((c.r[1], c.r[15]), (0x123, 0x2002));
    Ok(())
}

#[test]
fn it_restrictions_and_stop_reasons() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for h in [0xe000, 0x4710, 0x4790, 0x4687, 0xbd01, 0xbf08, 0xb100, 0xd000] {
        code(&m, 0x1000, &[h])?;
        enter(&mut c, 0x1000, 0xc30); // ITE EQ, first slot, EQ false
        assert_eq!(observed(&mut c, 1)?, Stop::Unpredictable, "{h:04x}");
        assert_eq!((c.r[15], c.it), (0x1000, 12));
    }
    for (h1, h2, stop) in [
        (0xde01, 0, Stop::Breakpoint),
        (0xde42, 0, Stop::Undefined),
        (0xf7f0, 0xa000, Stop::Breakpoint),
        (0xbfe3, 0, Stop::Unpredictable),
        (0xbff8, 0, Stop::Unpredictable),
        (0xbfe4, 0, Stop::Budget),
        (0xbf10, 0, Stop::Budget),
        (0xf3bf, 0x8f5f, Stop::Budget),
        (0xef00, 0x0800, Stop::Budget),
        (0xfab1, 0xf082, Stop::Unpredictable),
        (0xea4f, 0x0d0d, Stop::Budget),
        (0xfb91, 0xf0ff, Stop::Unpredictable),
        (0xe8bd, 0xc001, Stop::Unpredictable),
        (0xffff, 0xffff, Stop::Undefined),
    ] {
        code(&m, 0x1000, &[h1, h2])?;
        enter(&mut c, 0x1000, 0x30);
        assert_eq!(observed(&mut c, 1)?, stop, "{h1:04x} {h2:04x}");
    }
    Ok(())
}

#[test]
fn both_encodings_share_media_results() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for (a, t, expected) in [
        (0xe710f211, 0xfb91f0f2u32, 0xc0000000), // signed division
        (0xe730f211, 0xfbb1f0f2, 0x40000000),
        (0xe16f0f11, 0xfab1f081, 0),
        (0xe6ff0f31, 0xfa91f0a1, 1),
        (0xe7e70051, 0xf3c10007, 0),
    ] {
        c.r[1] = 0x80000000;
        c.r[2] = 2;
        enter(&mut c, 0x1000, 0x10);
        assert_eq!(one(&mut c, a)?, Stop::Budget);
        assert_eq!(c.r[0], expected);
        c.r[0] = 42;
        enter(&mut c, 0x1000, 0x30);
        code(&m, 0x1000, &[crate::bits::low16(u64::from(t >> 16)), crate::bits::low16(u64::from(t))])?;
        assert_eq!(observed(&mut c, 1)?, Stop::Budget);
        assert_eq!(c.r[0], expected);
    }
    Ok(())
}

#[test]
fn table_branch_and_modified_carry() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    code(&m, 0x1002, &[0xe8df, 0xf011, 3, 7])?;
    c.r[1] = 1;
    enter(&mut c, 0x1002, 0x30);
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!(c.r[15], 0x1014);
    for (h1, h2, value, carry) in [(0xf05f, 0x1081, 0x00810081, true), (0xf05f, 0x4000, 0x80000000, true), (0xf45f, 0x4000, 0x8000, false)] {
        code(&m, 0x1000, &[h1, h2])?;
        enter(&mut c, 0x1000, 0x20000030);
        assert_eq!(observed(&mut c, 1)?, Stop::Budget);
        assert_eq!((c.r[0], c.apsr & (1 << 29) != 0), (value, carry));
    }
    Ok(())
}

#[test]
fn dual_abort_preserves_base_and_itstate() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    // LDRD r1,r2,[r1],#4 is refused. Without writeback the base may also be a destination.
    code(&m, 0x1000, &[0xe8f1, 0x1201])?;
    enter(&mut c, 0x1000, 0x30);
    assert_eq!(observed(&mut c, 1)?, Stop::Unpredictable);
    code(&m, 0x1000, &[0xe9d1, 0x1200])?;
    m.write(0x2ffc, &47u32.to_le_bytes())?;
    c.r[1] = 0x2ffc;
    enter(&mut c, 0x1000, 0x40000830);
    assert_eq!(observed(&mut c, 1)?, Stop::fault(0x3000, Access::Read, Cause::Translation));
    assert_eq!((c.r[1], c.r[15], c.cpsr()), (0x2ffc, 0x1000, 0x40000830));
    m.map(0x3000, 4096, Prot::R)?;
    m.write(0x3000, &19u32.to_le_bytes())?;
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!((c.r[1], c.r[2], c.it), (47, 19, 0));
    Ok(())
}

#[test]
fn long_accumulation_and_division_edges() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    // UMLAL and UMAAL read both accumulators before writing either destination.
    for (opcode, result) in [(0x0003, (5, 2)), (0x0063, (7, 0))] {
        code(&m, 0x1000, &[0xfbe0, 0x0100 | opcode])?;
        c.r[..4].copy_from_slice(&[1, 2, 0, 4]);
        enter(&mut c, 0x1000, 0x30);
        assert_eq!(observed(&mut c, 1)?, Stop::Budget);
        assert_eq!((c.r[0], c.r[1]), result);
    }
    for (divisor, result) in [(u32::MAX, 0x80000000), (0, 0)] {
        code(&m, 0x1000, &[0xfb91, 0xf0f2])?;
        c.r[1] = 0x80000000;
        c.r[2] = divisor;
        enter(&mut c, 0x1000, 0xf0000030);
        assert_eq!(observed(&mut c, 1)?, Stop::Budget);
        assert_eq!((c.r[0], c.apsr), (result, 0xf0000000));
    }
    Ok(())
}

#[test]
fn breakpoint_and_system_stops_in_it() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for flags in [0, 1 << 30] {
        for (word, stop) in [(0xbe00, Stop::Breakpoint), (0xb658, Stop::Unsupported), (0xb672, Stop::Undefined)] {
            code(&m, 0x1000, &[word])?;
            enter(&mut c, 0x1000, flags | 0x830);
            assert_eq!(observed(&mut c, 1)?, stop);
            assert_eq!((c.r[15], c.it), (0x1000, 8));
        }
    }
    Ok(())
}

#[test]
fn udf_and_esb_in_it() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for encoding in [&[0xdeab][..], &[0xf3af, 0x8010]] {
        code(&m, 0x1000, encoding)?;
        for it in [0x400, 0x800] {
            for z in [0, 1 << 30] {
                let cpsr = it | z | 0x30;
                enter(&mut c, 0x1000, cpsr);
                assert_eq!(observed(&mut c, 1)?, Stop::Undefined);
                assert_eq!((c.r[15], c.cpsr()), (0x1000, cpsr));
            }
        }
    }
    enter(&mut c, 0x1000, 0x30);
    assert_eq!(observed(&mut c, 1)?, Stop::Budget); // ESB outside IT
    Ok(())
}

#[test]
fn strd_second_word_permission_fault_and_retry() -> TestResult {
    let m = fixture()?;
    m.map(0x3000, 4096, Prot::R)?;
    code(&m, 0x1000, &[0xe8e1, 0x0302])?; // STRD r0,r3,[r1],#8
    m.write(0x2ffc, &[0xaa; 8])?;
    let mut c = m.new_a32_cpu()?;
    c.r[..4].copy_from_slice(&[1, 0x2ffc, 0, 2]);
    enter(&mut c, 0x1000, 0x40000830);
    let before = c.r;
    assert_eq!(observed(&mut c, 1)?, Stop::fault(0x3000, Access::Write, Cause::Permission));
    assert_eq!((c.r, c.cpsr()), (before, 0x40000830));
    let mut bytes = [0; 8];
    m.read(0x2ffc, &mut bytes)?;
    assert_eq!(bytes, [0xaa; 8]);

    m.unmap(0x3000, 4096)?;
    m.map(0x3000, 4096, Prot::R | Prot::W)?;
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!((c.r[1], c.r[15], c.it), (0x3004, 0x1004, 0));
    m.read(0x2ffc, &mut bytes)?;
    assert_eq!(bytes, [1, 0, 0, 0, 2, 0, 0, 0]);
    Ok(())
}

#[test]
fn armv8_sp_and_base_in_list() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.r[1] = 0x2000;
    c.r[0] = 27;
    code(&m, 0x1000, &[0xc103, 0xf240, 0x0d01, 0xfa01, 0xfd02])?;
    enter(&mut c, 0x1000, 0x30);
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!(c.r[1], 0x2008);
    let mut bytes = [0; 8];
    m.read(0x2000, &mut bytes)?;
    assert_eq!(u64::from_le_bytes(bytes), (0x2000 << 32) | 27);
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!(c.r[13], 1);
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!(c.r[13], 0x2008);
    code(&m, 0x1000, &[0xe8dd, 0xf000])?;
    c.r[0] = 0;
    c.r[13] = 0x2000;
    enter(&mut c, 0x1000, 0x30);
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!(c.r[15], 0x1004 + 2 * 27);
    for h in [0xe8a1, 0xe8b1] {
        code(&m, 0x1000, &[h, 3])?;
        enter(&mut c, 0x1000, 0x30);
        assert_eq!(observed(&mut c, 1)?, Stop::Unpredictable);
    }
    Ok(())
}

#[test]
fn overflow_preserves_state_and_store() -> TestResult {
    let m = fixture()?;
    m.map(0xfffff000, 4096, Prot::X | Prot::R)?;
    let mut c = m.new_a32_cpu()?;
    c.r[0] = 42;
    c.r[1] = 0x2000;
    for (h, cpsr) in [(0x3001, 0x40000830), (0xbfe8, 0x30), (0x6008, 0x30)] {
        code(&m, 0xfffffffe, &[h])?;
        enter(&mut c, 0xfffffffe, cpsr);
        let before = c.r;
        assert_eq!(observed(&mut c, 1)?, Stop::Unpredictable);
        assert_eq!((c.r, c.cpsr()), (before, cpsr));
        let mut bytes = [0; 4];
        m.read(0x2000, &mut bytes)?;
        assert_eq!(bytes, [0; 4]);
    }
    Ok(())
}

#[test]
fn wrapping_access_and_pc_load_alignment() -> TestResult {
    let m = fixture()?;
    m.map(0xfffff000, 4096, Prot::R)?;
    m.map(0, 4096, Prot::R)?;
    let mut c = m.new_a32_cpu()?;
    for (rt, addr, stop) in [(0, 0xfffffffd, Stop::Unpredictable), (15, 0x2001, Stop::fault(0x2001, Access::Read, Cause::Alignment))] {
        code(&m, 0x1000, &[0xf8d1, rt << 12])?;
        c.r[1] = addr;
        enter(&mut c, 0x1000, 0x30);
        assert_eq!(observed(&mut c, 1)?, stop);
        assert_eq!(c.r[15], 0x1000);
    }
    Ok(())
}

#[test]
#[cfg_attr(miri, ignore = "concurrent transfer stress")]
fn aligned_doubleword_single_copy() -> TestResult {
    let m = fixture()?;
    code(&m, 0x1000, &[0xe9c2, 0x0100, 0xe9d2, 0x0100])?;
    std::thread::scope(|scope| -> TestResult {
        let writer = scope.spawn(|| -> TestResult {
            let mut c = m.new_a32_cpu()?;
            c.r[2] = 0x2000;
            for i in 0..10000 {
                c.r[0] = if i & 1 == 0 { 0 } else { u32::MAX };
                c.r[1] = c.r[0];
                enter(&mut c, 0x1000, 0x30);
                assert_eq!(observed(&mut c, 1)?, Stop::Budget);
            }
            Ok(())
        });
        let mut c = m.new_a32_cpu()?;
        c.r[2] = 0x2000;
        for _ in 0..10000 {
            enter(&mut c, 0x1004, 0x30);
            assert_eq!(observed(&mut c, 1)?, Stop::Budget);
            assert_eq!(c.r[0], c.r[1]);
        }
        writer.join().map_err(|_| "writer panicked")?
    })
}

#[test]
fn cached_low_mov_resolves_flags_and_predicate_at_execution() -> TestResult {
    let m = fixture()?;
    code(&m, 0x1000, &[0x0008])?;
    for (psr, dst, flags) in [(0x30, 0, 1 << 30), (0x1830, 0, 0), (0x830, 42, 0)] {
        let mut c = m.new_a32_cpu()?;
        enter(&mut c, 0x1000, psr);
        c.r[0] = 42;
        assert_eq!(observed(&mut c, 1)?, Stop::Budget);
        assert_eq!((c.r[0], c.apsr), (dst, flags));
    }
    Ok(())
}

#[test]
fn setend() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    // SETEND LE, ITE NE, SETEND LE, MOVEQ r2, #7, SETEND BE.
    code(&m, 0x1000, &[0xb650, 0xbf14, 0xb650, 0x2207, 0xb658])?;
    enter(&mut c, 0x1000, 0x40000030);
    assert_eq!(observed(&mut c, 3)?, Stop::Budget);
    assert_eq!((c.r[15], c.it), (0x1006, 8));
    assert_eq!(observed(&mut c, 1)?, Stop::Budget);
    assert_eq!((c.r[2], c.cpsr()), (7, 0x40000030));
    assert_eq!(observed(&mut c, 1)?, Stop::Unsupported);
    Ok(())
}
