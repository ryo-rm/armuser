//! A structure fixes the register stride, lanes and alignment before memory is touched.
#![forbid(unsafe_code)]

use super::{d, Mem, State, Stop, Word};
use crate::a32::Access;
use Stop::{Undefined, Unpredictable};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Structure {
    load: bool,
    rn: u8,
    post: u8,
    first: u8,
    fields: u8,
    groups: u8,
    stride: u8,
    size: u8,
    align: u8,
    form: Form,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Multiple,
    Lane(u8),
    All,
}

impl Structure {
    pub(super) fn decode(w: Word) -> Result<Self, Stop> {
        let ty = w.reg(8);
        let a = w.reg(4);
        let mut r = Self {
            load: w.bit(21),
            rn: w.reg(16),
            post: w.reg(0),
            first: d(w),
            fields: (ty & 3) + 1,
            groups: 1,
            stride: 1,
            size: a >> 2,
            align: 1,
            form: Form::Multiple,
        };
        if !w.bit(23) {
            r.multiple(ty, a)?;
        } else if ty >= 12 {
            r.replicate(w)?;
        } else {
            r.lane(ty, a)?;
        }
        if r.rn == 15 || r.first + (r.fields - 1) * r.stride + r.groups > 32 {
            return Err(Unpredictable);
        }
        Ok(r)
    }

    fn multiple(&mut self, ty: u8, a: u8) -> Result<(), Stop> {
        (self.fields, self.groups, self.stride) = match ty {
            0 | 1 => (4, 1, ty + 1),
            2 => (1, 4, 1),
            3 => (2, 2, 2),
            4 | 5 => (3, 1, ty - 3),
            6 => (1, 3, 1),
            7 => (1, 1, 1),
            8 | 9 => (2, 1, ty - 7),
            10 => (1, 2, 1),
            _ => return Err(Undefined),
        };
        let align = a & 3;
        if align != 0 {
            self.align = 4 << align;
        }
        if self.size == 3 && self.fields != 1 || self.align > 8 * self.fields * self.groups || self.fields * self.groups == 3 && align > 1 {
            return Err(Undefined);
        }
        Ok(())
    }

    fn replicate(&mut self, w: Word) -> Result<(), Stop> {
        if !self.load {
            return Err(Undefined);
        }
        self.form = Form::All;
        if w.bit(5) {
            if self.fields == 1 {
                self.groups = 2;
            } else {
                self.stride = 2;
            }
        }
        if self.size == 3 {
            if self.fields != 4 || !w.bit(4) {
                return Err(Undefined);
            }
            self.size = 2;
            self.align = 16;
        } else if w.bit(4) {
            if self.fields == 3 || self.fields == 1 && self.size == 0 {
                return Err(Undefined);
            }
            self.align = (self.fields << self.size).min(8);
        }
        Ok(())
    }

    fn lane(&mut self, ty: u8, a: u8) -> Result<(), Stop> {
        self.size = ty >> 2;
        self.form = Form::Lane(a >> (self.size + 1));
        let mut low = a & ((2 << self.size) - 1);
        if self.fields > 1 && self.size != 0 {
            self.stride += low >> self.size;
            low &= (1 << self.size) - 1;
        }
        self.align = match (self.fields, self.size, low) {
            (_, _, 0) => 1,
            (1, 1, 1) => 2,
            (1, 2, 3) => 4,
            (2, s, 1) => 2 << s,
            (4, 0, 1) => 4,
            (4, 1 | 2, 1) => 8,
            (4, 2, 2) => 16,
            _ => return Err(Undefined),
        };
        Ok(())
    }

    pub(super) fn execute(self, m: &mut Mem, s: &mut State) -> Result<(), Stop> {
        let base = s.register(self.rn);
        let access = if self.load { Access::Read } else { Access::Write };
        let bytes = 1u8 << (self.size & 3);
        let len = match self.form {
            Form::Multiple => self.fields * self.groups * 8,
            Form::Lane(_) | Form::All => self.fields * bytes,
        };
        if base & (u32::from(self.align) - 1) != 0 {
            return Err(m.alignment(base, access, u32::from(len)));
        }
        base.checked_add(u32::from(len).wrapping_sub(1)).ok_or(Unpredictable)?;
        let mut buffer = [0; 32];
        let buf = buffer.get_mut(..usize::from(len)).ok_or(Undefined)?;
        if self.load {
            m.read(base, buf)?;
        }
        // Fixed element widths took 0.59x for native lane transfers. A single field occupies whole registers.
        match bytes {
            _ if self.fields == 1 && self.form == Form::Multiple => self.elements::<8>(s, buf)?,
            1 => self.elements::<1>(s, buf)?,
            2 => self.elements::<2>(s, buf)?,
            4 => self.elements::<4>(s, buf)?,
            _ => self.elements::<8>(s, buf)?,
        }
        if !self.load {
            // Stores commit power-of-two transfers up to 16 bytes. Three elements split after the first two.
            let beat = 1u8 << len.min(16).checked_ilog2().ok_or(Undefined)?;
            for (i, chunk) in (0u32..).zip(buf.chunks_mut(usize::from(beat))) {
                m.access(base.wrapping_add(u32::from(beat) * i), chunk, access)?;
            }
        }
        if self.post != 15 {
            let delta = if self.post == 13 { u32::from(len) } else { s.register(self.post) };
            s.set_reg(self.rn, base.wrapping_add(delta));
        }
        Ok(())
    }

    // Consecutive structures interleave their fields at the decoded register spacing.
    fn elements<const N: usize>(self, s: &mut State, buf: &mut [u8]) -> Result<(), Stop> {
        let lanes = 8u8 >> N.trailing_zeros();
        let fields = self.fields.max(1);
        for (k, element) in (0u8..).zip(buf.as_chunks_mut::<N>().0) {
            let field = k % fields;
            let pos = k / fields;
            let (group, lane) = match self.form {
                Form::Multiple => (pos / lanes, pos % lanes),
                Form::Lane(i) => (0, i),
                Form::All => (0, 0),
            };
            let index = self.first + field * self.stride + group;
            let mut value = s.dreg(index).to_le_bytes();
            if self.form == Form::All {
                for dst in value.as_chunks_mut::<N>().0 {
                    *dst = *element;
                }
                for g in 0..self.groups {
                    s.set_dreg(index + g, u64::from_le_bytes(value));
                }
            } else {
                let at = usize::from(lane) * N;
                let part = value.get_mut(at..at + N).ok_or(Undefined)?;
                if self.load {
                    part.copy_from_slice(element);
                    s.set_dreg(index, u64::from_le_bytes(value));
                } else {
                    element.copy_from_slice(part);
                }
            }
        }
        Ok(())
    }
}
