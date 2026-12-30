//! Each branch carries its decoded displacement or register. The write to PC selects the next instruction set.
#![forbid(unsafe_code)]
use crate::bits::{byte, low16, low32, sign_extend};

use super::{
    classes::{Flow, Word},
    Mem, State, Stop,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Control {
    ReadTls(u8),
    Nop,
    Esb,
    Svc(u32),
    Branch {
        offset: u32,
        link: bool,
        thumb: bool,
    },
    Exchange {
        reg: u8,
        link: bool,
    },
    Wide {
        rd: u8,
        top: bool,
        imm: u16,
    },
    /// MRS of the APSR: the flags, Q, SSBS and the GE bits.
    ReadStatus(u8),
    /// MSR to the APSR from a register or a rotated immediate. mask bit 3 selects the flags and Q, bit 2 the GE bits; bit 1 stops the run if the value sets E; the other fields write nothing.
    WriteStatus {
        mask: u8,
        source: Source,
    },
    /// MRC and MCR of the coprocessor registers that user mode reaches. Rt = 15 is refused: undefined, except for the thread register that user mode writes.
    Cp15 {
        read: bool,
        rt: u8,
        reg: Cp15,
    },
    /// MRRC of the virtual counter.
    ReadCounter {
        low: u8,
        high: u8,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Register(u8),
    Immediate(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cp15 {
    ThreadReadWrite,
    ThreadReadOnly,
    CounterFrequency,
    PerformanceEnable,
}

impl Cp15 {
    // (opc1, CRn, CRm, opc2) of the registers that user mode reads and writes, and what is allowed on each.
    fn decode(code: u32) -> Option<(Self, bool)> {
        let read = Word(code).bit(20);
        let key = (code >> 21 & 7, code >> 16 & 15, code & 15, code >> 5 & 7);
        let reg = match (read, key) {
            (_, (0, 13, 0, 2)) => Self::ThreadReadWrite,
            (true, (0, 13, 0, 3)) => Self::ThreadReadOnly,
            (true, (0, 14, 0, 0)) => Self::CounterFrequency,
            (true, (0, 9, 14, 0)) => Self::PerformanceEnable,
            _ => return None,
        };
        Some((reg, read))
    }

    fn read(self, s: &State) -> Result<u32, Stop> {
        match self {
            Self::ThreadReadWrite => Ok(s.tpidrurw),
            Self::ThreadReadOnly => Ok(s.tpidruro),
            Self::PerformanceEnable => Ok(0),
            Self::CounterFrequency => Err(Stop::Counter),
        }
    }
}

impl Control {
    pub fn decode(w: Word) -> Option<Result<Self, Stop>> {
        let code = w.0 & 0x0fff_ffff;
        let unconditional = w.0 >> 28 == 15;
        // Permanently undefined media encoding (also with cond=1111), reserved coprocessor
        // prefix, and the hole above unconditional coprocessor operations.
        if code == 0x07f0_01f0 {
            return Some(Err(Stop::Breakpoint));
        }
        if code & 0x0ff0_00f0 == 0x07f0_00f0 || code >> 21 == 0x60 || w.0 >> 24 == 0xff {
            return Some(Err(Stop::Undefined));
        }
        Some(Ok(if code >> 25 == 5 {
            let offset = low32(sign_extend(u64::from(code), 24).cast_unsigned()) << 2 | if unconditional { (code >> 23) & 2 } else { 0 };
            Self::Branch { offset, link: unconditional || w.bit(24), thumb: unconditional }
        } else if w.0 & 0xff70_f000 == 0xf550_f000 {
            Self::Nop // PLD (immediate or literal)
        } else if let Some(r) = super::system::arm(w) {
            return Some(r);
        } else if unconditional {
            return Some(Err(Stop::Undefined));
        } else {
            return Self::conditional(w, code);
        }))
    }

    fn conditional(w: Word, code: u32) -> Option<Result<Self, Stop>> {
        Some(Ok(if code & 0x0fff_0fff == 0x0e1d_0f70 && w.reg(12) != 15 {
            Self::ReadTls(w.reg(12))
        } else if let Some(r) = Self::coprocessor(code).or_else(|| Self::status(code)) {
            return Some(r);
        } else if code >> 24 == 15 {
            Self::Svc(code & 0xff_ffff)
        } else if code & 0x0fff_0000 == 0x0320_0000 {
            return Some(super::profile::hint(byte(code, 0, 8)));
        } else if code & 0x0fff_ffd0 == 0x012f_ff10 {
            if w.bit(5) && w.reg(0) == 15 {
                return Some(Err(Stop::Unpredictable));
            }
            Self::Exchange { reg: w.reg(0), link: w.bit(5) }
        } else if code & 0x0fb0_0000 == 0x0300_0000 {
            if w.reg(12) == 15 {
                return Some(Err(Stop::Unpredictable));
            }
            Self::Wide { rd: w.reg(12), top: w.bit(22), imm: low16(u64::from((code >> 4 & 0xf000) | (code & 0xfff))) }
        } else {
            return None;
        }))
    }

    // MRC, MCR and MRRC of coprocessor 15. A register that user mode does not reach is not decoded here and ends as undefined.
    pub(super) fn coprocessor(code: u32) -> Option<Result<Self, Stop>> {
        let (rt, rt2) = (Word(code).reg(12), Word(code).reg(16));
        if code & 0x0f00_0f10 == 0x0e00_0f10 {
            let (reg, read) = Cp15::decode(code)?;
            if rt == 15 {
                return Some(Err(if reg == Cp15::ThreadReadWrite { Stop::Unpredictable } else { Stop::Undefined }));
            }
            return Some(Ok(Self::Cp15 { read, rt, reg }));
        }
        if code & 0x0ff0_0fff == 0x0c50_0f1e {
            return Some(if rt == 15 || rt2 == 15 || rt == rt2 { Err(Stop::Undefined) } else { Ok(Self::ReadCounter { low: rt, high: rt2 }) });
        }
        None
    }

    // MRS and MSR of the APSR. The banked forms and the SPSR forms are not decoded here.
    fn status(code: u32) -> Option<Result<Self, Stop>> {
        let (rd, rn, mask) = (Word(code).reg(12), Word(code).reg(0), Word(code).reg(16));
        if code & 0x0ff0_02f0 == 0x0100_0000 {
            return Some(if rd == 15 { Err(Stop::Unpredictable) } else { Ok(Self::ReadStatus(rd)) });
        }
        if code & 0x0ff0_02f0 == 0x0120_0000 {
            return Some(if rn == 15 { Err(Stop::Undefined) } else { Ok(Self::WriteStatus { mask, source: Source::Register(rn) }) });
        }
        if code & 0x0ff0_0000 == 0x0320_0000 && mask != 0 {
            let imm = (code & 0xff).rotate_right(2 * (code >> 8 & 15));
            return Some(Ok(Self::WriteStatus { mask, source: Source::Immediate(imm) }));
        }
        None
    }

    // Inlining control execution took 0.74x on wasm32 MOVW/MOVT.
    #[inline(always)]
    pub fn execute(self, _: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        let write = |s: &mut State, r, v| {
            s.set_reg(r, v);
            Ok(Flow::Next)
        };
        let pc = s.r[15];
        match self {
            Self::Nop | Self::Esb => Ok(Flow::Next),
            Self::ReadTls(rd) => write(s, rd, s.tpidruro),
            Self::Svc(imm) => Ok(Flow::Svc(imm)),
            Self::ReadStatus(rd) => write(s, rd, s.apsr),
            Self::WriteStatus { mask, source } => source.write_status(mask, s),
            Self::ReadCounter { .. } => Err(Stop::Counter),
            Self::Cp15 { read: true, rt, reg } => write(s, rt, reg.read(s)?),
            Self::Cp15 { read: false, rt, .. } => {
                s.tpidrurw = s.register(rt);
                Ok(Flow::Next)
            }
            Self::Wide { rd, top, imm } => {
                let value = if top { (s.register(rd) & 0xffff) | u32::from(imm) << 16 } else { u32::from(imm) };
                write(s, rd, value)
            }
            Self::Branch { offset, link, thumb } => {
                use super::operands::Source::{AlignedPc, Pc};
                let base = if s.thumb && !thumb { AlignedPc } else { Pc }.read(s);
                if link {
                    s.r[14] = pc.wrapping_add(4) | u32::from(s.thumb);
                }
                s.thumb = thumb;
                Ok(Flow::Branch(base.wrapping_add(offset)))
            }
            Self::Exchange { reg, link } => {
                let lr = if s.thumb { pc.wrapping_add(2) | 1 } else { pc.wrapping_add(4) };
                let target = s.exchange(s.operand(reg))?;
                if link {
                    s.r[14] = lr;
                }
                Ok(Flow::Branch(target))
            }
        }
    }
}

impl Source {
    fn write_status(self, mask: u8, s: &mut State) -> Result<Flow, Stop> {
        let value = match self {
            Source::Register(r) => s.operand(r),
            Source::Immediate(v) => v,
        };
        // Writing the E bit makes data accesses big-endian, which the engine does not model.
        if mask & 2 != 0 && value & 0x200 != 0 {
            return Err(Stop::Unsupported);
        }
        let fields = [(8, 0xf800_0000), (4, 0x008f_0000)];
        let keep = fields.iter().filter(|f| mask & f.0 != 0).fold(0, |bits, f| bits | f.1);
        s.apsr = s.apsr & !keep | value & keep;
        Ok(Flow::Next)
    }
}
