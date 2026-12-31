#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::open::OpenFlags;

// One open file: a host file, or one end of a pipe. Guest fds made by dup and the fds a child inherits at fork share it, with its position and its
// status flags. The host fd closes, and the pipe loses the end, when the last guest fd goes away.
// A host file keeps what it takes to open it again: its path, its open flags and its position, so that the host fd is only a cache. A restore bumps
// the epoch of the host state (host.rs), and a file whose epoch is older opens again at its first use (handle). The inherited streams are the host's
// own and are never opened again.
pub(crate) const RESTORE_FILE_CHANGED: &str =
    "unimplemented restore of a file that was removed, renamed or replaced since the snapshot (the host cannot reopen it by its path)";
const RESTORE_DIR_UNIDENTIFIED: &str = "unimplemented restore of a directory without a persistent host file identity";
const RESTORE_DIR_REMOVED: &str = "unimplemented restore of a directory that was removed while a descriptor held it";
const RESTORE_FILE_UNIDENTIFIED: &str = "unimplemented restore of a regular file without a persistent host file identity";

pub(crate) struct File {
    pub host: Host,
    pub hfd: Cell<i32>, // the host fd, valid while epoch is the epoch of the host state; -1 for a pipe end
    pub epoch: Cell<u32>,
    pub reopen: bool,            // a host file the layer opened, as opposed to an inherited stream or a pipe end
    pub hflags: Cell<u32>,       // the ARMU_HOST_O_* flags of an open again: the flags of the first open without O_CREAT, O_EXCL and O_TRUNC
    pub pos: Cell<i64>,          // the position of a file, as the host has it. The layer follows every call that moves it.
    pub entries: Cell<u64>,      // the host records a directory has returned: its position
    pub skip: Cell<u64>,         // the records an opened-again directory still has to pass over to be where it was
    pub held: RefCell<Vec<u8>>, // records the host gave a directory that getdents64 has not returned yet: a buffer too small for them leaves them here
    pub owner: Cell<(u32, i32)>, // F_SETOWN and F_SETOWN_EX: the kind and the id, kept for the get
    pub signum: Cell<i32>,      // F_SETSIG, kept for F_GETSIG
    pub status: Cell<u32>,      // the O_* status flags F_GETFL reports. The access mode tells the ends of a pipe apart.
    pub dir: bool,
    pub link: bool,                 // a symbolic link opened as itself (O_PATH with O_NOFOLLOW)
    pub chr: bool, // a character device, which the host serves: its position never moves and a read or a write leaves it where it was
    pub rdev: u64, // the device number of a character device, in the encoding of struct stat (host.h)
    pub file_identity: Option<u64>, // the first fstat of a regular file or directory, zero if unknown
    reopened: Cell<bool>, // a path-based operation must confirm the path still names the file reopened after restore
    pub ino: u64, // the inode number the host reported at the first open (a restore opens the path again and the file must be the same one); of a file
    // without a handle of the host, a number of the run
    pub extra: Cell<u64>,               // the entries the layer has added to a listing of a directory of the host
    pub name: Option<Rc<place::Place>>, // the guest path of a host file or of a file of the tree; for a directory it is the base of openat
    seen: Cell<u32>,                    // the moves of name that the host handle of a directory has followed
    pub dots: Cell<u32>,                // how many of "." and ".." getdents64 has returned
    pub cookie: Cell<u64>,              // d_off of the last entry returned
    pub pipe: Option<Rc<Pipe>>,
    pub special: Option<Special>, // an eventfd, an epoll descriptor or a descriptor of a group's kind (a socket is one)
    pub writing: Option<Rc<()>>,  // held while the file is open for writing (lock.rs, Busy)
    pub touched: Cell<u64>, // the system calls the guest made on a descriptor of the file: what stands for wake-ups where the layer sees none (events::wakes)
    pub charged: Cell<u64>, // the bytes of the budget of host memory that the file holds (its path, and what a directory keeps of the host's records), given back when it closes
    pub ofd: Cell<i64>,     // the holder number of the record locks of the open file (F_OFD_SETLK), 0 before its first
    pub taken: Cell<Option<(u64, u64)>>, // the wake-ups (events::wakes) that blocked waiters of watches with EPOLLEXCLUSIVE have claimed
}
impl File {
    pub(crate) fn note_io(&self) {
        self.touched.set(self.touched.get().wrapping_add(1));
    }

    pub fn new(host: Host, hfd: i32, status: u32) -> File {
        File {
            host,
            hfd: Cell::new(hfd),
            epoch: Cell::new(host.state().epoch.get()),
            reopen: false,
            hflags: Cell::new(0),
            pos: Cell::new(0),
            entries: Cell::new(0),
            skip: Cell::new(0),
            held: RefCell::new(Vec::new()),
            owner: Cell::new((0, 0)),
            signum: Cell::new(0),
            status: Cell::new(status),
            dir: false,
            link: false,
            chr: false,
            rdev: 0,
            ino: if hfd < 0 { host.state().new_ino() } else { 0 },
            extra: Cell::new(0),
            file_identity: None,
            reopened: Cell::new(false),
            name: None,
            seen: Cell::new(0),
            dots: Cell::new(0),
            cookie: Cell::new(0),
            pipe: None,
            special: None,
            writing: None,
            touched: Cell::new(0),
            charged: Cell::new(0),
            ofd: Cell::new(0),
            taken: Cell::new(None),
        }
    }
    // A host file opened at path with the host flags hflags.
    #[expect(clippy::too_many_arguments, reason = "descriptor restore and open share this interface")]
    pub fn opened(host: Host, hfd: i32, status: u32, path: Vec<u8>, hflags: u32) -> File {
        let mut f = File::new(host, hfd, status);
        f.reopen = true;
        f.hflags.set(hflags & !(ARMU_HOST_O_CREAT | ARMU_HOST_O_EXCL | ARMU_HOST_O_TRUNC));
        f.name = Some(place::Place::new(host, path, false, false));
        f
    }
    // The path of the file: its last one when the name is gone, and empty for a file that has none.
    pub fn path(&self) -> Vec<u8> {
        self.name.as_ref().map_or_else(Vec::new, |p| p.path())
    }
    // The name of an open directory no longer names it.
    fn nameless_dir(&self) -> bool {
        self.dir && self.name.as_ref().is_some_and(|p| p.state() != place::State::Named)
    }
    // status holds O_WRONLY for the write end and O_RDONLY for the read end.
    pub fn pipe_end(host: Host, pipe: &Rc<Pipe>, status: u32) -> File {
        let mut f = File::new(host, -1, status);
        f.pipe = Some(pipe.clone());
        // A descriptor with O_PATH names the pipe and is no end of it.
        if u64::from(status) & O_PATH != 0 {
            return f;
        }
        let ends = f.ends(pipe);
        ends.set(ends.get().saturating_add(1));
        // A new end is no wake-up: the count starts from the pipe as it is now.
        pipe.level.set((pipe.level.get().0, pipe.readers.get() == 0, pipe.writers.get() == 0));
        f
    }
    // The pipe a write to this file goes to: the write end of a pipe.
    pub fn out_pipe(&self) -> Option<&Rc<Pipe>> {
        if self.writes() {
            self.pipe.as_ref()
        } else {
            None
        }
    }
    pub fn writes(&self) -> bool {
        self.status.get() & 3 == 1
    }
    fn ends<'a>(&self, pipe: &'a Pipe) -> &'a Cell<u32> {
        if self.writes() {
            &pipe.writers
        } else {
            &pipe.readers
        }
    }
    fn current(&self) -> bool {
        !self.reopen || self.epoch.get() == self.host.state().epoch.get()
    }
    // The host fd to use now, or a negated errno. After a restore the file opens again here, at the position the layer kept.
    pub fn handle(&self) -> i32 {
        if self.current() {
            if let Some(place) = self.name.as_ref().filter(|p| self.dir && !self.nameless_dir() && p.moves() != self.seen.get()) {
                let refused = self.follow_move(place);
                if refused < 0 {
                    return refused;
                }
            }
            return self.hfd.get();
        }
        if self.nameless_dir() {
            self.host.state().stale.set(Some(RESTORE_DIR_REMOVED));
            return -ARMU_ERRNO_EIO;
        }
        let fd = self.host.open(&self.path(), self.hflags.get(), 0);
        if fd < 0 {
            self.host.state().stale.set(Some(RESTORE_FILE_CHANGED));
            return -ARMU_ERRNO_EIO;
        }
        // The path must name the file it named: a handle of another file would read and write what the process never opened.
        if let Some(reason) = self.identity_failure(fd) {
            self.host.close(fd);
            self.host.state().stale.set(Some(reason));
            return -ARMU_ERRNO_EIO;
        }
        if self.dir {
            self.rewind();
            self.seen.set(self.name.as_ref().map_or(0, |p| p.moves()));
        } else if self.pos.get() != 0 && self.host.seek(fd, self.pos.get(), ARMU_HOST_SEEK_SET) < 0 {
            // A file that cannot be put back where the process left it is no more the file it had than one that cannot be opened.
            self.host.close(fd);
            self.host.state().stale.set(Some(RESTORE_FILE_CHANGED));
            return -ARMU_ERRNO_EIO;
        }
        self.hfd.set(fd);
        self.reopened.set(true);
        self.epoch.set(self.host.state().epoch.get());
        fd
    }
    // A directory opened again passes over the records it had returned.
    fn rewind(&self) {
        self.skip.set(self.entries.get());
        self.extra.set(0);
        self.held.borrow_mut().clear();
    }
    // A rename took the directory elsewhere: a host may hold a directory by its path, so it is opened again by the new one. A negative errno of
    // the host is the call's answer, and the next use asks again. Another file at the path (a change from outside the run) leaves the directory
    // without a name.
    fn follow_move(&self, place: &place::Place) -> i32 {
        let fd = self.host.open(&place.path(), self.hflags.get(), 0);
        if fd < 0 {
            return fd;
        }
        let mut s = ArmuHostStat::default();
        let r = self.host.fstat(fd, &mut s);
        if r < 0 {
            self.host.close(fd);
            return r;
        }
        self.seen.set(place.moves());
        if s.ino != self.ino {
            self.host.close(fd);
            place.lose();
            return 0;
        }
        self.host.close(self.hfd.get());
        self.hfd.set(fd);
        self.rewind();
        0
    }
    fn identity_failure(&self, fd: i32) -> Option<&'static str> {
        let mut s = ArmuHostStat::default();
        if self.host.fstat(fd, &mut s) < 0 || s.ino != self.ino {
            return Some(RESTORE_FILE_CHANGED);
        }
        let identity = self.file_identity?;
        let kind = if self.dir { 0o040000 } else { 0o100000 };
        if s.mode & 0o170000 != kind {
            Some(RESTORE_FILE_CHANGED)
        } else if identity == 0 || s.file_identity == 0 {
            Some(if self.dir { RESTORE_DIR_UNIDENTIFIED } else { RESTORE_FILE_UNIDENTIFIED })
        } else {
            (identity != s.file_identity).then_some(RESTORE_FILE_CHANGED)
        }
    }
    // The host takes O_APPEND at an open alone. False, with the handle kept, where the path no longer leads to the file.
    pub fn reopen_append(&self, flags: OpenFlags) -> bool {
        let append = if flags.contains(OpenFlags::APPEND) { ARMU_HOST_O_APPEND } else { 0 };
        let old = self.handle();
        let path = self.path();
        if old < 0 || path.is_empty() {
            return false;
        }
        let hflags = self.hflags.get() & !ARMU_HOST_O_APPEND | append;
        let fd = self.host.open(&path, hflags, 0);
        if fd < 0 {
            return false;
        }
        let at = self.pos.get();
        if self.identity_failure(fd).is_some() || (at != 0 && self.host.seek(fd, at, ARMU_HOST_SEEK_SET) < 0) {
            self.host.close(fd);
            return false;
        }
        self.host.close(old);
        self.hfd.set(fd);
        self.hflags.set(hflags);
        true
    }
    // A host operation by the saved name (relative to a dirfd, or setting times by fd). A guest can rename or replace the path after a successful reopen.
    pub(crate) fn named_handle(&self) -> i32 {
        let current = self.current();
        let handle = self.handle();
        if handle < 0 || !current || !self.reopened.get() || self.nameless_dir() {
            return handle;
        }
        let candidate = self.host.open(&self.path(), self.hflags.get(), 0);
        let failure = if candidate < 0 {
            Some(RESTORE_FILE_CHANGED)
        } else {
            let failure = self.identity_failure(candidate);
            self.host.close(candidate);
            failure
        };
        if let Some(reason) = failure {
            self.host.state().stale.set(Some(reason));
            return -ARMU_ERRNO_EIO;
        }
        handle
    }
    // The host moved the position of the file by n bytes (a negative n is a failed call and moves nothing).
    pub fn read_done(&self, n: i32) {
        if self.reopen && !self.dir && !self.chr && n > 0 {
            self.pos.set(self.pos.get().saturating_add(i64::from(n)));
        }
    }
    // A write to a file opened to append goes to the end, so the host says where the position is.
    pub fn write_done(&self, n: i32) {
        if !self.reopen || self.dir || self.chr || n <= 0 {
            return;
        }
        if self.hflags.get() & ARMU_HOST_O_APPEND != 0 {
            let at = self.host.seek(self.hfd.get(), 0, ARMU_HOST_SEEK_CUR);
            if at >= 0 {
                self.pos.set(at);
            }
        } else {
            self.read_done(n);
        }
    }
    // The host seeked: to the position at, or for a directory to its start.
    pub fn seek_done(&self, at: i64) {
        if !self.reopen || at < 0 {
            return;
        }
        if self.dir {
            self.entries.set(0);
            self.skip.set(0);
            self.extra.set(0);
            self.held.borrow_mut().clear();
        } else {
            self.pos.set(at);
        }
    }
}
impl Drop for File {
    fn drop(&mut self) {
        self.host.state().release(self.charged.get());
        // The last descriptor is gone: the kind of the file and the locks held on open files learn of it (calls/hooks.rs).
        if let Some(kind) = self.special.as_ref().and_then(|s| s.kind()) {
            kind.close(self);
        }
        handles_state::file_closed(self);
        Proc::release_open_locks(self);
        match &self.pipe {
            Some(_) if u64::from(self.status.get()) & O_PATH != 0 => {}
            Some(pipe) => {
                let ends = self.ends(pipe);
                // PipeCounts of proofs/sched: the count of an end is the number of its open files, so the one that goes was counted.
                debug_assert!(ends.get() > 0);
                ends.set(ends.get().saturating_sub(1));
                pipe.note();
            }
            // A descriptor of a kind has no handle of the host: its kind was told above.
            None if self.special.is_some() => {}
            None => {
                // A handle of a host that is gone is not ours to close: the new host may have given the number to another file.
                if self.current() {
                    self.host.close(self.hfd.get());
                }
            }
        }
    }
}
#[derive(Default, Clone)]
pub(crate) struct Fd {
    pub file: Option<Rc<File>>,
    pub cloexec: bool,
}

impl Fd {
    pub(crate) fn inherited(host: Host, source: i32, table: &[Fd]) -> Self {
        let existing = table.iter().filter_map(|e| e.file.as_ref()).find(|f| f.hfd.get() == source);
        let mode = match source {
            0 => 0,
            1 | 2 => 1,
            _ => 2,
        };
        let file = existing.cloned().unwrap_or_else(|| Rc::new(File::new(host, source, mode)));
        Self { file: Some(file), cloexec: false }
    }
}
