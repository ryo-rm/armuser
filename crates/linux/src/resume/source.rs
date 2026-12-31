use super::*;
use crate::host::{ArmuHostStat, ARMU_HOST_O_RDONLY, ARMU_HOST_SEEK_SET};
use alloc::rc::Rc;
use armuser_elf::CFile;

pub(super) struct Reader {
    host: Host,
    file: CFile,
}

impl CoreFile for Reader {
    #[allow(unsafe_code)]
    fn read(&mut self, offset: u64, dst: &mut [u8]) -> Result<(), i32> {
        if dst.is_empty() {
            return Ok(());
        }
        let q = crate::source::Callback::CoreFile { file: &mut self.file, offset, dst };
        // CFile holds the checked reader for both the initial notes and later page faults.
        match unsafe { self.host.state().source.callback(q) } {
            ARMU_OK => Ok(()),
            code => Err(code),
        }
    }
}

// Pages [page, page + count) of the block, whose bytes are `avail` bytes from `offset` of the core (file 0) or of the host file `paths[file - 1]`,
// and zeros after them.
#[derive(Clone, Copy)]
struct Run {
    page: u32,
    count: u32,
    file: u32,
    offset: u64,
    avail: u64,
}

/// The page source of a run started from a core: the caller's function that reads the core, and where each page of the block lies.
pub(crate) struct CoreSource {
    read: FileFn,
    user: *mut c_void,
    host: Host,
    runs: Vec<Run>,
    paths: Vec<HostFile>,
}

// A host file whose pages the core leaves out: its path, and the file the path named when the run started, which it must name at each read.
pub(super) struct HostFile {
    pub(super) path: Rc<[u8]>,
    pub(super) ino: u64,
    pub(super) identity: u64,
}

#[derive(Clone, Copy)]
pub(super) struct Source {
    pub host: Host,
    pub read: FileFn,
    pub user: *mut c_void,
}
impl Source {
    #[allow(unsafe_code)]
    pub fn reader(self) -> Reader {
        // The caller keeps the callback and its context alive throughout the run.
        Reader { host: self.host, file: unsafe { CFile::new(self.read, self.user) } }
    }
    pub fn install(self) -> Start<()> {
        let core = Box::new(CoreSource { read: self.read, user: self.user, host: self.host, runs: Vec::new(), paths: Vec::new() });
        if !self.host.state().source.take_core(core_source, core) {
            return Err(source_busy());
        }
        Ok(())
    }
}

pub(super) struct Page {
    pub page: u32,
    pub file: u32,
    pub offset: u64,
    pub avail: u64,
}

impl Run {
    fn extends(&self, p: &Page) -> bool {
        self.page.checked_add(self.count) == Some(p.page)
            && self.file == p.file
            && u64::from(self.count).checked_mul(PAGE) == Some(self.avail)
            && self.offset.checked_add(self.avail) == Some(p.offset)
    }
}

impl CoreSource {
    pub(super) fn populate(&mut self, paths: Vec<HostFile>, pages: Vec<Page>) -> Start<()> {
        self.paths = paths;
        for p in pages {
            self.add(p)?;
        }
        Ok(())
    }

    fn add(&mut self, p: Page) -> Start<()> {
        let outside = || bad("a page lies past the largest offset of a file");
        p.offset.checked_add(PAGE).ok_or_else(outside)?;
        if let Some(last) = self.runs.last_mut().filter(|last| last.extends(&p)) {
            last.count = last.count.checked_add(1).ok_or_else(outside)?;
            last.avail = last.avail.checked_add(p.avail).ok_or_else(outside)?;
            return Ok(());
        }
        self.runs.try_reserve(1).map_err(|_| no_memory())?;
        self.runs.push(Run { page: p.page, count: 1, file: p.file, offset: p.offset, avail: p.avail });
        Ok(())
    }

    fn page(&self, page: u32, out: &mut [u8]) -> Result<(), i32> {
        let i = self.runs.partition_point(|r| r.page.checked_add(r.count).is_some_and(|end| end <= page));
        let Some(r) = self.runs.get(i).filter(|r| r.page <= page) else {
            out.fill(0);
            return Ok(());
        };
        let within = u64::from(page.abs_diff(r.page)).checked_mul(PAGE).ok_or(ARMU_ERR_FORMAT)?;
        let n = usize::try_from(r.avail.saturating_sub(within).min(PAGE)).map_err(|_| ARMU_ERR_FORMAT)?;
        let (head, tail) = out.split_at_mut_checked(n).ok_or(ARMU_ERR_ARG)?;
        tail.fill(0);
        if head.is_empty() {
            return Ok(());
        }
        let offset = r.offset.checked_add(within).ok_or(ARMU_ERR_FORMAT)?;
        let Some(index) = r.file.checked_sub(1) else {
            let source = Source { host: self.host, read: self.read, user: self.user };
            return source.reader().read(offset, head);
        };
        let file = usize::try_from(index).ok().and_then(|i| self.paths.get(i)).ok_or(ARMU_ERR_ARG)?;
        host_read(self.host, file, offset, head)
    }
}
// The bytes of a host file at offset, zeros past its end: a page a kernel would read from the file the core names. The path is opened again for
// each read, so it must still name the file it named at the start: a guest that may write the directory can put another file there, or a link
// to a file of another device with the same inode number. Only the identity of fstat tells them apart (host.h): a file whose identity the host
// cannot prove is refused, as a file of the note is at its first use (identity_failure).

fn host_read(h: Host, file: &HostFile, offset: u64, out: &mut [u8]) -> Result<(), i32> {
    let fd = h.open(&file.path, ARMU_HOST_O_RDONLY, 0);
    if fd < 0 {
        return Err(fd);
    }
    let mut st = ArmuHostStat::default();
    let same =
        h.fstat(fd, &mut st) >= 0 && st.ino == file.ino && st.mode & 0o170000 == 0o100000 && file.identity != 0 && st.file_identity == file.identity;
    let result = if same { read_at(h, fd, offset, out) } else { Err(Errno::EIO.get().wrapping_neg()) };
    h.close(fd);
    result
}

fn read_at(h: Host, fd: i32, offset: u64, mut out: &mut [u8]) -> Result<(), i32> {
    if h.seek(fd, i64::try_from(offset).unwrap_or(i64::MAX), ARMU_HOST_SEEK_SET) < 0 {
        return Err(-1);
    }
    while !out.is_empty() {
        let n = h.read(fd, out);
        if n < 0 {
            return Err(n);
        }
        if n == 0 {
            out.fill(0);
            break;
        }
        let count = usize::try_from(n).map_err(|_| ARMU_ERR_FORMAT)?;
        out = out.get_mut(count..).ok_or(ARMU_ERR_FORMAT)?;
    }
    Ok(())
}

// Block zero belongs to the core. The caller provides storage for count full pages.
#[allow(unsafe_code)]
unsafe extern "C" fn core_source(user: *mut c_void, block: u32, page: u32, count: u32, dst: *mut c_void) -> i32 {
    if block != 0 || dst.is_null() || user.is_null() {
        return ARMU_ERR_ARG;
    }
    let Some(len) = usize::try_from(count).ok().and_then(|n| n.checked_mul(4096)).filter(|&n| isize::try_from(n).is_ok()) else {
        return ARMU_ERR_ARG;
    };
    let source = &*user.cast::<CoreSource>();
    let bytes = core::slice::from_raw_parts_mut(dst.cast::<u8>(), len);
    for (i, out) in (0..count).zip(bytes.as_chunks_mut::<4096>().0) {
        let Some(at) = page.checked_add(i) else {
            return ARMU_ERR_FORMAT;
        };
        if let Err(e) = source.page(at, out) {
            return e;
        }
    }
    ARMU_OK
}
