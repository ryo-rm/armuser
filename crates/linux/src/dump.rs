// The core file of a process (include/armuser/diagnostics.h, "Core file"): the writer of the ELF crate with what only the layer knows, the ids and
// signal state of the threads, the process information, the auxiliary vector, the file mappings and the signal that ended the process. The
// mappings are what the memory report lists; their pages are read without being brought in, so a run with a page source keeps what it keeps.
use crate::guest::GuestMem;
use crate::report::Mapping;
use crate::syscall::calls::identity_state::creds;
use crate::thread::{Thread, Wait};
use crate::{shared_of, ArmuLinux, Proc, ARMU_LINUX_SIGNAL};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_FORMAT, ARMU_OK};
use armuser_elf::{CoreMemory, CoreNote, CoreRange, CoreSink, CoreThread, ARMU_ELF_CORE_EMPTY};
use armuser_linux_logic::core_note::standard::{FileMap, ProcessInfo, ProcessState, NT_AUXV, NT_FILE, NT_PRPSINFO, NT_SIGINFO};
use core::ffi::c_void;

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
        match unsafe { (self.f)(self.user, offset, bytes.as_ptr().cast(), bytes.len()) } {
            ARMU_OK => Ok(()),
            r if r < 0 => Err(r),
            _ => Err(ARMU_ERR_ARG),
        }
    }
}

fn id(v: i64) -> i32 {
    i32::try_from(v).unwrap_or(0)
}

fn prpsinfo(q: &Proc) -> Vec<u8> {
    let state = if matches!(q.job, crate::proc::Job::Stopped(_)) { ProcessState::Stopped } else { ProcessState::Running };
    let [user, group] = creds(q);
    let mut name = q.leader_comm();
    name[15] = 0;
    let mut args = [0; 80];
    for (dst, &src) in args.iter_mut().take(79).zip(&q.psargs) {
        *dst = src;
    }
    ProcessInfo { ids: [q.pid, q.ppid, q.pgid, q.sid], name, args }.encode(state, [user.real, group.real])
}

fn file_note(maps: &[Mapping]) -> Result<Vec<u8>, i32> {
    let files: Vec<_> = maps
        .iter()
        .filter(|m| m.kind == 0)
        .filter_map(|m| {
            let name = m.name.as_deref().filter(|name| !name.is_empty())?;
            Some(FileMap { start: m.start, end: m.end, offset: m.offset, name })
        })
        .collect();
    FileMap::encode(&files).ok_or(ARMU_ERR_FORMAT)
}

struct SignalInfo {
    signal: i32,
    code: i32,
    addr: u64,
}
impl SignalInfo {
    fn of(run: &ArmuLinux, q: &Proc) -> Self {
        let ended = run.result == ARMU_LINUX_SIGNAL && run.ended_pid == q.pid;
        let signal = if ended { run.signal } else { 0 };
        let (code, addr) = match q.fault {
            Some((sig, code, addr)) if sig == signal => (code, addr),
            _ => (0, 0),
        };

        Self { signal, code, addr }
    }

    fn encode(&self) -> [u8; 128] {
        let mut bytes = [0; 128];
        bytes[0..4].copy_from_slice(&self.signal.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.code.to_le_bytes());
        bytes[16..24].copy_from_slice(&self.addr.to_le_bytes());
        bytes
    }
}

impl Thread {
    pub(crate) fn completed_futex(&self) -> Option<i64> {
        self.done.filter(|_| matches!(self.wait, Wait::Futex { .. }))
    }
}

fn threads<'a>(q: &'a Proc, info: &SignalInfo) -> Vec<CoreThread<'a>> {
    q.each_thread()
        .enumerate()
        .map(|(i, t)| CoreThread {
            regs: t.core.state(),
            tid: id(t.tid),
            ppid: id(q.ppid),
            pgrp: id(q.pgid),
            sid: id(q.sid),
            signal: if i == 0 { info.signal } else { 0 },
            code: if i == 0 { info.code } else { 0 },
            pending: t.pending | q.pending,
            blocked: t.sigmask,
        })
        .collect()
}

fn ranges(q: &Proc, maps: &[Mapping]) -> Result<Vec<CoreRange>, i32> {
    maps.iter()
        .map(|m| {
            Ok(CoreRange {
                start: m.start,
                size: m.end.checked_sub(m.start).ok_or(ARMU_ERR_FORMAT)?,
                prot: u32::from(m.prot),
                // A mapping without a page of memory, as a kernel leaves an anonymous mapping nothing has touched: no contents, not even holes.
                flags: if q.mem.held_range(m.start, m.end) == 0 { ARMU_ELF_CORE_EMPTY } else { 0 },
            })
        })
        .collect()
}

fn write(run: &ArmuLinux, q: &Proc, sink: &mut dyn CoreSink) -> Result<u64, i32> {
    let signal = SignalInfo::of(run, q);
    // A wake can arrive before the waiter's next turn. Repeating its svc would lose the wake.
    let completed: Vec<_> = q
        .each_thread()
        .enumerate()
        .filter_map(|(i, t)| {
            let result = t.completed_futex()?;
            let mut regs = armuser_core::CpuState { pc: t.core.pc().wrapping_add(4), ..*t.core.state() };
            regs.x[0] = result.cast_unsigned();
            Some((i, regs))
        })
        .collect();
    let mut threads = threads(q, &signal);
    for (i, regs) in &completed {
        threads.get_mut(*i).ok_or(ARMU_ERR_FORMAT)?.regs = regs;
    }
    let maps = q.mappings();
    let ranges = ranges(q, &maps)?;
    let info = prpsinfo(q);
    let files = file_note(&maps)?;
    let siginfo = signal.encode();
    let mut notes = vec![CoreNote { name: b"CORE", kind: NT_PRPSINFO, desc: &info }];
    if signal.signal != 0 {
        notes.push(CoreNote { name: b"CORE", kind: NT_SIGINFO, desc: &siginfo });
    }
    notes.push(CoreNote { name: b"CORE", kind: NT_AUXV, desc: &q.auxv });
    notes.push(CoreNote { name: b"CORE", kind: NT_FILE, desc: &files });
    // What a standard core does not hold, under a name of armuser's own that other readers skip (core_note.rs).
    let run_note = crate::core_note::encode(run, q)?;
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
    let mut n = 0;
    let r = (*p).inbound(crate::inbound::Inbound::CoreWrite { pid, sink: &mut Sink { f, user }, size: &mut n });
    if r == ARMU_OK && !size.is_null() {
        size.write(n);
    }
    r
}

pub(crate) fn export(run: &mut ArmuLinux, pid: i64, sink: &mut dyn CoreSink, size: &mut u64) -> i32 {
    let Some(q) = run.procs.iter().find(|q| q.pid == pid) else { return ARMU_ERR_ARG };
    #[cfg(feature = "aarch32")]
    if q.mem.is_arm() {
        run.set_message("core export of ARM EABI thread state is unsupported");
        return crate::ARMU_ERR_UNIMPL;
    }
    // The page source may be called: a function of it that calls the layer on this run finds the run taken, as inside a step.
    run.state.running.set(true);
    let r = write(run, q, sink);
    run.state.running.set(false);
    match r {
        Ok(n) => {
            *size = n;
            ARMU_OK
        }
        Err(code) => code,
    }
}
