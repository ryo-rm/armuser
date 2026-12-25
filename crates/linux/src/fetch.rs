// The contents a run asks its embedder for (linux.h, "Fetch"; host.h, "Fetch first"): the value by which a page source or the host says that
// contents are not at hand, the list of what a step wants, the entry points that read the list, and what a system call names before it runs.
//
// How a step is kept whole. Every place that calls the page source knows in which of three ways an answer of ARMU_HOST_FETCH_FIRST is taken:
//   naming   the step has done nothing yet and can be made again: the pages go on the list of what the step wants (an instruction that
//            touched a page, the buffers a system call names before its handler runs, the frame of a signal before the signal is taken);
//   lenient  a handler that moves bytes in pieces and answers a short count where a piece cannot be reached (read, write and their kin):
//            the access fails as one outside guest memory does, and the call answers what it moved, which is at least the first piece,
//            because that one was named;
//   strict   everything else, a handler above all: the call has begun and is not made again, so the run stops and names the call and the
//            pages. A source that answers at once never comes here.
// A handler therefore needs no knowledge of any of this: what it may touch is named from its arguments before it runs (NAMED below), and a
// call that NAMED forgets stops by name where it would otherwise have run by halves.
// The naming runs for every system call of a run that has a page source, whether or not the source ever answers ARMU_HOST_FETCH_FIRST: the
// first such answer may come in the middle of a handler, and only what was named before keeps that call whole. For a source that answers
// at once it brings in what the handler would have brought in, a moment earlier. A run without a page source skips it by one test.
use crate::guest::GuestMem;
use crate::host::ARMU_HOST_SEEK_CUR;
use crate::{shared_of, ArmuLinux, Proc, PAGE};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_OK};
use core::ffi::c_void;
use std::cell::{Cell, RefCell};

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
pub(crate) const AGAIN: i32 = -512;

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
enum Mode {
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
    who: Cell<&'static str>,      // strict: the call a stop names
    pid: Cell<i64>,               // the process whose step names pages
    step: RefCell<Vec<Want>>,     // what the step under way wants: armu_linux_step returns ARMU_LINUX_FETCH when it is not empty
    any: Cell<bool>,              // step is not empty: read by the run loop at every turn, so a flag and no borrow
    listed: RefCell<Vec<Want>>,   // the list of the last return of ARMU_LINUX_FETCH
    missed: Cell<bool>,           // lenient: an access failed because its page was not at hand
    restart: Cell<bool>,          // an ioctl of a device of the host answered ARMU_HOST_FETCH_FIRST with pages on the list: the call is made again
    file: Cell<Option<FileWant>>, // a host function answered ARMU_HOST_FETCH_FIRST in the call under way
    path: RefCell<Vec<u8>>,       // the path of that file, when the handler knows it and no descriptor of the process has it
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
    pub(crate) fn named(&self, who: &'static str, lenient: bool) {
        self.who.set(who);
        self.missed.set(false);
        self.mode.set(if lenient { Mode::Lenient } else { Mode::Strict });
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
                && page as u64 + count as u64 <= w.req.page as u64 + w.req.count as u64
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
        Some((w, self.path.try_borrow_mut().map(|mut p| std::mem::take(&mut *p)).unwrap_or_default()))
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
        *listed = std::mem::take(&mut *step);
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

// What a system call may touch in guest memory, as its arguments say (linux.h, "Fetch": "buffers named by the arguments" and "buffers found
// only by reading guest memory"). The numbers are indexes of the arguments x0 to x5. Every form only reads: it brings pages in, or puts
// them on the list of the step, and changes nothing else, so a call whose pages are not at hand has not begun.
#[derive(Clone, Copy)]
pub(crate) enum Named {
    // `bytes` bytes at the address in the argument: a structure, a word, an array of fixed size.
    Bytes(u8, u64),
    // As many units of `unit` bytes at the address in the first argument as the second argument says.
    Sized(u8, u8, u64),
    // As many bytes at the address in the first argument as the second argument says, but at most the limit the call itself puts on what
    // it touches: a large count of the guest names no more than the handler uses.
    Capped(u8, u8, u64),
    // The buffer of a call that moves bytes in pieces and answers what it moved (the count is the second argument): the first piece is
    // named, and the call is lenient about the pieces after it.
    Io(u8, u8),
    // A NUL-terminated string of at most PATH_MAX bytes.
    Str(u8),
    // A buffer whose length is the 32-bit word the second argument points at, which the call reads and writes (a socket address).
    LenAt(u8, u8),
    // A vector of iovec (the address and the count of its elements) and the first piece of each buffer it points at. Lenient.
    Iov(u8, u8),
    // A msghdr: the structure, its name, its control buffer, its vector and the first piece of each buffer of the vector. Lenient.
    Msg(u8),
    // A vector of mmsghdr and what each msghdr of it names. Lenient.
    Mmsg(u8, u8),
    // What only the call knows how to find: it reads as the handler will, and writes nothing.
    By(fn(&Proc, &[u64; 6])),
}

const PATH_MAX: u64 = 4096;
const IOV_MAX: u64 = 1024;

// Whether a call that names these answers a short count where a piece of its buffer cannot be reached.
pub(crate) fn lenient(names: &[Named]) -> bool {
    names.iter().any(|n| matches!(n, Named::Io(..) | Named::Iov(..) | Named::Msg(..) | Named::Mmsg(..)))
}

fn arg(a: &[u64; 6], i: u8) -> u64 {
    a.get(i as usize).copied().unwrap_or(0)
}
fn word(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b.get(at..at + 8).and_then(|w| w.try_into().ok()).unwrap_or([0; 8]))
}

// The first piece of a buffer of n bytes that a call moves in pieces: what GuestMem::room gives a handler for it.
fn piece(m: &GuestMem, addr: u64, n: u64) {
    m.name(addr, m.room(addr, n));
}

fn iov(m: &GuestMem, vec: u64, count: u64) {
    let count = count.min(IOV_MAX);
    m.name(vec, count * 16);
    for i in 0..count {
        let Some(e) = m.read_array::<16>(vec.wrapping_add(i * 16)) else { return };
        piece(m, word(&e, 0), word(&e, 8));
    }
}

fn msg(m: &GuestMem, hdr: u64) {
    m.name(hdr, 56);
    let Some(h) = m.read_array::<56>(hdr) else { return };
    // msg_name and msg_namelen (32 bits), msg_iov and msg_iovlen, msg_control and msg_controllen.
    m.name(word(&h, 0), word(&h, 8) & 0xffff_ffff);
    iov(m, word(&h, 16), word(&h, 24));
    m.name(word(&h, 32), word(&h, 40));
}

impl Proc {
    // Names what a call may touch, before its handler runs. The caller has set the naming mode (Wants::naming).
    pub(crate) fn name_call(&self, names: &[Named], a: &[u64; 6]) {
        let m = &self.mem;
        for n in names {
            match *n {
                Named::Bytes(at, bytes) => m.name(arg(a, at), bytes),
                Named::Sized(at, count, unit) => m.name(arg(a, at), arg(a, count).saturating_mul(unit)),
                Named::Capped(at, count, cap) => m.name(arg(a, at), arg(a, count).min(cap)),
                Named::Io(at, count) => piece(m, arg(a, at), arg(a, count)),
                Named::Str(at) => {
                    let _ = m.read_cstr(arg(a, at), PATH_MAX + 1);
                }
                Named::LenAt(at, len) => {
                    m.name(arg(a, len), 4);
                    if let Some(n) = m.read_u32(arg(a, len)) {
                        m.name(arg(a, at), n as u64);
                    }
                }
                Named::Iov(vec, count) => crate::abi!(self, self.name_arm_iov(arg(a, vec), arg(a, count)), iov(m, arg(a, vec), arg(a, count))),
                Named::Msg(hdr) => crate::abi!(self, self.name_arm_msg(arg(a, hdr)), msg(m, arg(a, hdr))),
                Named::Mmsg(vec, count) => {
                    let count = arg(a, count).min(IOV_MAX);
                    m.name(arg(a, vec), count * crate::abi!(self, 32, 64));
                    for i in 0..count {
                        crate::abi!(self, self.name_arm_msg(arg(a, vec).wrapping_add(i * 32)), msg(m, arg(a, vec).wrapping_add(i * 64)));
                    }
                }
                Named::By(f) => f(self, a),
            }
            if self.h.state().source.fetch.full() {
                return;
            }
        }
    }

    // Before the handler of system call nr runs, in a run that has a page source or a process that shows a file: names what the call may touch,
    // which brings its pages in. False when pages or a part of a file are wanted: the call has not begun and is made again. True otherwise, and
    // under a page source from here on a page that is not at hand stops the run with the name of the call, or, for a call that moves bytes in
    // pieces, ends the call with what it moved.
    pub(crate) fn name_before(&self, _nr: u64, a: &[u64; 6]) -> bool {
        let fetch = &self.h.state().source.fetch;
        let framed = self.mem.framed();
        let row = crate::abi!(self, self.th.call.and_then(|c| c.row), row_of(_nr));
        let names = row.map_or(&[][..], |c| c.names);
        if framed {
            fetch.naming(self.pid);
            // The step is made again from its svc: with a resident limit the page of the svc is one of the pages it keeps.
            if fetch.keeps.get() {
                crate::abi!(self, self.name_arm_svc(), self.mem.name(self.core.pc().wrapping_sub(4), 4));
            }
        }
        self.name_call(names, a);
        // A page of a shared file that the host has to fetch.
        if let Some((want, path)) = fetch.take_file() {
            fetch.want_file(want, path, self.pid);
        }
        if fetch.wanting() {
            fetch.over();
            return false;
        }
        if framed {
            fetch.named(row.map_or("a system call", |c| c.name), lenient(names));
        }
        true
    }
    // The handler has returned. Whether the call met a piece of its buffer that was not at hand.
    pub(crate) fn name_over(&self) -> bool {
        self.h.state().source.fetch.take_missed()
    }
    // A function of the host answered ARMU_HOST_FETCH_FIRST during the call nr, which answered r (returned says that it returned, and neither
    // waits nor ended its thread). Ok(true): the call moved nothing and is made again, and the file is on the list of the step.
    // Ok(false): the call moved some bytes before, and answers those. Err: the reason the run stops with, for a call that is not
    // known to have left everything as it was.
    pub(crate) fn file_fetch(&self, _nr: u64, r: i64, returned: bool) -> Result<bool, String> {
        let fetch = &self.h.state().source.fetch;
        if fetch.restart.replace(false) {
            // The flag is set only by an ioctl that returned AGAIN with pages on the list: any other state is a layer fault, stopped by name.
            return if returned && r == AGAIN as i64 && fetch.wanting() {
                Ok(true)
            } else {
                Err("ioctl: the host answered ARMU_HOST_FETCH_FIRST where the call cannot be made again (linux.h, \"Devices of the host\")"
                    .to_string())
            };
        }
        let Some((want, path)) = fetch.take_file() else { return Ok(false) };
        let name =
            crate::abi!(self, self.th.call.map_or("a system call", |c| c.name()), crate::syscall::syscall_name(_nr).unwrap_or("a system call"));
        // The file of the descriptor, unless the handler said which file it read (execve).
        let path = if path.is_empty() {
            self.fds.iter().filter_map(|fd| fd.file.as_ref()).find(|f| f.reopen && f.hfd.get() == want.hfd).map(|f| f.path()).unwrap_or_default()
        } else {
            path
        };
        if returned && r == AGAIN as i64 && AGAIN_CALLS.contains(&name) {
            // host.h restricts the answer to a regular file opened by its path: for any other descriptor there is nothing to ask the embedder
            // to fetch, and the call would be made again for ever.
            if path.is_empty() {
                return Err(format!(
                    "host {} answered ARMU_HOST_FETCH_FIRST for host fd {}, which is no file opened by its path (host.h, \"Fetch first\")",
                    name, want.hfd
                ));
            }
            let mut want = want;
            if want.offset == AT_POSITION {
                // The position of the file, where the function did not say which: asked of the host now that the file is known to be one.
                want.offset = u64::try_from(self.h.seek(want.hfd, 0, ARMU_HOST_SEEK_CUR)).unwrap_or(0);
            }
            fetch.want_file(want, path, self.pid);
            return Ok(true);
        }
        if returned && r > 0 && SHORT_CALLS.contains(&name) {
            return Ok(false);
        }
        Err(file_not_taken(name, want.hfd, &path))
    }

    // Closes the fd held for a call that was not made again (Wants::hold), unless it belongs to the host before a restore.
    pub(crate) fn close_held(&self) {
        let st = self.h.state();
        if let Some((hfd, _)) = st.source.fetch.release_held().filter(|&(_, at)| at == st.epoch.get()) {
            self.h.close(hfd);
        }
    }

    // futex: the word, the timeout of the operations that wait, and the second word of the operations that have one.
    fn name_futex(&self, a: &[u64; 6]) {
        let m = &self.mem;
        m.name(a[0], 4);
        match a[1] & 0x7f {
            0 | 6 | 9 | 13 => m.name(a[3], 16),
            3 | 4 | 5 | 12 => m.name(a[4], 4),
            11 => {
                m.name(a[3], 16);
                m.name(a[4], 4);
            }
            _ => {}
        }
    }
    // pselect6: three sets of n bits, the timeout, and the pair of a signal set and its size.
    fn name_pselect6(&self, a: &[u64; 6]) {
        let m = &self.mem;
        let bytes = a[0].min(1 << 20).div_ceil(64) * 8;
        for set in [a[1], a[2], a[3]] {
            m.name(set, bytes);
        }
        m.name(a[4], 16);
        m.name(a[5], 16);
        if let Some(set) = crate::abi!(self, self.user_word(a[5]), m.read_u64(a[5])) {
            m.name(set, 8);
        }
    }
    // clone3: the tid words that the structure names (pidfd, child_tid, parent_tid: its words 1 to 3).
    fn name_clone3(&self, at: u64, size: u64) {
        if !(64..=PAGE).contains(&size) {
            return;
        }
        for i in 1..=3u64 {
            if let Some(tid) = self.mem.read_u64(at.wrapping_add(8 * i)) {
                self.mem.name(tid, 4);
            }
        }
    }
    // prctl: the options whose second argument is an address (PR_GET_PDEATHSIG, PR_SET_NAME, PR_GET_NAME, PR_GET_CHILD_SUBREAPER,
    // PR_GET_TID_ADDRESS, and the name of PR_SET_VMA).
    fn name_prctl(&self, a: &[u64; 6]) {
        match a[0] {
            2 | 15 | 16 | 37 | 40 => self.mem.name(a[1], 16),
            0x5356_4d41 => {
                let _ = self.mem.read_cstr(a[4], 81);
            }
            _ => {}
        }
    }
    // fcntl: the commands that take a struct flock (the record locks and the locks of an open file description) or a struct f_owner_ex.
    fn name_fcntl(&self, a: &[u64; 6]) {
        match a[1] {
            5..=7 | 36..=38 => self.mem.name(a[2], 32),
            15 | 16 => self.mem.name(a[2], 8),
            _ => {}
        }
    }
    // ioctl: a request built with _IOC says the size of what its argument points at; the terminal requests (0x54xx) take a termios, a
    // window size or a word, none longer than 64 bytes; the interface requests (0x89xx) take an ifreq of 40 bytes, and SIOCGIFCONF a
    // pair of a length and a buffer.
    fn name_ioctl(&self, a: &[u64; 6]) {
        let (m, req) = (&self.mem, a[1] & 0xffff_ffff);
        match req >> 8 & 0xff {
            _ if req >> 30 != 0 => m.name(a[2], req >> 16 & 0x3fff),
            0x54 => m.name(a[2], 64),
            0x89 if req == 0x8912 => {
                m.name(a[2], 16);
                if let Some(c) = m.read_array::<16>(a[2]) {
                    m.name(word(&c, 8), word(&c, 0) & 0x7fff_ffff);
                }
            }
            0x89 => m.name(a[2], 40),
            _ => {}
        }
    }
    // semctl: the structure or the array of values that the command takes at its fourth argument (IPC_64 aside).
    fn name_semctl(&self, a: &[u64; 6]) {
        match a[2] & !0x100 {
            1 | 2 | 18 | 20 => self.mem.name(a[3], 104),
            3 | 19 => self.mem.name(a[3], 40),
            // GETALL and SETALL: a value of 16 bits for each semaphore of the set, as many as the handler reads or writes.
            13 | 17 => self.mem.name(a[3], self.semaphores_of(a[0] as i32) * 2),
            _ => {}
        }
    }
}

// The row of system call nr, by its number: the naming runs before every call of a run that has a page source, so it indexes a table by number
// instead of searching the map of table::call by name.
pub(crate) fn row_of(nr: u64) -> Option<&'static crate::table::Call> {
    static BY_NR: std::sync::OnceLock<Vec<Option<&'static crate::table::Call>>> = std::sync::OnceLock::new();
    let rows = BY_NR.get_or_init(|| (0..1024).map(|n| crate::syscall::syscall_name(n).and_then(crate::table::call)).collect());
    rows.get(usize::try_from(nr).ok()?).copied().flatten()
}

// The reason a run stops with when a page that a call needed was not at hand and the call had not named it.
pub(crate) fn not_named(who: &str, block: u32, page: u32, count: u32) -> String {
    format!("page source: block {}, page {}, count {} answered ARMU_HOST_FETCH_FIRST for pages that {} did not name before it began, so it cannot be made again (linux.h, \"Fetch\")", block, page, count, who)
}

// The reason a run stops with when a host function answered ARMU_HOST_FETCH_FIRST to a call that cannot be made again.
pub(crate) fn file_not_taken(call: &str, hfd: i32, path: &[u8]) -> String {
    format!(
        "{}: the host answered ARMU_HOST_FETCH_FIRST for host fd {} ({}) where the call cannot be made again (linux.h, \"Fetch\")",
        call,
        hfd,
        String::from_utf8_lossy(path)
    )
}

// The calls whose handlers answer the error of the host only when they have moved no byte and changed nothing, so that they can be made
// again after the host answered ARMU_HOST_FETCH_FIRST: each was read for it. mmap asks for its first bytes before it maps, and execve reads
// its files before the old program goes.
const AGAIN_CALLS: &[&str] = &[
    "read",
    "pread64",
    "readv",
    "preadv",
    "preadv2",
    "write",
    "pwrite64",
    "writev",
    "pwritev",
    "pwritev2",
    "ftruncate",
    "truncate",
    "fallocate",
    "sendfile",
    "copy_file_range",
    "mmap",
    "execve",
    "execveat",
];
// Those of them that answer the bytes they moved when the host fails after some: a short count, as a kernel may answer.
const SHORT_CALLS: &[&str] =
    &["read", "pread64", "readv", "preadv", "preadv2", "write", "pwrite64", "writev", "pwritev", "pwritev2", "sendfile", "copy_file_range"];

const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

// What the row of a call names: the entry of NAMED with its name, or nothing. Evaluated when the table is built.
pub(crate) const fn named(name: &str) -> &'static [Named] {
    let mut i = 0;
    while i < NAMED.len() {
        if same(NAMED[i].0, name) {
            return NAMED[i].1;
        }
        i += 1;
    }
    &[]
}

use Named::{By, Bytes, Capped, Io, Iov, LenAt, Mmsg, Msg, Sized, Str};

// The sizes of the structures of the AArch64 Linux ABI that the calls below take.
const TIMESPEC: u64 = 16;
const SIGSET: u64 = 8;
const STAT: u64 = 128;
const RUSAGE: u64 = 144;
const SIGINFO: u64 = 128;
const RLIMIT: u64 = 16;
const ITIMERVAL: u64 = 32;
const ITIMERSPEC: u64 = 32;

// What each system call names. A call that takes no address has no entry; a call with an address that has none here stops the run by
// name when a page it touches is not at hand (the head of this file). A length the call checks itself (the size of a signal set, of a
// structure the guest sizes) is taken as the guest gave it: naming more than the handler reads costs a page, naming less stops the run.
const NAMED: &[(&str, &[Named])] = &[
    // Files and paths.
    ("openat", &[Str(1)]),
    ("openat2", &[Str(1), Sized(2, 3, 1)]),
    ("mknodat", &[Str(1)]),
    ("mkdirat", &[Str(1)]),
    ("unlinkat", &[Str(1)]),
    ("renameat", &[Str(1), Str(3)]),
    ("renameat2", &[Str(1), Str(3)]),
    ("symlinkat", &[Str(0), Str(2)]),
    ("linkat", &[Str(1), Str(3)]),
    ("readlinkat", &[Str(1), Capped(2, 3, PATH_MAX)]),
    ("faccessat", &[Str(1)]),
    ("faccessat2", &[Str(1)]),
    ("fchmodat", &[Str(1)]),
    ("fchownat", &[Str(1)]),
    ("utimensat", &[Str(1), Bytes(2, 2 * TIMESPEC)]),
    ("newfstatat", &[Str(1), Bytes(2, STAT)]),
    ("fstat", &[Bytes(1, STAT)]),
    ("statx", &[Str(1), Bytes(4, 256)]),
    ("statfs", &[Str(0), Bytes(1, 120)]),
    ("fstatfs", &[Bytes(1, 120)]),
    ("truncate", &[Str(0)]),
    ("chdir", &[Str(0)]),
    ("getcwd", &[Capped(0, 1, PATH_MAX)]),
    ("getdents64", &[Capped(1, 2, 65536)]),
    ("pipe2", &[Bytes(0, 8)]),
    ("memfd_create", &[Str(0)]),
    ("execve", &[By(|p, a| p.name_execve(a[0], a[1], a[2]))]),
    ("execveat", &[By(|p, a| p.name_execve(a[1], a[2], a[3]))]),
    ("listxattr", &[Str(0)]),
    ("llistxattr", &[Str(0)]),
    ("flistxattr", &[]),
    ("getxattr", &[Str(0), Str(1)]),
    ("lgetxattr", &[Str(0), Str(1)]),
    ("fgetxattr", &[Str(1)]),
    ("setxattr", &[Str(0)]),
    ("lsetxattr", &[Str(0)]),
    ("removexattr", &[Str(0), Str(1)]),
    ("lremovexattr", &[Str(0), Str(1)]),
    ("fremovexattr", &[Str(1)]),
    // Bytes moved in pieces.
    ("read", &[Io(1, 2)]),
    ("write", &[Io(1, 2)]),
    ("pread64", &[Io(1, 2)]),
    ("pwrite64", &[Io(1, 2)]),
    ("readv", &[Iov(1, 2)]),
    ("writev", &[Iov(1, 2)]),
    ("preadv", &[Iov(1, 2)]),
    ("pwritev", &[Iov(1, 2)]),
    ("preadv2", &[Iov(1, 2)]),
    ("pwritev2", &[Iov(1, 2)]),
    ("vmsplice", &[Iov(1, 2)]),
    ("sendfile", &[Bytes(2, 8)]),
    ("copy_file_range", &[Bytes(1, 8), Bytes(3, 8)]),
    ("splice", &[Bytes(1, 8), Bytes(3, 8)]),
    ("getrandom", &[Sized(0, 1, 1)]),
    // Events and time.
    ("ppoll", &[Sized(0, 1, 8), Bytes(2, TIMESPEC), Bytes(3, SIGSET)]),
    ("pselect6", &[By(|p, a| p.name_pselect6(a))]),
    ("epoll_ctl", &[Bytes(3, 16)]),
    ("epoll_pwait", &[Sized(1, 2, 16), Bytes(4, SIGSET)]),
    ("times", &[Bytes(0, 32)]),
    ("getitimer", &[Bytes(1, ITIMERVAL)]),
    ("setitimer", &[Bytes(1, ITIMERVAL), Bytes(2, ITIMERVAL)]),
    ("clock_getres", &[Bytes(1, TIMESPEC)]),
    ("clock_gettime", &[Bytes(1, TIMESPEC)]),
    ("gettimeofday", &[Bytes(0, 16), Bytes(1, 8)]),
    ("nanosleep", &[Bytes(0, TIMESPEC), Bytes(1, TIMESPEC)]),
    ("clock_nanosleep", &[Bytes(2, TIMESPEC), Bytes(3, TIMESPEC)]),
    ("timerfd_settime", &[Bytes(2, ITIMERSPEC), Bytes(3, ITIMERSPEC)]),
    ("timerfd_gettime", &[Bytes(1, ITIMERSPEC)]),
    ("timer_create", &[Bytes(1, 64), Bytes(2, 4)]),
    ("timer_settime", &[Bytes(2, ITIMERSPEC), Bytes(3, ITIMERSPEC)]),
    ("timer_gettime", &[Bytes(1, ITIMERSPEC)]),
    // Signals.
    ("rt_sigaction", &[Bytes(1, 32), Bytes(2, 32)]),
    ("rt_sigprocmask", &[Sized(1, 3, 1), Sized(2, 3, 1)]),
    ("rt_sigpending", &[Sized(0, 1, 1)]),
    ("rt_sigsuspend", &[Sized(0, 1, 1)]),
    ("rt_sigtimedwait", &[Sized(0, 3, 1), Bytes(1, SIGINFO), Bytes(2, TIMESPEC)]),
    ("rt_sigqueueinfo", &[Bytes(2, SIGINFO)]),
    ("rt_tgsigqueueinfo", &[Bytes(3, SIGINFO)]),
    ("pidfd_send_signal", &[Bytes(2, SIGINFO)]),
    ("sigaltstack", &[Bytes(0, 24), Bytes(1, 24)]),
    ("signalfd4", &[Sized(1, 2, 1)]),
    ("rt_sigreturn", &[By(|p, _| p.name_sigreturn())]),
    // Processes and threads.
    ("exit", &[By(|p, _| p.name_thread_leaves())]),
    ("exit_group", &[By(|p, _| p.name_process_leaves())]),
    ("clone", &[Bytes(2, 4), Bytes(4, 4)]),
    ("clone3", &[Sized(0, 1, 1), By(|p, a| p.name_clone3(a[0], a[1]))]),
    ("wait4", &[Bytes(1, 4), Bytes(3, RUSAGE)]),
    ("waitid", &[Bytes(2, SIGINFO), Bytes(4, RUSAGE)]),
    ("set_tid_address", &[Bytes(0, 4)]),
    ("futex", &[By(|p, a| p.name_futex(a))]),
    ("get_robust_list", crate::arm_only!(&[By(crate::a32::name_robust)], &[Bytes(1, 8), Bytes(2, 8)])),
    ("getrusage", &[Bytes(1, RUSAGE)]),
    ("sched_getaffinity", &[Sized(2, 1, 1)]),
    ("sched_setaffinity", &[Sized(2, 1, 1)]),
    ("sched_getparam", &[Bytes(1, 4)]),
    ("sched_setparam", &[Bytes(1, 4)]),
    ("sched_setscheduler", &[Bytes(2, 4)]),
    ("sched_rr_get_interval", &[Bytes(1, TIMESPEC)]),
    ("sched_getattr", &[Capped(1, 2, 56)]),
    ("sched_setattr", &[Bytes(1, 56)]),
    ("getcpu", &[Bytes(0, 4), Bytes(1, 4)]),
    ("uname", &[Bytes(0, 390)]),
    ("sysinfo", &[Bytes(0, 112)]),
    ("prctl", &[By(|p, a| p.name_prctl(a))]),
    ("rseq", &[Sized(0, 1, 1)]),
    ("prlimit64", &[Bytes(2, RLIMIT), Bytes(3, RLIMIT)]),
    ("getrlimit", &[Bytes(1, RLIMIT)]),
    ("setrlimit", &[Bytes(1, RLIMIT)]),
    ("getresuid", &[Bytes(0, 4), Bytes(1, 4), Bytes(2, 4)]),
    ("getresgid", &[Bytes(0, 4), Bytes(1, 4), Bytes(2, 4)]),
    ("getgroups", &[Sized(1, 0, 4)]),
    ("setgroups", &[Sized(1, 0, 4)]),
    ("capget", &[Bytes(0, 8), Bytes(1, 24)]),
    ("capset", &[Bytes(0, 8), Bytes(1, 24)]),
    // Memory.
    ("mincore", &[By(|p, a| p.mem.name(a[2], a[1].div_ceil(PAGE)))]),
    // Only the direct region copies what it moves; a lazy area is resized and moved without reading its pages.
    (
        "mremap",
        &[
            By(|p, a| {
                if a[0] < p.mem.lazy_lo() {
                    p.mem.name(a[0], a[1])
                }
            }),
            By(|p, a| p.name_takes("mremap", a)),
        ],
    ),
    ("brk", &[By(|p, a| p.name_takes("brk", a))]),
    ("mmap", &[By(|p, a| p.name_takes("mmap", a))]),
    ("mprotect", &[By(|p, a| p.name_takes("mprotect", a))]),
    ("pkey_mprotect", &[By(|p, a| p.name_takes("mprotect", a))]),
    // Descriptors with a structure behind an argument.
    ("fcntl", &[By(|p, a| p.name_fcntl(a))]),
    ("ioctl", &[By(|p, a| p.name_ioctl(a))]),
    // Message queues and System V objects.
    ("mq_open", &[Str(0), Bytes(3, 64)]),
    ("mq_unlink", &[Str(0)]),
    ("mq_timedsend", &[Sized(1, 2, 1), Bytes(4, TIMESPEC)]),
    ("mq_timedreceive", &[Sized(1, 2, 1), Bytes(3, 4), Bytes(4, TIMESPEC)]),
    ("mq_notify", &[Bytes(1, 64)]),
    ("mq_getsetattr", &[Bytes(1, 64), Bytes(2, 64)]),
    ("msgctl", &[Bytes(2, 120)]),
    ("msgsnd", &[Bytes(1, 8), By(|p, a| p.mem.name(a[1].wrapping_add(8), a[2]))]),
    ("msgrcv", &[Bytes(1, 8), By(|p, a| p.mem.name(a[1].wrapping_add(8), a[2]))]),
    ("semctl", &[By(|p, a| p.name_semctl(a))]),
    ("semop", &[Sized(1, 2, 6)]),
    ("semtimedop", &[Sized(1, 2, 6), Bytes(3, TIMESPEC)]),
    ("shmctl", &[Bytes(2, 112)]),
    // Sockets.
    ("socketpair", &[Bytes(3, 8)]),
    ("bind", &[Sized(1, 2, 1)]),
    ("connect", &[Sized(1, 2, 1)]),
    ("accept", &[LenAt(1, 2)]),
    ("accept4", &[LenAt(1, 2)]),
    ("getsockname", &[LenAt(1, 2)]),
    ("getpeername", &[LenAt(1, 2)]),
    ("sendto", &[Io(1, 2), Sized(4, 5, 1)]),
    ("recvfrom", &[Io(1, 2), LenAt(4, 5)]),
    ("sendmsg", &[Msg(1)]),
    ("recvmsg", &[Msg(1)]),
    ("sendmmsg", &[Mmsg(1, 2)]),
    ("recvmmsg", &[Mmsg(1, 2), Bytes(4, TIMESPEC)]),
    ("setsockopt", &[Sized(3, 4, 1)]),
    ("getsockopt", &[LenAt(3, 4)]),
];

// Every entry names a call of the table: a name that no row has would name nothing and say so nowhere.
const _: () = {
    let calls = crate::syscall::CALLS;
    let mut i = 0;
    while i < NAMED.len() {
        let (mut j, mut found) = (0, false);
        while j < calls.len() {
            if same(calls[j].name, NAMED[i].0) {
                found = true;
            }
            j += 1;
        }
        assert!(found, "an entry of NAMED names a call the table does not have");
        i += 1;
    }
};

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
        core::ptr::copy_nonoverlapping(w.path.as_ptr(), buf as *mut u8, k);
    }
    len.write(w.path.len());
    ARMU_OK
}

#[cfg(feature = "aarch32")]
impl Proc {
    fn name_arm_svc(&self) {
        if let Some(c) = self.th.call {
            self.mem.name(c.pc, c.len);
        }
    }

    fn name_arm_msg(&self, at: u64) {
        self.mem.name(at, 28);
        let Some(h) = self.arm_message(at) else { return };
        self.mem.name(word(&h, 0), word(&h, 8));
        self.name_arm_iov(word(&h, 16), word(&h, 24));
        self.mem.name(word(&h, 32), word(&h, 40));
    }
    fn name_arm_iov(&self, at: u64, count: u64) {
        let count = count.min(IOV_MAX);
        self.mem.name(at, count * 8);
        for i in 0..count {
            let Ok(Some((addr, len))) = self.arm_iovec(at, i) else { return };
            piece(&self.mem, addr, len);
        }
    }
}
