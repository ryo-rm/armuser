use crate::host::{Host, ARMU_HOST_SEEK_SET};
use armuser_core::ffi::ARMU_OK;
use armuser_elf::ElfSource;
use std::cell::{Cell, OnceCell};
use std::ffi::c_void;

// Large enough that reading a program twice takes few host calls, and small beside the memory of a process.
pub(crate) const PIECE: usize = 256 * 1024;

const CALLER_PIECE: usize = 64 * 1024;

// No lookup takes a path this long: the bound keeps the file from sizing an allocation.
const INTERPRETER_MAX: u64 = 1 << 16;

// Whether the program header table is longer than the 65536 bytes a kernel takes.
pub(crate) fn headers_too_long(file: &dyn ElfSource) -> bool {
    let head = head(file, 64);
    let word = |at: usize| head.get(at..at + 2).and_then(|b| b.try_into().ok()).map_or(0, |b| u32::from(u16::from_le_bytes(b)));
    // e_phentsize and e_phnum, where ELF32 and ELF64 have them.
    let (size, count) = if head.get(4) == Some(&1) { (word(42), word(44)) } else { (word(54), word(56)) };
    u64::from(size) * u64::from(count) > 1 << 16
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
    Ok(Some((at, path.len() as u64)))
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
        let whole = head.len() as u64 == size;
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
        let mut got = 0;
        while let Some(rest) = out.get_mut(got..).filter(|r| !r.is_empty()) {
            let r = self.h.read(hfd, rest);
            if r <= 0 {
                return false;
            }
            got += r as usize;
        }
        self.position.set(at.checked_add(got as i64));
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
    pub(crate) unsafe fn new(read: ArmuProgramReadFn, user: *mut c_void, size: u64) -> CallerFile {
        CallerFile { read, user, size, head: OnceCell::new(), unread: Cell::new(false) }
    }
    pub(crate) fn unread(&self) -> bool {
        self.unread.get()
    }
    #[allow(unsafe_code)]
    fn ask(&self, offset: u64, out: &mut [u8]) -> bool {
        let read = out.chunks_mut(CALLER_PIECE).zip((offset..).step_by(CALLER_PIECE)).all(|(piece, at)| {
            // SAFETY: `new` was told that the function takes these: piece is piece.len() writable bytes.
            unsafe { (self.read)(self.user, at, piece.as_mut_ptr().cast(), piece.len()) == ARMU_OK }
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
        if offset.checked_add(n as u64).is_none_or(|end| end > kept as u64) {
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
