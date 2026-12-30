// Start a single process from a checked ELF core. Guest pages stay in the caller's file until first access.
use crate::core_note::{self, RunNote};
use crate::guest::GuestMem;
use crate::host::Host;
use crate::proc::{pid_cursor, TaskStats, MAX_TASKS};
use crate::{shared_of, ArmuLinux, Proc, GUEST_LO, PAGE};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_ERR_FORMAT, ARMU_ERR_NOMEM, ARMU_ERR_STATE, ARMU_ERR_UNIMPL, ARMU_OK};
use armuser_elf::{CoreFile, CoreThreadState};
use armuser_linux_logic::core_note::standard::{normalized, AuxVector, FileMap, ProcessInfo};
use armuser_linux_logic::errno::Errno;
use core::ffi::c_void;

mod files;
mod memory;
mod pages;
mod parse;
mod source;
mod standard;
mod threads;
mod validate;
use parse::{Parsed, Segment};
pub(crate) use source::CoreSource;
use source::Source;
use validate::Plan;

type Start<T> = Result<T, (i32, String)>;
type FileFn = unsafe extern "C" fn(user: *mut c_void, offset: u64, dst: *mut c_void, n: usize) -> i32;

fn no_memory() -> (i32, String) {
    (ARMU_ERR_NOMEM, "no memory to start a run from the core".to_string())
}
fn bad(why: &str) -> (i32, String) {
    (ARMU_ERR_FORMAT, format!("the core file is malformed: {}", why))
}
fn limit(why: String) -> (i32, String) {
    (ARMU_ERR_UNIMPL, format!("unimplemented start from a core file: {}", why))
}

fn source_busy() -> (i32, String) {
    (ARMU_ERR_STATE, "armu_linux_exec_core: the run has a page source already".into())
}

fn index(n: u32) -> Start<usize> {
    usize::try_from(n).map_err(|_| bad("invalid record index"))
}

fn wide(n: usize) -> Start<u64> {
    u64::try_from(n).map_err(|_| no_memory())
}

fn memory_end(size: u64) -> Start<u64> {
    GUEST_LO.checked_add(size).ok_or_else(|| bad("the note ARMUSER names a memory size the layer does not have"))
}

pub(crate) fn auxv_entry(auxv: &[u8], kind: u64) -> Option<u64> {
    AuxVector::entry(auxv, kind)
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

fn initial(k: &ArmuLinux) -> Start<&Proc> {
    if k.result != 0 {
        return Err((ARMU_ERR_STATE, "armu_linux_exec_core: the run has ended".to_string()));
    }
    let Some(first) = k.procs.first().filter(|f| !f.has_program() && k.procs.len() == 1) else {
        return Err((ARMU_ERR_STATE, "armu_linux_exec_core: the run has its program already".to_string()));
    };
    if k.state.source.on() {
        return Err(source_busy());
    }
    if first.mem.recording() {
        return Err(limit("of a run that records first touches (first_touch_frames)".to_string()));
    }

    Ok(first)
}

fn start(k: &mut ArmuLinux, read: FileFn, user: *mut c_void, size: u64) -> Start<()> {
    let first = initial(k)?;
    let source = Source { host: first.h, read, user };
    let mut parsed = Parsed::read(&mut source.reader(), size)?;
    let plan = parsed.validate(first)?;
    let restored = plan.build(first, source)?;
    restored.publish(k, parsed.note.as_ref())
}

struct Restored {
    process: Box<Proc>,
    offset: Option<i64>,
    statuses: files::Statuses,
    tasks: TaskStats,
    cursor: i64,
}

impl Plan<'_> {
    fn build(self, first: &Proc, source: Source) -> Start<Restored> {
        // A process with an installed source starts with empty frames. Its standard streams
        // share ownership with the original process even if a later check fails.
        source.install()?;
        let mut q = Proc::bare(first.h, self.size, first.uid, first.gid, first.code_chunk_insns)
            .map_err(|code| (code, "no memory for the process of the core".to_string()))?;
        q.fds = first.fds.clone();
        let core = self.parsed;
        let files = core.files.as_deref().map_err(Clone::clone)?;
        self.memory?;
        let (offset, statuses) = match core.note.as_ref() {
            Some(n) => memory::restore(&mut q, n)?,
            None => {
                standard::restore(&mut q, core, files)?;
                (None, Vec::new())
            }
        };
        pages::populate(&mut q, core, files)?;
        if let Some(auxv) = core.auxv.take() {
            q.auxv = auxv.0;
        }
        if let Some(ps) = &core.ps {
            q.psargs = ps.args.iter().take_while(|&&c| c != 0).copied().collect();
            q.departed_leader_comm = threads::comm_of(&ps.name);
            if core.note.is_none() {
                q.th.comm = q.departed_leader_comm;
            }
        }
        [q.pid, q.ppid, q.pgid, q.sid] = self.ids?;
        threads::restore(&mut q, core)?;
        self.threads?;
        if let Some(n) = &core.note {
            threads::signals(&mut q, n)?;
        }
        Restored::finish(q, core.note.as_ref(), offset, statuses)
    }
}

impl Restored {
    fn finish(mut q: Box<Proc>, note: Option<&RunNote>, offset: Option<i64>, statuses: files::Statuses) -> Start<Self> {
        if q.pending & (1 << 8) != 0 || q.each_thread().any(|t| t.pending & (1 << 8) != 0) {
            q.job = crate::proc::Job::Killed;
        }
        let highest = q.each_thread().map(|t| t.tid).fold(q.pid, i64::max);
        let cursor = match note {
            Some(n) => n.next_pid,
            None => highest.checked_add(1).ok_or_else(|| bad("invalid process id"))?,
        };
        // Without creation history only named tasks, including a departed leader, can be counted.
        let tasks = match note.and_then(|n| n.tasks) {
            Some(tasks) => tasks,
            None => {
                let departed = !q.each_thread().any(|t| t.tid == q.pid);
                let created = wide(q.threads())?.checked_add(u64::from(departed)).ok_or_else(no_memory)?;
                TaskStats { created, last_pid: highest }
            }
        };
        Ok(Self { process: q, offset, statuses, tasks, cursor })
    }

    fn publish(self, k: &mut ArmuLinux, note: Option<&RunNote>) -> Start<()> {
        let old = k.procs.first_mut().ok_or_else(|| (ARMU_ERR_STATE, "the run has no process".into()))?;
        // Commit clock and stream changes only after all checks and host calls have succeeded.
        k.tasks = self.tasks;
        if let Some(offset) = self.offset {
            let state = self.process.h.state();
            if let Some((mono, elapsed)) = note.and_then(|n| n.clock.map(|(mono, _)| (mono, n.elapsed_ns))) {
                state.start_ns.set(mono.saturating_sub(elapsed));
                state.mono_last.set(mono);
            }
            state.mono_offset.set(offset);
        }
        for (stream, status) in self.statuses {
            stream.status.set(status);
        }
        drop(core::mem::replace(old, self.process));
        GuestMem::forget_spare();
        (k.eng, k.cpu, k.st) = old.machine.handles();
        k.next_pid = pid_cursor(self.cursor);
        if let Some(n) = note {
            let [stretch, ran, left, _, calls, turn] = n.sched;
            k.stretch = stretch.clamp(crate::FIRST_STRETCH, crate::SLICE);
            k.turn_ran = ran.min(crate::SLICE);
            k.stretch_left = left.min(crate::SLICE);
            // Carried waits restart at their calls. No waiting turn has run yet.
            k.waiting = 0;
            k.calls = u32::try_from(calls).unwrap_or(u32::MAX).min(crate::CALLS_PER_TURN);
            // Older readers take the host word before clamping the index to the restored threads.
            let mask = u64::try_from(usize::MAX).unwrap_or(u64::MAX);
            old.turn = usize::try_from(turn & mask).unwrap_or(usize::MAX).min(old.rest.len());
            old.futex_seq = n.futex_seq;
        }
        k.cur = 0;
        Ok(())
    }
}

// Harnesses for the Kani verifier (the `rust-proofs` job of `.github/workflows/ci.yml` runs them). Assumed: usize is 64 bits.
#[cfg(kani)]
mod proofs {
    use super::validate::check_note;
    use super::*;

    // The messages of a refusal, which the harnesses do not look at: formatting them is most of the work of the verifier.
    fn refused(_: &str) -> (i32, String) {
        (ARMU_ERR_FORMAT, String::new())
    }
    fn refused_by_limit(_: String) -> (i32, String) {
        (ARMU_ERR_UNIMPL, String::new())
    }

    // A note of the lists under proof, with the least ids and break check_note accepts, the stack at the top of a memory of size, and nothing else.
    fn note_with(size: u64) -> core::mem::ManuallyDrop<RunNote> {
        // Never dropped: the drop of its lists is no part of the check, and the verifier would unroll it.
        core::mem::ManuallyDrop::new(RunNote {
            pid: 1,
            pgid: 1,
            sid: 1,
            next_pid: 2,
            brk_lo: GUEST_LO,
            brk: GUEST_LO,
            stack_lo: GUEST_LO + size,
            taken: list(),
            lazy: list(),
            lent: list(),
            maps: list(),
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
        let n = note_with(size);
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
