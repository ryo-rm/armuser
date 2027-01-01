#![forbid(unsafe_code)]
use super::*;
use crate::core_note::{FileNote, K_HOST, K_STREAM};
use crate::host::{ArmuHostStat, ARMU_HOST_AT_SYMLINK_NOFOLLOW, ARMU_HOST_O_APPEND, ARMU_HOST_O_DIRECTORY, ARMU_HOST_O_NOFOLLOW};
use crate::{Fd, File, Pipe};
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use core::cell::{Cell, RefCell};

// The status flags of an open file a note may name (syscall.rs).
const O_APPEND: u32 = 0o2000;
const O_NONBLOCK: u32 = 0o4000;
const O_LARGEFILE: u32 = 0o400000;
// O_SYNC with its O_DSYNC bit.
const O_SYNC: u32 = 0o4010000;
const O_DIRECT: u32 = 0o200000;
const O_ASYNC: u32 = 0o20000;
const O_PATH: u32 = 0o10000000;

// The status flags a note gives the standard streams the run shares, to set when the start has succeeded.
pub(super) type Statuses = Vec<(Rc<File>, u32)>;

fn stream(streams: &[Fd], f: &FileNote) -> Start<Rc<File>> {
    let same = streams.iter().filter_map(|d| d.file.as_ref()).find(|s| s.pipe.is_none() && !s.reopen && s.special.is_none() && s.hfd.get() == f.hfd);
    // Only a stream the run has: a host descriptor the note names is no descriptor the guest was given.
    let s = same.ok_or_else(|| bad("the note ARMUSER names a stream of the host that the run does not have"))?;
    // The access mode and the other flags are the stream's: a note cannot make a descriptor readable or writable that the run gave in
    // one direction, and changes only what F_SETFL changes.
    if (f.status ^ s.status.get()) & 3 != 0 {
        return Err(bad("the note ARMUSER names another access mode for a stream of the host than the run gave it"));
    }
    if (f.status ^ s.status.get()) & !(O_NONBLOCK | O_APPEND) != 0 {
        return Err(bad("the note ARMUSER names status flags for a stream of the host that F_SETFL does not set"));
    }

    Ok(s.clone())
}

fn pipe_end(q: &mut Proc, pipes: &mut Vec<Rc<Pipe>>, f: &FileNote) -> Start<File> {
    let h = q.h;
    let at = index(f.pipe)?;
    let cost = wide(crate::events::PIPE_CAP)?;
    // The flags of an end are those pipe2 gives (an access mode of 0 or 1, O_NONBLOCK) and F_SETFL sets.
    if f.status & !(1 | O_NONBLOCK | O_APPEND) != 0 {
        return Err(bad("the note ARMUSER names status flags for an end of a pipe that pipe2 and F_SETFL do not give"));
    }
    let pipe = match pipes.get(at) {
        Some(p) => p.clone(),
        None if at == pipes.len() => {
            if f.pipe_bytes.len() > crate::events::PIPE_CAP || !q.charge(cost) {
                return Err(bad("a pipe of the note ARMUSER holds more than a pipe"));
            }
            let p = Rc::new(Pipe {
                created_ns: h.clock(crate::host::ARMU_HOST_CLOCK_REALTIME).max(0),
                ino: h.state().new_ino(),
                slots: Default::default(),
                tail_room: Cell::new(0),
                buf: RefCell::new(f.pipe_bytes.iter().copied().collect::<VecDeque<u8>>()),
                readers: Cell::new(0),
                writers: Cell::new(0),
                host: h,
                charged: cost,
                wakes: Cell::new((0, 0)),
                level: Cell::new((f.pipe_bytes.len(), true, true)),
            });
            p.append_pages(f.pipe_bytes.len(), true);
            pipes.push(p.clone());
            p
        }
        None => return Err(bad("the note ARMUSER names a pipe out of order")),
    };

    Ok(File::pipe_end(h, &pipe, f.status))
}

pub(super) fn files_of(q: &mut Proc, n: &RunNote) -> Start<Statuses> {
    let mut made = Vec::new();
    let mut pipes = Vec::new();
    let mut statuses = Statuses::new();
    let streams = core::mem::take(&mut q.fds);
    for f in &n.files {
        let file = match f.kind {
            K_STREAM => {
                let s = stream(&streams, f)?;
                statuses.try_reserve(1).map_err(|_| no_memory())?;
                statuses.push((s.clone(), f.status));
                s
            }
            K_HOST => Rc::new(host_file(q, f)?),
            _ => Rc::new(pipe_end(q, &mut pipes, f)?),
        };
        made.push(file);
    }
    for d in &n.fds {
        let file = made.get(index(d.file)?).cloned().ok_or_else(|| bad("the note ARMUSER names a file it does not hold"))?;
        let at = index(d.fd)?;
        if at >= q.max_fds() {
            return Err(bad("the note ARMUSER names a descriptor above the limit of the process"));
        }
        if at >= q.fds.len() {
            q.fds.resize(at.checked_add(1).ok_or_else(no_memory)?, Fd::default());
        }
        *q.fds.get_mut(at).ok_or_else(no_memory)? = Fd { file: Some(file), cloexec: d.cloexec };
    }
    Ok(statuses)
}

fn may_open(q: &mut Proc, f: &FileNote) -> Start<()> {
    // The flags the layer itself passes to a host (host.h): an access mode that is one of the three, and no bit of another kind.
    let known = 3 | ARMU_HOST_O_APPEND | ARMU_HOST_O_DIRECTORY | ARMU_HOST_O_NOFOLLOW;
    if f.hflags & 3 == 3 || f.hflags & !known != 0 {
        return Err(bad("the note ARMUSER names open flags that the layer never passes to a host"));
    }
    // The status flags of openat: O_PATH with O_DIRECTORY and O_NOFOLLOW, or the access mode and O_APPEND of the open with O_NONBLOCK, O_LARGEFILE, O_SYNC and O_ASYNC.
    let path_only = f.status & !(0o40000 | 0o100000) == O_PATH && f.hflags & (3 | ARMU_HOST_O_APPEND) == 0;
    let opened = (f.status & 3 == f.hflags & 3 || f.status & 3 == 3 && f.hflags & 3 == 0)
        && (f.status & O_APPEND != 0) == (f.hflags & ARMU_HOST_O_APPEND != 0)
        && f.status & !(3 | O_APPEND | O_NONBLOCK | O_LARGEFILE | O_SYNC | O_ASYNC | O_DIRECT) == 0;
    if !(path_only || opened) {
        return Err(bad("the note ARMUSER names status flags for a file that its open does not give"));
    }
    if !normalized(&f.path) {
        return Err(bad("the note ARMUSER names a file by a path that is not normalized and absolute"));
    }
    // A position lseek gives: it refuses a negative one.
    if f.pos < 0 {
        return Err(bad("the note ARMUSER names a negative position of a file"));
    }
    // The file opens again with the rights of the host, so the process must have had them: its user and group, as an open asks.
    let want = match f.hflags & 3 {
        0 => 4,
        1 => 2,
        _ => 6,
    };
    match q.may_reopen(&f.path, want) {
        Ok(()) => {}
        Err(e) if e == Errno::ENAMETOOLONG.negated() => return Err(bad("the note ARMUSER names a file by a path of PATH_MAX bytes or more")),
        Err(_) => return Err(bad("the note ARMUSER names a file that is not there or that the process may not open")),
    }

    Ok(())
}

fn describe(h: Host, f: &FileNote) -> Start<ArmuHostStat> {
    // The file the open at the first use reaches, as the host describes an open file: its identity is known only so (host.h). A file the host
    // does not open now is described by its path, with no identity, so that its first use is refused unless it is the same file and the host
    // can prove it then. A link at the end is followed unless the open does not follow it, which a link refuses.
    let mut st = ArmuHostStat::default();
    let fd = h.open(&f.path, f.hflags, 0);
    let described = if fd >= 0 {
        let r = h.fstat(fd, &mut st);
        h.close(fd);
        r >= 0
    } else {
        let follow = if f.hflags & ARMU_HOST_O_NOFOLLOW != 0 { ARMU_HOST_AT_SYMLINK_NOFOLLOW } else { 0 };
        let r = h.stat(&f.path, follow, &mut st);
        st.file_identity = 0;
        r >= 0
    };
    if !described || st.mode & 0o170000 == 0o120000 {
        return Err(bad("the note ARMUSER names a file that its open does not reach"));
    }

    Ok(st)
}

// A file of the note opened by its path: opened again at its first use, as after a restore, and refused there when the path names another file
// than the one the start checks here. What the layer knows of the file (its inode, identity and kind) is what the host says now of the file the
// path names, after the checks of an open, not what the note says: the note is the core's, and the check at the first use compares with these.
fn host_file(q: &mut Proc, f: &FileNote) -> Start<File> {
    let h = q.h;

    may_open(q, f)?;
    let st = describe(h, f)?;
    let kind = st.mode & 0o170000;
    let dir = kind == 0o040000;
    let cost = crate::syscall::FILE_BYTES
        .checked_add(wide(f.path.len())?)
        .and_then(|v| v.checked_add(if dir { crate::syscall::DIR_BYTES } else { 0 }))
        .ok_or_else(no_memory)?;
    if !q.charge(cost) {
        return Err(limit("an open file does not fit the budget of the run".to_string()));
    }
    let mut g = File::opened(h, -1, f.status, f.path.clone(), f.hflags);
    g.charged.set(cost);
    g.pos.set(f.pos);
    (g.dir, g.chr, g.rdev, g.ino) = (dir, kind == 0o020000, st.rdev, st.ino);
    // As openat keeps it: a regular file or a directory has an identity, which the open at the first use must find again.
    g.file_identity = (dir || kind == 0o100000).then_some(st.file_identity);
    g.entries.set(f.entries);
    g.dots.set(f.dots);
    g.cookie.set(f.cookie);
    // An epoch the host state has not reached yet: the file opens again by its path at its first use, as after a restore.
    g.epoch.set(h.state().epoch.get().wrapping_sub(1));
    Ok(g)
}
