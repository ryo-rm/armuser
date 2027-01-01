// Independent T32 placement oracle for the exhaustive walk and Pi replay.
// The three-register group encodes min/max in bit 21. Two-register
// miscellaneous uses bits 17:16 for the group and 10:7 for the operation.
// The half-precision vector forms are undefined in an IT block as well (see half).
// The cryptographic extension, VMULL.P64, the dot product and rounding doubling multiply-accumulate are undefined in an IT block, as are CRC32 (see crc_forbidden).
pub(super) fn forbidden(w: u32) -> bool {
    let crypto = w & 0xefa0_0f10 == 0xefa0_0e00 && w & 0x0010_0000 == 0
        || w & 0xef80_0f50 == 0xef00_0c40
        || w & 0xffbf_0f10 == 0xffb0_0300
        || matches!(w & 0xffbf_0fd0, 0xffb9_02c0 | 0xffba_0380 | 0xffba_03c0);
    if crypto || half(w) {
        return true;
    }
    if w >> 24 != 0xff {
        return false;
    }
    if w & (1 << 23) == 0 {
        return w & 0x0010_0f10 == 0x0f10;
    }
    if w & 0x003c_0810 != 0x0038_0000 {
        return false;
    }
    matches!((w >> 16 & 3, w >> 7 & 15), (2, 8..=11 | 13 | 15) | (3, 0..=7))
}

pub(super) fn crc_forbidden(w: u32) -> bool {
    w & 0xffe0_f0c0 == 0xfac0_f080
}

pub(super) fn extension(w: u32) -> bool {
    matches!(w & 0xffb0_0f00, 0xfc20_0d00 | 0xfe20_0d00)
        || matches!(w & 0xff80_0f10, 0xff00_0b10 | 0xff00_0c10)
        || matches!(w & 0xef80_0f50, 0xef80_0e40 | 0xef80_0f40) && w & 0x0030_0000 != 0x0030_0000
}

// Three-register and by-scalar forms with the half-precision size, the float two-register groups with size 1 and fixed point conversions of halfwords.
fn half(w: u32) -> bool {
    let float_misc = w & 0xffbc_0810 == 0xffb4_0000 && matches!((w >> 16 & 3, w >> 7 & 15), (1, 8..=12 | 14 | 15) | (2, 8..=11 | 13 | 15) | (3, _));
    w & 0xef90_0c00 == 0xef10_0c00
        || w & 0xefb0_0350 == 0xef90_0140 && w & 0x0c00 != 0x0c00
        || w & 0xef80_0e90 == 0xef80_0c10 && w & 0x0030_0000 == 0x0030_0000
        || float_misc
}

// The unconditional forms of coprocessors 9 to 11 and the half-precision data operations and VMOV to and from a core register are undefined in an IT block,
// whatever the condition of the slot says. VLDR and VSTR of a half are not.
pub(super) fn refused_in_it(w: u32) -> bool {
    w >> 24 == 0xfe && matches!(w >> 8 & 15, 9..=11) || w & 0x0c00_0f00 == 0x0c00_0900 && w >> 24 & 15 == 14 && w >> 28 != 15
}
