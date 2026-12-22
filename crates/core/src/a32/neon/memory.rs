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
            (r.fields, r.groups, r.stride) = match ty {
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
                r.align = 4 << align;
            }
            if r.size == 3 && r.fields != 1 || r.align > 8 * r.fields * r.groups || r.fields * r.groups == 3 && align > 1 {
                return Err(Undefined);
            }
        } else if ty >= 12 {
            if !r.load {
                return Err(Undefined);
            }
            r.form = Form::All;
            if w.bit(5) {
                if r.fields == 1 {
                    r.groups = 2;
                } else {
                    r.stride = 2;
                }
            }
            if r.size == 3 {
                if r.fields != 4 || !w.bit(4) {
                    return Err(Undefined);
                }
                r.size = 2;
                r.align = 16;
            } else if w.bit(4) {
                if r.fields == 3 || r.fields == 1 && r.size == 0 {
                    return Err(Undefined);
                }
                r.align = (r.fields << r.size).min(8);
            }
        } else {
            r.size = ty >> 2;
            r.form = Form::Lane(a >> (r.size + 1));
            let mut low = a & ((2 << r.size) - 1);
            if r.fields > 1 && r.size != 0 {
                r.stride += low >> r.size;
                low &= (1 << r.size) - 1;
            }
            r.align = match (r.fields, r.size, low) {
                (_, _, 0) => 1,
                (1, 1, 1) => 2,
                (1, 2, 3) => 4,
                (2, s, 1) => 2 << s,
                (4, 0, 1) => 4,
                (4, 1 | 2, 1) => 8,
                (4, 2, 2) => 16,
                _ => return Err(Undefined),
            };
        }
        if r.rn == 15 || r.first + (r.fields - 1) * r.stride + r.groups > 32 {
            return Err(Unpredictable);
        }
        Ok(r)
    }

    pub(super) fn execute(self, m: &mut Mem, s: &mut State) -> Result<(), Stop> {
        let base = s.operand(self.rn);
        let access = if self.load { Access::Read } else { Access::Write };
        let bytes = 1usize << (self.size & 3);
        let lanes = 8 >> self.size;
        let len = if self.form == Form::Multiple { usize::from(self.fields * self.groups) * 8 } else { usize::from(self.fields) * bytes };
        if base & (u32::from(self.align) - 1) != 0 {
            return Err(m.alignment(base, access, len as u32));
        }
        base.checked_add((len as u32).wrapping_sub(1)).ok_or(Unpredictable)?;
        let mut buffer = [0u8; 32];
        let buf = buffer.get_mut(..len).ok_or(Undefined)?;
        if self.load {
            m.read(base, buf)?;
        }
        // A group contains consecutive structures. Within a structure the
        // fields go to separate registers at the encoded D-register spacing.
        for (k, element) in buf.chunks_exact_mut(bytes).enumerate() {
            let fields = usize::from(self.fields.max(1));
            let field = (k % fields) as u8;
            let pos = (k / fields) as u8;
            let (group, lane) = match self.form {
                Form::Multiple => (pos >> (3 - self.size), pos & (lanes - 1)),
                Form::Lane(i) => (0, i),
                Form::All => (0, 0),
            };
            let index = usize::from(self.first + field * self.stride + group);
            let mut value = s.d[index & 31].to_le_bytes();
            if self.form == Form::All {
                for dst in value.chunks_exact_mut(bytes) {
                    dst.copy_from_slice(element);
                }
                for g in 0..self.groups {
                    s.d[(index + usize::from(g)) & 31] = u64::from_le_bytes(value);
                }
            } else {
                let at = usize::from(lane) * bytes;
                let part = value.get_mut(at..at + bytes).ok_or(Undefined)?;
                if self.load {
                    part.copy_from_slice(element);
                    s.d[index & 31] = u64::from_le_bytes(value);
                } else {
                    element.copy_from_slice(part);
                }
            }
        }
        if !self.load {
            // Cortex-A76 commits complete power-of-two transfers up to 16 bytes.
            // A three-element structure splits after its first two elements.
            let beat = 1 << len.min(16).checked_ilog2().ok_or(Undefined)?;
            for (i, chunk) in buf.chunks_mut(beat).enumerate() {
                m.access(base.wrapping_add((beat * i) as u32), chunk, access)?;
            }
        }
        if self.post != 15 {
            let delta = if self.post == 13 { len as u32 } else { s.operand(self.post) };
            s.set_reg(self.rn, base.wrapping_add(delta));
        }
        Ok(())
    }
}
