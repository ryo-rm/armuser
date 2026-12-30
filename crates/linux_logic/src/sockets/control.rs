use crate::errno::Errno;
use crate::io::byte_count;
use alloc::vec::Vec;

pub const SOL_SOCKET: i32 = 1;
pub const SCM_RIGHTS: i32 = 1;
pub const SCM_CREDENTIALS: i32 = 2;
const MOST_FDS: usize = 253;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Width {
    Four,
    Eight,
}

impl Width {
    fn bytes(self) -> usize {
        match self {
            Self::Four => 4,
            Self::Eight => 8,
        }
    }
    fn header(self) -> usize {
        match self {
            Self::Four => 12,
            Self::Eight => 16,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    Local,
    Internet,
    Netlink,
}

#[derive(Debug, PartialEq)]
pub enum Item<'a> {
    Rights(&'a [u8]),
    Credentials([u32; 3]),
    Dropped,
    Unknown,
    OtherLevel,
}

pub struct Control<'a> {
    raw: &'a [u8],
    width: Width,
    policy: Policy,
    at: usize,
    left: usize,
}

impl<'a> Control<'a> {
    pub fn new(raw: &'a [u8], width: Width, policy: Policy) -> Self {
        Self { raw, width, policy, at: 0, left: MOST_FDS }
    }
    pub fn limit(mut self, most: usize) -> Self {
        self.left = most.min(MOST_FDS);
        self
    }

    fn item(&mut self) -> Option<Result<Item<'a>, Errno>> {
        let (header, word) = (self.width.header(), self.width.bytes());
        let rest = self.raw.get(self.at..)?;
        if rest.len() < header {
            // The compat ABI rejects a short first header. Both ABIs ignore trailing padding.
            return (self.width == Width::Four && self.at == 0 && !rest.is_empty()).then_some(Err(Errno::EINVAL));
        }
        let mut length = [0u8; 8];
        length.get_mut(..word)?.copy_from_slice(rest.get(..word)?);
        let length = u64::from_le_bytes(length);
        if length < byte_count(header) || length > byte_count(rest.len()) {
            return Some(Err(Errno::EINVAL));
        }
        let length = usize::try_from(length).ok()?;
        let int = |at: usize| rest.get(at..)?.first_chunk::<4>().copied().map(i32::from_le_bytes);
        let (level, kind) = (int(word)?, int(word.saturating_add(4))?);
        let data = rest.get(header..length)?;
        self.at = self.at.saturating_add(length.checked_next_multiple_of(word).unwrap_or(usize::MAX));
        Some(self.decode(level, kind, data))
    }

    fn decode(&mut self, level: i32, kind: i32, data: &'a [u8]) -> Result<Item<'a>, Errno> {
        match (level, kind) {
            (SOL_SOCKET, SCM_RIGHTS | SCM_CREDENTIALS) if self.policy == Policy::Internet => Ok(Item::Dropped),
            (SOL_SOCKET, SCM_RIGHTS) if self.policy == Policy::Netlink => Err(Errno::EINVAL),
            (SOL_SOCKET, SCM_RIGHTS) => {
                let n = data.len() / 4;
                self.left = self.left.checked_sub(n).ok_or(Errno::EINVAL)?;
                Ok(Item::Rights(data.get(..4usize.saturating_mul(n)).ok_or(Errno::EINVAL)?))
            }
            (SOL_SOCKET, SCM_CREDENTIALS) => match data.as_chunks::<4>() {
                ([pid, uid, gid], []) => Ok(Item::Credentials([u32::from_le_bytes(*pid), u32::from_le_bytes(*uid), u32::from_le_bytes(*gid)])),
                _ => Err(Errno::EINVAL),
            },
            (SOL_SOCKET, _) => Ok(Item::Unknown),
            _ => Ok(Item::OtherLevel),
        }
    }
}

impl<'a> Iterator for Control<'a> {
    type Item = Result<Item<'a>, Errno>;
    fn next(&mut self) -> Option<Self::Item> {
        let item = self.item();
        if matches!(item, Some(Err(_))) {
            self.at = self.raw.len()
        }
        item
    }
}

pub struct Output {
    width: Width,
    room: u64,
    pub used: u64,
    pub cut: bool,
}

impl Output {
    pub fn new(width: Width, room: u64) -> Self {
        Self { width, room, used: 0, cut: false }
    }
    pub fn advance(&mut self, length: u64) {
        let n = length.checked_next_multiple_of(byte_count(self.width.bytes())).unwrap_or(u64::MAX).min(self.room);
        self.used = self.used.saturating_add(n);
        self.room = self.room.saturating_sub(n);
    }
    fn header(&mut self, level: i32, kind: i32, len: u64) -> Option<(Vec<u8>, u64)> {
        let header = byte_count(self.width.header());
        if self.room < header {
            self.cut = true;
            return None;
        }
        let whole = header.saturating_add(len);
        self.cut |= self.room < whole;
        let length = whole.min(self.room);
        let mut bytes = Vec::with_capacity(usize::try_from(length).ok()?);
        bytes.extend_from_slice(length.to_le_bytes().get(..self.width.bytes())?);
        bytes.extend_from_slice(&level.to_le_bytes());
        bytes.extend_from_slice(&kind.to_le_bytes());
        Some((bytes, whole))
    }

    pub fn message(&mut self, level: i32, kind: i32, data: &[u8]) -> Option<(Vec<u8>, u64)> {
        let (mut bytes, whole) = self.header(level, kind, byte_count(data.len()))?;
        let n = whole.min(self.room).saturating_sub(byte_count(bytes.len()));
        bytes.extend_from_slice(data.get(..usize::try_from(n).ok()?)?);
        Some((bytes, whole))
    }

    // A descriptor is installed only if its entire number fits.
    pub fn rights(&mut self, fds: &[i32]) -> Option<(Vec<u8>, u64)> {
        if fds.len() > self.fds_room() {
            self.cut = true;
            return None;
        }
        let (mut bytes, whole) = self.header(SOL_SOCKET, SCM_RIGHTS, byte_count(fds.len()).saturating_mul(4))?;
        for fd in fds {
            bytes.extend_from_slice(&fd.to_le_bytes());
        }
        Some((bytes, whole))
    }
    pub fn fds_room(&self) -> usize {
        usize::try_from(self.room.saturating_sub(byte_count(self.width.header())) / 4).unwrap_or(usize::MAX)
    }
}

pub fn reach(held: &mut [bool], edges: &[(usize, usize)]) {
    let mut more = true;
    while more {
        more = false;
        for &(from, to) in edges {
            if held.get(from) == Some(&true) {
                if let Some(mark) = held.get_mut(to).filter(|m| !**m) {
                    *mark = true;
                    more = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    #[test]
    fn both_widths_stop_at_a_bad_length() {
        for width in [Width::Four, Width::Eight] {
            let mut out = Output::new(width, 64);
            let (mut bytes, length) = out.rights(&[3]).unwrap();
            out.advance(length);
            bytes.resize(usize::try_from(out.used).unwrap(), 0);
            bytes.extend_from_slice(&[0; 16]);
            let mut scan = Control::new(&bytes, width, Policy::Local);
            assert_eq!(scan.next(), Some(Ok(Item::Rights(&[3, 0, 0, 0]))));
            assert_eq!(scan.next(), Some(Err(Errno::EINVAL)));
            assert_eq!(scan.next(), None);
        }
    }

    #[test]
    fn rights_never_write_a_partial_descriptor() {
        for (width, room) in [(Width::Four, 19), (Width::Eight, 23)] {
            let mut out = Output::new(width, room);
            assert_eq!(out.fds_room(), 1);
            assert!(out.rights(&[3, 4]).is_none());
            assert_eq!(out.used, 0);
            let (bytes, whole) = out.rights(&[0x1234]).unwrap();
            let mut scan = Control::new(&bytes, width, Policy::Local);
            assert_eq!(scan.next(), Some(Ok(Item::Rights(&[0x34, 0x12, 0, 0]))));
            out.advance(whole);
            assert_eq!(out.used, if width == Width::Four { 16 } else { 23 });
        }
    }

    #[test]
    fn rights_limit_applies_to_all_headers() {
        let mut out = Output::new(Width::Eight, 2048);
        let (mut bytes, _) = out.message(SOL_SOCKET, SCM_RIGHTS, &vec![0; 252 * 4]).unwrap();
        bytes.extend_from_slice(&out.message(SOL_SOCKET, SCM_RIGHTS, &[0; 8]).unwrap().0);
        let mut scan = Control::new(&bytes, Width::Eight, Policy::Local);
        assert!(matches!(scan.next(), Some(Ok(Item::Rights(_)))));
        assert_eq!(scan.next(), Some(Err(Errno::EINVAL)));
        assert_eq!(Control::new(&bytes, Width::Eight, Policy::Netlink).next(), Some(Err(Errno::EINVAL)));
        assert_eq!(Control::new(&bytes, Width::Eight, Policy::Internet).next(), Some(Ok(Item::Dropped)));
    }

    #[test]
    fn the_last_header_can_lack_padding() {
        let mut out = Output::new(Width::Eight, 20);
        let (bytes, length) = out.message(SOL_SOCKET, SCM_CREDENTIALS, &[0; 12]).unwrap();
        out.advance(length);
        assert!(out.cut);
        assert_eq!(out.used, 20);
        assert_eq!(bytes.len(), 20);
        assert_eq!(out.fds_room(), 0)
    }
}
