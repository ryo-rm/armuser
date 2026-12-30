#![forbid(unsafe_code)]
use super::*;
use crate::core_note::{K_HOST, K_PIPE, K_STREAM};
use crate::proc::{valid_id, NO_PARENT};
use armuser_linux_logic::core_note::WaitNote;

pub(super) struct Plan<'a> {
    pub parsed: &'a mut Parsed,
    pub size: u64,
    // Apply each verdict only after the operations that have precedence over it.
    pub memory: Start<()>,
    pub ids: Start<[i64; 4]>,
    pub threads: Start<()>,
}

fn memory_size(n: &RunNote, config_size: u64) -> Start<u64> {
    let ok = n.memory_bytes.is_multiple_of(65536)
        && (crate::ARMU_LINUX_MEMORY_BYTES_MIN..=crate::ARMU_LINUX_MEMORY_BYTES_MAX).contains(&n.memory_bytes)
        && usize::try_from(n.memory_bytes).is_ok();
    if !ok {
        return Err(bad("the note ARMUSER names a memory size the layer does not have"));
    }
    if n.memory_bytes > config_size {
        return Err(bad("the note ARMUSER names more memory than memory_bytes of the configuration"));
    }

    Ok(n.memory_bytes)
}

fn leader(n: &mut RunNote, ps: Option<&ProcessInfo>, size: Option<usize>, threads: &[CoreThreadState]) -> Start<()> {
    // A foreign core can omit or truncate NT_PRPSINFO. Our writer always gives the full arm64 descriptor.
    if size.is_some_and(|len| len != ProcessInfo::SIZE) || ps.is_some_and(|p| !p.name.contains(&0)) {
        return Err(bad("invalid NT_PRPSINFO size or unterminated leader name"));
    }
    if !n.threads.iter().any(|t| t.tid == n.pid) && ps.is_none_or(|p| p.ids[0] != n.pid) {
        return Err(bad("the core lacks NT_PRPSINFO for its departed leader"));
    }
    // Before task counters, version 1 wrote the original parent in every note. Detach only a consistent external parent.
    if n.version == 1 && n.tasks.is_none() && n.ppid > crate::proc::NO_PARENT {
        if !valid_id(n.ppid)
            || n.ppid == n.pid
            || n.threads.iter().any(|t| t.tid == n.ppid)
            || ps.is_none_or(|p| p.ids != [n.pid, n.ppid, n.pgid, n.sid])
            || threads.iter().any(|t| i64::from(t.ppid) != n.ppid)
        {
            return Err(bad("inconsistent parent in a version 1 core"));
        }
        n.ppid = crate::proc::NO_PARENT;
    }

    Ok(())
}

fn standard_ids(ps: Option<&ProcessInfo>, threads: &[CoreThreadState]) -> Start<[i64; 4]> {
    let mut ids = ps.map_or([0; 4], |p| p.ids);
    if ids == [0; 4] {
        let t = threads.first().ok_or_else(|| bad("invalid thread count"))?;
        ids = [t.tid, t.ppid, t.pgrp, t.sid].map(i64::from);
        if ids[0] == 0 {
            ids[0] = crate::proc::FIRST_PID;
        }
    }
    let [pid, ppid, pgid, sid] = ids;
    // The original parent of a foreign process does not participate in the restart.
    if valid_id(ppid) && ppid != pid && !threads.iter().any(|t| i64::from(t.tid) == ppid) {
        ids[1] = NO_PARENT;
    }
    check_process(pid, ids[1], pgid, sid)?;
    Ok(ids)
}

fn signal_counts(n: &RunNote) -> Start<()> {
    if n.infos.is_empty() {
        return Ok(());
    }
    let count = n.threads.len().checked_add(1).ok_or_else(no_memory)?;
    let mut counts = vec![0u8; count];
    for s in &n.infos {
        let Some(count) = counts.get_mut(index(s.thread)?) else { continue };
        if *count == 64 {
            return Err(bad("more than 64 signal records for one process or thread"));
        }
        *count = count.saturating_add(1);
    }
    Ok(())
}

impl Parsed {
    pub(super) fn validate(&mut self, first: &Proc) -> Start<Plan<'_>> {
        let mut size = first.size;
        let (memory, ids, threads) = if let Some(n) = self.note.as_mut() {
            size = memory_size(n, size)?;
            if n.uid != first.uid || n.gid != first.gid {
                return Err(bad("the note ARMUSER names another user or group than the configuration"));
            }
            check_carried(n, self.threads.len())?;
            leader(n, self.ps.as_ref(), self.ps_size, &self.threads)?;
            (check_note(n, size), Ok([n.pid, n.ppid, n.pgid, n.sid]), signal_counts(n))
        } else {
            let ids = standard_ids(self.ps.as_ref(), &self.threads);
            let threads = match &ids {
                Ok([pid, ..]) => check_tids(self.threads.iter().map(|t| if t.tid == 0 { *pid } else { i64::from(t.tid) })),
                Err(_) => Ok(()),
            };
            (Ok(()), ids, threads)
        };
        Ok(Plan { parsed: self, size, memory, ids, threads })
    }
}

// What the note says the process had that a run started from it does not carry.
fn check_carried(n: &RunNote, threads: usize) -> Start<()> {
    let named = [
        (core_note::F_TIMERS, "POSIX timers"),
        (core_note::F_SHARED, "a shared mapping that can be written"),
        (core_note::F_VFORK, "a vfork in progress"),
        (core_note::F_QUEUED, "queued real-time signals"),
        (core_note::F_CHILDREN, "child processes, running or not yet waited for"),
        (core_note::F_NAMELESS, "a working directory or an open file whose name was removed"),
    ];
    if let Some((_, what)) = named.iter().find(|(bit, _)| n.flags & bit != 0) {
        return Err(limit(format!("the process had {}", what)));
    }
    if n.threads.len() != threads {
        return Err(bad("the note ARMUSER names another number of threads than the core"));
    }
    if let Some(t) = n.threads.iter().find(|t| t.wait == WaitNote::Uncarried) {
        return Err(limit(format!(
            "thread {} waits in a host call, a vfork, a terminal read, a socket transfer, a partial write, \
             a call on a closed or replaced descriptor or a wait with a result to return",
            t.tid
        )));
    }
    if let Some(f) = n.files.iter().position(|f| ![K_STREAM, K_HOST, K_PIPE].contains(&f.kind)) {
        let fd = n.fds.iter().find(|d| usize::try_from(d.file) == Ok(f)).map_or(-1, |d| i64::from(d.fd));
        return Err(limit(format!("descriptor {} is an eventfd, an epoll set, a socket or another file the core does not carry", fd)));
    }
    Ok(())
}

// A core restores just one process. A parent link can only end at a no-parent value.
fn check_process(pid: i64, ppid: i64, pgid: i64, sid: i64) -> Start<()> {
    if ![pid, pgid, sid].into_iter().all(valid_id) {
        return Err(bad("the core names an invalid process, group or session id"));
    }
    if pid == ppid || !matches!(ppid, 0 | crate::proc::NO_PARENT) {
        return Err(bad("the core names itself or an absent process as its parent"));
    }
    Ok(())
}

// What the note says of the process, against what the layer assumes of one it made itself: ids below the pid_max of Linux, a break and a stack inside the
// memory, mappings in order and apart, no two threads of one tid. The note is the file's, and the layer's code does arithmetic on these.
pub(super) fn check_note(n: &RunNote, size: u64) -> Start<()> {
    let (lo, hi) = (GUEST_LO, memory_end(size)?);
    check_process(n.pid, n.ppid, n.pgid, n.sid)?;
    // Older notes can point one past the last usable id. Only the cursor may equal pid_max.
    if !(1..=crate::proc::PID_LIMIT).contains(&n.next_pid) {
        return Err(bad("the note ARMUSER names an id past the pid_max of Linux"));
    }
    if !(lo <= n.brk_lo && n.brk_lo <= n.brk && n.brk <= n.stack_lo && n.stack_lo <= hi && n.image.lo <= n.image.hi) {
        return Err(bad("the note ARMUSER names a program break, a stack or an image out of order or outside the memory"));
    }
    let l = n.layout;
    let image = |(a, b)| (a, b) == (0, 0) || (n.image.lo <= a && a <= b && b <= n.image.hi && b <= hi);
    let stack = (l.sp, l.arg_start, l.env_start, l.env_end) == (0, 0, 0, 0)
        || (n.stack_lo <= l.sp && l.sp <= l.arg_start && l.arg_start <= l.env_start && l.env_start <= l.env_end && l.env_end <= hi);
    if !image(l.code) || !image(l.data) || !stack {
        return Err(bad("the note ARMUSER names bounds outside the image or the initial stack"));
    }
    // sigaltstack leaves a stack of MINSIGSTKSZ bytes or more, or none.
    if n.threads.iter().any(|t| t.alt != (0, 0) && t.alt.1 < crate::thread::MINSIGSTKSZ) {
        return Err(bad("the note ARMUSER names an alternate signal stack smaller than sigaltstack allows"));
    }
    runs(n, hi)?;
    mappings(n, hi)?;
    check_tids(n.threads.iter().map(|t| t.tid))
}

fn runs(n: &RunNote, hi: u64) -> Start<()> {
    let lo = GUEST_LO;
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
        let Some(end) = a.checked_add(len).filter(|&end| len != 0 && a >= floor && end <= hi && (a | len).is_multiple_of(PAGE)) else {
            return Err(bad("the note ARMUSER names taken pages out of order, overlapping, unaligned or outside the memory"));
        };
        floor = end;
    }
    let mut floor = 0;
    for &(a, b) in &n.lazy {
        if !(a < b && a >= floor) {
            return Err(bad("the note ARMUSER names lazy areas out of order or overlapping"));
        }
        floor = b;
    }
    if n.lazy.len() > crate::guest::MAX_AREAS || n.lent.array_windows().any(|[a, b]| a.0 >= b.0) {
        return Err(bad("the note ARMUSER names more lazy areas than a process has, or lent pages out of order"));
    }
    Ok(())
}

fn mappings(n: &RunNote, hi: u64) -> Start<()> {
    // What every fork copies is bounded by what a process of the layer has. The decoder bounds the mappings and their names.
    if n.ranges.iter().any(|r| r.len() > crate::guest::MAX_AREAS) {
        return Err(bad("the note ARMUSER names more ranges of mappings than a process has"));
    }
    // The cpu time is read as a signed count of nanoseconds, and no process runs for 2^63 of them.
    if n.clock.is_some_and(|(_, cpu)| cpu > i64::MAX.cast_unsigned()) {
        return Err(bad("the note ARMUSER names a cpu time past the largest of a clock"));
    }
    if n.vm.iter().any(|(a, s)| !(*a < s.end && (*a | s.end).is_multiple_of(PAGE) && s.end <= crate::guest::LAZY_HI)) {
        return Err(bad("the note ARMUSER names a mapping that is empty, unaligned or outside the address space"));
    }
    let mut floor = 0;
    for &(a, b, bits) in &n.guards {
        if !(a < b && a >= floor && (a | b).is_multiple_of(PAGE) && b <= crate::guest::LAZY_HI && GuestMem::guard_bits(bits)) {
            return Err(bad("the note ARMUSER names protected ranges out of order, overlapping, unaligned or of no protection"));
        }
        floor = b;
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
    Ok(())
}

fn check_tids(ids: impl Iterator<Item = i64>) -> Start<()> {
    let mut tids: Vec<i64> = ids.collect();
    tids.sort_unstable();
    if !tids.iter().copied().all(crate::proc::valid_tid) {
        return Err(bad("the core names an invalid or reserved thread id"));
    }
    if tids.array_windows().any(|[a, b]| a == b) {
        return Err(bad("two threads of the core have one thread id"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parent_must_be_outside_the_restored_process() {
        for ppid in [0, NO_PARENT] {
            assert!(check_process(100, ppid, 100, 100).is_ok());
        }
        for ppid in [-1, 100, 101] {
            assert_eq!(check_process(100, ppid, 100, 100).unwrap_err().0, ARMU_ERR_FORMAT);
        }
        assert!(check_process(NO_PARENT, NO_PARENT, 100, 100).is_err());
    }
    #[test]
    fn task_ids_cannot_be_reserved_repeated_or_out_of_range() {
        for ids in [[1, 2], [0, 2], [2, 2], [2, crate::proc::PID_LIMIT]] {
            assert_eq!(check_tids(ids.into_iter()).unwrap_err().0, ARMU_ERR_FORMAT);
        }
        assert!(check_tids([3, 2].into_iter()).is_ok());
    }
}
