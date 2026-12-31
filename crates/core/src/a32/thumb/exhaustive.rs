#![forbid(unsafe_code)]

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Family {
    Unexpected,
    Data,
    Vfp,
    Neon,
    Crc,
    Sync,
    Single,
    Multiple,
    Dual,
    Multiply,
    Media,
    Dsp,
    Branch,
    Exchange,
    Hint,
    ReadTls,
    System,
    It,
    Table,
    CompareBranch,
    Wide,
    Svc,
}

fn family(op: Op) -> Family {
    match op {
        Op::Vfp(_) => Family::Vfp,
        Op::Neon(_) => Family::Neon,
        Op::Crc(_) => Family::Crc,
        Op::Sync(_) => Family::Sync,
        Op::FlatData(_) => Family::Unexpected,
        Op::Data(_) => Family::Data,
        Op::Dsp(_) => Family::Dsp,
        Op::Media(_) => Family::Media,
        Op::Dual(_) => Family::Dual,
        Op::Multiply(_) => Family::Multiply,
        Op::Multiple(_) => Family::Multiple,
        Op::Transfer(_) => Family::Single,
        Op::Control(c) => match c {
            Control::ReadTls(_) => Family::ReadTls,
            Control::ReadStatus(_) | Control::WriteStatus { .. } | Control::Cp15 { .. } | Control::ReadCounter { .. } => Family::System,
            Control::Nop | Control::Esb => Family::Hint,
            Control::Svc(_) => Family::Svc,
            Control::Exchange { .. } => Family::Exchange,
            Control::Wide { .. } => Family::Wide,
            Control::Branch { .. } => Family::Branch,
        },
        Op::Thumb(t) => match t {
            Special::CompareBranch { .. } => Family::CompareBranch,
            Special::It(_) => Family::It,
            Special::Table { .. } => Family::Table,
        },
    }
}

// Derive placement from reference families and encoding fields, including the PC destinations.
// Refused words that raise SIGILL in an IT slot whatever its condition: SB, RFE, SRS, HVC, SMC, ERET and a load into PC with writeback.
const TRAPS: [(u32, u32); 9] = [
    (0xffff_ffff, 0xf3bf_8f70),
    (0xffd0_ffff, 0xe810_c000),
    (0xffd0_ffff, 0xe990_c000),
    (0xffdf_ffe0, 0xe80d_c000),
    (0xffdf_ffe0, 0xe98d_c000),
    (0xffff_ffff, 0xf3de_8f00),
    (0xfff0_f000, 0xf7e0_8000),
    (0xfff0_ffff, 0xf7f0_8000),
    (0xfe10_f000, 0xf810_f000),
];

fn placement(w: u32, encoding: Encoding, class: Result<Family, Stop>) -> super::super::classes::ItRule {
    use super::super::classes::ItRule::*;
    let wide = encoding == Encoding::Wide;
    if !wide {
        match w {
            0xbe00..=0xbeff | 0xde00..=0xdeff | 0xba80..=0xbabf | 0xb640..=0xb65f => return Always,
            0xb600..=0xb6ff => return Undefined,
            _ => (),
        }
    } else {
        if class == Ok(Family::Neon) && (simd_it::forbidden(w) || simd_it::extension(w))
            || class == Err(Stop::Undefined) && simd_it::extension(w)
            || class == Ok(Family::Crc) && simd_it::crc_forbidden(w)
        {
            return Undefined;
        }
        if w & 0xfff0_f000 == 0xf7f0_a000 || class == Err(Stop::Undefined) && TRAPS.iter().any(|&(mask, value)| w & mask == value) {
            return Always;
        }
        if w & 0xffff_f7ff == 0xf3af_8010 {
            return Undefined;
        }
        if matches!(w >> 8, 0xf3af81 | 0xf3af84..=0xf3af87) {
            return Outside;
        }
        if w >> 24 == 0xfe && reference32::VFP_OUTSIDE_IT.iter().any(|&(mask, value)| w & mask == value)
            || class == Ok(Family::Vfp) && super::super::vfp::oracle::refused_in_it(w)
        {
            return Undefined;
        }
    }
    match class {
        Err(Stop::Unpredictable) => Always,
        Ok(Family::It | Family::CompareBranch) => Outside,
        Ok(Family::Branch) if if wide { w & 0xd000 == 0x8000 } else { w >> 12 == 13 } => Outside,
        Ok(Family::Branch | Family::Exchange | Family::Table) => Last,
        Ok(Family::Multiple) if if wide { w & 0x8000 != 0 } else { w & 0xff00 == 0xbd00 } => Last,
        Ok(Family::Single) if wide && w >> 12 & 15 == 15 => Last,
        Ok(Family::Data) if !wide && matches!(w >> 8, 0x44 | 0x46) && w & 0x87 == 0x87 => Last,
        _ => Predicated,
    }
}

fn narrow_valid(h: u32, f: Family) -> bool {
    let rd = h & 7 | h >> 4 & 8;
    let rm = h >> 3 & 15;
    match f {
        Family::Hint => h >> 4 & 15 != 3,
        Family::Exchange => h & 128 == 0 || rm != 15,
        Family::It => match h >> 4 & 15 {
            15 => false,
            14 => (h & 15).is_power_of_two(),
            _ => true,
        },
        Family::Multiple => {
            if h < 0xc000 {
                return h & 511 != 0;
            }
            h & 255 != 0
        }
        Family::Data if h >> 8 == 0x44 => (rd, rm) != (15, 15),
        Family::Data if h >> 8 == 0x45 => rd < 15 && rm < 15 && (rd >= 8 || rm >= 8),
        Family::Unexpected
        | Family::Data
        | Family::Vfp
        | Family::Neon
        | Family::Crc
        | Family::Sync
        | Family::Single
        | Family::Dual
        | Family::Multiply
        | Family::Media
        | Family::Dsp
        | Family::Branch
        | Family::ReadTls
        | Family::System
        | Family::Table
        | Family::CompareBranch
        | Family::Wide
        | Family::Svc => true,
    }
}

#[test]
#[cfg_attr(miri, ignore = "the decoder job checks every halfword")]
fn halfwords() {
    for h in 0..=65535 {
        let expected = match reference16::ROWS.iter().find(|&&(m, v, _)| h & m == v) {
            Some(&(_, _, f)) if narrow_valid(h, f) => Ok(f),
            Some(&(_, _, Family::Hint)) => Err(Stop::Undefined),
            Some(_) => Err(Stop::Unpredictable),
            None if h >> 8 == 0x47 => Err(Stop::Unpredictable),
            None if matches!(h, 0xb600..=0xb61f) || matches!(h, 0xb660..=0xb67f) && h & 7 != 0 => Ok(Family::Hint),
            None if matches!(h, 0xb640..=0xb647 | 0xb650..=0xb657) => Ok(Family::Hint),
            None if matches!(h, 0xb648..=0xb64f | 0xb658..=0xb65f) => Err(Stop::Unsupported),
            None if matches!(h, 0xbe00..=0xbeff | 0xde01) => Err(Stop::Breakpoint),
            None => Err(Stop::Undefined),
        };
        let record = decode(h, false);
        assert_eq!(record.it_rule, placement(h, Encoding::Narrow, expected), "{h:04x}");
        let actual = record.op.map(family);
        assert_eq!(actual, expected, "{h:04x}");
    }
}

fn wide_valid(w: u32, f: Family) -> bool {
    let [n, t, d, m] = [16, 12, 8, 0].map(|s| w >> s & 15u32);
    let general = |r| r != 15;
    let s = w & (1 << 20) != 0;
    let list = w & 65535;
    match f {
        Family::Branch => w & 0xd000 != 0xc000 || w & 1 == 0,
        Family::Table => general(m),
        Family::ReadTls => (w >> 12) & 15 != 15,
        Family::Hint => w & 255 != 3,
        Family::Wide => general(d),
        Family::Crc => ![n, d, m].contains(&15) && w >> 4 & 3 != 3,
        Family::Multiple => {
            n != 15
                && list.count_ones() >= 2
                && list & 0x2000 == 0
                && (list & 0x8000 == 0 || s && list & 0x4000 == 0)
                && (w >> 21 & 1 == 0 || list >> n & 1 == 0)
        }
        Family::Dual => general(t) && general(d) && (!s || t != d) && (n != 15 || s) && (w >> 21 & 1 == 0 || ![t, d, 15].contains(&n)),
        Family::Single => {
            let word = w >> 21 & 3 == 2;
            let indexed = n != 15 && w >> 23 & 1 == 0;
            let reg = indexed && w & 2048 == 0;
            let wb = indexed && !reg && w & 256 != 0;
            (general(t) || word && (t == 13 || s) && !(indexed && w & 0xf00 == 0xe00)) && (!wb || n != t) && (!reg || general(m))
        }
        Family::Multiply => general(d) && general(n) && general(m) && if w >> 23 & 1 != 0 { t != 15 && t != d } else { w & 16 == 0 || t != 15 },
        Family::Media => media_valid(w),
        Family::Data => data_valid(w),
        Family::Unexpected
        | Family::Vfp
        | Family::Neon
        | Family::Sync
        | Family::Dsp
        | Family::Exchange
        | Family::System
        | Family::It
        | Family::CompareBranch
        | Family::Svc => false,
    }
}

fn media_valid(w: u32) -> bool {
    let [n, d, m] = [16, 8, 0].map(|s| w >> s & 15u32);
    if d == 15 {
        return false;
    }
    if w >> 24 == 0xf3 {
        let lsb = (w >> 10 & 28) | (w >> 6 & 3);
        let limit = w & 31;
        return if w >> 20 & 15 == 6 { lsb <= limit } else { n != 15 && lsb + limit < 32 };
    }
    m != 15 && if w >> 24 == 0xfb { n != 15 } else { w >> 23 & 1 == 0 || n == m }
}

fn data_valid(w: u32) -> bool {
    let [n, d, m] = [16, 8, 0].map(|s| w >> s & 15u32);
    if w >> 24 == 0xfa {
        return ![n, d, m].contains(&15);
    }
    if w & 0xfa000000 == 0xf2000000 {
        return d != 15;
    }
    let s = w & (1 << 20) != 0;
    let opcode = w >> 21 & 15;
    let immediate = w >> 28 == 15;
    let test = s && d == 15 && matches!(opcode, 0 | 4 | 8 | 13);
    let mov = n == 15 && matches!(opcode, 2 | 3);
    let valid_literal = !immediate || w & (1 << 26) != 0 || w & 0x4000 != 0 || w & 0x3000 == 0 || w & 255 != 0;
    (n != 15 || mov) && (d != 15 || test) && (immediate || m != 15) && valid_literal
}

// The reference masks omit a few operand-dependent holes and encode required
// register bits. Separate refused operands from reserved words and memory hints.
fn unallocated(w: u32) -> Result<Family, Stop> {
    unallocated_stop(w).map_or(Ok(Family::Hint), Err)
}

// None is a load into the PC without writeback, which does nothing.
fn unallocated_stop(w: u32) -> Option<Stop> {
    let rn = (w >> 16) & 15;
    let rt = (w >> 12) & 15;
    if w & 0xffc00000 == 0xe9000000 || w & 0xffc00000 == 0xe8800000 || w & 0xfe400000 == 0xe8400000 && w & 0x01200000 != 0 {
        return Some(Stop::Unpredictable);
    }
    if w & 0xfe000000 == 0xf8000000 && (w >> 21 & 3) < 3 && (w & 0x1000000 == 0 || w & 0x500000 == 0x100000) {
        let load = w & 0x100000 != 0;
        let indexed = rn != 15 && w & 0x800000 == 0;
        if !load && rn == 15 || indexed && (w & 0x800 == 0 && w & 0xfc0 != 0 || w & 0xd00 == 0x800) {
            return Some(Stop::Undefined);
        }
        if rt == 15 && load && w >> 21 & 3 != 2 && !(indexed && (w & 0xf00 == 0xe00 || w & 0x80f == 15)) {
            return if indexed && w & 0x900 == 0x900 { Some(Stop::Undefined) } else { None };
        }
        return Some(Stop::Unpredictable);
    }
    Some(if w == 0xf7f0_a000 { Stop::Breakpoint } else { Stop::Undefined })
}

#[test]
#[ignore = "all Thumb-2 halfword pairs with a wide prefix"]
fn words() -> Result<(), Stop> {
    for hi in 0xe800..=0xffff {
        let mut expected = [None; 65536];
        fill(hi, &mut expected)?;
        for (lo, reference) in (0u32..).zip(expected) {
            let word = hi << 16 | lo;
            let scalar = matches!(hi >> 8, 0xec..=0xee | 0xfe).then(|| super::super::vfp::oracle::classify(word, true)).flatten();
            let reference = super::super::encoding::system(word, true)
                .map(|r| r.map(|_| Family::System))
                .or_else(|| super::super::encoding::vector(word, true).map(|r| r.map(|_| Family::Neon)))
                .or_else(|| super::super::encoding::sync(word, true).map(|r| r.map(|_| Family::Sync)))
                .or_else(|| super::super::encoding::dsp(word, true).map(|r| r.map(|_| Family::Dsp)))
                .or(reference);
            let preload = matches!(hi & 0xfff0, 0xf810 | 0xf830 | 0xf910 | 0xf890 | 0xf8b0 | 0xf990)
                && !matches!(hi, 0xf83f | 0xf8bf)
                && lo >> 12 == 15
                && (hi & 0x80 != 0 || hi & 15 == 15 || lo & 0xf00 == 0xc00 || lo & 0xfc0 == 0 && lo & 15 != 15);
            let reference = preload.then_some(Ok(Family::Hint)).or(reference);
            let (imod, mode, aif) = (word >> 9 & 3, word >> 8 & 1 != 0, word >> 5 & 7);
            let executes = if imod == 0 && !mode { word & 255 != 3 } else { imod == 0 && mode || imod == 2 || imod == 3 && aif != 0 };
            let cps = (word & 0xffff_f000 == 0xf3af_8000).then_some(if executes { Ok(Family::Hint) } else { Err(Stop::Undefined) });
            let bxj = (word & 0xfff0_ffff == 0xf3c0_8f00).then_some(Ok(Family::Exchange));
            let load_to_pc =
                (word & 0xfe90_f800 == 0xf810_f800 && word >> 21 & 3 < 2 && word >> 16 & 15 != 15 && word & 0x900 == 0x900 && word & 0xf00 != 0xe00)
                    .then_some(Err(Stop::Undefined));
            let reference = cps.or(bxj).or(load_to_pc).or(reference);
            let expected = scalar.map(|r| r.map(|()| Family::Vfp)).or(reference).unwrap_or_else(|| unallocated(word));
            let record = decode(word, true);
            assert_eq!(record.op.map(family), expected, "{word:08x}");
            assert_eq!(record.it_rule, placement(word, Encoding::Wide, expected), "{word:08x}");
        }
    }
    Ok(())
}

fn fill(hi: u32, expected: &mut [Option<Result<Family, Stop>>; 65536]) -> Result<(), Stop> {
    for &(mask, value, f) in reference32::ROWS.iter().chain(&[(0xffff0fff, 0xee1d0f70, Family::ReadTls)]) {
        if hi & (mask >> 16) != value >> 16 {
            continue;
        }
        let free = !mask & 65535;
        let mut subset = free;
        loop {
            let lo = (value & 65535) | subset;
            let class = if wide_valid(hi << 16 | lo, f) {
                Ok(f)
            } else if f == Family::ReadTls {
                Err(Stop::Unsupported)
            } else if f == Family::Hint || f == Family::Branch || f == Family::Crc && [16, 8, 0].iter().any(|&s| (hi << 16 | lo) >> s & 15 == 15) {
                Err(Stop::Undefined)
            } else {
                Err(Stop::Unpredictable)
            };
            let slot = expected.get_mut(crate::bits::index(lo)).ok_or(Stop::Undefined)?;
            assert!(slot.is_none() || *slot == Some(class));
            *slot = Some(class);
            if subset == 0 {
                break;
            }
            subset = (subset - 1) & free;
        }
    }
    Ok(())
}

#[test]
fn thumb_preload() {
    assert_eq!(decode(0xf890_f000, true).op.map(family), Ok(Family::Hint));
    assert_eq!(decode(0xf91f_f004, true).op.map(family), Ok(Family::Hint));
    assert_eq!(decode(0xf830_f021, true).op.map(family), Ok(Family::Hint));
    assert_eq!(decode(0xf810_fc04, true).op.map(family), Ok(Family::Hint));
    assert_eq!(decode(0xf810_ff04, true).op.map(family), Err(Stop::Undefined));
    assert_eq!(decode(0xf9b0_f000, true).op.map(family), Ok(Family::Hint));
}
