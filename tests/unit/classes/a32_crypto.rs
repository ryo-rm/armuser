#![forbid(unsafe_code)]

use super::*;

// Fixed answers: the CRC32 table entries, FIPS 197 MixColumns and SubBytes of zero, a rotated word and a carry-less square.
fn thumb(c: &mut GuestCpu<'_>, word: u32) -> TestResult<Stop> {
    c.thumb = true;
    let stop = one(c, word.rotate_left(16));
    c.thumb = false;
    stop
}

#[test]
fn crc32_known_answers() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for (word, acc, data, want) in
        [(0xe1012043, 0, 1, 0x77073096), (0xe1012243, 0, 1, 0xf26b8303), (0xe1412043, 0xffff_ffff, 0, 0xdebb_20e3), (0xe1212043, 0, 1, 0x191b3141)]
    {
        c.r[1] = acc;
        c.r[3] = data;
        assert_eq!(one(&mut c, word)?, Stop::Budget);
        assert_eq!(c.r[2], want, "{word:08x}");
    }
    c.r[1] = 0;
    c.r[3] = 1;
    assert_eq!(thumb(&mut c, 0xfac1f283)?, Stop::Budget);
    assert_eq!(c.r[2], 0x77073096);
    assert_eq!(thumb(&mut c, 0xfad1f283)?, Stop::Budget);
    assert_eq!(c.r[2], 0xf26b8303);
    Ok(())
}

#[test]
fn crc32_operand_rules() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.r[3] = 1;
    c.apsr = 0;
    assert_eq!(one(&mut c, 0x01012043)?, Stop::Budget); // CRC32BEQ with Z clear
    assert_eq!(c.r[2], 0x77073096);
    for word in [0xe101f043, 0xe10f2043, 0xe101204f] {
        assert_eq!(one(&mut c, word)?, Stop::Undefined);
    }
    assert_eq!(one(&mut c, 0xe1612043)?, Stop::Unpredictable);
    assert_eq!(thumb(&mut c, 0xfac1f2b3)?, Stop::Unpredictable);
    assert_eq!(thumb(&mut c, 0xfac1f28f)?, Stop::Undefined);
    for it in [0x08, 0x18, 0xe8] {
        c.it = it;
        assert_eq!(thumb(&mut c, 0xfac1f283)?, Stop::Undefined);
    }
    Ok(())
}

#[test]
fn aes_and_pmull_known_answers() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    c.d = [0; 32];
    assert_eq!(one(&mut c, 0xf3b00302)?, Stop::Budget); // AESE q0, q1
    assert_eq!((c.d[0], c.d[1]), (0x6363_6363_6363_6363, 0x6363_6363_6363_6363));
    c.d[2] = 0x4553_13db_4553_13db;
    c.d[3] = 0x4553_13db_4553_13db;
    assert_eq!(one(&mut c, 0xf3b00382)?, Stop::Budget); // AESMC q0, q1
    assert_eq!((c.d[0], c.d[1]), (0xbca1_4d8e_bca1_4d8e, 0xbca1_4d8e_bca1_4d8e));
    c.d[2] = 0x1234_5678;
    assert_eq!(one(&mut c, 0xf3b902c2)?, Stop::Budget); // SHA1H q0, q1
    assert_eq!((c.d[0], c.d[1]), (0x048d_159e, 0));
    c.d[2] = 3;
    c.d[3] = 3;
    assert_eq!(one(&mut c, 0xf2a20e03)?, Stop::Budget); // VMULL.P64 q0, d2, d3
    assert_eq!((c.d[0], c.d[1]), (5, 0));
    Ok(())
}

#[test]
fn crypto_undefined_forms() -> TestResult {
    let m = fixture()?;
    let mut c = m.new_a32_cpu()?;
    for word in [0xf3b01302, 0xf3b00303, 0xf3b40302, 0xf2000c00, 0xf2000c43, 0xf3300c40, 0xf3b90282, 0xf3b102c2, 0xf2a21e03, 0xf3a20e03] {
        assert_eq!(one(&mut c, word)?, Stop::Undefined, "{word:08x}");
    }
    for word in [0xffb00302, 0xffb902c2, 0xefa20e03, 0xef000c42] {
        c.it = 0x08;
        assert_eq!(thumb(&mut c, word)?, Stop::Undefined, "{word:08x}");
    }
    Ok(())
}

#[test]
fn crypto_features() -> TestResult {
    use crate::features::arm;
    let all = arm::all();
    assert!(Engine::with_arm_features(all & !arm::NEON).is_err());
    assert!(Engine::with_arm_features(all & !arm::AES).is_err());
    for (off, word, hwcap2) in [
        (arm::CRC32, 0xe1012043, 1 << 4),
        (arm::AES | arm::PMULL, 0xf3b00302, 3),
        (arm::PMULL, 0xf2a20e03, 2),
        (arm::SHA1, 0xf2000c42, 4),
        (arm::SHA256, 0xf3000c42, 8),
    ] {
        let m = Engine::with_arm_features(all & !off)?;
        let caps = m.hwcaps();
        assert_eq!(caps.hwcap2, 0x1f & !hwcap2);
        m.map(0x1000, 4096, Prot::R | Prot::X)?;
        let mut c = m.new_a32_cpu()?;
        assert_eq!(one(&mut c, word)?, Stop::Unsupported, "{word:08x}");
    }
    Ok(())
}
