#![forbid(unsafe_code)]

use super::super::{classes::Flow, Mem, State, Stop};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Special {
    It(u8),
    CompareBranch { rn: u8, nonzero: bool, offset: u32 },
    Table { rn: u8, rm: u8, half: bool },
}

impl Special {
    // Inlining Thumb dispatch took 0.84x for IT and ADD on wasm32.
    #[inline(always)]
    pub fn execute(self, m: &mut Mem, s: &mut State) -> Result<Flow, Stop> {
        match self {
            Self::It(it) => {
                s.it = it;
                Ok(Flow::Next)
            }
            Self::CompareBranch { rn, nonzero, offset } => {
                if (s.operand(rn) != 0) == nonzero {
                    Ok(Flow::Branch(s.operand(15).wrapping_add(offset)))
                } else {
                    Ok(Flow::Next)
                }
            }
            Self::Table { rn, rm, half } => {
                let base = s.operand(rn);
                let address = base.wrapping_add(s.operand(rm) << u32::from(half));
                let mut bytes = [0; 2];
                if half {
                    m.read(address, &mut bytes)?;
                } else {
                    m.read(address, &mut bytes[..1])?;
                }
                Ok(Flow::Branch(s.operand(15).wrapping_add(2 * u32::from(u16::from_le_bytes(bytes)))))
            }
        }
    }
}
