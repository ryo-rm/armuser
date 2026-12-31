#![forbid(unsafe_code)]

use super::{
    classes::{Flow, Word},
    Mem, State, Stop,
};
use crate::{
    bits::{byte, low32},
    classes::int_misc::Polynomial,
    mem_ops::Size,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Crc {
    rd: u8,
    rn: u8,
    rm: u8,
    polynomial: Polynomial,
    size: Size,
}

impl Crc {
    pub(super) fn decode(w: Word) -> Option<Result<Self, Stop>> {
        (w.reg(28) != 15 && w.0 & 0x0f90_00f0 == 0x0100_0040)
            .then(|| Self::new(w, w.reg(12), Size::new(byte(w.0, 21, 2)), Polynomial::new(byte(w.0, 9, 1))))
    }

    pub(super) fn thumb(w: Word) -> Option<Result<Self, Stop>> {
        (w.0 & 0xffe0_f0c0 == 0xfac0_f080).then(|| Self::new(w, w.reg(8), Size::new(byte(w.0, 4, 2)), Polynomial::new(byte(w.0, 20, 1))))
    }

    // A PC operand takes precedence over an unpredictable size.
    fn new(w: Word, rd: u8, size: Size, polynomial: Polynomial) -> Result<Self, Stop> {
        let (rn, rm) = (w.reg(16), w.reg(0));
        if [rd, rn, rm].contains(&15) {
            return Err(Stop::Undefined);
        }
        if size == Size::DOUBLE {
            return Err(Stop::Unpredictable);
        }
        Ok(Self { rd, rn, rm, size, polynomial })
    }

    pub(super) fn execute(self, _mem: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        let crc = self.polynomial.apply(self.size, s.operand(self.rn), u64::from(s.operand(self.rm)));
        s.set_reg(self.rd, low32(crc));
        Ok(Flow::Next)
    }
}

#[test]
fn same_kernel_in_both_encodings() -> Result<(), Stop> {
    for size in 0..3 {
        for poly in 0..2 {
            let arm = Crc::decode(Word(0xe101_0042 | size << 21 | poly << 9)).ok_or(Stop::Undefined)??;
            let thumb = Crc::thumb(Word(0xfac1_f082 | size << 4 | poly << 20)).ok_or(Stop::Undefined)??;
            assert_eq!(arm, thumb);
            assert_eq!((arm.size, arm.polynomial), (Size::new(byte(size, 0, 2)), Polynomial::new(byte(poly, 0, 1))));
        }
    }
    Ok(())
}
