// The core file of a process (include/armuser/diagnostics.h, "Core file"): the writer of the ELF crate with what only the layer knows, the ids and
// signal state of the threads, the process information, the auxiliary vector, the file mappings and the signal that ended the process. The
// mappings are what the memory report lists; their pages are read without being brought in, so a run with a page source keeps what it keeps.
use crate::guest::GuestMem;
use crate::syscall::calls::identity_state::creds;
use crate::{shared_of, ArmuLinux, Proc, ARMU_LINUX_SIGNAL, PAGE};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_OK};
use armuser_elf::{CoreMemory, CoreNote, CoreRange, CoreSink, CoreThread, ARMU_ELF_CORE_EMPTY};
use std::ffi::c_void;

const NT_PRPSINFO: u32 = 3;
const NT_AUXV: u32 = 6;
const NT_SIGINFO: u32 = 0x5349_4749;
const NT_FILE: u32 = 0x4649_4c45;

struct Pages<'a>(&'a GuestMem);
impl CoreMemory for Pages<'_> {
    fn page(&mut self, addr: u64, out: &mut [u8]) -> Result<bool, i32> {
        self.0.dump_page(addr, out)
    }
}

type SinkFn = unsafe extern "C" fn(user: *mut c_void, offset: u64, bytes: *const c_void, n: usize) -> i32;
struct Sink {
    f: SinkFn,
    user: *mut c_void,
}
impl CoreSink for Sink {
    #[allow(unsafe_code)]
    fn put(&mut self, offset: u64, bytes: &[u8]) -> Result<(), i32> {
        // The function and its user pointer are the caller's, for the length of the call (diagnostics.h).
        match unsafe { (self.f)(self.user, offset, bytes.as_ptr() as *const c_void, bytes.len()) } {
            ARMU_OK => Ok(()),
            r if r < 0 => Err(r),
            _ => Err(ARMU_ERR_ARG),
        }
    }
}

fn id(v: i64) -> i32 {
    i32::try_from(v).unwrap_or(0)
}

// struct elf_prpsinfo of Linux on arm64, 136 bytes.
fn prpsinfo(q: &Proc) -> Vec<u8> {
    let mut b = vec![0u8; 136];
    b[1] = b'R';
    let c = creds(q);
    b[16..20].copy_from_slice(&c[0].real.to_le_bytes());
    b[20..24].copy_from_slice(&c[1].real.to_le_bytes());
    for (i, v) in [q.pid, q.ppid, q.pgid, q.sid].into_iter().enumerate() {
        b[24 + 4 * i..28 + 4 * i].copy_from_slice(&id(v).to_le_bytes());
    }
    let leader = q.each_thread().find(|t| t.tid == q.pid).unwrap_or(&q.th);
    let name = leader.comm.iter().take_while(|&&c| c != 0).copied().take(15).collect::<Vec<u8>>();
    b[40..40 + name.len()].copy_from_slice(&name);
    let args = &q.psargs[..q.psargs.len().min(79)];
    b[56..56 + args.len()].copy_from_slice(args);
    b
}

// NT_FILE: the count, the page size, then start, end and offset in pages of each mapping of a file, then their names.
fn file_note(maps: &[crate::report::Mapping]) -> Vec<u8> {
    let files: Vec<_> = maps.iter().filter(|m| m.kind == 0 && m.name.as_ref().is_some_and(|n| !n.is_empty())).collect();
    let mut b = Vec::new();
    for w in [files.len() as u64, PAGE] {
        b.extend_from_slice(&w.to_le_bytes());
    }
    for m in &files {
        for w in [m.start, m.end, m.offset / PAGE] {
            b.extend_from_slice(&w.to_le_bytes());
        }
    }
    for m in &files {
        b.extend_from_slice(m.name.as_deref().unwrap_or(b""));
        b.push(0);
    }
    b
}

fn write(run: &ArmuLinux, q: &Proc, sink: &mut dyn CoreSink) -> Result<u64, i32> {
    let ended = run.result == ARMU_LINUX_SIGNAL && run.ended_pid == q.pid;
    let signal = if ended { run.signal } else { 0 };
    let (code, addr) = match q.fault {
        Some((sig, code, addr)) if sig == signal => (code, addr),
        _ => (0, 0),
    };
    let threads: Vec<CoreThread> = q
        .each_thread()
        .enumerate()
        .map(|(i, t)| CoreThread {
            regs: t.core.state(),
            tid: id(t.tid),
            ppid: id(q.ppid),
            pgrp: id(q.pgid),
            sid: id(q.sid),
            signal: if i == 0 { signal } else { 0 },
            code: if i == 0 { code } else { 0 },
            pending: t.pending | q.pending,
            blocked: t.sigmask,
        })
        .collect();
    let maps = q.mappings();
    let ranges: Vec<CoreRange> = maps
        .iter()
        .map(|m| CoreRange {
            start: m.start,
            size: m.end - m.start,
            prot: m.prot as u32,
            // A mapping without a page of memory, as a kernel leaves an anonymous mapping nothing has touched: no contents, not even holes.
            flags: if q.mem.held_range(m.start, m.end) == 0 { ARMU_ELF_CORE_EMPTY } else { 0 },
        })
        .collect();
    let info = prpsinfo(q);
    let files = file_note(&maps);
    let mut siginfo = vec![0u8; 128];
    siginfo[0..4].copy_from_slice(&signal.to_le_bytes());
    siginfo[8..12].copy_from_slice(&code.to_le_bytes());
    siginfo[16..24].copy_from_slice(&addr.to_le_bytes());
    let mut notes = vec![CoreNote { name: b"CORE", kind: NT_PRPSINFO, desc: &info }];
    if signal != 0 {
        notes.push(CoreNote { name: b"CORE", kind: NT_SIGINFO, desc: &siginfo });
    }
    notes.push(CoreNote { name: b"CORE", kind: NT_AUXV, desc: &q.auxv });
    notes.push(CoreNote { name: b"CORE", kind: NT_FILE, desc: &files });
    // What a standard core does not hold, under a name of armuser's own that other readers skip (core_note.rs).
    let run_note = crate::core_note::encode(run, q);
    notes.push(CoreNote { name: crate::core_note::NOTE_NAME, kind: crate::core_note::NOTE_TYPE, desc: &run_note });
    armuser_elf::write_core(&threads, &ranges, &notes, &mut Pages(&q.mem), sink)
}

/// `armu_linux_core_write` of `include/armuser/diagnostics.h`: the core file of a live process, to the sink.
///
/// # Safety
/// The pointers are as the header says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_core_write(p: *mut ArmuLinux, pid: i64, sink: Option<SinkFn>, user: *mut c_void, size: *mut u64) -> i32 {
    let Some(f) = sink.filter(|_| !p.is_null()) else { return ARMU_ERR_ARG };
    if shared_of(p).running.get() {
        return ARMU_ERR_BUSY;
    }
    let run = &*p;
    let Some(q) = run.procs.iter().find(|q| q.pid == pid) else { return ARMU_ERR_ARG };
    #[cfg(feature = "aarch32")]
    if q.mem.is_arm() {
        (*p).set_message("core export of ARM EABI thread state is unsupported");
        return crate::ARMU_ERR_UNIMPL;
    }
    // The page source may be called: a function of it that calls the layer on this run finds the run taken, as inside a step.
    shared_of(p).running.set(true);
    let r = write(run, q, &mut Sink { f, user });
    shared_of(p).running.set(false);
    match r {
        Ok(n) => {
            if !size.is_null() {
                size.write(n);
            }
            ARMU_OK
        }
        Err(code) => code,
    }
}
