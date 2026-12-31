use crate::host::{Host, ARMU_HOST_SEEK_SET};
use armuser_core::ffi::ARMU_OK;
use armuser_elf::ElfSource;
use armuser_linux_logic::io::byte_count;
use core::cell::{Cell, OnceCell};
use core::ffi::c_void;

// Large enough that reading a program twice takes few host calls, and small beside the memory of a process.
pub(crate) const PIECE: usize = 256 * 1024;

const CALLER_PIECE: usize = 64 * 1024;

// No lookup takes a path this long: the bound keeps the file from sizing an allocation.
const INTERPRETER_MAX: u64 = 1 << 16;

// Whether the program header table is longer than the 65536 bytes a kernel takes.
pub(crate) fn headers_too_long(file: &dyn ElfSource) -> bool {
    let head = head(file, 64);
    let word = |at: usize| head.get(at..).and_then(|tail| tail.first_chunk::<2>()).map_or(0, |b| u32::from(u16::from_le_bytes(*b)));
    // e_phentsize and e_phnum, where ELF32 and ELF64 have them.
    let (size, count) = if head.get(4) == Some(&1) { (word(42), word(44)) } else { (word(54), word(56)) };
    u64::from(size).saturating_mul(u64::from(count)) > 1 << 16
}

pub(crate) fn head(file: &dyn ElfSource, n: usize) -> Vec<u8> {
    let n = usize::try_from(file.size()).map_or(n, |size| size.min(n));
    let mut bytes = vec![0; n];
    if !file.read(0, &mut bytes) {
        bytes.clear();
    }
    bytes
}

pub(crate) fn interpreter(file: &dyn ElfSource) -> Result<Option<Vec<u8>>, ()> {
    #[cfg(feature = "aarch32")]
    let range = if crate::a32::is_arm(file) { armuser_elf::__a32::linux_image_from(file).map_err(|_| ())?.interpreter } else { native(file)? };
    #[cfg(not(feature = "aarch32"))]
    let range = native(file)?;
    let Some((at, len)) = range else { return Ok(None) };
    if len > INTERPRETER_MAX {
        return Err(());
    }
    let mut path = vec![0; usize::try_from(len).map_err(|_| ())?];
    if !file.read(at, &mut path) {
        return Err(());
    }
    Ok(Some(path))
}

fn native(file: &dyn ElfSource) -> Result<Option<(u64, u64)>, ()> {
    let Some((at, len)) = armuser_elf::interpreter_from(file).map_err(|_| ())? else { return Ok(None) };
    if len > INTERPRETER_MAX {
        return Err(());
    }
    let mut bytes = vec![0; usize::try_from(len).map_err(|_| ())?];
    if !file.read(at, &mut bytes) {
        return Err(());
    }
    let path = armuser_elf::interpreter_path(&bytes)?;
    Ok(Some((at, byte_count(path.len()))))
}

// Only the first piece is kept, where an ordinary file has its headers: a start makes no copy of the file.
pub(crate) struct ProgramFile {
    h: Host,
    hfd: Option<i32>, // None where head holds the whole file
    position: Cell<Option<i64>>,
    size: u64,
    head: Vec<u8>,
    unread: Cell<bool>,
}

impl ProgramFile {
    // Takes ownership of hfd. head is the start of the file.
    pub(crate) fn new(h: Host, hfd: i32, size: u64, head: Vec<u8>) -> ProgramFile {
        let whole = byte_count(head.len()) == size;
        if whole {
            h.close(hfd);
        }
        ProgramFile { h, hfd: (!whole).then_some(hfd), position: Cell::new(None), size, head, unread: Cell::new(false) }
    }
    pub(crate) fn unread(&self) -> bool {
        self.unread.get()
    }
    fn read_host(&self, offset: u64, out: &mut [u8]) -> bool {
        let (Some(hfd), Ok(at)) = (self.hfd, i64::try_from(offset)) else { return false };
        if self.position.take() != Some(at) && self.h.seek(hfd, at, ARMU_HOST_SEEK_SET) != at {
            return false;
        }
        let mut got = 0usize;
        while let Some(rest) = out.get_mut(got..).filter(|r| !r.is_empty()) {
            let r = self.h.read(hfd, rest);
            if r <= 0 {
                return false;
            }
            let Some(next) = usize::try_from(r).ok().and_then(|n| got.checked_add(n)) else { return false };
            got = next;
        }
        self.position.set(i64::try_from(got).ok().and_then(|n| at.checked_add(n)));
        true
    }
}

impl ElfSource for ProgramFile {
    fn size(&self) -> u64 {
        self.size
    }
    fn read(&self, offset: u64, out: &mut [u8]) -> bool {
        if let Some(held) = self.held(offset, out.len()) {
            out.copy_from_slice(held);
            return true;
        }
        let read = self.read_host(offset, out);
        if !read {
            self.unread.set(true);
        }
        read
    }
    fn held(&self, offset: u64, n: usize) -> Option<&[u8]> {
        self.head.as_slice().held(offset, n)
    }
}

impl Drop for ProgramFile {
    fn drop(&mut self) {
        if let Some(hfd) = self.hfd {
            self.h.close(hfd);
        }
    }
}

/// `armu_linux_program_fn`: writes the `n` bytes at `offset` of the program to `dst` and returns 0, or returns an `ARMU_ERR_*` code.
pub type ArmuProgramReadFn = unsafe extern "C" fn(user: *mut c_void, offset: u64, dst: *mut c_void, n: usize) -> i32;

pub(crate) struct CallerFile {
    host: Host,
    read: ArmuProgramReadFn,
    user: *mut c_void,
    size: u64,
    head: OnceCell<Vec<u8>>,
    unread: Cell<bool>,
}

impl CallerFile {
    /// # Safety
    /// `read` with `user` is as `armu_linux_program_fn` says for as long as the value lives.
    #[allow(unsafe_code)]
    pub(crate) unsafe fn new(host: Host, read: ArmuProgramReadFn, user: *mut c_void, size: u64) -> CallerFile {
        CallerFile { host, read, user, size, head: OnceCell::new(), unread: Cell::new(false) }
    }
    pub(crate) fn unread(&self) -> bool {
        self.unread.get()
    }
    #[allow(unsafe_code)]
    fn ask(&self, offset: u64, out: &mut [u8]) -> bool {
        let read = out.chunks_mut(CALLER_PIECE).enumerate().all(|(index, piece)| {
            let Some(at) = offset.checked_add(byte_count(index.saturating_mul(CALLER_PIECE))) else { return false };
            // SAFETY: `new` was told that the function takes these: piece is piece.len() writable bytes.
            let q = crate::source::Callback::Program { read: self.read, user: self.user, offset: at, dst: piece };
            unsafe { self.host.state().source.callback(q) == ARMU_OK }
        });
        if !read {
            self.unread.set(true);
        }
        read
    }
}

impl ElfSource for CallerFile {
    fn size(&self) -> u64 {
        self.size
    }
    fn read(&self, offset: u64, out: &mut [u8]) -> bool {
        if let Some(held) = self.held(offset, out.len()) {
            out.copy_from_slice(held);
            return true;
        }
        !self.unread.get() && self.ask(offset, out)
    }
    fn held(&self, offset: u64, n: usize) -> Option<&[u8]> {
        let kept = usize::try_from(self.size).unwrap_or(CALLER_PIECE).min(CALLER_PIECE);
        if offset.checked_add(byte_count(n)).is_none_or(|end| end > byte_count(kept)) {
            return None;
        }
        let head = self.head.get_or_init(|| {
            let mut head = vec![0; kept];
            if !self.ask(0, &mut head) {
                head.clear();
            }
            head
        });
        head.as_slice().held(offset, n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_size_limit_applies_to_both_elf_classes() {
        for (class, offset) in [(1, 42), (2, 54)] {
            let mut head = [0; 64];
            head[4] = class;
            head[offset..][..4].copy_from_slice(&[0, 1, 0, 1]);
            assert!(!headers_too_long(&head.as_slice()));
            head[offset..][2] = 1;
            assert!(headers_too_long(&head.as_slice()));
            assert!(!headers_too_long(&head[..offset].as_ref()));
        }
    }
}
