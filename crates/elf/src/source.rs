use armuser_core::ffi::ARMU_ERR_HOST;

/// An ELF file that the loader reads in pieces: it keeps no copy of the file, and asks at a time for no more than the buffer it was given holds, or
/// 1024 bytes for headers and notes.
/// Every offset and size in the file is checked against [`size`](ElfSource::size) before [`read`](ElfSource::read) is asked for it. A slice is a
/// source that holds all of its bytes.
pub trait ElfSource {
    /// The length of the file.
    fn size(&self) -> u64;
    /// Fills `out` with the bytes at `offset`, all of them: the loader asks only for ranges inside `size()`. `false` if they cannot be read.
    fn read(&self, offset: u64, out: &mut [u8]) -> bool;
    /// The `n` bytes at `offset` where the source holds them in memory, which the loader then takes without a copy of its own.
    fn held(&self, _offset: u64, _n: usize) -> Option<&[u8]> {
        None
    }
}

impl ElfSource for [u8] {
    fn size(&self) -> u64 {
        self.len() as u64
    }
    fn read(&self, offset: u64, out: &mut [u8]) -> bool {
        let Some(from) = self.held(offset, out.len()) else { return false };
        out.copy_from_slice(from);
        true
    }
    fn held(&self, offset: u64, n: usize) -> Option<&[u8]> {
        let at = usize::try_from(offset).ok()?;
        self.get(at..at.checked_add(n)?)
    }
}

impl<S: ElfSource + ?Sized> ElfSource for &S {
    fn size(&self) -> u64 {
        (**self).size()
    }
    fn read(&self, offset: u64, out: &mut [u8]) -> bool {
        (**self).read(offset, out)
    }
    fn held(&self, offset: u64, n: usize) -> Option<&[u8]> {
        (**self).held(offset, n)
    }
}

/// A source did not give bytes that lie inside its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unread;

pub(crate) const UNREAD: (i32, &str) = (ARMU_ERR_HOST, "the ELF file could not be read");

impl From<Unread> for (i32, &'static str) {
    fn from(_: Unread) -> Self {
        UNREAD
    }
}

pub(crate) fn inside<S: ElfSource + ?Sized>(file: &S, offset: u64, n: u64) -> bool {
    offset.checked_add(n).is_some_and(|end| end <= file.size())
}

pub(crate) const WINDOW: usize = 1024;

// The piece of the file that a pass over many small records reads them from, so that a source that holds nothing is not asked for each.
pub(crate) struct Window {
    at: u64,
    len: usize,
    bytes: [u8; WINDOW],
}

impl Window {
    pub(crate) fn new() -> Window {
        Window { at: 0, len: 0, bytes: [0; WINDOW] }
    }
    // The n bytes at offset, n at most WINDOW. Ok(None): they are not all inside the file.
    pub(crate) fn get<'a, S: ElfSource + ?Sized>(&'a mut self, file: &'a S, offset: u64, n: usize) -> Result<Option<&'a [u8]>, Unread> {
        if !inside(file, offset, n as u64) {
            return Ok(None);
        }
        if let Some(held) = file.held(offset, n) {
            return Ok(Some(held));
        }
        let kept = offset >= self.at && offset - self.at + n as u64 <= self.len as u64;
        if !kept {
            let len = usize::try_from(file.size() - offset).unwrap_or(WINDOW).min(WINDOW);
            self.len = 0;
            if !self.bytes.get_mut(..len).is_some_and(|out| file.read(offset, out)) {
                return Err(Unread);
            }
            (self.at, self.len) = (offset, len);
        }
        let from = usize::try_from(offset - self.at).map_err(|_| Unread)?;
        Ok(self.bytes.get(from..from + n))
    }
}

// Fills out with the bytes at offset. Ok(false): they are not all inside the file, and out is as it was.
pub(crate) fn fill<S: ElfSource + ?Sized>(file: &S, offset: u64, out: &mut [u8]) -> Result<bool, Unread> {
    if !inside(file, offset, out.len() as u64) {
        return Ok(false);
    }
    if file.read(offset, out) {
        Ok(true)
    } else {
        Err(Unread)
    }
}

/// Hands the `len` bytes at `offset` of the file, which the caller has checked to lie inside it, to `f` in order, with the offset of each
/// piece from the first: all at once where the source holds them, and else in pieces of at most `piece.len()` bytes. The inner result is the
/// first `Err` of `f`.
pub fn copy<S: ElfSource + ?Sized, E>(
    file: &S,
    offset: u64,
    len: u64,
    piece: &mut [u8],
    mut f: impl FnMut(u64, &[u8]) -> Result<(), E>,
) -> Result<Result<(), E>, Unread> {
    if let Some(all) = usize::try_from(len).ok().and_then(|n| file.held(offset, n)) {
        return Ok(f(0, all));
    }
    let mut done = 0u64;
    while done < len {
        let n = usize::try_from(len - done).unwrap_or(usize::MAX).min(piece.len());
        let part = piece.get_mut(..n).filter(|p| !p.is_empty()).ok_or(Unread)?;
        if !file.read(offset.checked_add(done).ok_or(Unread)?, part) {
            return Err(Unread);
        }
        if let Err(e) = f(done, part) {
            return Ok(Err(e));
        }
        done += n as u64;
    }
    Ok(Ok(()))
}
