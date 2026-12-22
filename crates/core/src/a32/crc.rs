// CRC32 and CRC32C of a byte, halfword or word of a register, computed by the A64 kernel on a scratch register file.
use super::{
    classes::{Flow, Word},
    neon::{kernel, scratch},
    Mem, State, Stop,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Crc {
    rd: u8,
    rn: u8,
    rm: u8,
    // The A64 word with Wd = W0, Wn = W1 and Wm = W2.
    word: u32,
}

impl Crc {
    pub(super) fn decode(w: Word) -> Option<Result<Self, Stop>> {
        (w.reg(28) != 15 && w.0 & 0x0f90_00f0 == 0x0100_0040).then(|| Self::new(w.reg(12), w.reg(16), w.reg(0), w.0 >> 21 & 3, w.bit(9)))
    }

    pub(super) fn thumb(w: Word) -> Option<Result<Self, Stop>> {
        (w.0 & 0xffe0_f0c0 == 0xfac0_f080).then(|| Self::new(w.reg(8), w.reg(16), w.reg(0), w.0 >> 4 & 3, w.bit(20)))
    }

    // The Arm architecture leaves size 3 UNPREDICTABLE and the Raspberry Pi 5 executes it as a word; a PC operand raises SIGILL there. A32 ignores bits 11, 10 and 8; T32 requires bits 15:12 to be 1111.
    fn new(rd: u8, rn: u8, rm: u8, size: u32, castagnoli: bool) -> Result<Self, Stop> {
        if rd == 15 || rn == 15 || rm == 15 {
            return Err(Stop::Undefined);
        }
        if size == 3 {
            return Err(Stop::Unpredictable);
        }
        Ok(Self { rd, rn, rm, word: 0x1ac0_4000 | u32::from(castagnoli) << 12 | size << 10 | 2 << 16 | 1 << 5 })
    }

    pub(super) fn execute(self, mem: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        let mut st = scratch();
        st.x[1] = u64::from(s.operand(self.rn));
        st.x[2] = u64::from(s.operand(self.rm));
        kernel(self.word, &mut st, mem)?;
        s.set_reg(self.rd, st.x[0] as u32);
        Ok(Flow::Next)
    }
}
