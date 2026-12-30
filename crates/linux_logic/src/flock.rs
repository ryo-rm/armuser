use crate::errno::Errno;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Query,
    Try,
    Wait,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Owner {
    Process,
    Description,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Read,
    Write,
    Unlock,
}

#[derive(Clone, Copy)]
pub enum Origin {
    Start,
    Current,
    End,
}

pub struct Request {
    pub kind: Kind,
    pub origin: Origin,
    start: i64,
    length: i64,
}

impl Request {
    pub fn parse(raw: &[u8; 32], action: Action, owner: Owner) -> Result<Self, Errno> {
        let ([a, b, c, d, ..], [_, start, length, pid]) = (*raw, *raw.as_chunks::<8>().0.first_chunk::<4>().ok_or(Errno::EINVAL)?);
        let kind = match i16::from_le_bytes([a, b]) {
            0 => Kind::Read,
            1 => Kind::Write,
            2 if action != Action::Query || owner == Owner::Description => Kind::Unlock,
            _ => return Err(Errno::EINVAL),
        };
        if owner == Owner::Description && !matches!(pid, [0, 0, 0, 0, ..]) {
            return Err(Errno::EINVAL);
        }
        let origin = match i16::from_le_bytes([c, d]) {
            0 => Origin::Start,
            1 => Origin::Current,
            2 => Origin::End,
            _ => return Err(Errno::EINVAL),
        };
        Ok(Self { kind, origin, start: i64::from_le_bytes(start), length: i64::from_le_bytes(length) })
    }

    /// Inclusive byte range. Zero length covers future extension of the file.
    pub fn range(&self, base: i64) -> Result<(u64, u64), Errno> {
        let start = base.checked_add(self.start).filter(|&n| n >= 0).ok_or(Errno::EINVAL)?;
        match self.length {
            0 => Ok((start.cast_unsigned(), u64::MAX)),
            1.. => {
                let last = start.checked_add(self.length.saturating_sub(1)).ok_or(Errno::EOVERFLOW)?;
                Ok((start.cast_unsigned(), last.cast_unsigned()))
            }
            _ => {
                let first = start.checked_add(self.length).filter(|&n| n >= 0).ok_or(Errno::EINVAL)?;
                Ok((first.cast_unsigned(), start.saturating_sub(1).cast_unsigned()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_distinguish_invalid_starts_and_long_ends() {
        let q = |start, length| Request { kind: Kind::Read, origin: Origin::Start, start, length }.range(0);
        assert_eq!(q(0, 0), Ok((0, u64::MAX)));
        assert_eq!(q(4, -4), Ok((0, 3)));
        assert_eq!(q(4, -5), Err(Errno::EINVAL));
        assert_eq!(q(i64::MAX, 2), Err(Errno::EOVERFLOW));
        assert_eq!(q(-1, i64::MAX), Err(Errno::EINVAL));
    }

    #[test]
    fn only_an_open_description_can_query_its_own_locks() {
        let mut raw = [0; 32];
        raw[0] = 2;
        assert!(Request::parse(&raw, Action::Query, Owner::Process).is_err());
        assert!(Request::parse(&raw, Action::Query, Owner::Description).is_ok());
        raw[24] = 1;
        assert!(Request::parse(&raw, Action::Query, Owner::Description).is_err());
        assert!(Request::parse(&raw, Action::Try, Owner::Process).is_ok());
    }
}
