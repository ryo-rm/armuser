//! Little-endian fields of the Linux core notes. Offsets are relative to the current descriptor.

use alloc::rc::Rc;
use alloc::vec::Vec;

pub mod standard;

/// The longest descriptor of a note, and so the longest list of bytes in one.
pub const NOTE: Bound = Bound::new(64 << 20);
/// The longest name of a mapping in the note ARMUSER: PATH_MAX of Linux. A path of the guest has at most 4095 bytes, as PATH_MAX counts its NUL.
pub const NAME: Bound = Bound::new(4096);

/// Why a list of a core gets no memory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    Limit,
    Memory,
}

/// The most entries of one list of a core. A count or a length of the file becomes memory only through a bound, so a new note or record states its own.
#[derive(Clone, Copy)]
pub struct Bound(usize);

impl Bound {
    pub const fn new(most: usize) -> Self {
        Self(most)
    }

    pub const fn most(self) -> usize {
        self.0
    }

    pub fn holds(self, count: u64) -> bool {
        usize::try_from(count).is_ok_and(|n| n <= self.0)
    }

    /// An empty list with room for count entries.
    pub fn list<T>(self, count: usize) -> Result<Vec<T>, Refusal> {
        if count > self.0 {
            return Err(Refusal::Limit);
        }
        let mut list = Vec::new();
        list.try_reserve_exact(count).map_err(|_| Refusal::Memory)?;
        Ok(list)
    }

    pub fn copy<T: Copy>(self, items: &[T]) -> Result<Vec<T>, Refusal> {
        let mut list = self.list(items.len())?;
        list.extend_from_slice(items);
        Ok(list)
    }

    pub fn push<T>(self, list: &mut Vec<T>, item: T) -> Result<(), Refusal> {
        if list.len() >= self.0 {
            return Err(Refusal::Limit);
        }
        list.try_reserve(1).map_err(|_| Refusal::Memory)?;
        list.push(item);
        Ok(())
    }

    /// Rc has no fallible allocation: use it only with a small bound.
    pub fn shared(self, bytes: &[u8]) -> Result<Rc<[u8]>, Refusal> {
        if bytes.len() > self.0 {
            return Err(Refusal::Limit);
        }
        Ok(Rc::from(bytes))
    }
}

#[derive(Clone, Copy)]
pub struct Input<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Input<'a> {
    #[inline]
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    #[inline]
    pub fn position(&self) -> usize {
        self.at
    }

    #[inline]
    pub fn done(&self) -> bool {
        self.at == self.bytes.len()
    }

    #[inline]
    pub fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(len)?;
        let bytes = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(bytes)
    }

    #[inline]
    pub fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    #[inline]
    pub fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.array()?))
    }

    #[inline]
    pub fn length(&mut self) -> Option<usize> {
        usize::try_from(self.u32()?).ok()
    }

    #[inline]
    pub fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.array()?))
    }

    #[inline]
    pub fn i64(&mut self) -> Option<i64> {
        Some(self.u64()?.cast_signed())
    }

    #[inline]
    pub fn pair(&mut self) -> Option<(u64, u64)> {
        Some((self.u64()?, self.u64()?))
    }

    /// The final record may end before its trailing padding.
    #[inline]
    pub fn pad(&mut self) -> Option<()> {
        let end = self.at.checked_next_multiple_of(8)?.min(self.bytes.len());
        self.take(end.checked_sub(self.at)?)?;
        Some(())
    }

    #[inline]
    pub fn record(&mut self) -> Option<(u32, &'a [u8])> {
        let tag = self.u32()?;
        let len = self.length()?;
        let payload = self.take(len)?;
        self.pad()?;
        Some((tag, payload))
    }
}

/// A wait can restart at the saved instruction only if it needs no state outside the core.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitNote {
    Replay,
    Uncarried,
}

impl WaitNote {
    pub fn word(self) -> u32 {
        match self {
            Self::Replay => 0,
            Self::Uncarried => 1,
        }
    }
}

pub struct ThreadNote {
    pub cpu_ns: u64,
    pub tid: i64,
    pub sigmask: u64,
    pub pending: u64,
    pub alt: (u64, u64),
    pub autodisarm: bool,
    pub clear_tid: u64,
    pub robust: u64,
    pub wait: WaitNote,
    pub comm: [u8; 16],
}

impl ThreadNote {
    pub fn parse(r: &mut Input<'_>) -> Option<Self> {
        let tid = r.i64()?;
        let sigmask = r.u64()?;
        let pending = r.u64()?;
        let alt = r.pair()?;
        let clear_tid = r.u64()?;
        let robust = r.u64()?;
        // Unknown wait kinds must reach validation for the same named refusal.
        let wait = if r.u32()? == 0 { WaitNote::Replay } else { WaitNote::Uncarried };
        let autodisarm = r.u32()? & (1 << 31) != 0;
        Some(Self { cpu_ns: 0, tid, sigmask, pending, alt, autodisarm, clear_tid, robust, wait, comm: r.array()? })
    }
}

pub struct SigInfoNote {
    /// Zero selects the process, one selects the first thread.
    pub thread: u32,
    pub sig: u32,
    pub info: [u32; 3],
    pub tail: Option<[u8; 16]>,
}

impl SigInfoNote {
    pub fn parse(r: &mut Input<'_>) -> Option<Self> {
        let (thread, sig) = (r.u32()?, r.u32()?);
        if !(1..=64).contains(&sig) {
            return None;
        }
        let info = [r.u32()?, r.u32()?, r.u32()?];
        let tail = (r.u32()? != 0).then_some(r.array()?);
        Some(Self { thread, sig, info, tail })
    }
}

pub struct FdNote {
    pub fd: u32,
    pub cloexec: bool,
    pub file: u32,
}

impl FdNote {
    pub fn parse(r: &mut Input<'_>) -> Option<Self> {
        let entry = Self { fd: r.u32()?, cloexec: r.u32()? != 0, file: r.u32()? };
        r.u32()?;
        Some(entry)
    }
}

pub struct FileNote {
    pub kind: u32,
    pub status: u32,
    pub hflags: u32,
    pub hfd: i32,
    pub pos: i64,
    pub entries: u64,
    pub dots: u32,
    pub cookie: u64,
    pub pipe: u32,
    pub pipe_bytes: Vec<u8>,
    pub path: Vec<u8>,
}

impl FileNote {
    pub fn parse(mut r: Input<'_>) -> Option<Self> {
        let (kind, status, hflags, hfd) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?.cast_signed());
        let pos = r.i64()?;
        // The host supplies the inode, identity, type and device number again on restore.
        r.take(20)?;
        let dots = r.u32()?;
        r.take(8)?;
        let (entries, cookie, pipe) = (r.u64()?, r.u64()?, r.u32()?);
        let path_len = r.length()?;
        let bytes_len = usize::try_from(r.u64()?).ok()?;
        let path = r.take(path_len)?;
        let pipe_bytes = r.take(bytes_len)?;
        if !r.done() {
            return None;
        }
        let (pipe_bytes, path) = (NOTE.copy(pipe_bytes).ok()?, NOTE.copy(path).ok()?);
        Some(Self { kind, status, hflags, hfd, pos, entries, dots, cookie, pipe, pipe_bytes, path })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn a_bound_refuses_one_entry_more_and_a_list_no_memory_holds() {
        let two = Bound::new(2);
        assert_eq!(two.copy(&[1, 2]), Ok(vec![1, 2]));
        assert_eq!(two.copy(&[1, 2, 3]), Err(Refusal::Limit));
        assert_eq!(two.shared(&[1, 2, 3]), Err(Refusal::Limit));
        let mut list = vec![1, 2];
        assert_eq!(two.push(&mut list, 3), Err(Refusal::Limit));
        assert_eq!(list, [1, 2]);
        assert!(two.holds(2) && !two.holds(3) && !two.holds(u64::MAX));
        assert_eq!(Bound::new(usize::MAX).list::<u64>(usize::MAX), Err(Refusal::Memory));
    }

    #[test]
    fn lengths_are_checked_before_advancing() {
        let mut r = Input::new(&[1; 9]);
        assert_eq!(r.take(1), Some([1].as_slice()));
        assert_eq!(r.take(usize::MAX), None);
        assert_eq!(r.position(), 1);
        r.pad().unwrap();
        assert_eq!(r.position(), 8);
        assert_eq!(r.u32(), None);
        assert_eq!(r.position(), 8);
    }

    #[test]
    fn only_the_zero_wait_word_replays() {
        for (word, expected) in [(0u32, WaitNote::Replay), (1, WaitNote::Uncarried), (u32::MAX, WaitNote::Uncarried)] {
            let mut bytes = [0; 80];
            bytes[56..60].copy_from_slice(&word.to_le_bytes());
            let t = ThreadNote::parse(&mut Input::new(&bytes)).unwrap();
            assert_eq!(t.wait, expected);
            assert_eq!(t.wait.word(), word.min(1));
        }
    }

    #[test]
    fn truncated_payload_is_not_padding() {
        let mut bytes = [0; 11];
        bytes[4] = 4;
        assert_eq!(Input::new(&bytes).record(), None);
        bytes[4] = 3;
        let mut r = Input::new(&bytes);
        assert_eq!(r.record(), Some((0, &bytes[8..])));
        assert!(r.done());
    }

    #[test]
    fn file_lengths_must_account_for_the_entire_record() {
        let mut bytes = [0; 90];
        bytes[76] = 1;
        bytes[80] = 1;
        let file = FileNote::parse(Input::new(&bytes)).unwrap();
        assert_eq!((file.path.len(), file.pipe_bytes.len()), (1, 1));
        bytes[80] = 0;
        assert!(FileNote::parse(Input::new(&bytes)).is_none());
        bytes[80..88].fill(255);
        assert!(FileNote::parse(Input::new(&bytes)).is_none());
    }
}
