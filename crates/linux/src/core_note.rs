// The note of armuser in a core file (include/armuser/diagnostics.h, "Core file", ARMU_LINUX_CORE_NOTE): what a standard core does not hold and a
// run started from the core needs to go on as the run that wrote it would have. The writer (dump.rs) encodes it; resume.rs decodes it, as
// untrusted input: every count and length is checked against the descriptor, and a note that does not parse is refused.
//
// The layout, little endian. A header of `size` bytes (104 in version 1), then records, each a u32 tag, a u32 length and the payload padded to 8.
// A reader takes the members of the header it knows and skips the rest of it, and skips records of tags it does not know: a later version adds
// members at the end of the header and new tags, and changes none.
use crate::report::Seg;
use crate::{ArmuLinux, File, Proc};
use armuser_elf::ArmuElfImage;
use std::rc::Rc;

/// The name of the note.
pub(crate) const NOTE_NAME: &[u8] = b"ARMUSER";
/// Its type.
pub(crate) const NOTE_TYPE: u32 = 0x4152_4d55;
const VERSION: u32 = 1;
const HEADER: usize = 104;
// The most entries of a list the decoder keeps: what a process of the layer has, so that a note makes no more of them than a run does.
const MAX_FILES: usize = crate::syscall::MAX_FDS;
const MAX_INFOS: usize = 64 * (crate::resume::MAX_THREADS as usize + 1);

// The flags of the header.
pub(crate) const F_NO_NEW_PRIVS: u32 = 1;
pub(crate) const F_THP_DISABLE: u32 = 2;
pub(crate) const F_EXECED: u32 = 4;
// What the process had that a run started from the core does not carry: such a core is refused by name.
pub(crate) const F_TIMERS: u32 = 1 << 8;
pub(crate) const F_SHARED: u32 = 1 << 9;
pub(crate) const F_VFORK: u32 = 1 << 10;
pub(crate) const F_QUEUED: u32 = 1 << 11;
pub(crate) const F_CHILDREN: u32 = 1 << 12;

const T_THREAD: u32 = 1;
const T_SIGACTIONS: u32 = 2;
const T_SIGINFO: u32 = 3;
const T_CWD: u32 = 4;
const T_MAPS: u32 = 5;
const T_VM: u32 = 6;
const T_RANGES: u32 = 7;
const T_TAKEN: u32 = 8;
const T_LAZY: u32 = 9;
const T_LENT: u32 = 10;
const T_FILE: u32 = 11;
const T_FD: u32 = 12;
const T_SCHED: u32 = 13;
const T_CLOCK: u32 = 14;

// The kinds of an open file.
pub(crate) const K_UNCARRIED: u32 = 0; // an eventfd, an epoll set, a socket or another file of a group's kind
pub(crate) const K_STREAM: u32 = 1; // a stream of the host (the standard streams)
pub(crate) const K_HOST: u32 = 2; // a file the layer opened by its path
pub(crate) const K_PIPE: u32 = 3; // an end of a pipe

// The waits of a thread a run started from the core cannot redo: the thread is refused by name. Every other wait runs its call again.
pub(crate) const W_NONE: u32 = 0;
pub(crate) const W_UNCARRIED: u32 = 1;

pub(crate) struct ThreadNote {
    pub tid: i64,
    pub sigmask: u64,
    pub pending: u64,
    pub alt: (u64, u64),
    pub clear_tid: u64,
    pub robust: u64,
    pub wait: u32,
    pub comm: [u8; 16],
}
pub(crate) struct SigInfoNote {
    pub thread: u32, // 0 for the process, i + 1 for thread i
    pub sig: u32,
    pub info: [u32; 3],
    pub tail: Option<[u8; 16]>,
}
pub(crate) struct FileNote {
    pub kind: u32,
    pub status: u32,
    pub hflags: u32,
    pub hfd: i32,
    pub pos: i64,
    // The inode, identity, kind and device number the writer kept are not read: a start takes them from the host (resume.rs, host_file).
    pub entries: u64,
    pub dots: u32,
    pub cookie: u64,
    pub pipe: u32,           // the pipe of an end: an index among the pipes of the files
    pub pipe_bytes: Vec<u8>, // what the pipe holds, on the first end of each pipe
    pub path: Vec<u8>,
}
pub(crate) struct FdNote {
    pub fd: u32,
    pub cloexec: bool,
    pub file: u32,
}

/// What the note holds, decoded.
#[derive(Default)]
pub(crate) struct RunNote {
    pub memory_bytes: u64,
    pub pid: i64,
    pub ppid: i64,
    pub pgid: i64,
    pub sid: i64,
    pub next_pid: i64,
    pub uid: u32,
    pub gid: u32,
    pub umask: u32,
    pub flags: u32,
    pub brk_lo: u64,
    pub brk: u64,
    pub stack_lo: u64,
    pub pending: u64,
    pub image: ArmuElfImage,
    pub threads: Vec<ThreadNote>,
    pub sigactions: Option<Vec<u8>>,
    pub infos: Vec<SigInfoNote>,
    pub cwd: Vec<u8>,
    pub maps: Vec<(u64, u64)>,
    pub vm: Vec<(u64, Seg)>,
    pub ranges: [Vec<(u64, u64)>; 5], // filed, shared, shared_ro, dontfork, wipefork
    pub taken: Vec<(u64, u64)>,
    pub lazy: Vec<(u64, u64)>,
    pub lent: Vec<(u64, u32)>,
    pub files: Vec<FileNote>,
    pub fds: Vec<FdNote>,
    pub sched: [u64; 6], // stretch, turn_ran, stretch_left, waiting, calls, turn
    pub futex_seq: u64,
    // The monotonic clock of the guest when the core was written, the cpu time of the process, and its interval timers on those clocks.
    pub clock: Option<(i64, u64)>,
    pub itimer: Option<(i64, i64)>,
    pub cpu_itimer: [Option<(u64, u64)>; 2],
}

struct Out(Vec<u8>);
impl Out {
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn bytes(&mut self, v: &[u8]) {
        self.0.extend_from_slice(v);
    }
    fn pad(&mut self) {
        while !self.0.len().is_multiple_of(8) {
            self.0.push(0);
        }
    }
    fn record(&mut self, tag: u32, payload: &[u8]) {
        self.u32(tag);
        self.u32(payload.len() as u32);
        self.bytes(payload);
        self.pad();
    }
}

fn image_bytes(i: &ArmuElfImage) -> [u8; 48] {
    let mut b = [0u8; 48];
    for (k, w) in [i.entry, i.phdr, i.lo, i.hi, i.base].iter().enumerate() {
        b[8 * k..8 * k + 8].copy_from_slice(&w.to_le_bytes());
    }
    b[40..42].copy_from_slice(&i.phent.to_le_bytes());
    b[42..44].copy_from_slice(&i.phnum.to_le_bytes());
    b[44] = i.pie;
    b[45] = i.exec_stack;
    b[46] = i.has_tls;
    b[47] = i.has_interp;
    b
}

fn pairs(v: impl IntoIterator<Item = (u64, u64)>) -> Vec<u8> {
    let mut o = Out(Vec::new());
    for (a, b) in v {
        o.u64(a);
        o.u64(b);
    }
    o.0
}

// The kind of a file and what it takes to make it again.
fn file_record(f: &File, pipes: &mut Vec<*const crate::Pipe>) -> Vec<u8> {
    let mut o = Out(Vec::new());
    let (kind, pipe, bytes) = if let Some(p) = f.pipe.as_ref() {
        let at = Rc::as_ptr(p);
        match pipes.iter().position(|&q| q == at) {
            Some(i) => (K_PIPE, i as u32, Vec::new()),
            None => {
                pipes.push(at);
                (K_PIPE, (pipes.len() - 1) as u32, p.buf.borrow().iter().copied().collect())
            }
        }
    } else if f.special.is_some() {
        (K_UNCARRIED, 0, Vec::new())
    } else if f.reopen {
        (K_HOST, 0, Vec::new())
    } else {
        (K_STREAM, 0, Vec::new())
    };
    o.u32(kind);
    o.u32(f.status.get());
    o.u32(f.hflags);
    o.u32(f.hfd.get() as u32);
    o.u64(f.pos.get() as u64);
    o.u64(f.ino);
    o.u64(f.file_identity.unwrap_or(0));
    o.u32(f.file_identity.is_some() as u32 | (f.dir as u32) << 1 | (f.chr as u32) << 2);
    o.u32(f.dots.get());
    o.u64(f.rdev);
    o.u64(f.entries.get());
    o.u64(f.cookie.get());
    o.u32(pipe);
    o.u32(f.path.len() as u32);
    o.u64(bytes.len() as u64);
    o.bytes(&f.path);
    o.bytes(&bytes);
    o.0
}

/// The descriptor of the note for process q of run k.
pub(crate) fn encode(k: &ArmuLinux, q: &Proc) -> Vec<u8> {
    let mut o = Out(Vec::with_capacity(4096));
    let flags = [
        (q.no_new_privs, F_NO_NEW_PRIVS),
        (q.thp_disable, F_THP_DISABLE),
        (q.execed, F_EXECED),
        (crate::syscall::calls::timers_state::any(q), F_TIMERS),
        (q.shared.len() + q.shared_ro.len() != 0, F_SHARED),
        (q.vforked != crate::Vforked::No || q.lent.is_some(), F_VFORK),
        (crate::syscall::calls::sigevents_state::queued(q), F_QUEUED),
        (k.procs.iter().any(|p| p.ppid == q.pid) || k.zombies.iter().any(|z| z.ppid == q.pid), F_CHILDREN),
    ]
    .iter()
    .filter(|(set, _)| *set)
    .fold(0, |all, (_, bit)| all | bit);
    o.u32(HEADER as u32);
    o.u32(VERSION);
    o.u64(q.size);
    for v in [q.pid, q.ppid, q.pgid, q.sid, k.next_pid] {
        o.u64(v as u64);
    }
    for v in [q.uid, q.gid, q.umask, flags] {
        o.u32(v);
    }
    for v in [q.brk_lo, q.brk, q.stack_lo, q.pending] {
        o.u64(v);
    }
    debug_assert_eq!(o.0.len(), HEADER);
    o.record(T_SCHED, &pairs([(k.stretch, k.turn_ran), (k.stretch_left, k.waiting as u64), (k.calls as u64, q.turn as u64), (q.futex_seq, 0)]));
    let mono = q.h.clock(crate::host::ARMU_HOST_CLOCK_MONOTONIC);
    let timer = |t: Option<(u64, u64)>| t.unwrap_or((0, 0));
    let (it, c0, c1) = (q.itimer.map(|(a, b)| (a as u64, b as u64)), q.cpu_itimer[0], q.cpu_itimer[1]);
    let set = it.is_some() as u64 | (c0.is_some() as u64) << 1 | (c1.is_some() as u64) << 2;
    o.record(T_CLOCK, &pairs([(mono as u64, q.cpu_ns), timer(it), timer(c0), timer(c1), (set, 0)]));
    let img = image_bytes(&q.image);
    for (i, t) in q.each_thread().enumerate() {
        let mut r = Out(Vec::new());
        for v in [t.tid as u64, t.sigmask, t.pending, t.alt.0, t.alt.1, t.clear_tid, t.robust] {
            r.u64(v);
        }
        let carried = matches!(t.wait, crate::thread::Wait::None | crate::thread::Wait::Retry | crate::thread::Wait::Poll)
            || t.parked()
            || matches!(t.wait, crate::thread::Wait::Futex { .. });
        let wait = if carried && t.wrote == 0 && t.done.is_none() { W_NONE } else { W_UNCARRIED };
        r.u32(wait);
        r.u32(0);
        r.bytes(&t.comm);
        if i == 0 {
            r.bytes(&img);
        }
        o.record(T_THREAD, &r.0);
    }
    o.record(T_SIGACTIONS, q.sigactions.as_flattened());
    let mut infos = Out(Vec::new());
    let mut info = |thread: u32, pending: u64, info: &[[u32; 3]; 65], tails: &[Option<[u8; 16]>; 65]| {
        for sig in 1..=64u32 {
            if pending >> (sig - 1) & 1 != 0 {
                infos.u32(thread);
                infos.u32(sig);
                for w in info[sig as usize] {
                    infos.u32(w);
                }
                infos.u32(tails[sig as usize].is_some() as u32);
                infos.bytes(&tails[sig as usize].unwrap_or([0; 16]));
            }
        }
    };
    info(0, q.pending, &q.info, &q.tails);
    for (i, t) in q.each_thread().enumerate() {
        info(i as u32 + 1, t.pending, &t.info, &t.tails);
    }
    o.record(T_SIGINFO, &infos.0);
    o.record(T_CWD, &q.cwd);
    o.record(T_MAPS, &pairs(q.maps.iter().copied()));
    let mut vm = Out(Vec::new());
    for (start, s) in q.vm.each() {
        let name = s.name.as_deref();
        vm.u64(start);
        vm.u64(s.end);
        vm.u64(s.offset);
        vm.u32(s.prot as u32 | (s.shared as u32) << 8 | (name.is_some() as u32) << 9);
        vm.u32(name.map_or(0, |n| n.len()) as u32);
        vm.bytes(name.unwrap_or(b""));
        vm.pad();
    }
    o.record(T_VM, &vm.0);
    for (which, r) in [&q.filed, &q.shared, &q.shared_ro, &q.dontfork, &q.wipefork].into_iter().enumerate() {
        let mut b = (which as u64).to_le_bytes().to_vec();
        b.extend(pairs(r.iter()));
        o.record(T_RANGES, &b);
    }
    o.record(T_TAKEN, &pairs(q.mem.taken_runs()));
    o.record(T_LAZY, &pairs(q.mem.lazy_areas()));
    o.record(T_LENT, &pairs(q.mem.lent_pages().into_iter().map(|(v, p)| (v, p as u64))));
    let mut files: Vec<*const File> = Vec::new();
    let mut pipes = Vec::new();
    let mut fds = Out(Vec::new());
    for (fd, e) in q.fds.iter().enumerate() {
        let Some(f) = e.file.as_ref() else { continue };
        let at = Rc::as_ptr(f);
        let id = match files.iter().position(|&g| g == at) {
            Some(i) => i,
            None => {
                files.push(at);
                o.record(T_FILE, &file_record(f, &mut pipes));
                files.len() - 1
            }
        };
        fds.u32(fd as u32);
        fds.u32(e.cloexec as u32);
        fds.u32(id as u32);
        fds.u32(0);
    }
    o.record(T_FD, &fds.0);
    o.0
}

// The reader of a descriptor: every read is checked, and a short descriptor is an error.
struct In<'a> {
    b: &'a [u8],
    at: usize,
}
impl<'a> In<'a> {
    // The next n bytes: a record or padding, which holds fields and is none.
    fn slice(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let s = self.b.get(self.at..end)?;
        self.at = end;
        Some(s)
    }
    // The next field, of n bytes.
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.slice(n)?;
        #[cfg(test)]
        trace::read(s.as_ptr() as usize, n);
        Some(s)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn done(&self) -> bool {
        self.at == self.b.len()
    }
    fn pad(&mut self) -> Option<()> {
        let n = self.at.next_multiple_of(8).min(self.b.len()) - self.at;
        self.slice(n).map(|_| ())
    }
}

fn read_pairs(b: &[u8]) -> Option<Vec<(u64, u64)>> {
    if !b.len().is_multiple_of(16) {
        return None;
    }
    let mut r = In { b, at: 0 };
    let mut v = Vec::new();
    v.try_reserve_exact(b.len() / 16).ok()?;
    while !r.done() {
        v.push((r.u64()?, r.u64()?));
    }
    Some(v)
}

fn read_image(b: &[u8]) -> Option<ArmuElfImage> {
    let mut r = In { b, at: 0 };
    let (entry, phdr, lo, hi, base) = (r.u64()?, r.u64()?, r.u64()?, r.u64()?, r.u64()?);
    let mut u16_ = || Some(u16::from_le_bytes(r.take(2)?.try_into().ok()?));
    let (phent, phnum) = (u16_()?, u16_()?);
    let mut u8_ = || Some(*r.take(1)?.first()?);
    Some(ArmuElfImage { entry, phdr, lo, hi, base, phent, phnum, pie: u8_()?, exec_stack: u8_()?, has_tls: u8_()?, has_interp: u8_()? })
}

fn read_file(b: &[u8]) -> Option<FileNote> {
    let mut r = In { b, at: 0 };
    let (kind, status, hflags, hfd) = (r.u32()?, r.u32()?, r.u32()?, r.u32()? as i32);
    let (pos, _ino, _identity, _bits, dots) = (r.u64()? as i64, r.u64()?, r.u64()?, r.u32()?, r.u32()?);
    let (_rdev, entries, cookie, pipe, path_len, bytes_len) = (r.u64()?, r.u64()?, r.u64()?, r.u32()?, r.u32()?, r.u64()?);
    let path = r.take(path_len as usize)?.to_vec();
    let pipe_bytes = r.take(usize::try_from(bytes_len).ok()?)?.to_vec();
    r.done().then_some(FileNote { kind, status, hflags, hfd, pos, entries, dots, cookie, pipe, pipe_bytes, path })
}

/// Decodes a descriptor; None for one that does not parse.
pub(crate) fn decode(b: &[u8]) -> Option<RunNote> {
    let mut r = In { b, at: 0 };
    let size = r.u32()? as usize;
    let version = r.u32()?;
    if size < HEADER || size > b.len() || version == 0 {
        return None;
    }
    let mut n = RunNote { memory_bytes: r.u64()?, ..RunNote::default() };
    [n.pid, n.ppid, n.pgid, n.sid, n.next_pid] = [r.u64()? as i64, r.u64()? as i64, r.u64()? as i64, r.u64()? as i64, r.u64()? as i64];
    [n.uid, n.gid, n.umask, n.flags] = [r.u32()?, r.u32()?, r.u32()?, r.u32()?];
    [n.brk_lo, n.brk, n.stack_lo, n.pending] = [r.u64()?, r.u64()?, r.u64()?, r.u64()?];
    r.at = size;
    while !r.done() {
        let (tag, len) = (r.u32()?, r.u32()? as usize);
        let p = r.slice(len)?;
        r.pad()?;
        match tag {
            T_THREAD => {
                let mut t = In { b: p, at: 0 };
                let w: Vec<u64> = (0..7).map(|_| t.u64()).collect::<Option<_>>()?;
                let wait = t.u32()?;
                t.u32()?;
                let comm: [u8; 16] = t.take(16)?.try_into().ok()?;
                if n.threads.is_empty() {
                    n.image = read_image(t.take(48)?)?;
                }
                if n.threads.len() >= crate::resume::MAX_THREADS as usize {
                    return None;
                }
                n.threads.try_reserve(1).ok()?;
                n.threads.push(ThreadNote {
                    tid: w[0] as i64,
                    sigmask: w[1],
                    pending: w[2],
                    alt: (w[3], w[4]),
                    clear_tid: w[5],
                    robust: w[6],
                    wait,
                    comm,
                });
            }
            T_SIGACTIONS if p.len() == 65 * 32 => n.sigactions = Some(In { b: p, at: 0 }.take(p.len())?.to_vec()),
            T_SIGINFO => {
                if !p.len().is_multiple_of(40) {
                    return None;
                }
                let mut t = In { b: p, at: 0 };
                while !t.done() {
                    let (thread, sig) = (t.u32()?, t.u32()?);
                    let info = [t.u32()?, t.u32()?, t.u32()?];
                    let has = t.u32()?;
                    let tail: [u8; 16] = t.take(16)?.try_into().ok()?;
                    if !(1..=64).contains(&sig) || n.infos.len() >= MAX_INFOS {
                        return None;
                    }
                    n.infos.try_reserve(1).ok()?;
                    n.infos.push(SigInfoNote { thread, sig, info, tail: (has != 0).then_some(tail) });
                }
            }
            T_CWD => n.cwd = In { b: p, at: 0 }.take(p.len())?.to_vec(),
            T_MAPS => n.maps = read_pairs(p)?,
            T_VM => {
                let mut t = In { b: p, at: 0 };
                while !t.done() {
                    let (start, end, offset, bits, len) = (t.u64()?, t.u64()?, t.u64()?, t.u32()?, t.u32()? as usize);
                    let name = t.take(len)?;
                    t.pad()?;
                    if n.vm.len() >= crate::guest::MAX_AREAS {
                        return None;
                    }
                    let seg =
                        Seg { end, prot: (bits & 7) as u8, shared: bits & 0x100 != 0, offset, name: (bits & 0x200 != 0).then(|| Rc::from(name)) };
                    n.vm.try_reserve(1).ok()?;
                    n.vm.push((start, seg));
                }
            }
            T_RANGES => {
                let which = usize::try_from(In { b: p, at: 0 }.u64()?).ok()?;
                *n.ranges.get_mut(which)? = read_pairs(p.get(8..)?)?;
            }
            T_TAKEN => n.taken = read_pairs(p)?,
            T_LAZY => n.lazy = read_pairs(p)?,
            T_LENT => n.lent = read_pairs(p)?.into_iter().map(|(v, page)| Some((v, u32::try_from(page).ok()?))).collect::<Option<_>>()?,
            T_FILE => {
                if n.files.len() >= MAX_FILES {
                    return None;
                }
                n.files.try_reserve(1).ok()?;
                n.files.push(read_file(p)?);
            }
            T_FD => {
                if !p.len().is_multiple_of(16) {
                    return None;
                }
                let mut t = In { b: p, at: 0 };
                while !t.done() {
                    let (fd, cloexec, file, _) = (t.u32()?, t.u32()?, t.u32()?, t.u32()?);
                    if n.fds.len() >= MAX_FILES {
                        return None;
                    }
                    n.fds.try_reserve(1).ok()?;
                    n.fds.push(FdNote { fd, cloexec: cloexec != 0, file });
                }
            }
            T_CLOCK => {
                let v = read_pairs(p)?;
                let ((mono, cpu), it, c0, c1, (set, _)) = (*v.first()?, *v.get(1)?, *v.get(2)?, *v.get(3)?, *v.get(4)?);
                n.clock = (mono as i64 >= 0).then_some((mono as i64, cpu));
                n.itimer = (set & 1 != 0).then_some((it.0 as i64, it.1 as i64));
                n.cpu_itimer = [(set & 2 != 0).then_some(c0), (set & 4 != 0).then_some(c1)];
            }
            T_SCHED => {
                let v = read_pairs(p)?;
                let flat: Vec<u64> = v.iter().flat_map(|&(a, b)| [a, b]).collect();
                if flat.len() < 7 {
                    return None;
                }
                n.sched.copy_from_slice(&flat[..6]);
                n.futex_seq = flat[6];
            }
            _ => {}
        }
    }
    Some(n)
}

// The reads of the decoders of a core under test (this file and resume.rs): each field as its address and width, so that the test of the hostile
// cases takes the fields from the decoders themselves. A read of the auxiliary vector is the address usize::MAX with the type of the entry as width.
#[cfg(test)]
pub(crate) mod trace {
    use std::cell::RefCell;
    std::thread_local! {
        static READS: RefCell<Vec<(usize, usize)>> = const { RefCell::new(Vec::new()) };
    }
    pub(crate) fn read(at: usize, n: usize) {
        READS.with(|r| r.borrow_mut().push((at, n)));
    }
    pub(crate) fn take() -> Vec<(usize, usize)> {
        READS.with(|r| std::mem::take(&mut *r.borrow_mut()))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeSet;

    // The hostile cases of tests/unit/linux/core_hostile.cpp: one row a field, each the change of that field alone and the answer of the start.
    const ROWS: &str = include_str!("../../../tests/unit/linux/core_fields.inc");

    // The numeric arguments of the rows of a macro, up to the first that is no number.
    pub(crate) fn rows(name: &str) -> Vec<Vec<u64>> {
        let num = |s: &str| s.strip_prefix("0x").map_or_else(|| s.parse().ok(), |h| u64::from_str_radix(h, 16).ok());
        ROWS.lines()
            .filter_map(|l| l.trim().strip_prefix(name)?.strip_prefix('('))
            .map(|args| args.split(',').map_while(|a| num(a.trim())).collect())
            .collect()
    }

    fn record(tag: u32, payload: &[u8]) -> Vec<u8> {
        let mut o = Out(Vec::new());
        o.record(tag, payload);
        o.0
    }
    fn header() -> Vec<u8> {
        let mut h = vec![0u8; HEADER];
        h[..4].copy_from_slice(&(HEADER as u32).to_le_bytes());
        h[4..8].copy_from_slice(&VERSION.to_le_bytes());
        h
    }
    // A record of a tag with one entry in each list and one byte in each name: the decoder reads each of its fields once, at the offset of the
    // first entry.
    fn payload(tag: u32) -> Option<Vec<u8>> {
        let mut p = match tag {
            T_THREAD => vec![0; 128],
            T_SIGACTIONS => vec![0; 65 * 32],
            T_SIGINFO => vec![0; 40],
            T_CWD => b"/".to_vec(),
            T_MAPS | T_TAKEN | T_LAZY | T_LENT | T_FD => vec![0; 16],
            T_VM => vec![0; 40],
            T_RANGES => vec![0; 24],
            T_FILE => vec![0; 90],
            T_SCHED => vec![0; 64],
            T_CLOCK => vec![0; 80],
            _ => return None,
        };
        match tag {
            T_SIGINFO => p[4] = 1,
            T_VM => p[28] = 1,
            T_FILE => (p[76], p[80]) = (1, 1),
            _ => {}
        }
        Some(p)
    }

    #[test]
    fn every_field_the_decoder_reads_has_a_hostile_case() {
        // The tags the decoder reads: those of which it reads a byte of a record of zeros, of any length up to 4096 bytes.
        let mut tags = Vec::new();
        for tag in 1..=255u32 {
            for len in (0..=4096).step_by(8) {
                let d = [header(), record(tag, &vec![0; len])].concat();
                trace::take();
                let _ = decode(&d);
                let at = d.as_ptr() as usize + HEADER + 8;
                if trace::take().iter().any(|&(a, _)| a >= at && a < at + len.max(1)) {
                    tags.push(tag);
                    break;
                }
            }
        }
        assert!(!tags.is_empty());
        let missing: Vec<u32> = tags.iter().copied().filter(|&t| payload(t).is_none()).collect();
        assert!(missing.is_empty(), "the decoder reads records of the tags {:?}, which the test has no record of", missing);
        // The fields: each read of the decoder in the header or in a payload, as (tag, offset, width), tag 0 for the header.
        let mut d = header();
        let mut spans = vec![(0u32, 0usize, HEADER)];
        for &tag in &tags {
            let p = payload(tag).unwrap_or_default();
            spans.push((tag, d.len() + 8, p.len()));
            d.extend(record(tag, &p));
        }
        trace::take();
        assert!(decode(&d).is_some(), "the record of each tag decodes");
        let base = d.as_ptr() as usize;
        let mut fields = BTreeSet::new();
        for (a, n) in trace::take() {
            let off = a - base;
            if let Some(&(tag, at, _)) = spans.iter().find(|&&(_, at, len)| off >= at && off < at + len.max(1)) {
                fields.insert((tag as u64, (off - at) as u64, n as u64));
            }
        }
        let cases: BTreeSet<(u64, u64)> = rows("ARMUSER_FIELD").iter().filter_map(|r| Some((*r.first()?, *r.get(2)?))).collect();
        let uncovered: Vec<_> = fields.iter().filter(|f| !cases.contains(&(f.0, f.1))).collect();
        assert!(uncovered.is_empty(), "fields (tag, offset, width) the decoder reads and no row of core_fields.inc changes: {:?}", uncovered);
        let named: BTreeSet<(u64, u64)> = fields.iter().map(|f| (f.0, f.1)).collect();
        let stale: Vec<_> = cases.iter().filter(|c| !named.contains(c)).collect();
        assert!(stale.is_empty(), "rows of core_fields.inc for (tag, offset) the decoder does not read: {:?}", stale);
    }
}

// Harnesses for the Kani verifier (the `rust-proofs` job of `.github/workflows/ci.yml` runs them). decode as a whole is too large for the
// verifier to finish in minutes; its every read is one of In, proved here for all inputs. Assumed: usize is 64 bits.
#[cfg(kani)]
mod proofs {
    use super::*;

    // In, on a descriptor of at most 24 bytes of any content at any position, for a field or record of any length (also one past 2^64 with the
    // position): no panic and no overflow, the position stays inside the descriptor, slice gives exactly the bytes asked for and moves past
    // them or refuses and stays, and pad moves to the next multiple of 8 or to the end. That decode's loop of records moves forward on each
    // iteration, and so returns, is not proved here: it follows from how decode calls these, which the harness does not see.
    #[kani::proof]
    #[kani::unwind(26)]
    fn every_read_of_a_descriptor_stays_inside_it() {
        let b: [u8; 24] = kani::any();
        let (len, at, n): (usize, usize, usize) = (kani::any(), kani::any(), kani::any());
        kani::assume(len <= 24 && at <= len);
        let mut r = In { b: &b[..len], at };
        if kani::any() {
            match r.slice(n) {
                Some(s) => assert!(s.len() == n && r.at == at + n && s.as_ptr() == b[at..].as_ptr()),
                None => assert!(r.at == at && n > len - at),
            }
        } else {
            let moved = r.pad();
            assert!(moved.is_some() && r.at == at.next_multiple_of(8).min(len));
        }
        assert!(r.at <= len);
        kani::cover!(r.at == 24 && at == 17);
    }
}
