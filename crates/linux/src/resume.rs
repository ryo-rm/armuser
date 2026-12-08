// A run started from a core file (include/armuser/diagnostics.h, "Starting from a core file"): the process of the core as the initial process of a
// run that has not started. The reader of the ELF crate checks the container; this file makes the process: its memory, as pages of one block that
// the source of the core gives when they are first touched (the page source of paging.h, with a function of the layer's own that reads the core
// through the caller's function), its threads and registers, and what the note of armuser keeps (core_note.rs). A core without that note, as
// Linux writes it, gives what a standard core holds, and the rest is derived or left at the defaults of a new process.
use crate::core_note::{self, RunNote, K_HOST, K_PIPE, K_STREAM, W_NONE};
use crate::guest::GuestMem;
use crate::host::{
    ArmuHostStat, Host, ARMU_ERRNO_EIO, ARMU_HOST_AT_SYMLINK_NOFOLLOW, ARMU_HOST_O_APPEND, ARMU_HOST_O_DIRECTORY, ARMU_HOST_O_NOFOLLOW,
    ARMU_HOST_O_RDONLY, ARMU_HOST_SEEK_SET,
};
use crate::report::Seg;
use crate::source::ArmuPageSourceFn;
use crate::thread::Thread;
use crate::{shared_of, ArmuLinux, Fd, File, Pipe, Proc, GUEST_LO, PAGE};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_FORMAT, ARMU_ERR_NOMEM, ARMU_ERR_STATE, ARMU_ERR_UNIMPL, ARMU_OK};
use armuser_elf::{CFile, CoreFile, CoreReader, CoreSegment, CoreThreadState};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::rc::Rc;

const NT_PRPSINFO: u32 = 3;
const NT_AUXV: u32 = 6;
const NT_FILE: u32 = 0x4649_4c45;
// The longest descriptor of a note the layer reads into memory.
const NOTE_MAX: u64 = 64 << 20;
// The most segments a core of a process of the layer has: a mapping each, and the heap and the stack.
const SEGMENTS_MAX: u64 = crate::guest::MAX_AREAS as u64 + 16;
pub(crate) const MAX_THREADS: u64 = 256;
// The longest auxiliary vector (16 bytes an entry) and name of a mapping a run started from a core keeps: more than the layer writes, as every fork copies them.
const AUXV_MAX: usize = 64 * 16;
const NAME_MAX_BYTES: usize = 4096;
const AT_PHDR: u64 = 3;
const AT_PHENT: u64 = 4;
const AT_PHNUM: u64 = 5;
const AT_BASE: u64 = 7;
const AT_ENTRY: u64 = 9;
// The status flags of an open file a note may name (syscall.rs).
const O_APPEND: u32 = 0o2000;
const O_NONBLOCK: u32 = 0o4000;
const O_LARGEFILE: u32 = 0o400000;
const O_PATH: u32 = 0o10000000;

type FileFn = unsafe extern "C" fn(user: *mut c_void, offset: u64, dst: *mut c_void, n: usize) -> i32;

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
struct HostFile {
    path: Vec<u8>,
    ino: u64,
    identity: u64,
}

impl CoreSource {
    // Adds the page of the block whose bytes lie at offset of a file, avail of them (at most a page).
    fn add(&mut self, page: u32, file: u32, offset: u64, avail: u64) -> Result<(), (i32, String)> {
        // A page whose place in the file would pass 2^64 is no page of any file.
        if offset.checked_add(PAGE).is_none() {
            return Err(bad("a page lies past the largest offset of a file"));
        }
        if let Some(r) = self.runs.last_mut() {
            if r.page + r.count == page && r.file == file && r.avail == r.count as u64 * PAGE && r.offset.checked_add(r.avail) == Some(offset) {
                r.count += 1;
                r.avail += avail;
                return Ok(());
            }
        }
        self.runs.try_reserve(1).map_err(|_| no_memory())?;
        self.runs.push(Run { page, count: 1, file, offset, avail });
        Ok(())
    }
    // Writes page `page` of the block to out, 4096 bytes. ARMU_OK or the code of the read.
    fn page(&self, page: u32, out: &mut [u8]) -> i32 {
        let i = self.runs.partition_point(|r| r.page as u64 + r.count as u64 <= page as u64);
        let Some(r) = self.runs.get(i).filter(|r| r.page <= page) else {
            out.fill(0);
            return ARMU_OK;
        };
        let within = (page - r.page) as u64 * PAGE;
        let n = (r.avail.saturating_sub(within).min(PAGE)) as usize;
        let (head, tail) = out.split_at_mut(n.min(out.len()));
        tail.fill(0);
        if head.is_empty() {
            return ARMU_OK;
        }
        if r.file == 0 {
            // The function and its user pointer are the caller's for the life of the run (diagnostics.h).
            #[allow(unsafe_code)]
            let mut f = unsafe { CFile::new(self.read, self.user) };
            return match f.read(r.offset.saturating_add(within), head) {
                Ok(()) => ARMU_OK,
                Err(code) => code,
            };
        }
        let Some(file) = self.paths.get(r.file as usize - 1) else { return ARMU_ERR_ARG };
        host_read(self.host, file, r.offset.saturating_add(within), head)
    }
}

// The bytes of a host file at offset, zeros past its end: a page a kernel would read from the file the core names. The path is opened again for
// each read, so it must still name the file it named at the start: a guest that may write the directory can put another file there, or a link
// to a file of another device with the same inode number. Only the identity of fstat tells them apart (host.h): a file whose identity the host
// cannot prove is refused, as a file of the note is at its first use (identity_failure).
fn host_read(h: Host, file: &HostFile, offset: u64, out: &mut [u8]) -> i32 {
    let fd = h.open(&file.path, ARMU_HOST_O_RDONLY, 0);
    if fd < 0 {
        return fd;
    }
    let mut st = ArmuHostStat::default();
    let same =
        h.fstat(fd, &mut st) >= 0 && st.ino == file.ino && st.mode & 0o170000 == 0o100000 && file.identity != 0 && st.file_identity == file.identity;
    if !same {
        h.close(fd);
        return -ARMU_ERRNO_EIO;
    }
    let mut done = 0usize;
    let mut r = if h.seek(fd, i64::try_from(offset).unwrap_or(i64::MAX), ARMU_HOST_SEEK_SET) < 0 { -1 } else { 0 };
    while r >= 0 && done < out.len() {
        r = h.read(fd, out.get_mut(done..).unwrap_or_default());
        if r <= 0 {
            break;
        }
        done += r as usize;
    }
    h.close(fd);
    if r < 0 {
        return r;
    }
    out.get_mut(done..).unwrap_or_default().fill(0);
    ARMU_OK
}

// The function the layer gives itself as the page source (paging.h): block 0 is the block of the core.
#[allow(unsafe_code)]
unsafe extern "C" fn core_source(user: *mut c_void, block: u32, page: u32, count: u32, dst: *mut c_void) -> i32 {
    // user is the CoreSource the run keeps (source.rs, take_core), and dst holds count pages (paging.h).
    let s = &*(user as *const CoreSource);
    if block != 0 || dst.is_null() {
        return ARMU_ERR_ARG;
    }
    for i in 0..count {
        let out = core::slice::from_raw_parts_mut((dst as *mut u8).add(i as usize * PAGE as usize), PAGE as usize);
        let r = s.page(page.saturating_add(i), out);
        if r != ARMU_OK {
            return r;
        }
    }
    ARMU_OK
}

fn no_memory() -> (i32, String) {
    (ARMU_ERR_NOMEM, "no memory to start a run from the core".to_string())
}
fn bad(why: &str) -> (i32, String) {
    (ARMU_ERR_FORMAT, format!("the core file is malformed: {}", why))
}
fn limit(why: String) -> (i32, String) {
    (ARMU_ERR_UNIMPL, format!("unimplemented start from a core file: {}", why))
}

// The notes the layer reads, with their descriptors.
#[derive(Default)]
struct Notes {
    armuser: Option<Vec<u8>>,
    auxv: Option<Vec<u8>>,
    prpsinfo: Option<Vec<u8>>,
    file: Option<Vec<u8>>,
}

fn read_notes(r: &CoreReader, f: &mut dyn CoreFile) -> Result<Notes, (i32, String)> {
    let mut n = Notes::default();
    let mut failed = None;
    r.each_note(f, &mut |f, at| {
        let slot = match (at.name(), at.kind) {
            (core_note::NOTE_NAME, core_note::NOTE_TYPE) => &mut n.armuser,
            (b"CORE", NT_AUXV) => &mut n.auxv,
            (b"CORE", NT_PRPSINFO) => &mut n.prpsinfo,
            (b"CORE", NT_FILE) => &mut n.file,
            _ => return Ok(true),
        };
        if slot.is_some() {
            return Ok(true); // the first of a process note counts, as a reader of a kernel's core takes it
        }
        if at.size > NOTE_MAX {
            failed = Some(limit(format!("a note of {} bytes, more than the {} the layer reads", at.size, NOTE_MAX)));
            return Ok(false);
        }
        let mut v = Vec::new();
        if v.try_reserve_exact(at.size as usize).is_err() {
            failed = Some(no_memory());
            return Ok(false);
        }
        v.resize(at.size as usize, 0);
        f.read(at.offset, &mut v)?;
        *slot = Some(v);
        Ok(true)
    })
    .map_err(|code| (code, "the core file could not be read".to_string()))?;
    failed.map_or(Ok(n), Err)
}

// The n bytes at `at` of the descriptor of a note: every field of a standard note is read through here.
fn bytes(b: &[u8], at: usize, n: usize) -> Option<&[u8]> {
    let s = b.get(at..at.checked_add(n)?)?;
    #[cfg(test)]
    core_note::trace::read(s.as_ptr() as usize, n);
    Some(s)
}
fn le64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes(b, at, 8)?.try_into().ok()?))
}
fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes(b, at, 4)?.try_into().ok()?))
}

// NT_FILE: the mappings of files, as (start, end, offset in bytes, name).
fn file_maps(b: &[u8]) -> Result<Vec<(u64, u64, u64, Vec<u8>)>, (i32, String)> {
    let count = le64(b, 0).ok_or_else(|| bad("NT_FILE is short"))?;
    let page = le64(b, 8).ok_or_else(|| bad("NT_FILE is short"))?;
    if count > (b.len() as u64).saturating_sub(16) / 24 || !(page.is_power_of_two() && page <= 1 << 20) {
        return Err(bad("NT_FILE holds more mappings than its bytes"));
    }
    if count > SEGMENTS_MAX {
        return Err(limit(format!("NT_FILE holds {} mappings, more than the {} segments a process of the layer has", count, SEGMENTS_MAX)));
    }
    let names_at = 16 + 24 * count as usize;
    let mut names = bytes(b, names_at, b.len().saturating_sub(names_at)).unwrap_or_default().split(|&c| c == 0);
    let mut out = Vec::new();
    out.try_reserve_exact(count as usize).map_err(|_| no_memory())?;
    for i in 0..count as usize {
        let w = |k: usize| le64(b, 16 + 24 * i + 8 * k).unwrap_or(0);
        let name = names.next().ok_or_else(|| bad("NT_FILE has fewer names than mappings"))?;
        let offset = w(2).checked_mul(page).ok_or_else(|| bad("NT_FILE names an offset past the largest of a file"))?;
        if w(0) >= w(1) {
            return Err(bad("NT_FILE names an empty mapping"));
        }
        out.push((w(0), w(1), offset, name.to_vec()));
    }
    // By address, apart: the lookups of a segment are then a search, not a scan of every mapping.
    out.sort_unstable_by_key(|f| f.0);
    if out.windows(2).any(|w| w[0].1 > w[1].0) {
        return Err(bad("NT_FILE names mappings that overlap"));
    }
    Ok(out)
}

// A path as the host contract has it (host.h, "Paths"): absolute, no NUL, and no empty, "." or ".." component.
fn normalized(p: &[u8]) -> bool {
    p == b"/" || (p.first() == Some(&b'/') && !p.contains(&0) && p[1..].split(|&c| c == b'/').all(|c| !c.is_empty() && c != b"." && c != b".."))
}

fn auxv_entry(auxv: &[u8], kind: u64) -> Option<u64> {
    #[cfg(test)]
    core_note::trace::read(usize::MAX, kind as usize);
    auxv.as_chunks::<16>().0.iter().find(|e| le64(&e[..], 0) == Some(kind)).and_then(|e| le64(&e[..], 8))
}

// What a start reads of NT_AUXV.
struct AuxInfo {
    entry: Option<u64>,
    phdr: Option<u64>,
    phent: Option<u64>,
    phnum: Option<u64>,
    base: Option<u64>,
}
fn aux_info(auxv: &[u8]) -> AuxInfo {
    let at = |kind| auxv_entry(auxv, kind);
    AuxInfo { entry: at(AT_ENTRY), phdr: at(AT_PHDR), phent: at(AT_PHENT), phnum: at(AT_PHNUM), base: at(AT_BASE) }
}

// What a start reads of NT_PRPSINFO (struct elf_prpsinfo of arm64): the arguments, the name, and the pid, ppid, pgid and sid; None for a
// descriptor too short to hold them.
struct PsInfo {
    args: Vec<u8>,
    name: Vec<u8>,
    ids: [i64; 4],
}
fn prpsinfo(ps: &[u8]) -> Option<PsInfo> {
    let upto_nul = |b: &[u8]| b.iter().take_while(|&&c| c != 0).copied().collect::<Vec<u8>>();
    let id = |at: usize| le32(ps, at).map(|v| v as i32 as i64);
    Some(PsInfo { args: upto_nul(bytes(ps, 56, 80)?), name: upto_nul(bytes(ps, 40, 16)?), ids: [id(24)?, id(28)?, id(32)?, id(36)?] })
}

/// `armu_linux_exec_core` of `include/armuser/diagnostics.h`.
///
/// # Safety
/// The pointers are as the header says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_exec_core(p: *mut ArmuLinux, size: u64, read: Option<FileFn>, user: *mut c_void) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    let shared = shared_of(p);
    if shared.running.replace(true) {
        return ARMU_ERR_BUSY;
    }
    let k = &mut *p;
    // A page source the run had before this call is not this call's to take away.
    let had_source = k.state.source.on();
    let r = match read {
        None => Err((ARMU_ERR_ARG, "armu_linux_exec_core: no read function was given".to_string())),
        Some(read) => start(k, read, user, size),
    };
    shared.running.set(false);
    match r {
        Ok(()) => ARMU_OK,
        Err((code, why)) => {
            if !had_source {
                k.state.source.drop_core();
            }
            k.set_message(&why);
            code
        }
    }
}

fn start(k: &mut ArmuLinux, read: FileFn, user: *mut c_void, size: u64) -> Result<(), (i32, String)> {
    if k.result != 0 {
        return Err((ARMU_ERR_STATE, "armu_linux_exec_core: the run has ended".to_string()));
    }
    let Some(first) = k.procs.first().filter(|f| !f.has_program() && k.procs.len() == 1) else {
        return Err((ARMU_ERR_STATE, "armu_linux_exec_core: the run has its program already".to_string()));
    };
    if k.state.source.on() {
        return Err((ARMU_ERR_STATE, "armu_linux_exec_core: the run has a page source already".to_string()));
    }
    if first.mem.recording() {
        return Err(limit("of a run that records first touches (first_touch_frames)".to_string()));
    }
    let (h, config_size, uid, gid, chunk) = (first.h, first.size, first.uid, first.gid, first.code_chunk_insns);
    // The caller's function is valid for the life of the run (diagnostics.h).
    #[allow(unsafe_code)]
    let mut f = unsafe { CFile::new(read, user) };
    let reader = CoreReader::open(&mut f, size).map_err(|code| match code {
        ARMU_ERR_FORMAT => bad("its structure does not check (elf.h, \"Reading a core file\")"),
        ARMU_ERR_UNIMPL => (code, "the file is no little-endian AArch64 ELF64 core".to_string()),
        _ => (code, "the core file could not be read".to_string()),
    })?;
    if reader.threads() > MAX_THREADS {
        return Err(limit(format!("the core holds {} threads, more than the {} of a process of the layer", reader.threads(), MAX_THREADS)));
    }
    if reader.segments() > SEGMENTS_MAX {
        return Err(limit(format!("the core holds {} segments, more than a process of the layer maps", reader.segments())));
    }
    let io = |code: i32| (code, "the core file could not be read".to_string());
    let notes = read_notes(&reader, &mut f)?;
    if notes.auxv.as_ref().is_some_and(|a| a.len() > AUXV_MAX) {
        return Err(limit(format!("an auxiliary vector longer than the {} bytes of a process of the layer", AUXV_MAX)));
    }
    let note = match notes.armuser.as_deref() {
        Some(b) => Some(core_note::decode(b).ok_or_else(|| bad("the note ARMUSER does not parse"))?),
        None => None,
    };
    let mut threads = Vec::new();
    reader
        .each_thread(&mut f, &mut |t| {
            threads.try_reserve(1).map_err(|_| ARMU_ERR_NOMEM)?;
            threads.push(t);
            Ok(())
        })
        .map_err(io)?;
    let mut segments: Vec<CoreSegment> = Vec::new();
    reader
        .each_segment(&mut f, &mut |_, s| {
            segments.try_reserve(1).map_err(|_| ARMU_ERR_NOMEM)?;
            segments.push(s);
            Ok(())
        })
        .map_err(io)?;
    let mem_size = match note.as_ref() {
        Some(n) => {
            let ok = n.memory_bytes.is_multiple_of(65536)
                && (crate::ARMU_LINUX_MEMORY_BYTES_MIN..=crate::ARMU_LINUX_MEMORY_BYTES_MAX).contains(&n.memory_bytes)
                && usize::try_from(n.memory_bytes).is_ok();
            if !ok {
                return Err(bad("the note ARMUSER names a memory size the layer does not have"));
            }
            if n.memory_bytes > config_size {
                return Err(bad("the note ARMUSER names more memory than memory_bytes of the configuration"));
            }
            n.memory_bytes
        }
        None => config_size,
    };
    if let Some(n) = note.as_ref() {
        // The user of the process is the one the run is configured with: a core is no way to become another.
        if n.uid != uid || n.gid != gid {
            return Err(bad("the note ARMUSER names another user or group than the configuration"));
        }
        check_carried(n, threads.len())?;
    }
    let source = Box::new(CoreSource { read, user, host: h, runs: Vec::new(), paths: Vec::new() });
    if !k.state.source.take_core(core_source as ArmuPageSourceFn, source) {
        return Err((ARMU_ERR_STATE, "armu_linux_exec_core: the run has a page source already".to_string()));
    }
    // The page source is on: the memory of the process is one of frames, with no page and nothing in the source yet.
    let mut q = Proc::bare(h, mem_size, uid, gid, chunk).map_err(|code| (code, "no memory for the process of the core".to_string()))?;
    // The standard streams are those of the process the run has, shared: a host that closes a stream it is told to close would lose it if a
    // second file of the same handle were dropped, and a start that fails leaves them to the run as they were.
    q.fds = k.procs.first().map_or_else(Vec::new, |p| p.fds.clone());
    let files = match notes.file.as_deref() {
        Some(b) => file_maps(b)?,
        None => Vec::new(),
    };
    let (mono_offset, statuses) = match note.as_ref() {
        Some(n) => from_note(&mut q, n)?,
        None => {
            from_standard(&mut q, &segments, &files, &threads, notes.auxv.as_deref())?;
            // The ids are the core's: NT_PRPSINFO, else the first NT_PRSTATUS (below), not those of a new process.
            (q.pid, q.ppid, q.pgid, q.sid) = (0, 0, 0, 0);
            (None, Vec::new())
        }
    };
    let held = |s: &CoreSegment| s.filesz != 0;
    // The pages the core holds are in the source; a page that it leaves out reads as zeros, or, for a core of Linux, as its file where the run
    // has it (file_pages).
    let mut runs = Vec::new();
    for s in segments.iter().filter(|s| held(s)) {
        mark_segment(&mut q.mem, s, &mut runs)?;
    }
    let mut paths: Vec<HostFile> = Vec::new();
    if note.is_none() {
        file_pages(&mut q, &segments, &files, &mut runs, &mut paths)?;
    }
    runs.sort_unstable_by_key(|r| r.0);
    k.state
        .source
        .with_core(|c| {
            c.paths = paths;
            for (page, file, offset, avail) in runs {
                c.add(page, file, offset, avail)?;
            }
            Ok::<(), (i32, String)>(())
        })
        .unwrap_or_else(|| Err((ARMU_ERR_STATE, "armu_linux_exec_core: the source of the core is gone".to_string())))?;
    if let Some(auxv) = notes.auxv {
        q.auxv = auxv;
    }
    if let Some(ps) = notes.prpsinfo.as_deref().and_then(prpsinfo) {
        q.psargs = ps.args;
        if note.is_none() {
            q.th.comm = comm_of(&ps.name);
            [q.pid, q.ppid, q.pgid, q.sid] = ps.ids;
        }
    }
    if note.is_none() {
        let t0 = &threads[0];
        if q.pid <= 0 {
            (q.pid, q.ppid, q.pgid, q.sid) = (t0.tid as i64, t0.ppid as i64, t0.pgrp as i64, t0.sid as i64);
        }
        if q.pid <= 0 {
            q.pid = crate::proc::FIRST_PID;
        }
        // The ids of the process are those a note may name (check_note): a pid_t of each, which the layer's own calls never leave.
        let id = |v: i64, least: i64| (least..=i32::MAX as i64).contains(&v);
        if !(id(q.pid, 1) && id(q.ppid, 0) && id(q.pgid, 1) && id(q.sid, 1)) {
            return Err(bad("the core names a process id, group or session that a pid_t does not hold"));
        }
    }
    threads_of(&mut q, &threads, note.as_ref())?;
    // Every id is one Linux could have given: none negative, and each below its pid_max.
    let outside = |v: i64| !(0..crate::proc::PID_LIMIT).contains(&v);
    if [q.pid, q.ppid, q.pgid, q.sid].into_iter().any(outside) || q.each_thread().any(|t| outside(t.tid)) {
        return Err(bad("the core names a negative id or one past the pid_max of Linux"));
    }
    let next = q.each_thread().map(|t| t.tid).chain([q.pid]).max().unwrap_or(0).saturating_add(1);
    // Nothing can fail after this: the clock of the note and the status flags of the streams are the guest's only now.
    if let Some(offset) = mono_offset {
        h.state().mono_offset.set(offset);
    }
    for (stream, status) in statuses {
        stream.status.set(status);
    }
    let old = std::mem::replace(&mut k.procs[0], q);
    drop(old);
    GuestMem::forget_spare();
    if let Some(first) = k.procs.first() {
        (k.eng, k.cpu, k.st) = first.machine.handles();
    }
    k.next_pid = next;
    if let Some(n) = note.as_ref() {
        k.next_pid = n.next_pid.max(next);
        // The counters of the turn are the note's, within what the scheduler itself keeps them to.
        (k.stretch, k.turn_ran, k.stretch_left) =
            (n.sched[0].clamp(crate::FIRST_STRETCH, crate::SLICE), n.sched[1].min(crate::SLICE), n.sched[2].min(crate::SLICE));
        // No thread waits after a start (check_carried): each carried wait makes its call again, so the count of waiting turns starts from none.
        k.waiting = 0;
        k.calls = n.sched[4].min(crate::CALLS_PER_TURN as u64) as u32;
        if let Some(q) = k.procs.first_mut() {
            q.turn = (n.sched[5] as usize).min(q.rest.len());
            q.futex_seq = n.futex_seq;
        }
    }
    k.cur = 0;
    Ok(())
}

// What the note says the process had that a run started from it does not carry.
fn check_carried(n: &RunNote, threads: usize) -> Result<(), (i32, String)> {
    let named = [
        (core_note::F_TIMERS, "POSIX timers"),
        (core_note::F_SHARED, "a shared mapping that can be written"),
        (core_note::F_VFORK, "a vfork in progress"),
        (core_note::F_QUEUED, "queued real-time signals"),
        (core_note::F_CHILDREN, "child processes, running or not yet waited for"),
    ];
    if let Some((_, what)) = named.iter().find(|(bit, _)| n.flags & bit != 0) {
        return Err(limit(format!("the process had {}", what)));
    }
    if n.threads.len() != threads {
        return Err(bad("the note ARMUSER names another number of threads than the core"));
    }
    if let Some(t) = n.threads.iter().find(|t| t.wait != W_NONE) {
        return Err(limit(format!("thread {} waits in a host call, a vfork, a write it has begun or with a result to return", t.tid)));
    }
    if let Some(f) = n.files.iter().position(|f| ![K_STREAM, K_HOST, K_PIPE].contains(&f.kind)) {
        let fd = n.fds.iter().find(|d| d.file as usize == f).map_or(-1, |d| d.fd as i64);
        return Err(limit(format!("descriptor {} is an eventfd, an epoll set, a socket or another file the core does not carry", fd)));
    }
    Ok(())
}

// Marks the pages of a segment the core holds as pages of the source, and notes where they lie. A page of a lazy area that has no place in the
// block yet is given one, and a block that is full refuses the core. A segment lies wholly in the memory or in the lazy range, as from_standard
// asks, so that the pages walked are pages the process can have: a core with the note reaches here without that check.
fn mark_segment(mem: &mut GuestMem, s: &CoreSegment, runs: &mut Vec<(u32, u32, u64, u64)>) -> Result<(), (i32, String)> {
    let end = s.start + s.filesz.next_multiple_of(PAGE).min(s.size);
    let lazy = mem.lazy_range(s.start, end);
    if !lazy && !(s.start >= mem.lo() && s.start + s.size <= mem.lo() + mem.size()) {
        return Err(bad(&format!("the core holds the segment at {:#x}, outside the memory and the lazy areas of the process", s.start)));
    }
    let mut a = s.start;
    while a < end {
        let page = if lazy {
            // The pages of a lazy area; where the process maps nothing the core has no pages to give.
            if !mem.lazy_covers(a, a + PAGE) {
                return Err(bad(&format!("the core holds a page at {:#x}, where the process maps nothing", a)));
            }
            let v = a / PAGE;
            Some(
                mem.lent_at(v)
                    .or_else(|| mem.lend_page(v))
                    .ok_or_else(|| limit(format!("the pages of the segment at {:#x} do not fit the block of the run", s.start)))?,
            )
        } else {
            mem.taken_page(a).map(|p| p as u32)
        };
        if let Some(page) = page {
            mem.mark_stored(page as usize);
            runs.try_reserve(1).map_err(|_| no_memory())?;
            runs.push((page, 0, s.offset + (a - s.start), (s.filesz - (a - s.start)).min(PAGE)));
        }
        a += PAGE;
    }
    Ok(())
}

// The file a path names now, as the host describes an open file: its inode and its identity, which stat does not carry (host.h). A file the
// host does not open or describe has identity 0, and each read of it fails.
fn described(h: Host, name: &[u8]) -> HostFile {
    let mut st = ArmuHostStat::default();
    let fd = h.open(name, ARMU_HOST_O_RDONLY, 0);
    if fd >= 0 {
        if h.fstat(fd, &mut st) < 0 || st.mode & 0o170000 != 0o100000 {
            st.file_identity = 0;
        }
        h.close(fd);
    }
    HostFile { path: name.to_vec(), ino: st.ino, identity: st.file_identity }
}

// A core of Linux leaves out the pages a process only read from files (core(5)): each such page of a mapping NT_FILE names is the page of the
// file in the run's file system, where it has the file, read when the page is touched.
fn file_pages(
    q: &mut Proc,
    segments: &[CoreSegment],
    files: &[(u64, u64, u64, Vec<u8>)],
    runs: &mut Vec<(u32, u32, u64, u64)>,
    paths: &mut Vec<HostFile>,
) -> Result<(), (i32, String)> {
    let h = q.h;
    for (start, end, offset, name) in files {
        let mut st = ArmuHostStat::default();
        if !normalized(name) || !start.is_multiple_of(PAGE) || start >= end || h.stat(name, 0, &mut st) < 0 || st.mode & 0o170000 != 0o100000 {
            continue;
        }
        let mut index = None;
        // The segments are in order and apart (the reader checks): those that overlap the mapping are a run of them.
        let first = segments.partition_point(|s| s.start + s.size <= *start);
        for s in segments[first..].iter().take_while(|s| s.start < *end) {
            let from = (*start).max(s.start + s.filesz.next_multiple_of(PAGE).min(s.size));
            let to = (*end).min(s.start + s.size);
            let mut a = from;
            while a < to {
                // Every page of a segment is a taken page or a page of a lazy area; a lazy page the block has no place for is refused.
                let page = q.mem.taken_page(a).map(|p| p as u32).or_else(|| q.mem.lent_at(a / PAGE).or_else(|| q.mem.lend_page(a / PAGE)));
                let page =
                    page.ok_or_else(|| limit(format!("the pages of the file {} do not fit the block of the run", String::from_utf8_lossy(name))))?;
                let file = match index {
                    Some(file) => file,
                    None => {
                        // The pages are read with the rights of the host, so the process must have the right to read the file: the check of an open.
                        if q.may_reopen(name, 4).is_err() {
                            return Err(bad(&format!("the core names the file {}, which the process may not read", String::from_utf8_lossy(name))));
                        }
                        paths.try_reserve(1).map_err(|_| no_memory())?;
                        paths.push(described(h, name));
                        *index.insert(paths.len() as u32)
                    }
                };
                q.mem.mark_stored(page as usize);
                runs.try_reserve(1).map_err(|_| no_memory())?;
                let at = offset.checked_add(a - start).ok_or_else(|| bad("NT_FILE names an offset past the largest of a file"))?;
                runs.push((page, file, at, PAGE));
                a += PAGE;
            }
        }
    }
    Ok(())
}

// What the note says of the process, against what the layer assumes of one it made itself: ids below the pid_max of Linux, a break and a stack inside the
// memory, mappings in order and apart, no two threads of one tid. The note is the file's, and the layer's code does arithmetic on these.
fn check_note(n: &RunNote, size: u64) -> Result<(), (i32, String)> {
    let (lo, hi) = (GUEST_LO, GUEST_LO + size);
    let id = |v: i64, least: i64| (least..crate::proc::PID_LIMIT).contains(&v);
    if !(id(n.pid, 1) && id(n.ppid, 0) && id(n.pgid, 1) && id(n.sid, 1) && id(n.next_pid, 1)) {
        return Err(bad("the note ARMUSER names an id past the pid_max of Linux"));
    }
    if !(lo <= n.brk_lo && n.brk_lo <= n.brk && n.brk <= n.stack_lo && n.stack_lo <= hi && n.image.lo <= n.image.hi) {
        return Err(bad("the note ARMUSER names a program break, a stack or an image out of order or outside the memory"));
    }
    // sigaltstack leaves a stack of MINSIGSTKSZ bytes or more, or none.
    if n.threads.iter().any(|t| t.alt != (0, 0) && t.alt.1 < crate::thread::MINSIGSTKSZ) {
        return Err(bad("the note ARMUSER names an alternate signal stack smaller than sigaltstack allows"));
    }
    let mut floor = lo;
    for &(a, b) in &n.maps {
        if !(a < b && a >= floor && b <= hi && (a | b).is_multiple_of(PAGE)) {
            return Err(bad("the note ARMUSER names mappings out of order, overlapping, unaligned or outside the memory"));
        }
        floor = b;
    }
    if n.maps.len() > crate::guest::MAX_AREAS {
        return Err(bad("the note ARMUSER names more mappings than a process has"));
    }
    // The taken pages and the lazy areas are runs in order and apart, as the layer writes them, and the lent pages are in order of their address:
    // each page is then given once, and the start takes no longer than the memory has pages.
    let mut floor = lo;
    for &(a, len) in &n.taken {
        if !(len != 0 && a >= floor && a.checked_add(len).is_some_and(|end| end <= hi) && (a | len).is_multiple_of(PAGE)) {
            return Err(bad("the note ARMUSER names taken pages out of order, overlapping, unaligned or outside the memory"));
        }
        floor = a + len;
    }
    let mut floor = 0;
    for &(a, b) in &n.lazy {
        if !(a < b && a >= floor) {
            return Err(bad("the note ARMUSER names lazy areas out of order or overlapping"));
        }
        floor = b;
    }
    if n.lazy.len() > crate::guest::MAX_AREAS || n.lent.windows(2).any(|w| w[0].0 >= w[1].0) {
        return Err(bad("the note ARMUSER names more lazy areas than a process has, or lent pages out of order"));
    }
    // What every fork copies is bounded by what a process of the layer has: as many entries as it has mappings, and names no longer than a path.
    let too_many = n.vm.len() > crate::guest::MAX_AREAS || n.ranges.iter().any(|r| r.len() > crate::guest::MAX_AREAS);
    if too_many || n.vm.iter().any(|(_, s)| s.name.as_ref().is_some_and(|name| name.len() > NAME_MAX_BYTES)) {
        return Err(bad("the note ARMUSER names more mappings or longer names than a process has"));
    }
    // The cpu time is read as a signed count of nanoseconds, and no process runs for 2^63 of them.
    if n.clock.is_some_and(|(_, cpu)| cpu > i64::MAX as u64) {
        return Err(bad("the note ARMUSER names a cpu time past the largest of a clock"));
    }
    if n.vm.iter().any(|(a, s)| !(*a < s.end && (*a | s.end).is_multiple_of(PAGE) && s.end <= crate::guest::LAZY_HI)) {
        return Err(bad("the note ARMUSER names a mapping that is empty, unaligned or outside the address space"));
    }
    // mmap places nothing on the stack (mm.rs): every mapping lies below stack_lo, or above the memory.
    if n.vm.iter().any(|(a, s)| *a < hi && s.end > n.stack_lo) || n.maps.iter().any(|&(_, b)| b > n.stack_lo) {
        return Err(bad("the note ARMUSER names a mapping on the stack"));
    }
    if !n.ranges[1].is_empty() {
        return Err(limit("the process had a shared mapping that can be written".to_string()));
    }
    // A shared mapping that cannot be written yet is not carried either: mprotect would make it one that can, which the start never registered.
    if !n.ranges[2].is_empty() {
        return Err(limit("the process had a shared mapping".to_string()));
    }
    let mut tids: Vec<i64> = n.threads.iter().map(|t| t.tid).collect();
    tids.sort_unstable();
    if tids.iter().any(|&t| !id(t, 1)) || tids.windows(2).any(|w| w[0] == w[1]) {
        return Err(bad("the note ARMUSER names a thread id past the pid_max of Linux or one taken twice"));
    }
    Ok(())
}

// The status flags a note gives the standard streams the run shares, to set when the start has succeeded.
type Statuses = Vec<(Rc<File>, u32)>;

// The memory and the process state of a core that has the note of armuser.
// Returns the offset of the monotonic clock of the guest that the note gives and the status flags of the streams, to set when the start has succeeded.
fn from_note(q: &mut Proc, n: &RunNote) -> Result<(Option<i64>, Statuses), (i32, String)> {
    check_note(n, q.size)?;
    let refused = || bad("the note ARMUSER names memory the process cannot have");
    for &(a, len) in &n.taken {
        if !q.mem.hold(a, len) {
            return Err(refused());
        }
    }
    for &(a, b) in &n.lazy {
        if !q.mem.lazy_map(a, b) {
            return Err(refused());
        }
    }
    for &(v, page) in &n.lent {
        if !q.mem.restore_lent(v, page) {
            return Err(refused());
        }
    }
    (q.pid, q.ppid, q.pgid, q.sid) = (n.pid, n.ppid, n.pgid, n.sid);
    q.umask = n.umask & 0o777;
    q.no_new_privs = n.flags & core_note::F_NO_NEW_PRIVS != 0;
    q.thp_disable = n.flags & core_note::F_THP_DISABLE != 0;
    q.execed = n.flags & core_note::F_EXECED != 0;
    (q.brk_lo, q.brk, q.stack_lo) = (n.brk_lo, n.brk, n.stack_lo);
    q.image = n.image;
    if q.image.hi == 0 {
        return Err(bad("the note ARMUSER names no program"));
    }
    q.pending = n.pending;
    // The monotonic clock of the guest goes on from where the core was written, as after a restore, so the deadlines of the interval timers stand.
    let mut mono_offset = None;
    if let Some((mono, cpu)) = n.clock {
        let raw = q.h.clock_raw(crate::host::ARMU_HOST_CLOCK_MONOTONIC);
        if raw >= 0 {
            mono_offset = Some(mono.saturating_sub(raw));
        }
        q.cpu_ns = cpu;
    }
    (q.itimer, q.cpu_itimer) = (n.itimer, n.cpu_itimer);
    if let Some(s) = n.sigactions.as_deref() {
        for (d, c) in q.sigactions.iter_mut().zip(s.as_chunks::<32>().0) {
            d.copy_from_slice(c);
        }
        // SIGKILL and SIGSTOP have no action to set.
        for sig in [9, 19] {
            q.sigactions[sig] = [0; 32];
        }
    }
    for i in n.infos.iter().filter(|i| i.thread == 0) {
        q.info[i.sig as usize] = i.info;
        q.tails[i.sig as usize] = i.tail;
    }
    if !normalized(&n.cwd) {
        return Err(bad("the note ARMUSER names a working directory that is no normalized absolute path"));
    }
    // The root is where every process starts; any other is one chdir would have made, with its checks.
    if n.cwd != b"/" {
        q.cwd = q.chdir_target(&n.cwd).map_err(|e| match e {
            e if e == -(crate::host::ARMU_ERRNO_ENAMETOOLONG as i64) => bad("the note ARMUSER names a working directory of PATH_MAX bytes or more"),
            _ => bad("the note ARMUSER names a working directory that chdir would refuse the process"),
        })?;
    }
    q.maps = n.maps.clone();
    for (start, seg) in &n.vm {
        q.vm.map(*start, seg.end, seg.clone());
    }
    // The ranges of files, of MADV_DONTFORK and of MADV_WIPEONFORK lie where the process has mapped pages, as mmap and madvise leave them, in
    // order and apart as the layer keeps them: what a fork does with them stays inside the memory of the process.
    for r in [&n.ranges[0], &n.ranges[3], &n.ranges[4]] {
        let mut floor = 0;
        for &(a, b) in r {
            if !(a < b && a >= floor && (a | b).is_multiple_of(PAGE) && q.mapped(a, b)) {
                return Err(bad("the note ARMUSER names a range of mappings out of order, unaligned or where the process has none"));
            }
            floor = b + 1;
        }
    }
    for (list, r) in [&mut q.filed, &mut q.shared, &mut q.shared_ro, &mut q.dontfork, &mut q.wipefork].into_iter().zip(&n.ranges) {
        list.extend(r.iter().copied());
    }
    let statuses = files_of(q, n)?;
    Ok((mono_offset, statuses))
}

// The open files of the note: the standard streams of the host, files opened by their path, and pipes with what they hold. The status flags
// of each are those its open or pipe2 gave, changed only as F_SETFL changes them.
fn files_of(q: &mut Proc, n: &RunNote) -> Result<Statuses, (i32, String)> {
    let h = q.h;
    let mut made: Vec<Rc<File>> = Vec::new();
    let mut pipes: Vec<Rc<Pipe>> = Vec::new();
    let mut statuses = Statuses::new();
    let streams = std::mem::take(&mut q.fds);
    for f in &n.files {
        if f.kind == K_STREAM {
            let same =
                streams.iter().filter_map(|d| d.file.as_ref()).find(|s| s.pipe.is_none() && !s.reopen && s.special.is_none() && s.hfd.get() == f.hfd);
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
            statuses.try_reserve(1).map_err(|_| no_memory())?;
            statuses.push((s.clone(), f.status));
            made.push(s.clone());
            continue;
        }
        let file = match f.kind {
            K_HOST => host_file(q, f)?,
            _ => {
                // The flags of an end are those pipe2 gives (an access mode of 0 or 1, O_NONBLOCK) and F_SETFL sets.
                if f.status & !(1 | O_NONBLOCK | O_APPEND) != 0 {
                    return Err(bad("the note ARMUSER names status flags for an end of a pipe that pipe2 and F_SETFL do not give"));
                }
                let pipe = match pipes.get(f.pipe as usize) {
                    Some(p) => p.clone(),
                    None if f.pipe as usize == pipes.len() => {
                        if f.pipe_bytes.len() > crate::events::PIPE_CAP || !q.charge(crate::events::PIPE_CAP as u64) {
                            return Err(bad("a pipe of the note ARMUSER holds more than a pipe"));
                        }
                        let p = Rc::new(Pipe {
                            buf: RefCell::new(f.pipe_bytes.iter().copied().collect::<VecDeque<u8>>()),
                            readers: Cell::new(0),
                            writers: Cell::new(0),
                            host: h,
                            charged: crate::events::PIPE_CAP as u64,
                            wakes: Cell::new((0, 0)),
                            level: Cell::new((f.pipe_bytes.len(), true, true)),
                        });
                        pipes.push(p.clone());
                        p
                    }
                    None => return Err(bad("the note ARMUSER names a pipe out of order")),
                };
                File::pipe_end(h, &pipe, f.status)
            }
        };
        made.push(Rc::new(file));
    }
    for d in &n.fds {
        let file = made.get(d.file as usize).cloned().ok_or_else(|| bad("the note ARMUSER names a file it does not hold"))?;
        let at = d.fd as usize;
        if at >= q.max_fds() {
            return Err(bad("the note ARMUSER names a descriptor above the limit of the process"));
        }
        if at >= q.fds.len() {
            q.fds.resize(at + 1, Fd::default());
        }
        q.fds[at] = Fd { file: Some(file), cloexec: d.cloexec };
    }
    Ok(statuses)
}

// A file of the note opened by its path: opened again at its first use, as after a restore, and refused there when the path names another file
// than the one the start checks here. What the layer knows of the file (its inode, identity and kind) is what the host says now of the file the
// path names, after the checks of an open, not what the note says: the note is the core's, and the check at the first use compares with these.
fn host_file(q: &mut Proc, f: &core_note::FileNote) -> Result<File, (i32, String)> {
    let h = q.h;
    // The flags the layer itself passes to a host (host.h): an access mode that is one of the three, and no bit of another kind.
    let known = 3 | ARMU_HOST_O_APPEND | ARMU_HOST_O_DIRECTORY | ARMU_HOST_O_NOFOLLOW;
    if f.hflags & 3 == 3 || f.hflags & !known != 0 {
        return Err(bad("the note ARMUSER names open flags that the layer never passes to a host"));
    }
    // The status flags of openat: O_PATH alone, or the access mode and O_APPEND of the open with O_NONBLOCK and O_LARGEFILE.
    let path_only = f.status == O_PATH && f.hflags & (3 | ARMU_HOST_O_APPEND) == 0;
    let opened = f.status & 3 == f.hflags & 3
        && (f.status & O_APPEND != 0) == (f.hflags & ARMU_HOST_O_APPEND != 0)
        && f.status & !(3 | O_APPEND | O_NONBLOCK | O_LARGEFILE) == 0;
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
        Err(e) if e == -(crate::host::ARMU_ERRNO_ENAMETOOLONG as i64) => {
            return Err(bad("the note ARMUSER names a file by a path of PATH_MAX bytes or more"))
        }
        Err(_) => return Err(bad("the note ARMUSER names a file that is not there or that the process may not open")),
    }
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
    let kind = st.mode & 0o170000;
    let dir = kind == 0o040000;
    let cost = crate::syscall::FILE_BYTES + f.path.len() as u64 + if dir { crate::syscall::DIR_BYTES } else { 0 };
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

// The memory and the process state of a core without the note: the mappings of its segments, the heap and the stack found among them.
fn from_standard(
    q: &mut Proc,
    segments: &[CoreSegment],
    files: &[(u64, u64, u64, Vec<u8>)],
    threads: &[CoreThreadState],
    auxv: Option<&[u8]>,
) -> Result<(), (i32, String)> {
    let lo = GUEST_LO;
    let hi = GUEST_LO + q.size;
    // The mappings are in order and apart (file_maps).
    let named = |s: &CoreSegment| files.get(files.partition_point(|f| f.1 <= s.start)).filter(|f| f.0 <= s.start);
    let aux = aux_info(auxv.unwrap_or_default());
    let (entry, phdr) = (aux.entry.unwrap_or(threads[0].regs.pc), aux.phdr.unwrap_or(0));
    // The program: the mappings of the file that holds AT_PHDR (or the entry point).
    let program =
        files.iter().find(|f| f.0 <= phdr && phdr < f.1).or_else(|| files.iter().find(|f| f.0 <= entry && entry < f.1)).map(|f| f.3.clone());
    let (mut img_lo, mut img_hi) = (u64::MAX, 0u64);
    for f in files.iter().filter(|f| Some(&f.3) == program.as_ref()) {
        (img_lo, img_hi) = (img_lo.min(f.0), img_hi.max(f.1));
    }
    if img_hi == 0 {
        let s = segments
            .iter()
            .find(|s| s.start <= entry && entry - s.start < s.size)
            .ok_or_else(|| limit("no segment holds the entry point".to_string()))?;
        (img_lo, img_hi) = (s.start, s.start + s.size);
    }
    let sp = threads[0].regs.x[31];
    let stack = segments.iter().find(|s| s.start <= sp && sp - s.start <= s.size && named(s).is_none());
    let heap = segments.iter().find(|s| s.start >= img_hi && named(s).is_none() && s.prot & 2 != 0 && Some(s.start) != stack.map(|t| t.start));
    let heap = heap.filter(|s| segments.iter().filter(|t| t.start >= img_hi && t.start < s.start).all(|t| named(t).is_some()));
    for s in segments {
        let end = s.start + s.size;
        if s.start >= lo && end <= hi {
            if !q.mem.hold(s.start, s.size) {
                return Err(limit(format!("the segment at {:#x} does not fit the memory of a process of {} bytes", s.start, q.size)));
            }
        } else if !q.mem.lazy_map(s.start, end) {
            return Err(limit(format!("the segment at {:#x} lies outside the memory of a process of {} bytes", s.start, q.size)));
        }
        if Some(s.start) == stack.map(|t| t.start) || Some(s.start) == heap.map(|t| t.start) {
            continue;
        }
        if s.start < q.mem.lazy_lo() {
            q.maps.push((s.start, end));
        }
        let (name, offset) = match named(s) {
            Some(f) => (Some(Rc::<[u8]>::from(f.3.as_slice())), f.2.saturating_add(s.start - f.0)),
            None => (None, 0),
        };
        if name.is_some() {
            q.filed.push((s.start, end));
        }
        q.vm.map(s.start, end, Seg { end, prot: s.prot as u8, shared: false, offset, name });
    }
    q.maps.sort_unstable();
    q.stack_lo = stack.map_or(hi, |s| s.start);
    (q.brk_lo, q.brk) = heap.map_or((img_hi, img_hi), |s| (s.start, s.start + s.size));
    q.image = armuser_elf::ArmuElfImage {
        entry,
        phdr,
        lo: img_lo,
        hi: img_hi,
        base: 0,
        phent: aux.phent.unwrap_or(56) as u16,
        phnum: aux.phnum.unwrap_or(0) as u16,
        pie: 0,
        exec_stack: 0,
        has_tls: 0,
        has_interp: aux.base.is_some_and(|b| b != 0) as u8,
    };
    Ok(())
}

// The threads: the registers of the core, and from the note what each kept beside them.
fn threads_of(q: &mut Proc, threads: &[CoreThreadState], note: Option<&RunNote>) -> Result<(), (i32, String)> {
    for (i, t) in threads.iter().enumerate() {
        let core = if i == 0 { q.core } else { q.machine.new_cpu().map_err(|_| no_memory())? };
        // Registers a guest could not have: FPCR or FPSR bits that msr does not keep, or DIT in an engine without FEAT_DIT. A core of hardware
        // with features the engine lacks has them; the first step would refuse them.
        if !core.holds(&t.regs) {
            return Err(limit(format!("thread {} has FPCR, FPSR or PSTATE bits the engine does not implement", i)));
        }
        core.set_state(&t.regs);
        let mut th = if i == 0 { std::mem::replace(&mut q.th, Thread::new(0, core)) } else { Thread::new(t.tid as i64, core) };
        th.core = core;
        match note.and_then(|n| n.threads.get(i)) {
            Some(n) => {
                // SIGKILL and SIGSTOP cannot be blocked.
                (th.tid, th.sigmask, th.pending) = (n.tid, n.sigmask & !(1 << 8 | 1 << 18), n.pending);
                (th.alt, th.clear_tid, th.robust, th.comm) = (n.alt, n.clear_tid, n.robust, comm_of(&n.comm));
                for s in note.into_iter().flat_map(|n| n.infos.iter()).filter(|s| s.thread as usize == i + 1) {
                    th.info[s.sig as usize] = s.info;
                    th.tails[s.sig as usize] = s.tail;
                }
            }
            None => {
                th.tid = if t.tid > 0 { t.tid as i64 } else { q.pid };
                // SIGKILL and SIGSTOP cannot be blocked.
                (th.sigmask, th.pending) = (t.blocked & !(1 << 8 | 1 << 18), t.pending);
                if i != 0 {
                    th.comm = q.th.comm;
                }
            }
        }
        if i == 0 {
            q.th = th;
        } else {
            q.rest.push_back(th);
        }
    }
    q.core = q.th.core;
    let mut tids: Vec<i64> = q.each_thread().map(|t| t.tid).collect();
    tids.sort_unstable();
    if tids.windows(2).any(|w| w[0] == w[1]) {
        return Err(bad("two threads of the core have one thread id"));
    }
    Ok(())
}

// The name of a thread as PR_SET_NAME leaves it: the bytes up to the first NUL, at most 15, and zeros after them.
fn comm_of(name: &[u8]) -> [u8; 16] {
    let mut comm = [0; 16];
    let len = name.iter().take(15).take_while(|&&c| c != 0).count();
    comm[..len].copy_from_slice(&name[..len]);
    comm
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core_note::{tests::rows, trace};
    use std::collections::BTreeSet;

    // The fields of the standard notes a start reads (NT_FILE, NT_PRPSINFO and the types of NT_AUXV), each against the rows of
    // tests/unit/linux/core_fields.inc for those notes. The notes of the threads are the reader's (crates/elf/src/core_read.rs).
    #[test]
    fn every_field_of_the_standard_notes_the_start_reads_has_a_hostile_case() {
        let mut fields = BTreeSet::new();
        let mut read = |kind: u64, b: &[u8]| {
            for (a, n) in trace::take() {
                fields.insert(if a == usize::MAX { (kind, n as u64) } else { (kind, (a - b.as_ptr() as usize) as u64) });
            }
        };
        // NT_FILE of one mapping and its name.
        let mut file = vec![0u8; 16 + 24 + 2];
        file[..8].copy_from_slice(&1u64.to_le_bytes());
        file[8..16].copy_from_slice(&4096u64.to_le_bytes());
        file[24..32].copy_from_slice(&4096u64.to_le_bytes());
        file[40] = b'a';
        trace::take();
        assert!(file_maps(&file).is_ok());
        read(NT_FILE as u64, &file);
        let ps = vec![0u8; 136];
        assert!(prpsinfo(&ps).is_some());
        read(NT_PRPSINFO as u64, &ps);
        let _ = aux_info(&[]);
        read(NT_AUXV as u64, &[]);
        assert!(!fields.is_empty());
        let mine = [NT_FILE as u64, NT_PRPSINFO as u64, NT_AUXV as u64];
        let mut cases = BTreeSet::new();
        for r in rows("NOTE_FIELD").iter().filter(|r| r.first().is_some_and(|t| mine.contains(t))) {
            let (count, stride) = (r.get(3).copied().unwrap_or(1), r.get(4).copied().unwrap_or(0));
            for i in 0..count {
                cases.insert((r[0], r.get(1).copied().unwrap_or(u64::MAX) + i * stride));
            }
        }
        let uncovered: Vec<_> = fields.iter().filter(|f| !cases.contains(f)).collect();
        assert!(uncovered.is_empty(), "fields (note, offset or type of entry) a start reads and no row of core_fields.inc changes: {:?}", uncovered);
        let stale: Vec<_> = cases.iter().filter(|c| !fields.contains(c)).collect();
        assert!(stale.is_empty(), "rows of core_fields.inc for fields a start does not read: {:?}", stale);
    }
}

// Harnesses for the Kani verifier (the `rust-proofs` job of `.github/workflows/ci.yml` runs them). Assumed: usize is 64 bits.
#[cfg(kani)]
mod proofs {
    use super::*;

    // The messages of a refusal, which the harnesses do not look at: formatting them is most of the work of the verifier.
    fn refused(_: &str) -> (i32, String) {
        (ARMU_ERR_FORMAT, String::new())
    }
    fn refused_by_limit(_: String) -> (i32, String) {
        (ARMU_ERR_UNIMPL, String::new())
    }

    // A note of the lists under proof, with the least ids and break check_note accepts, the stack at the top of a memory of size, and nothing else.
    fn note_with(
        size: u64,
        taken: Vec<(u64, u64)>,
        lazy: Vec<(u64, u64)>,
        lent: Vec<(u64, u32)>,
        maps: Vec<(u64, u64)>,
    ) -> core::mem::ManuallyDrop<RunNote> {
        // Never dropped: the drop of its lists is no part of the check, and the verifier would unroll it.
        core::mem::ManuallyDrop::new(RunNote {
            pid: 1,
            pgid: 1,
            sid: 1,
            next_pid: 2,
            brk_lo: GUEST_LO,
            brk: GUEST_LO,
            stack_lo: GUEST_LO + size,
            taken,
            lazy,
            lent,
            maps,
            ..RunNote::default()
        })
    }
    // Up to three entries of any value.
    fn list<T: kani::Arbitrary>() -> Vec<T> {
        let mut v = vec![kani::any(), kani::any(), kani::any()];
        v.truncate(kani::any());
        v
    }
    fn memory_size() -> u64 {
        let size: u64 = kani::any();
        kani::assume((crate::ARMU_LINUX_MEMORY_BYTES_MIN..=crate::ARMU_LINUX_MEMORY_BYTES_MAX).contains(&size));
        size
    }

    // check_note, on any lists of up to three taken runs, lazy areas, lent pages and mappings, for a memory of any size the layer has: when it
    // accepts, the taken runs and the mappings are non-empty, page aligned, inside the memory and pairwise apart, so the taken runs hold no more
    // pages than the memory has and the work of hold is bounded by it; the lazy areas are non-empty and pairwise apart; no two lent pages have
    // one address. Not proved here: that a lent page lies in a lazy area and that two have different pages of the block, which
    // GuestMem::restore_lent refuses.
    #[kani::proof]
    #[kani::unwind(6)]
    #[kani::stub(bad, refused)]
    #[kani::stub(limit, refused_by_limit)]
    fn an_accepted_note_has_its_runs_apart_and_inside_the_memory() {
        let size = memory_size();
        let n = note_with(size, list(), list(), list(), list());
        if check_note(&n, size).is_err() {
            return;
        }
        let (lo, hi) = (GUEST_LO, GUEST_LO + size);
        let mut pages = 0;
        for (i, &(a, len)) in n.taken.iter().enumerate() {
            assert!(len != 0 && (a | len) % PAGE == 0 && a >= lo && len <= hi - a);
            assert!(n.taken[i + 1..].iter().all(|&(b, _)| a + len <= b));
            pages += len / PAGE;
        }
        assert!(pages <= size / PAGE);
        for (i, &(a, b)) in n.maps.iter().enumerate() {
            assert!(a < b && (a | b) % PAGE == 0 && a >= lo && b <= hi);
            assert!(n.maps[i + 1..].iter().all(|&(c, _)| b <= c));
        }
        for (i, &(a, b)) in n.lazy.iter().enumerate() {
            assert!(a < b && n.lazy[i + 1..].iter().all(|&(c, _)| b <= c));
        }
        for (i, &(v, _)) in n.lent.iter().enumerate() {
            assert!(n.lent[i + 1..].iter().all(|&(w, _)| v != w));
        }
        kani::cover!(n.taken.len() == 3 && n.lazy.len() == 3 && n.lent.len() == 3 && n.maps.len() == 3);
    }
}
