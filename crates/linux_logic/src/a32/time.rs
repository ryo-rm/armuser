use super::layout::narrow;
use super::wire::Field;
use crate::errno::Errno;

#[derive(Clone, Copy)]
pub enum Time {
    Timespec,
    Select,
    Utimes,
}

impl Time {
    pub fn read(self, raw: [u8; 8]) -> Option<[i64; 2]> {
        let sec = i64::from(i32::from_le_bytes(Field::<0, 4>::read(&raw)));
        let sub = i64::from(i32::from_le_bytes(Field::<4, 4>::read(&raw)));
        match self {
            Self::Select if sec >= 0 && sub >= 0 => Some([sec.checked_add(sub / 1_000_000)?, (sub % 1_000_000).checked_mul(1000)?]),
            Self::Utimes => Some([sec, sub.checked_mul(1000)?]),
            Self::Timespec | Self::Select => Some([sec, sub]),
        }
    }
}

// The upper word of tv_nsec is padding for a compat task.
pub fn time64(raw: [u8; 16]) -> [i64; 2] {
    let sec = i64::from_le_bytes(Field::<0, 8>::read(&raw));
    let sub = i32::from_le_bytes(Field::<8, 4>::read(&raw));
    [sec, i64::from(sub)]
}

pub fn time32(k: &[u8; 16]) -> Result<[u8; 8], Errno> {
    narrow(Field::<0, 8>::read(k))?;
    Ok(fields!(k, 8, (0, 0, 4), (4, 8, 4)))
}

pub fn select_remaining(ts: &mut [u8; 16]) {
    let us = u64::from_le_bytes(Field::<8, 8>::read(ts)) / 1000;
    Field::<8, 8>::write(ts, us.to_le_bytes());
}

pub fn longs<const N: usize, const COUNT: usize>(values: [i64; COUNT]) -> [u8; N] {
    const { assert!(N == COUNT * 8) };
    let mut out = [0; N];
    for (slot, value) in out.as_chunks_mut::<8>().0.iter_mut().zip(values) {
        *slot = value.to_le_bytes();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_normalizes_only_nonnegative_timevals() {
        let mut raw = [0; 8];
        raw[4..].copy_from_slice(&1_000_007_i32.to_le_bytes());
        assert_eq!(Time::Select.read(raw), Some([1, 7000]));
        assert_eq!(Time::Utimes.read(raw), Some([0, 1_000_007_000]));
        raw[..4].fill(255);
        assert_eq!(Time::Select.read(raw), Some([-1, 1_000_007]));
    }

    #[test]
    fn compat_time64_ignores_padding() {
        let mut raw = [0; 16];
        raw[12..].fill(255);
        assert_eq!(time64(raw), [0, 0]);
        raw[8..12].fill(255);
        assert_eq!(time64(raw), [0, -1]);
    }
}
