#![forbid(unsafe_code)]
use super::files::{files_of, Statuses};
use super::*;
use crate::syscall::calls::identity_state::Cred;

fn refused() -> (i32, String) {
    bad("the note ARMUSER names memory the process cannot have")
}

// Older loaders took the whole image and recorded it as one file range. Only gaps between its load segments can be padding.
fn restore_image_span(q: &mut Proc, n: &RunNote, a: u64, b: u64) -> bool {
    if (a, b) != (n.image.lo, crate::page_up(n.image.hi))
        || n.image.hi != n.brk_lo
        || !n.taken.iter().any(|&(lo, len)| lo <= a && lo.checked_add(len).is_some_and(|end| b <= end))
        || !q.vm.holds(a)
        || b.checked_sub(1).is_none_or(|last| !q.vm.holds(last))
        || n.maps.iter().any(|&(lo, hi)| lo < b && a < hi)
    {
        return false;
    }
    let mut at = a;
    for (lo, hi, _) in q.vm.slice(a, b) {
        if at < lo {
            q.mem.give(at, lo.abs_diff(at));
        }
        q.filed.push((lo, hi));
        at = hi;
    }
    true
}

fn allocate(q: &mut Proc, n: &RunNote) -> Start<()> {
    let hi = memory_end(q.size)?;
    if n.lazy.iter().any(|&(a, _)| a < hi) {
        if !n.maps.is_empty() || !n.taken.is_empty() {
            return Err(refused());
        }
        q.use_page_map().map_err(|_| no_memory())?;
    }
    for &(a, b) in &n.lazy {
        if !q.mem.lazy_map(a, b) {
            return Err(refused());
        }
    }
    // In the order of the block, so that its sorted books only grow at their end.
    let mut lent = Vec::new();
    lent.try_reserve_exact(n.lent.len()).map_err(|_| no_memory())?;
    lent.extend(n.lent.iter().map(|&(v, page)| (page, v)));
    lent.sort_unstable();
    let mut lent = lent.into_iter().peekable();
    for &(a, len) in &n.taken {
        let first = a.abs_diff(GUEST_LO) / PAGE;
        while let Some((page, v)) = lent.next_if(|&(page, _)| u64::from(page) < first) {
            lend(q, v, page)?;
        }
        if !q.mem.hold(a, len) {
            return Err(refused());
        }
    }
    lent.try_for_each(|(page, v)| lend(q, v, page))
}

fn lend(q: &mut Proc, v: u64, page: u32) -> Start<()> {
    q.mem.restore_lent(v, page).then_some(()).ok_or_else(refused)
}

fn process(q: &mut Proc, n: &RunNote) -> Start<()> {
    (q.pid, q.ppid, q.pgid, q.sid) = (n.pid, n.ppid, n.pgid, n.sid);
    q.job = n.stop.map_or(crate::proc::Job::Running, crate::proc::Job::Stopped);
    q.umask = n.umask & 0o777;
    q.identity.caps = n.caps.map(|sets| sets.within(Cred { real: q.uid, eff: q.uid, saved: q.uid, fs: q.uid }));
    q.no_new_privs = n.flags & core_note::F_NO_NEW_PRIVS != 0;
    q.thp_disable = n.flags & core_note::F_THP_DISABLE != 0;
    q.execed = n.flags & core_note::F_EXECED != 0;
    (q.brk_lo, q.brk, q.stack_lo) = (n.brk_lo, n.brk, n.stack_lo);
    q.image = n.image;
    q.layout = n.layout;
    if q.image.hi == 0 {
        return Err(bad("the note ARMUSER names no program"));
    }
    q.pending = n.pending;
    (q.itimer, q.cpu_itimer) = (n.itimer, n.cpu_itimer);

    Ok(())
}

fn clock(q: &mut Proc, n: &RunNote) -> Option<i64> {
    let mut mono_offset = None;
    if let Some((mono, cpu)) = n.clock {
        let raw = q.h.clock_raw(crate::host::ARMU_HOST_CLOCK_MONOTONIC);
        if raw >= 0 {
            if !q.h.state().monotonic_passthrough {
                mono_offset = Some(mono.saturating_sub(raw));
            } else if n.flags & core_note::F_MONOTONIC_PASSTHROUGH == 0 {
                // A saturated deadline means never, independent of the clock's origin.
                if let Some((at, _)) = q.itimer.as_mut().filter(|(at, _)| *at != i64::MAX) {
                    *at = at.saturating_sub(mono).saturating_add(raw);
                }
            }
        }
        q.cpu_ns = cpu;
    }

    mono_offset
}

fn directory(q: &mut Proc, n: &RunNote) -> Start<()> {
    if !normalized(&n.cwd) {
        return Err(bad("the note ARMUSER names a working directory that is no normalized absolute path"));
    }
    // The root is where every process starts; any other is one chdir would have made, with its checks.
    if n.cwd != b"/" {
        let cwd = q.chdir_target(&n.cwd).map_err(|e| match e {
            e if e == Errno::ENAMETOOLONG.negated() => bad("the note ARMUSER names a working directory of PATH_MAX bytes or more"),
            _ => bad("the note ARMUSER names a working directory that chdir would refuse the process"),
        })?;
        q.cwd = cwd;
    }

    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Range {
    File,
    DontFork,
    WipeFork,
}

fn ranges(q: &mut Proc, n: &RunNote) -> Start<()> {
    let mut old_image = None;
    let [file, _, _, dont, wipe] = &n.ranges;
    for (kind, items) in [(Range::File, file), (Range::DontFork, dont), (Range::WipeFork, wipe)] {
        let mut floor = 0;
        for &(a, b) in items {
            if !(a < b && a >= floor && (a | b).is_multiple_of(PAGE)) {
                return Err(bad("the note ARMUSER names a range of mappings out of order, unaligned or where the process has none"));
            }
            floor = b.checked_add(1).ok_or_else(refused)?;
            if q.mapped(a, b) {
                match kind {
                    Range::File => q.filed.push((a, b)),
                    Range::DontFork => q.dontfork.push((a, b)),
                    Range::WipeFork => q.wipefork.push((a, b)),
                }
            } else if kind == Range::File && restore_image_span(q, n, a, b) {
                old_image = Some((a, b));
            } else if kind != Range::File && old_image.is_some_and(|(lo, hi)| lo <= a && a < hi && (b <= hi || q.mapped(hi, b))) {
                // Older madvise included the padding of an image. Keep only the mapped parts.
                let parts = q.mapped_parts(a, b);
                let advice = if kind == Range::DontFork { &mut q.dontfork } else { &mut q.wipefork };
                advice.extend(parts.iter());
            } else {
                return Err(bad("the note ARMUSER names a range where the process has no mapping"));
            }
        }
    }
    if [q.filed.len(), q.dontfork.len(), q.wipefork.len()].into_iter().any(|count| count > crate::guest::MAX_AREAS) {
        return Err(refused());
    }
    Ok(())
}

pub(super) fn restore(q: &mut Proc, n: &RunNote) -> Start<(Option<i64>, Statuses)> {
    allocate(q, n)?;
    process(q, n)?;
    let offset = clock(q, n);
    if let Some(s) = n.sigactions.as_deref() {
        for (d, c) in q.sigactions.iter_mut().zip(s.as_chunks::<32>().0) {
            d.copy_from_slice(c);
        }
        // SIGKILL and SIGSTOP have no action to set.
        q.sigactions[9] = [0; 32];
        q.sigactions[19] = [0; 32];
    }

    directory(q, n)?;
    q.maps.try_reserve_exact(n.maps.len()).map_err(|_| no_memory())?;
    q.maps.extend_from_slice(&n.maps);
    for (start, seg) in &n.vm {
        q.vm.map(*start, seg.end, seg.clone());
    }
    for &(a, b, bits) in &n.guards {
        q.mem.restore_guard(a, b, u8::try_from(bits).map_err(|_| refused())?);
    }

    ranges(q, n)?;
    Ok((offset, files_of(q, n)?))
}
