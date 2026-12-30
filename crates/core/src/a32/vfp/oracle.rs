#![forbid(unsafe_code)]

// Operand constraints on the independent encoding leaves, for exhaustive classification.
use super::reference;
use super::Stop;

// The half-precision VMOV immediate ignores bits 7 and 5 and the comparison with zero ignores Vm.
// The coprocessor 9 space holds the half-precision form of each single-precision data operation, VLDR and VSTR, and VMOV to and from a core register.
// Single-precision rows with no half-precision form, and every other transfer, are undefined there.
fn half(w: u32) -> Option<Result<u32, Stop>> {
    let unconditional = w >> 28 == 15;
    let mut single = w & !0xf00 | 0xa00;
    if w & 0x0fb0_0f50 == 0x0eb0_0900 {
        single &= !0xa0;
    }
    if w & 0x0fbe_0f50 == 0x0eb4_0940 {
        single &= !0x2f;
    }
    let transfer = w >> 25 & 7 == 6 || w >> 24 & 15 == 14 && w & 16 != 0;
    if transfer {
        let vldr = w & 0x0f20_0f00 == 0x0d00_0900 && !unconditional;
        let mov = w & 0x0fe0_0f10 == 0x0e00_0910 && !unconditional;
        return if mov {
            Some(Ok(w & 0x0fe0_0f10 | 0xe000_0a10 | w & 0x000f_f000))
        } else if vldr {
            Some(Ok(single))
        } else {
            Some(Err(Stop::Undefined))
        };
    }
    let without_half = [(0x0fbf_0fd0, 0x0eb0_0a40), (0x0fbf_0fd0, 0x0eb7_0ac0), (0x0fbe_0f50, 0x0eb2_0a40)];
    let excluded = without_half.iter().any(|&(mask, value)| single & mask == value) && !unconditional;
    if excluded || !reference::ROWS.iter().any(|&(mask, value)| single & mask == value) {
        return Some(Err(Stop::Undefined));
    }
    Some(Ok(single))
}

// The unconditional forms of coprocessors 9 to 11 and the half-precision data operations and VMOV to and from a core register are undefined in an IT block,
// whatever the condition of the slot says. VLDR and VSTR of a half are not.
pub(crate) fn refused_in_it(w: u32) -> bool {
    w >> 24 == 0xfe && matches!(w >> 8 & 15, 9..=11) || w & 0x0c00_0f00 == 0x0c00_0900 && w >> 24 & 15 == 14 && w >> 28 != 15
}

pub(crate) fn classify(bits: u32, thumb: impl Into<bool>) -> Option<Result<(), Stop>> {
    let bits = if bits & 0x0c00_0f00 == 0x0c00_0900 && bits >> 24 & 15 != 15 {
        let w = if bits >> 28 == 15 { bits } else { 0xe000_0000 | bits & 0x0fff_ffff };
        match half(w)? {
            Ok(single) => single,
            Err(stop) => return Some(Err(stop)),
        }
    } else {
        bits
    };
    if bits & 0x0c00_0e00 != 0x0c00_0a00 {
        return None;
    }
    let w = if bits >> 28 == 15 { bits } else { 0xe000_0000 | bits & 0x0fff_ffff };
    // VMOVX and VINS move a half between the halves of a single register.
    if !reference::ROWS.iter().any(|&(mask, value)| w & mask == value) && w & 0xffbf_0f50 != 0xfeb0_0a40 {
        return None;
    }
    constraints(w, thumb)
}

fn constraints(w: u32, thumb: impl Into<bool>) -> Option<Result<(), Stop>> {
    let thumb = thumb.into();
    let rn = w >> 16 & 15;
    let rt = w >> 12 & 15;
    let read = w >> 20 & 1 != 0;
    let double = w >> 8 & 1 != 0;
    let invalid = match w >> 24 {
        0xec if w >> 23 & 1 == 0 => rt == 15 || rn == 15 || read && rn == rt || !double && w & 47 == 47,
        0xec | 0xed if w >> 24 == 0xec || w >> 21 & 1 != 0 => {
            if thumb && rn == 15 {
                return Some(Err(Stop::Undefined));
            }
            let start = if double { w >> 18 & 16 | rt } else { rt * 2 + (w >> 22 & 1) };
            let count = (w & 255) >> u32::from(double);
            count == 0 || start + count > 32 || double && w & 1 != 0 && start + count > 16 || double && count > 16 || rn == 15 && w >> 21 & 1 != 0
        }
        0xed if thumb && rn == 15 && !read => return Some(Err(Stop::Undefined)),
        0xee if w & 0x0fe0_0fff == 0x0ee0_0a10 => {
            if rt == 15 {
                !read || rn != 1
            } else if rn != 1 {
                return Some(Err(Stop::Undefined));
            } else {
                false
            }
        }
        0xee if w & 16 != 0 => rt == 15,
        0xee if w & 0x0fba_00d0 == 0x0eba_0040 => (w & 15) * 2 + (w >> 5 & 1) > 16,
        _ => false,
    };
    Some(if invalid { Err(Stop::Unpredictable) } else { Ok(()) })
}
