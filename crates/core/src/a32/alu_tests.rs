#![forbid(unsafe_code)]
use super::{
    alu::*,
    classes::{Insn32, Op},
    decode_bytes,
    operands::ThumbState,
    State, Stop,
};

fn compare(bits: u32, thumb: ThumbState, it: u8, r4: u32) -> Result<(), Stop> {
    let Ok(Op::Data(data)) = decode_bytes(bits, thumb).op else { return Err(Stop::Undefined) };
    let Ok(Op::FlatData(flat)) = Insn32::new(bits, thumb, 0).op else { return Err(Stop::Undefined) };
    let mut s =
        State { r: core::array::from_fn(|n| 0x8000_0001 + u32::try_from(n).unwrap_or_default()), apsr: 0x380f_0000, thumb, it, ..State::default() };
    s.r[4] = r4;
    let mut expected = s.clone();
    data.run(&mut expected)?;
    flat.run(&mut s);
    assert_eq!((s.r, s.apsr), (expected.r, expected.apsr), "{bits:x}");
    Ok(())
}

#[test]
fn flat_rejects_pc_shift_count() -> Result<(), Stop> {
    let Ok(Op::Data(mut data)) = decode_bytes(0xe071_2473, false).op else { return Err(Stop::Undefined) };
    data.rhs = Operand::Shift { reg: 3, kind: 3, count: Count::Register(15) };
    assert!(FlatData::new(data).is_none());
    Ok(())
}

#[test]
fn flat_data() -> Result<(), Stop> {
    for bits in [
        0xe011_2003,
        0xe021_2183,
        0xe251_2001,
        0xe071_2473,
        0xe081_2003,
        0xe0b1_2003,
        0xe0d1_2003,
        0xe0f1_2003,
        0xe311_0102,
        0xe331_0101,
        0xe351_0001,
        0xe171_0063,
        0xe181_2003,
        0xe1b0_2063,
        0xe1c1_2003,
        0xe1f0_2003,
    ] {
        compare(bits, false, 0, 5)?;
    }
    for count in [0, 32, 33, 256] {
        compare(0xe071_2413, false, 0, count)?;
        compare(0xe071_2473, false, 0, count)?;
    }
    for bits in [0x1842, 0x2000, 0x4088, 0x43c8, 0x0233_ea41, 0x0001_f04f, 0x0081_ea4f] {
        compare(bits, true, 0, 5)?;
        compare(bits, true, 8, 5)?;
    }
    Ok(())
}
