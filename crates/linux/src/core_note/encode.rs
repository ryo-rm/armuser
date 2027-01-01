use super::*;
use crate::thread::{Thread, Wait, Worker};
use armuser_core::ffi::{ARMU_ERR_FORMAT, ARMU_EV_YIELD, ARMU_OK};
use armuser_linux_logic::args::uint;
use armuser_linux_logic::core_note::WaitNote;

#[derive(Default)]
pub(super) struct Out(pub(super) Vec<u8>);

type Written = Result<(), i32>;

fn thread_wait(q: &Proc, t: &Thread) -> WaitNote {
    let carried = matches!(t.wait, Wait::None | Wait::Retry | Wait::Poll) || t.parked();
    let posted = matches!(t.worker, Worker::Posted { ended, .. } if ended.result != ARMU_OK || ended.kind != ARMU_EV_YIELD);
    let pending = t.done.is_some() && t.completed_futex().is_none();
    if !carried || posted || pending || t.wrote != 0 || t.partial_send.is_some() || t.batch_deadline.is_some() {
        return WaitNote::Uncarried;
    }
    if t.stream.as_ref().is_some_and(|w| !w.restartable()) {
        return WaitNote::Uncarried;
    }
    if let Some(held) = &t.send {
        // Repeating the svc looks up the low word of x0 again. A duplicate at another number cannot satisfy that lookup.
        let fd = u64::from(uint(t.core.x(0)));
        if !held.with.files.is_empty() || held.with.cred.is_some() || !q.file(fd).is_some_and(|f| Rc::ptr_eq(f, &held.sender)) {
            return WaitNote::Uncarried;
        }
    }
    WaitNote::Replay
}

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

    // Write into the descriptor directly. The length excludes the tag, the length itself and padding.
    fn record(&mut self, tag: u32, write: impl FnOnce(&mut Self) -> Written) -> Written {
        self.u32(tag);
        let at = self.0.len();
        self.u32(0);
        let start = self.0.len();
        write(self)?;
        let len = word(self.0.len().abs_diff(start))?;
        self.0.get_mut(at..start).ok_or(ARMU_ERR_FORMAT)?.copy_from_slice(&len.to_le_bytes());
        self.pad();
        Ok(())
    }

    fn payload(&mut self, tag: u32, bytes: &[u8]) -> Written {
        self.u32(tag);
        self.u32(word(bytes.len())?);
        self.bytes(bytes);
        self.pad();
        Ok(())
    }

    fn pairs(&mut self, tag: u32, pairs: impl IntoIterator<Item = (u64, u64)>) -> Written {
        self.record(tag, |o| {
            for (lo, hi) in pairs {
                o.u64(lo);
                o.u64(hi);
            }
            Ok(())
        })
    }

    fn image(&mut self, i: &ArmuElfImage) {
        for w in [i.entry, i.phdr, i.lo, i.hi, i.base] {
            self.u64(w);
        }
        self.bytes(&i.phent.to_le_bytes());
        self.bytes(&i.phnum.to_le_bytes());
        self.bytes(&[i.pie, i.exec_stack, i.has_tls, i.has_interp]);
    }

    fn header(&mut self, k: &ArmuLinux, q: &Proc) -> Written {
        self.u32(word(HEADER)?);
        self.u32(VERSION);
        self.u64(q.size);
        // Standard notes keep the original parent. A restart carries only this process.
        let parent = if q.ppid == 0 { 0 } else { crate::proc::NO_PARENT };
        for v in [q.pid, parent, q.pgid, q.sid, k.next_pid] {
            self.u64(v.cast_unsigned());
        }
        for v in [q.uid, q.gid, q.umask, flags(k, q)] {
            self.u32(v);
        }
        for v in [q.brk_lo, q.brk, q.stack_lo, q.pending] {
            self.u64(v);
        }
        Ok(())
    }

    fn execution(&mut self, k: &ArmuLinux, q: &Proc) -> Written {
        self.pairs(T_SCHED, [(crate::SLICE, k.turn_ran), (0, wide(k.waiting)?), (u64::from(k.calls), wide(q.turn)?), (q.futex_seq, 0)])?;
        self.pairs(T_TASKS, [(k.tasks.created, k.tasks.last_pid.cast_unsigned())])?;
        let mono = q.h.clock(crate::host::ARMU_HOST_CLOCK_MONOTONIC);
        let sets = identity_state::caps(q);
        let uid = q.uid;
        if sets != Caps::of(Cred { real: uid, eff: uid, saved: uid, fs: uid }) {
            self.record(T_CAPS, |o| {
                for set in [sets.effective, sets.permitted, sets.inheritable, sets.bounding, sets.ambient] {
                    o.u64(set);
                }
                o.u32(sets.securebits);
                Ok(())
            })?;
        }
        let it = q.itimer.map(|(a, b)| (a.cast_unsigned(), b.cast_unsigned()));
        let [c0, c1] = q.cpu_itimer;
        let set = u64::from(it.is_some()) | (u64::from(c0.is_some()) << 1) | (u64::from(c1.is_some()) << 2);
        let elapsed = mono.saturating_sub(q.h.state().start_ns.get()).max(0);
        self.pairs(
            T_CLOCK,
            [
                (mono.cast_unsigned(), q.cpu_ns),
                it.unwrap_or_default(),
                c0.unwrap_or_default(),
                c1.unwrap_or_default(),
                (set, 0),
                (elapsed.cast_unsigned(), 0),
            ],
        )?;
        if let crate::proc::Job::Stopped(sig) = q.job {
            self.payload(T_JOB, &sig.number().to_le_bytes())?;
        }
        let l = q.layout;
        self.pairs(T_LAYOUT, [l.code, l.data, (l.sp, l.arg_start), (l.env_start, l.env_end)])
    }

    fn thread(&mut self, q: &Proc, t: &Thread, image: Option<&ArmuElfImage>) -> Written {
        for v in [t.tid.cast_unsigned(), t.sigevents.mask_outside_wait(t.sigmask), t.pending, t.alt.0, t.alt.1, t.clear_tid, t.robust] {
            self.u64(v);
        }
        self.u32(thread_wait(q, t).word());
        self.u32(u32::from(t.autodisarm) << 31);
        self.bytes(&t.comm);
        if let Some(i) = image {
            self.image(i);
        }
        self.u64(t.cpu_ns);
        Ok(())
    }

    fn signals(&mut self, thread: u32, mut pending: u64, records: (&[[u32; 3]; 65], &[Option<[u8; 16]>; 65])) -> Written {
        while pending != 0 {
            let bit = pending.trailing_zeros();
            let sig = bit.checked_add(1).ok_or(ARMU_ERR_FORMAT)?;
            let i = usize::try_from(sig).map_err(|_| ARMU_ERR_FORMAT)?;
            let info = records.0.get(i).ok_or(ARMU_ERR_FORMAT)?;
            let tail = records.1.get(i).ok_or(ARMU_ERR_FORMAT)?;
            self.u32(thread);
            self.u32(sig);
            for &v in info {
                self.u32(v);
            }
            self.u32(u32::from(tail.is_some()));
            self.bytes(&tail.unwrap_or_default());
            pending &= !(1u64 << bit);
        }
        Ok(())
    }

    fn threads(&mut self, q: &Proc) -> Written {
        for (i, t) in q.each_thread().enumerate() {
            self.record(T_THREAD, |o| o.thread(q, t, (i == 0).then_some(&q.image)))?;
        }
        self.payload(T_SIGACTIONS, q.sigactions.as_flattened())?;
        self.record(T_SIGINFO, |o| {
            o.signals(0, q.pending, (&q.info, &q.tails))?;
            for (i, t) in (1u32..).zip(q.each_thread()) {
                o.signals(i, t.pending, (&t.info, &t.tails))?;
            }
            Ok(())
        })
    }

    fn mappings(&mut self, q: &Proc) -> Written {
        self.pairs(T_MAPS, q.maps.iter().copied())?;
        self.record(T_VM, |o| {
            for (start, s) in q.vm.each() {
                let name = s.name.as_deref();
                o.u64(start);
                o.u64(s.end);
                o.u64(s.offset);
                o.u32(u32::from(s.prot) | (u32::from(s.shared) << 8) | (u32::from(name.is_some()) << 9) | (u32::from(s.grows) << 10));
                o.u32(word(name.map_or(0, <[u8]>::len))?);
                o.bytes(name.unwrap_or_default());
                o.pad();
            }
            Ok(())
        })?;
        self.record(T_GUARDS, |o| {
            for &(a, b, bits) in q.mem.guarded_ranges() {
                o.u64(a);
                o.u64(b);
                o.u64(u64::from(bits));
            }
            Ok(())
        })?;
        for (which, r) in (0u64..).zip([&q.filed, &q.shared, &q.shared_ro, &q.dontfork, &q.wipefork]) {
            self.record(T_RANGES, |o| {
                o.u64(which);
                for (a, b) in r.iter() {
                    o.u64(a);
                    o.u64(b);
                }
                Ok(())
            })?;
        }
        self.pairs(T_TAKEN, q.mem.taken_runs())?;
        self.pairs(T_LAZY, q.mem.lazy_areas())?;
        self.pairs(T_LENT, q.mem.lent_pages().into_iter().map(|(v, p)| (v, u64::from(p))))
    }

    fn file(&mut self, f: &File, pipes: &mut Vec<*const crate::Pipe>) -> Written {
        let (kind, pipe, bytes) = if let Some(p) = f.pipe.as_ref() {
            let at = Rc::as_ptr(p);
            match pipes.iter().position(|&q| q == at) {
                Some(i) => (K_PIPE, word(i)?, None),
                None => {
                    let index = word(pipes.len())?;
                    pipes.push(at);
                    (K_PIPE, index, Some(p.buf.borrow()))
                }
            }
        } else if f.special.is_some() || f.link {
            (K_UNCARRIED, 0, None)
        } else if f.reopen {
            (K_HOST, 0, None)
        } else {
            (K_STREAM, 0, None)
        };
        for v in [kind, f.status.get(), f.hflags.get(), f.hfd.get().cast_unsigned()] {
            self.u32(v);
        }
        for v in [f.pos.get().cast_unsigned(), f.ino, f.file_identity.unwrap_or(0)] {
            self.u64(v);
        }
        self.u32(u32::from(f.file_identity.is_some()) | (u32::from(f.dir) << 1) | (u32::from(f.chr) << 2));
        self.u32(f.dots.get());
        for v in [f.rdev, f.entries.get(), f.cookie.get()] {
            self.u64(v);
        }
        self.u32(pipe);
        let path = f.path();
        self.u32(word(path.len())?);
        self.u64(wide(bytes.as_ref().map_or(0, |b| b.len()))?);
        self.bytes(&path);
        if let Some(bytes) = bytes {
            let (a, b) = bytes.as_slices();
            self.bytes(a);
            self.bytes(b);
        }
        Ok(())
    }

    fn descriptors(&mut self, q: &Proc) -> Written {
        let mut files = Vec::new();
        let mut pipes = Vec::new();
        let mut fds = Out::default();
        for (fd, e) in q.fds.iter().enumerate() {
            let Some(f) = e.file.as_ref() else { continue };
            let at = Rc::as_ptr(f);
            let id = match files.iter().position(|&g| g == at) {
                Some(i) => i,
                None => {
                    let i = files.len();
                    files.push(at);
                    self.record(T_FILE, |o| o.file(f, &mut pipes))?;
                    i
                }
            };
            for v in [word(fd)?, u32::from(e.cloexec), word(id)?, 0] {
                fds.u32(v);
            }
        }
        self.payload(T_FD, &fds.0)
    }
}

fn word(n: usize) -> Result<u32, i32> {
    u32::try_from(n).map_err(|_| ARMU_ERR_FORMAT)
}
fn wide(n: usize) -> Result<u64, i32> {
    u64::try_from(n).map_err(|_| ARMU_ERR_FORMAT)
}

pub(crate) fn encode(k: &ArmuLinux, q: &Proc) -> Result<Vec<u8>, i32> {
    let mut o = Out(Vec::with_capacity(4096));
    o.header(k, q)?;
    o.execution(k, q)?;
    o.threads(q)?;
    o.payload(T_CWD, &q.cwd.path())?;
    o.mappings(q)?;
    o.descriptors(q)?;
    Ok(o.0)
}

// Whether the working directory or an open file has no name: the note keeps paths, and whatever has that name at a start is another file.
fn nameless(q: &Proc) -> bool {
    let gone = |place: &Place| place.state() != State::Named;
    gone(&q.cwd) || q.fds.iter().filter_map(|e| e.file.as_ref()).any(|f| f.reopen && f.name.as_deref().is_some_and(gone))
}

fn flags(k: &ArmuLinux, q: &Proc) -> u32 {
    [
        (q.no_new_privs, F_NO_NEW_PRIVS),
        (q.thp_disable, F_THP_DISABLE),
        (q.execed, F_EXECED),
        (q.h.state().monotonic_passthrough, F_MONOTONIC_PASSTHROUGH),
        (crate::syscall::calls::timers_state::any(q), F_TIMERS),
        (!q.shared.is_empty() || !q.shared_ro.is_empty() || q.mem.any_shared(0, u64::MAX), F_SHARED),
        (q.vforked != crate::Vforked::No || q.lent.is_some(), F_VFORK),
        (crate::syscall::calls::sigevents_state::queued(q), F_QUEUED),
        (k.procs.iter().any(|p| p.ppid == q.pid) || k.zombies.iter().any(|z| z.ppid == q.pid), F_CHILDREN),
        (nameless(q), F_NAMELESS),
    ]
    .iter()
    .filter(|(set, _)| *set)
    .fold(0, |all, (_, bit)| all | bit)
}
