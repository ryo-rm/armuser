#![forbid(unsafe_code)]

use crate::a32::*;

// Fixed-bit patterns from the A32 encoding fields in the BSD AARCHMRS Instructions.json
// pinned in cmake/generated.cmake. These identify the instruction independently of decode().
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Unexpected,
    ReadTls,
    Nop,
    Svc,
    Branch,
    Exchange,
    Wide,
    Multiply,
    LongMultiply,
    Single,
    Extra,
    Multiple,
    Media,
    Dsp,
    Dual,
    Data,
    Vfp,
    Neon,
    Crc,
    Sync,
    System,
}

fn expected(w: u32) -> Result<Class, Stop> {
    if let Some(r) = crate::a32::encoding::vector(w, false) {
        return r.map(|_| Class::Neon);
    }
    if let Some(r) = crate::a32::encoding::setend(w) {
        return r.map(|_| Class::Nop);
    }
    if let Some(r) = crate::a32::encoding::system(w, false) {
        return r.map(|_| Class::System);
    }
    if let Some(r) = crate::a32::encoding::dsp(w, false) {
        return r.map(|_| Class::Dsp);
    }
    if let Some(r) = crate::a32::encoding::sync(w, false) {
        return r.map(|_| Class::Sync);
    }
    crate::a32::vfp::oracle::classify(w, false).map(|r| r.map(|()| Class::Vfp)).unwrap_or_else(|| reference(w).ok_or_else(|| rejected(w)))
}

fn reference(w: u32) -> Option<Class> {
    use Class::*;
    let bits = w & 0x0fff_ffff;
    let fits = |mask, value| bits & mask == value;
    if w >> 28 == 15 {
        return unconditional(w);
    }
    let [n, d, _, m] = [16, 12, 8, 0].map(|k: u32| w >> k & 15);
    let mut result = None;
    let mut accept = |class| {
        assert!(result.replace(class).is_none(), "overlap {w:08x}");
    };
    if fits(0x0f000000, 0x0f000000) {
        accept(Svc);
    }
    if fits(0x0fff0fff, 0x0e1d0f70) && d != 15 {
        accept(ReadTls);
    }
    if fits(0x0f90_00f0, 0x0100_0040) && w >> 21 & 3 != 3 && ![n, d, m].contains(&15) {
        accept(Crc);
    }
    if fits(0x0e000000, 0x0a000000) {
        accept(Branch);
    }
    if fits(0x0fff_0000, 0x0320_0000) && bits & 255 != 3 {
        accept(Nop);
    }

    if fits(0x0ffffff0, 0x012fff10) || fits(0x0ffffff0, 0x012fff30) && m != 15 || fits(0x0ffffff0, 0x012fff20) {
        accept(Exchange);
    }
    if (fits(0x0ff00000, 0x03000000) || fits(0x0ff00000, 0x03400000)) && d != 15 {
        accept(Wide);
    }
    arithmetic(w, &mut accept);
    transfers(w, &mut accept);
    data_processing(w, &mut accept);
    result
}

fn arithmetic(w: u32, accept: &mut impl FnMut(Class)) {
    use Class::*;
    let bits = w & 0x0fff_ffff;
    let fits = |mask, value| bits & mask == value;
    let [n, d, s, m] = [16, 12, 8, 0].map(|k: u32| w >> k & 15);
    if ![n, d, s, m].contains(&15) {
        if fits(0x0fe0f0f0, 0x00000090) || fits(0x0fe000f0, 0x00200090) {
            accept(Multiply);
        }
        if fits(0x0ff000f0, 0x00600090) {
            accept(Multiply);
        }
        if n != d && (fits(0x0f8000f0, 0x00800090) || fits(0x0ff000f0, 0x00400090)) {
            accept(LongMultiply);
        }
    }
    if d != 15 && m != 15 && [0x016f0f10, 0x06bf0f30, 0x06bf0fb0, 0x06ff0f30, 0x06ff0fb0].iter().any(|&v| fits(0x0fff0ff0, v)) {
        accept(Media);
    }
    if n != 15 && s != 15 && m != 15 && [0x0710f010, 0x0730f010].iter().any(|&v| fits(0x0ff0f0f0, v)) {
        accept(Media);
    }
    if d != 15 && m != 15 && [0x06800070, 0x06a00070, 0x06b00070, 0x06c00070, 0x06e00070, 0x06f00070].iter().any(|&v| fits(0x0ff003f0, v)) {
        accept(Media);
    }
    let lsb = w >> 7 & 31;
    let field = w >> 16 & 31;
    if d != 15
        && (fits(0x0fe00070, 0x07c00010) && lsb <= field
            || m != 15 && lsb + field < 32 && (fits(0x0fe00070, 0x07a00050) || fits(0x0fe00070, 0x07e00050)))
    {
        accept(Media);
    }
}

fn transfers(w: u32, accept: &mut impl FnMut(Class)) {
    use Class::*;
    let bits = w & 0x0fff_ffff;
    let fits = |mask, value| bits & mask == value;
    let [n, d, _, m] = [16, 12, 8, 0].map(|k: u32| w >> k & 15);
    let p = w & (1 << 24) != 0;
    let wb = !p || w & (1 << 21) != 0;
    let load = w & (1 << 20) != 0;
    if (p || w & (1 << 21) == 0)
        && d % 2 == 0
        && d < 14
        && (!wb || n != 15 && n != d && n != d + 1)
        && (fits(0x0e5000d0, 0x004000d0) || fits(0x0e500fd0, 0x000000d0) && m != 15 && (w & 32 != 0 || m != d && m != d + 1))
    {
        accept(Dual);
    }
    let list = crate::bits::low16(u64::from(bits));
    if fits(0x0e000000, 0x08000000)
        && !(load && bits & (1 << 22) != 0 && list & 0x8000 != 0)
        && n != 15
        && list != 0
        && (w & (1 << 21) == 0 || bits & (1 << 22) != 0 || list >> n & 1 == 0 || !load && list.trailing_zeros() == n)
    {
        accept(Multiple);
    }
    if (p || w & (1 << 21) == 0 || d != 15) && (!wb || n != 15 && n != d) {
        if (fits(0x0e000000, 0x04000000) || fits(0x0e000010, 0x06000000) && m != 15) && (d != 15 || w & (1 << 22) == 0) {
            accept(Single);
        }
        if d != 15
            && (fits(0x0e400000, 0x00400000) || fits(0x0e400f00, 0) && m != 15)
            && (fits(0xf0, 0xb0) || load && (fits(0xf0, 0xd0) || fits(0xf0, 0xf0)))
        {
            accept(Extra);
        }
    }
}

fn data_processing(w: u32, accept: &mut impl FnMut(Class)) {
    use Class::*;
    let bits = w & 0x0fff_ffff;
    let fits = |mask, value| bits & mask == value;
    let [n, d, s, m] = [16, 12, 8, 0].map(|k: u32| w >> k & 15);
    let load = w & (1 << 20) != 0;
    let op = w >> 21 & 15;
    let dp_shape = fits(0x0e000000, 0x02000000) || fits(0x0e000010, 0) || fits(0x0e000090, 0x10) && ![n, d, s, m].contains(&15);
    if dp_shape
        && !(d == 15 && load)
        && match op {
            8..=11 => load && d == 0,
            13 | 15 => n == 0,
            _ => true,
        }
    {
        accept(Data);
    }
}

fn class(bits: u32) -> Result<Class, Stop> {
    use crate::a32::{classes::Op, control::Control};
    Ok(match decode(bits).op? {
        Op::Control(Control::ReadTls(_)) => Class::ReadTls,
        Op::Control(Control::ReadStatus(_) | Control::WriteStatus { .. } | Control::Cp15 { .. } | Control::ReadCounter { .. }) => Class::System,
        Op::Control(Control::Nop | Control::Esb) => Class::Nop,
        Op::Control(Control::Svc(_)) => Class::Svc,
        Op::Control(Control::Branch { .. }) => Class::Branch,
        Op::Control(Control::Exchange { .. }) => Class::Exchange,
        Op::Control(Control::Wide { .. }) => Class::Wide,
        Op::Multiply(m) if matches!(m.product, crate::a32::alu::Product::Long { .. }) => Class::LongMultiply,
        Op::Multiply(_) => Class::Multiply,
        Op::Vfp(_) => Class::Vfp,
        Op::Neon(_) => Class::Neon,
        Op::Crc(_) => Class::Crc,
        Op::Sync(_) => Class::Sync,
        Op::Thumb(_) => Class::Unexpected,
        Op::Dsp(_) => Class::Dsp,
        Op::Media(_) => Class::Media,
        Op::Dual(_) => Class::Dual,
        Op::FlatData(_) => Class::Unexpected,
        Op::Data(_) => Class::Data,
        Op::Transfer(t) if t.signed || t.size == 2 => Class::Extra,
        Op::Transfer(_) => Class::Single,
        Op::Multiple(_) => Class::Multiple,
    })
}

// Classify rejected words by allocation, separately from the valid-operand oracle.
fn rejected(w: u32) -> Stop {
    let b = w & 0x0fff_ffff;
    let fits = |mask, value| b & mask == value;
    if matches!(b >> 24, 12..=14) && matches!(b >> 8 & 15, 9..=11) {
        return Stop::Undefined;
    }
    if b == 0x07f0_01f0 || w >> 28 != 15 && fits(0x0ff0_00f0, 0x0120_0070) {
        return Stop::Breakpoint;
    }
    if w >> 28 != 15 && fits(0x0e50_8000, 0x0850_8000) {
        return Stop::Undefined;
    }
    if fits(0x0ff000f0, 0x07f000f0)
        || b >> 21 == 0x60
        || w >> 24 == 0xff
        || w >> 28 != 15 && (fits(0x0ff0_00f0, 0x0100_0070) || fits(0x0ff0_00f0, 0x0140_0070) || fits(0x0fff_fff0, 0x0160_0070) || b == 0x0160_006e)
    {
        return Stop::Undefined;
    }
    if w >> 28 != 15 && fits(0x0f90_00f0, 0x0100_0040) {
        return if [w >> 16 & 15, w >> 12 & 15, w & 15].contains(&15) { Stop::Undefined } else { Stop::Unpredictable };
    }
    if w >> 28 != 15 && fits(0x0fb000f0, 0x01000090) {
        return Stop::Undefined; // SWP and SWPB with a field that must be zero
    }
    if w >> 28 == 15 {
        return Stop::Undefined;
    }
    if fits(0x0fff_00ff, 0x0320_0003) {
        return Stop::Undefined;
    }
    rejected_operand(b)
}

fn rejected_operand(b: u32) -> Stop {
    let fits = |mask, value| b & mask == value;
    let group = b >> 25;
    let allocated = match group {
        4 => true,
        2 => true,
        3 => {
            b & 16 == 0
                || matches!(b & 0x0fff0ff0, 0x06bf0f30 | 0x06bf0fb0 | 0x06ff0f30 | 0x06ff0fb0)
                || fits(0x0fd0f0f0, 0x0710f010)
                || fits(0x0f8003f0, 0x06800070) && b >> 20 & 3 != 1
                || matches!(b & 0x0fe00070, 0x07c00010 | 0x07a00050 | 0x07e00050)
        }
        0 if b & 0x90 == 0x90 => {
            b & 0x60 != 0 || fits(0x0fc000f0, 0x90) || fits(0x0f8000f0, 0x00800090) || matches!(b & 0x0ff000f0, 0x00600090 | 0x00400090)
        }
        0 | 1 => {
            !(8..12).contains(&(b >> 21 & 15))
                || b & (1 << 20) != 0
                || fits(0x0fb00000, 0x03000000)
                || fits(0x0ffffff0, 0x012fff30)
                || fits(0x0fff0ff0, 0x016f0f10)
        }
        _ => false,
    };
    if allocated {
        Stop::Unpredictable
    } else {
        Stop::Undefined
    }
}

#[test]
#[ignore = "all 2^32 instruction words"]
fn exhaustive() {
    for bits in 0..1u32 << 28 {
        let predicated = expected(bits);
        for cond in 0..15 {
            let w = core::hint::black_box(cond << 28 | bits);
            assert_eq!(class(w), predicated, "{w:08x}");
        }
        let w = core::hint::black_box(0xf0000000 | bits);
        assert_eq!(class(w), expected(w), "{w:08x}");
    }
}

fn unconditional(w: u32) -> Option<Class> {
    use Class::*;
    let fits = |mask, value| w & mask == value;
    let (imod, mode, aif) = (w >> 18 & 3, w >> 17 & 1 != 0, w >> 6 & 7);
    let cps = w & 0xfff1_0020 == 0xf100_0000 && (imod == 0 && mode || imod == 2 && (mode || aif != 0) || imod == 3 && aif != 0);
    let preload_register = w & 0xfe30_f010 == 0xf610_f000 && w & 15 != 15 && !(w >> 24 & 1 == 1 && w >> 22 & 1 == 0 && w >> 16 & 15 == 15);
    if fits(0x0f70f000, 0x0550f000)
        || w & 0xff30_f000 == 0xf510_f000
        || w & 0xff70_f000 == 0xf450_f000
        || w & 0xfff0_00f0 == 0xf110_0000
        || cps
        || preload_register
    {
        return Some(Nop);
    }
    fits(0x0e000000, 0x0a000000).then_some(Branch)
}
