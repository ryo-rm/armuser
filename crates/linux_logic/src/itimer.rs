use crate::{args::int, errno::Errno};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Real,
    Virtual,
    Profile,
}

impl Which {
    pub fn parse(raw: u64) -> Result<Self, Errno> {
        match int(raw) {
            0 => Ok(Self::Real),
            1 => Ok(Self::Virtual),
            2 => Ok(Self::Profile),
            _ => Err(Errno::EINVAL),
        }
    }

    pub fn number(self) -> u64 {
        match self {
            Self::Real => 0,
            Self::Virtual => 1,
            Self::Profile => 2,
        }
    }
}

/// Nanoseconds in an itimerval. A zero value disarms the timer.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Setting {
    pub interval: i64,
    pub value: i64,
}

impl Setting {
    pub fn parse(bytes: [u8; 32]) -> Result<Self, Errno> {
        let words = bytes.as_chunks::<8>().0.first_chunk::<4>().ok_or(Errno::EINVAL)?;
        let [repeat_s, repeat_us, start_s, start_us] = words.map(i64::from_le_bytes);
        Ok(Self { interval: duration(repeat_s, repeat_us)?, value: duration(start_s, start_us)? })
    }
}

fn duration(seconds: i64, micros: i64) -> Result<i64, Errno> {
    if seconds < 0 || !(0..1_000_000).contains(&micros) {
        return Err(Errno::EINVAL);
    }
    Ok(seconds.saturating_mul(1_000_000_000).saturating_add(micros.saturating_mul(1000)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_selector_is_an_int() {
        assert_eq!(Which::parse((1 << 32) | 2), Ok(Which::Profile));
        assert_eq!(Which::parse(3), Err(Errno::EINVAL));
        assert_eq!(Which::parse(u64::MAX), Err(Errno::EINVAL));
    }

    #[test]
    fn check_each_timeval_before_arming() {
        let mut pair = [0; 32];
        for (at, bad) in [(0, -1i64), (8, 1_000_000), (16, -1), (24, -1)] {
            pair[at..at + 8].copy_from_slice(&bad.to_le_bytes());
            assert_eq!(Setting::parse(pair), Err(Errno::EINVAL));
            pair.fill(0);
        }
        pair[..8].copy_from_slice(&i64::MAX.to_le_bytes());
        pair[24..].copy_from_slice(&999_999i64.to_le_bytes());
        assert_eq!(Setting::parse(pair), Ok(Setting { interval: i64::MAX, value: 999_999_000 }));
    }
}
