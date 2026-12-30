use super::*;

/// What `read`, `write` and `ftruncate` of the host table, and a page source, return when the contents are not at hand (`ARMU_HOST_FETCH_FIRST`).
pub const ARMU_HOST_FETCH_FIRST: i32 = -65536;
/// `ArmuLinuxOutcome::kind`: the run needs contents the embedder holds elsewhere; `armu_linux_fetch_requests` lists them.
pub const ARMU_LINUX_FETCH: u32 = 6;
/// The most requests one return of `ARMU_LINUX_FETCH` lists (`ARMU_FETCH_REQUESTS_MAX`).
pub const ARMU_FETCH_REQUESTS_MAX: usize = 16;
/// `armu_fetch_request.kind`: pages of a block, as the page source is asked for them.
pub const ARMU_FETCH_PAGES: u32 = 1;
/// `armu_fetch_request.kind`: a range of a file of the host.
pub const ARMU_FETCH_FILE: u32 = 2;

// What a handler gets from Host::read, write and ftruncate in place of ARMU_HOST_FETCH_FIRST: an error like any other to the handler, which
// answers it when it has moved nothing, and a number no host returns (it is none of host.h, and the one a kernel uses inside itself
// for "make the call again"). It never reaches the guest: ArmuLinux::syscall makes the call again, or stops the run.
pub(crate) use armuser_linux_logic::errno::AGAIN;

/// One thing a step wants (`armu_fetch_request`).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ArmuFetchRequest {
    /// `ARMU_FETCH_PAGES` or `ARMU_FETCH_FILE`.
    pub kind: u32,
    /// Pages: the block.
    pub block: u32,
    /// Pages: the first page.
    pub page: u32,
    /// Pages: the number of pages.
    pub count: u32,
    /// File: the host fd whose function answered `ARMU_HOST_FETCH_FIRST`; -1 for pages.
    pub fd: i32,
    /// File: the length of the path, which `armu_linux_fetch_path` copies.
    pub path_bytes: u32,
    /// File: where in the file the first byte wanted is.
    pub offset: u64,
    /// File: how many bytes from there the call needs.
    pub size_bytes: u64,
    /// The process whose step wants it.
    pub pid: i64,
}

// A request with the path of its file.
#[derive(Clone, Default)]
struct Want {
    req: ArmuFetchRequest,
    path: Vec<u8>,
}

// How an answer of ARMU_HOST_FETCH_FIRST from the page source is taken now (the head of this file).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Mode {
    Strict,
    Naming,
    Lenient,
}

// What the offset of a FileWant is until the layer knows the descriptor is a file it can ask for: the position of the file.
pub(crate) const AT_POSITION: u64 = u64::MAX;

// What a host function answered ARMU_HOST_FETCH_FIRST for, until the call that met it has returned.
#[derive(Clone, Copy)]
pub(crate) struct FileWant {
    pub hfd: i32,
    pub offset: u64,
    pub size: u64,
}

// The state of the run that this file keeps, in the state the run shares with its host (source.rs holds it): it lies in the memory a
// snapshot stores, and a restored run asks again for what it wanted.
pub(crate) struct Wants {
    mode: Cell<Mode>,
    who: Cell<&'static str>,        // strict: the call a stop names
    pid: Cell<i64>,                 // the process whose step names pages
    step: RefCell<Vec<Want>>,       // what the step under way wants: armu_linux_step returns ARMU_LINUX_FETCH when it is not empty
    any: Cell<bool>,                // step is not empty: read by the run loop at every turn, so a flag and no borrow
    listed: RefCell<Vec<Want>>,     // the list of the last return of ARMU_LINUX_FETCH
    missed: Cell<bool>,             // lenient: an access failed because its page was not at hand
    pub(super) restart: Cell<bool>, // an ioctl of a device of the host answered ARMU_HOST_FETCH_FIRST with pages on the list: the call is made again
    file: Cell<Option<FileWant>>,   // a host function answered ARMU_HOST_FETCH_FIRST in the call under way
    path: RefCell<Vec<u8>>,         // the path of that file, when the handler knows it and no descriptor of the process has it
    // A host fd that the layer opened for a call and keeps open while the embedder fetches its file (execve): the request names an fd the
    // embedder can still look up, and the call made again reads through the same fd, so the list it asks with again is the same. With the
    // epoch of the host it belongs to and the path it was opened by.
    held: Cell<Option<(i32, u32)>>,
    held_path: RefCell<Vec<u8>>,
    // With a resident limit: the pages of the source (block, page) that the step under way named or touched, resident or not, since it
    // began to name. A step that ends asking keeps them through the eviction of that return, so that what earlier rounds brought it is
    // still there when it is made again (linux.h, "Fetch", "The round").
    pub(crate) keeps: Cell<bool>,
    step_pages: RefCell<Vec<(u32, u32)>>,
}

impl Default for Wants {
    fn default() -> Wants {
        Wants {
            mode: Cell::new(Mode::Strict),
            who: Cell::new("the layer"),
            pid: Cell::new(0),
            step: RefCell::new(Vec::new()),
            any: Cell::new(false),
            listed: RefCell::new(Vec::new()),
            missed: Cell::new(false),
            restart: Cell::new(false),
            file: Cell::new(None),
            path: RefCell::new(Vec::new()),
            held: Cell::new(None),
            held_path: RefCell::new(Vec::new()),
            keeps: Cell::new(false),
            step_pages: RefCell::new(Vec::new()),
        }
    }
}

fn pages_of(block: u32, page: u32, count: u32, pid: i64) -> ArmuFetchRequest {
    ArmuFetchRequest { kind: ARMU_FETCH_PAGES, block, page, count, fd: -1, path_bytes: 0, offset: 0, size_bytes: 0, pid }
}

impl Wants {
    // The step of process pid begins to name what it needs: until named() or over(), pages that are not at hand go on its list.
    pub(crate) fn naming(&self, pid: i64) {
        self.pid.set(pid);
        self.mode.set(Mode::Naming);
        if self.keeps.get() {
            if let Ok(mut s) = self.step_pages.try_borrow_mut() {
                s.clear();
            }
        }
    }
    // A page of the source that the step being named needs, whether it is resident or asked for.
    pub(crate) fn step_page(&self, block: u32, page: u32) {
        if self.keeps.get() && self.mode.get() == Mode::Naming {
            if let Ok(mut s) = self.step_pages.try_borrow_mut() {
                s.push((block, page));
            }
        }
    }
    // The pages of the step that asked, added to `to`.
    pub(crate) fn step_pages_into(&self, to: &mut Vec<(u32, u32)>) {
        if let Ok(s) = self.step_pages.try_borrow() {
            to.extend_from_slice(&s);
        }
    }
    // The naming is over. `who` is what a stop names if a page is missing from here on; lenient says that the call answers a short count.
    pub(crate) fn enter(&self, who: &'static str, mode: Mode) {
        self.who.set(who);
        self.missed.set(false);
        self.mode.set(mode);
    }
    // The call is over: whatever the layer does next is no part of it.
    pub(crate) fn over(&self) {
        self.who.set("the layer");
        self.mode.set(Mode::Strict);
    }
    // Whether a lenient call met a page that was not at hand, since named().
    pub(crate) fn take_missed(&self) -> bool {
        self.missed.replace(false)
    }
    // Runs f, a copy of guest memory for the embedder between two steps (hostcall.rs), as a lenient call: a page that is not at hand is no
    // memory to f, and the second value says that one was met. The mode of the run is as it was afterwards.
    pub(crate) fn lenient_for<R>(&self, f: impl FnOnce() -> R) -> (R, bool) {
        let (mode, who, missed) = (self.mode.get(), self.who.get(), self.missed.replace(false));
        self.mode.set(Mode::Lenient);
        let r = f();
        let met = self.missed.replace(missed);
        self.mode.set(mode);
        self.who.set(who);
        (r, met)
    }
    // Runs f, which names pages for the call under way, as the naming before a call does: the pages that are not at hand go on the list of the step.
    pub(crate) fn listing<R>(&self, pid: i64, f: impl FnOnce() -> R) -> R {
        let (mode, pid_before) = (self.mode.get(), self.pid.replace(pid));
        self.mode.set(Mode::Naming);
        let r = f();
        self.mode.set(mode);
        self.pid.set(pid_before);
        r
    }
    // The ioctl under way is to be made again once the pages on the list are fetched (file_fetch).
    pub(crate) fn again_ioctl(&self) {
        self.restart.set(true);
    }
    // Whether the step under way wants something: the run returns ARMU_LINUX_FETCH before anything else happens.
    pub(crate) fn wanting(&self) -> bool {
        self.any.get()
    }
    // Whether the list of the step is full: what is still missing is asked for in the next round.
    pub(crate) fn full(&self) -> bool {
        self.step.try_borrow().map_or(true, |s| s.len() >= ARMU_FETCH_REQUESTS_MAX)
    }
    // The page source answered ARMU_HOST_FETCH_FIRST for these pages. None when the step is made again (they are on its list, or the list is
    // full and they are asked for in a later round) and when the call goes on without them (lenient); Some with the call to name when the
    // run has to stop.
    pub(crate) fn pages(&self, block: u32, page: u32, count: u32) -> Option<&'static str> {
        match self.mode.get() {
            Mode::Strict => return Some(self.who.get()),
            Mode::Lenient => {
                self.missed.set(true);
                return None;
            }
            Mode::Naming => {}
        }
        let Ok(mut step) = self.step.try_borrow_mut() else { return None };
        // A page that two buffers of a call share is asked for once.
        let covered = step.iter().any(|w| {
            w.req.kind == ARMU_FETCH_PAGES
                && w.req.block == block
                && w.req.page <= page
                && u64::from(page).saturating_add(u64::from(count)) <= u64::from(w.req.page).saturating_add(u64::from(w.req.count))
        });
        if !covered && step.len() < ARMU_FETCH_REQUESTS_MAX {
            step.push(Want { req: pages_of(block, page, count, self.pid.get()), path: Vec::new() });
        }
        self.any.set(true);
        None
    }
    // A host function answered ARMU_HOST_FETCH_FIRST for size bytes at offset of the file of hfd (Host::fetched). The last answer of a call
    // is the one the call ended with.
    pub(crate) fn file(&self, hfd: i32, offset: u64, size: u64) {
        self.file.set(Some(FileWant { hfd, offset, size: size.max(1) }));
        if let Ok(mut p) = self.path.try_borrow_mut() {
            p.clear();
        }
    }
    // The handler that met the answer knows more than the host function did: the whole range it needs before it can run (mmap, execve),
    // and the path where the file is not one of the process's descriptors.
    pub(crate) fn file_range(&self, offset: u64, size: u64, path: Option<&[u8]>) {
        let Some(mut w) = self.file.get() else { return };
        (w.offset, w.size) = (offset, size.max(1));
        self.file.set(Some(w));
        if let (Some(path), Ok(mut p)) = (path, self.path.try_borrow_mut()) {
            *p = path.to_vec();
        }
    }
    // A call at an offset moves the position of a host file there and back: a host function that answered ARMU_HOST_FETCH_FIRST in between was
    // asked for the bytes at the position of that moment, which `now` reads before the call moves it back.
    pub(crate) fn position(&self, hfd: i32, now: impl FnOnce() -> i64) {
        let Some(mut w) = self.file.get().filter(|w| w.hfd == hfd && w.offset == AT_POSITION) else { return };
        if let Ok(at) = u64::try_from(now()) {
            w.offset = at;
            self.file.set(Some(w));
        }
    }
    // Whether a host function answered ARMU_HOST_FETCH_FIRST since the last take_file, or an fd is held for a call to be made again: two loads,
    // for every system call of every run.
    pub(crate) fn file_wanted(&self) -> bool {
        self.file.get().is_some() || self.held.get().is_some() || self.restart.get()
    }
    // Keeps hfd, opened by path for the call under way, open until the call is made again. Returns an fd held before, for the caller to close.
    pub(crate) fn hold(&self, hfd: i32, epoch: u32, path: &[u8]) -> Option<(i32, u32)> {
        if let Ok(mut p) = self.held_path.try_borrow_mut() {
            *p = path.to_vec();
        }
        self.held.replace(Some((hfd, epoch)))
    }
    // The fd held for path, opened by the host of this epoch, for the call that is made again.
    pub(crate) fn take_held(&self, path: &[u8], epoch: u32) -> Option<i32> {
        let (hfd, at) = self.held.get()?;
        if at != epoch || !self.held_path.try_borrow().is_ok_and(|p| p.as_slice() == path) {
            return None;
        }
        self.held.set(None);
        Some(hfd)
    }
    // The fd still held when the call it was held for is over without having been made again (or never came back), with its epoch.
    pub(crate) fn release_held(&self) -> Option<(i32, u32)> {
        self.held.take()
    }
    pub(crate) fn take_file(&self) -> Option<(FileWant, Vec<u8>)> {
        let w = self.file.take()?;
        Some((w, self.path.try_borrow_mut().map(|mut p| core::mem::take(&mut *p)).unwrap_or_default()))
    }
    // The call that met the answer is made again: the file goes on the list of the step.
    pub(crate) fn want_file(&self, w: FileWant, path: Vec<u8>, pid: i64) {
        let Ok(mut step) = self.step.try_borrow_mut() else { return };
        if step.len() >= ARMU_FETCH_REQUESTS_MAX {
            step.pop();
        }
        let req = ArmuFetchRequest {
            kind: ARMU_FETCH_FILE,
            block: 0,
            page: 0,
            count: 0,
            fd: w.hfd,
            path_bytes: u32::try_from(path.len()).unwrap_or(u32::MAX),
            offset: w.offset,
            size_bytes: w.size,
            pid,
        };
        step.push(Want { req, path });
        self.any.set(true);
    }
    // How many requests the last return of ARMU_LINUX_FETCH listed.
    pub(crate) fn listed_count(&self) -> usize {
        self.listed.try_borrow().map_or(0, |l| l.len())
    }
    // armu_linux_step returns ARMU_LINUX_FETCH: what the step wants becomes the list the embedder reads.
    pub(crate) fn publish(&self) {
        let (Ok(mut step), Ok(mut listed)) = (self.step.try_borrow_mut(), self.listed.try_borrow_mut()) else { return };
        *listed = core::mem::take(&mut *step);
        self.any.set(false);
    }
    // armu_linux_step begins: the list of the last return is gone, and nothing is wanted yet.
    pub(crate) fn begin_run(&self) {
        if let Ok(mut listed) = self.listed.try_borrow_mut() {
            listed.clear();
        }
        if let Ok(mut step) = self.step.try_borrow_mut() {
            step.clear();
        }
        self.any.set(false);
        self.file.set(None);
        self.over();
    }
}

/// `armu_linux_fetch_requests`: the list of what the last `ARMU_LINUX_FETCH` wants.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_fetch_requests(
    p: *const ArmuLinux,
    first: usize,
    out: *mut ArmuFetchRequest,
    cap: usize,
    total: *mut usize,
) -> i32 {
    if p.is_null() || total.is_null() || (out.is_null() && cap > 0) {
        return ARMU_ERR_ARG;
    }
    let shared = shared_of(p);
    if shared.running.get() {
        return ARMU_ERR_BUSY;
    }
    let Ok(listed) = shared.source.fetch.listed.try_borrow() else { return ARMU_ERR_BUSY };
    total.write(listed.len());
    for (i, w) in listed.iter().skip(first).take(cap).enumerate() {
        // i < cap, and out has room for cap requests (linux.h).
        out.add(i).write(w.req);
    }
    ARMU_OK
}

/// `armu_linux_fetch_path`: the path of a request of `ARMU_FETCH_FILE`.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_fetch_path(p: *const ArmuLinux, index: usize, buf: *mut c_void, n: usize, len: *mut usize) -> i32 {
    if p.is_null() || len.is_null() || (buf.is_null() && n > 0) {
        return ARMU_ERR_ARG;
    }
    let shared = shared_of(p);
    if shared.running.get() {
        return ARMU_ERR_BUSY;
    }
    let Ok(listed) = shared.source.fetch.listed.try_borrow() else { return ARMU_ERR_BUSY };
    let Some(w) = listed.get(index).filter(|w| w.req.kind == ARMU_FETCH_FILE) else { return ARMU_ERR_ARG };
    let k = w.path.len().min(n);
    if k > 0 {
        // buf has room for n bytes (linux.h), and k <= n.
        core::ptr::copy_nonoverlapping(w.path.as_ptr(), buf.cast::<u8>(), k);
    }
    len.write(w.path.len());
    ARMU_OK
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_file_replaces_only_the_last_request_when_full() {
        let fetch = Wants::default();
        fetch.naming(42);
        for page in 0..16 {
            assert_eq!(fetch.pages(2, page, 1), None);
        }
        assert!(fetch.full());
        fetch.want_file(FileWant { hfd: 4, offset: 7, size: 2 }, b"/f".to_vec(), 42);
        fetch.publish();
        let listed = fetch.listed.borrow();
        assert_eq!(listed.len(), ARMU_FETCH_REQUESTS_MAX);
        assert_eq!(listed[14].req.page, 14);
        assert_eq!(listed[15].req.kind, ARMU_FETCH_FILE);
        assert_eq!(listed[15].path, b"/f");
    }

    #[test]
    fn a_covered_page_is_listed_once_and_a_short_copy_records_the_miss() {
        let fetch = Wants::default();
        fetch.naming(2);
        fetch.pages(7, 3, 4);
        fetch.pages(7, 6, 1);
        fetch.publish();
        assert_eq!(fetch.listed_count(), 1);
        fetch.enter("read", Mode::Lenient);
        assert_eq!(fetch.pages(7, 8, 1), None);
        assert!(fetch.take_missed());
        assert!(!fetch.take_missed());
        fetch.enter("ioctl", Mode::Strict);
        assert_eq!(fetch.pages(7, 8, 1), Some("ioctl"));
        assert!(!fetch.wanting());
    }
}
