#![forbid(unsafe_code)]

use super::*;

#[test]
fn aliasing_and_predication() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.d[2] = 0x1111_1111_abcd_ef01;
    c.d[3] = 0x3f80_0000_0000_0000; // S7 = 1
    c.d[4] = 0x4000_0000_0000_0000; // S9 = 2
    let bits: u32 = 0xee73_2aa4; // VADD.F32 S5,S7,S9
    assert_eq!(decode(bits).op, thumb::decode(bits, true).op);
    assert_eq!(one(&mut c, bits)?, Stop::Budget);
    assert_eq!(c.d[2], 0x4040_0000_abcd_ef01);
    c.d[2] = 7;
    let r = c.r;
    assert_eq!(c.restore(r, 0x830), Ok(())); // IT EQ, Z clear
    assert_eq!(one(&mut c, bits.rotate_left(16))?, Stop::Budget);
    assert_eq!(c.d[2], 7);
    assert_eq!(c.cpsr(), 0x30);
    Ok(())
}

#[test]
fn fused_and_two_rounding_steps() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.d[18] = 0xbff0_0000_0000_0000;
    c.d[19] = 0x3ff0_0000_0000_0001;
    c.d[20] = 0x3fef_ffff_ffff_fffe;
    assert_eq!(one(&mut c, 0xeee3_2ba4)?, Stop::Budget); // VFMA.F64
    assert_eq!(c.d[18], 0xb970_0000_0000_0000); // -2^-104
    assert_eq!(c.fpscr(), 0);
    c.d[18] = 0xbff0_0000_0000_0000;
    assert_eq!(one(&mut c, 0xee43_2ba4)?, Stop::Budget); // VMLA.F64
    assert_eq!(c.d[18], 0);
    assert_eq!(c.fpscr(), 16);
    Ok(())
}

#[test]
fn rounding_and_status_transfers() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.d[3] = 0x3f80_0000_0000_0000;
    c.d[4] = 0x3380_0000_0000_0000;
    for (mode, rounded) in [0x3f80_0000, 0x3f80_0001, 0x3f80_0000, 0x3f80_0000].into_iter().enumerate() {
        c.r[1] = (u32::try_from(mode)?) << 22 | 7 << 16 | 3 << 20 | 2;
        assert_eq!(one(&mut c, 0xeee1_1a10)?, Stop::Budget);
        assert_eq!(one(&mut c, 0xee73_2aa4)?, Stop::Budget);
        assert_eq!(c.d[2] >> 32, rounded);
        assert_eq!(one(&mut c, 0xeef1_1a10)?, Stop::Budget);
        assert_eq!(c.r[1], (u32::try_from(mode)?) << 22 | 18);
    }
    c.d[4] = 0x7f80_0012_0000_0000;
    assert_eq!(one(&mut c, 0xeef4_2a64)?, Stop::Budget);
    assert_eq!(c.fpscr() & 0xf000009f, 0x30000013);
    assert_eq!(one(&mut c, 0xeef1_fa10)?, Stop::Budget);
    assert_eq!(c.apsr, 0x30000000);
    Ok(())
}

#[test]
fn fp_register_bounds() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for word in [0xecf1_fb04, 0xec51_1b12, 0xec41_2a3f, 0xeefa_2a4f, 0xeef7_fa10, 0xeee1_fa10] {
        assert_eq!(one(&mut c, word)?, Stop::Unpredictable, "{word:08x}");
    }
    assert_eq!(one(&mut c, 0xeea3_1b10)?, Stop::Undefined); // VDUP to an odd D pair
    for word in [0xf200_0840, 0xee53_1b90, 0xeea2_1b10] {
        assert_eq!(one(&mut c, word)?, Stop::Budget, "{word:08x}");
    }
    Ok(())
}

#[test]
fn nans_flush_and_half_alias() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.d[3] = 0x3f80_0000_0000_0000;
    c.d[4] = 0xff80_0025_0000_0000;
    c.fpscr = 2;
    assert_eq!(one(&mut c, 0xee73_2aa4)?, Stop::Budget);
    assert_eq!((c.d[2] >> 32, c.fpscr()), (0xffc00025, 3));
    c.fpscr = 3 << 24;
    assert_eq!(one(&mut c, 0xee73_2aa4)?, Stop::Budget);
    assert_eq!(c.d[2] >> 32, 0x7fc00000);
    c.d[4] = 1 << 32;
    assert_eq!(one(&mut c, 0xee73_2aa4)?, Stop::Budget);
    assert_eq!((c.d[2] >> 32, c.fpscr()), (0x3f800000, 3 << 24 | 0x81));
    c.d[2] = 0xabcd_ef01_1234_5678;
    c.d[4] = 0x3f80_0000_0000_0000;
    assert_eq!(one(&mut c, 0xeef3_2ae4)?, Stop::Budget); // VCVTT.F16.F32 S5,S9
    assert_eq!(c.d[2], 0x3c00_ef01_1234_5678);
    Ok(())
}

#[test]
fn fixed_saturation_and_sticky_inexact() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for previous in [0, 16] {
        c.d[18] = 0xbff8_0000_0000_0000; // -1.5, out of signed 16-bit range after scaling
        c.fpscr = previous;
        assert_eq!(one(&mut c, 0xeefe_2b40)?, Stop::Budget); // VCVT.S16.F64 D18,D18,#16
        assert_eq!(c.d[18], 0xffff_ffff_ffff_8000);
        assert_eq!(c.fpscr(), previous | 1);
        assert_eq!(one(&mut c, 0xeefa_2b40)?, Stop::Budget); // VCVT.F64.S16 D18,D18,#16
        assert_eq!(c.d[18], 0xbfe0_0000_0000_0000);
    }
    Ok(())
}

#[test]
fn fixed_and_integer_conversion_rounding() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    // 2^24 + 1 is halfway between two singles. The fixed operand has one fraction bit.
    for mode in 0..4 {
        c.fpscr = mode << 22 | 2;
        c.d[2] = 0x0100_0001_1234_5678;
        assert_eq!(one(&mut c, 0xeefa_2aef)?, Stop::Budget);
        assert_eq!(c.d[2], 0x4b00_0000_1234_5678);
        assert_eq!(c.fpscr(), mode << 22 | 18);
        c.d[4] = 0x0100_0001_0000_0000;
        assert_eq!(one(&mut c, 0xeef8_2ae4)?, Stop::Budget);
        assert_eq!(c.d[2] >> 32, 0x4b80_0000 + u64::from(mode == 1));
    }
    Ok(())
}

#[test]
fn fpscr_implemented_bits() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for bit in 0..32 {
        c.r[1] = 1 << bit;
        assert_eq!(one(&mut c, 0xeee1_1a10)?, Stop::Budget);
        assert_eq!(one(&mut c, 0xeef1_1a10)?, Stop::Budget);
        assert_eq!(c.r[1], (1 << bit) & 0xffc8_009f);
    }
    Ok(())
}

#[test]
fn faulting_register_lists() -> TestResult {
    let m = fixture()?;
    for (double, kept) in [(false, [0, 8, 8, 32, 64, 120]), (true, [0, 0, 0, 32, 64, 112])] {
        for (split, prefix) in [4, 8, 12, 32, 64, 124].into_iter().zip(kept) {
            for load in [false, true] {
                let mut c = m.new_a32_cpu()?;
                let addr = 0x3000 - split;
                c.r[1] = addr;
                c.d = [u64::MAX; 32];
                m.write(0x2f80, &[0; 128])?;
                let word = 0xeca1_0a20 | u32::from(load) << 20 | u32::from(double) << 8;
                let access = if load { Access::Read } else { Access::Write };
                assert_eq!(one(&mut c, word)?, Stop::Fault { address: 0x3000, access, cause: Cause::Translation });
                assert_eq!(c.r[1], addr);
                assert_eq!(c.d, [u64::MAX; 32]);
                let mut memory = [0; 128];
                m.read(0x2f80, &mut memory)?;
                let mut expected = [0; 128];
                let start = 128 - usize::try_from(split)?;
                if !load {
                    expected.get_mut(start..start + prefix).ok_or("store prefix")?.fill(255);
                }
                assert_eq!(memory, expected);
            }
        }
    }
    Ok(())
}

#[test]
fn fz16_preserves_single_and_double_subnormals() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for controls in [0, 1 << 19, 1 << 24, 1 << 24 | 1 << 19] {
        c.r[1] = controls;
        assert_eq!(one(&mut c, 0xeee1_1a10)?, Stop::Budget);
        c.d[3] = 1 << 32;
        c.d[4] = 1 << 32;
        c.d[19] = 1;
        c.d[20] = 1;
        assert_eq!(one(&mut c, 0xee73_2aa4)?, Stop::Budget);
        assert_eq!(one(&mut c, 0xee73_2ba4)?, Stop::Budget);
        let flush = controls & (1 << 24) != 0;
        let expected = if flush { 0 } else { 2 };
        assert_eq!((c.d[2] >> 32, c.d[18]), (expected, expected));
        assert_eq!(one(&mut c, 0xeef1_1a10)?, Stop::Budget);
        assert_eq!(c.r[1], controls | if flush { 0x80 } else { 0 });
    }
    Ok(())
}

#[test]
fn thumb_pc_base_requires_literal_load() -> TestResult {
    for word in [0xedcf_2a00, 0xeccf_2a04, 0xecdf_2a04] {
        assert_eq!(thumb::decode(word, true).op, Err(Stop::Undefined));
        assert!(decode(word).op.is_ok());
    }
    assert!(thumb::decode(0xeddf_2a00, true).op.is_ok());
    Ok(())
}

#[test]
fn legacy_list_boundary() -> TestResult {
    for decode in [decode, |w| thumb::decode(w, true)] {
        assert_eq!(decode(0xeca1_fb05).op, Err(Stop::Unpredictable));
        assert!(decode(0xeca1_fb04).op.is_ok());
        assert!(decode(0xeca1_eb05).op.is_ok());
    }
    Ok(())
}

#[test]
fn unconditional_vfp_in_it() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for word in [0xfe43_2aa4u32, 0xfec3_2ae4, 0xfef8_2a64, 0xfefc_2ae4] {
        for psr in [0x430, 0x830, 0x4000_0430, 0x4000_0830] {
            let regs = c.r;
            assert_eq!(c.restore(regs, psr), Ok(()));
            assert_eq!(one(&mut c, word.rotate_left(16))?, Stop::Undefined);
        }
    }
    Ok(())
}

#[test]
fn half_precision_vfp_in_it() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for word in [0xee30_0981u32, 0xee00_1910, 0xee80_0981, 0xeeb7_0900, 0xeebd_09e0, 0xfeb0_0a60, 0xfeb0_0ae0] {
        for psr in [0x430, 0x4000_0430, 0x4000_0830, 0x830] {
            let regs = c.r;
            assert_eq!(c.restore(regs, psr), Ok(()));
            assert_eq!(one(&mut c, word.rotate_left(16))?, Stop::Undefined, "{word:08x} {psr:08x}");
        }
    }
    c.r[1] = 0x2000;
    for psr in [0x430, 0x4000_0430] {
        let regs = c.r;
        assert_eq!(c.restore(regs, psr), Ok(()));
        assert_eq!(one(&mut c, 0xed91_0900u32.rotate_left(16))?, Stop::Budget);
    }
    Ok(())
}

#[test]
fn reserved_and_optional_vfp() -> TestResult {
    for decode in [decode, |w| thumb::decode(w, true)] {
        for w in [0xeec3_2ae4, 0xeda1_2a04] {
            assert_eq!(decode(w).op, Err(Stop::Undefined));
        }
        assert_eq!(decode(0xeeb9_0bc0).op, Err(Stop::Undefined));
        let arm = crate::features::arm::VFP;
        assert_eq!(crate::a32::classes::Insn32::new(0xee73_29a4, false, arm).op, Err(Stop::Unsupported));
        assert!(crate::a32::classes::Insn32::new(0xee73_29a4, false, arm | crate::features::arm::FP16).op.is_ok());
    }
    Ok(())
}
