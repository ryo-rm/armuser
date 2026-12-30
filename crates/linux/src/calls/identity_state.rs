#![forbid(unsafe_code)]
// The state of the identity: the calls that set user and group ids, groups, priorities and resource limits (rows in identity.rs).
// The shared code holds one value of the type below and calls the hooks (hooks.rs describes the seam).
//
// A process may give up the privilege it started with and the kernel's answers follow from the ids and capabilities it has left, so both
// are kept as a kernel keeps them: real, effective, saved and file-system ids for users and for groups, and the capability sets that every
// check of a privilege asks (capable). Proc::uid and Proc::gid stay the effective ids that the rest of the layer reads.
//
// The priority (nice value) belongs to the process: a kernel keeps one per thread, so a program that gives one thread a priority of its own sees all
// of its threads change.
mod caps;

use super::hooks::Hooks;
use crate::syscall::{CAP_LAST_CAP, MAX_FDS};
use crate::{After, ArmuLinux, Proc};
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::byte_count;
pub(crate) use armuser_linux_logic::processes::identity::{Cred, MAX_GROUPS, NO_ID};
use armuser_linux_logic::processes::identity::{Priority, PriorityTarget};
pub(crate) use caps::{Caps, SECBIT_KEEP_CAPS};
use caps::{Privileges, SECBIT_NO_SETUID_FIXUP};

pub(crate) const INFINITY: u64 = !0;
// The resources of getrlimit, RLIM_NLIMITS of them, and the ones the layer acts on.
pub(crate) const NLIMITS: usize = 16;
pub(crate) const RLIMIT_CPU: usize = 0;
pub(crate) const RLIMIT_FSIZE: usize = 1;
pub(crate) const RLIMIT_DATA: usize = 2;
pub(crate) const RLIMIT_STACK: usize = 3;
pub(crate) const RLIMIT_NPROC: usize = 6;
pub(crate) const RLIMIT_NOFILE: usize = 7;
pub(crate) const RLIMIT_MEMLOCK: usize = 8;
pub(crate) const RLIMIT_AS: usize = 9;
pub(crate) const RLIMIT_SIGPENDING: usize = 11;
pub(crate) const RLIMIT_NICE: usize = 13;
pub(crate) const RLIMIT_MSGQUEUE: usize = 12;
pub(crate) fn nice(p: &Proc) -> i32 {
    p.identity.nice
}

// The capabilities the layer asks about (linux/capability.h).
pub(crate) const CAP_CHOWN: u32 = 0;
pub(crate) const CAP_DAC_OVERRIDE: u32 = 1;
pub(crate) const CAP_DAC_READ_SEARCH: u32 = 2;
pub(crate) const CAP_FOWNER: u32 = 3;
pub(crate) const CAP_KILL: u32 = 5;
pub(crate) const CAP_SETGID: u32 = 6;
pub(crate) const CAP_SETUID: u32 = 7;
pub(crate) const CAP_SETPCAP: u32 = 8;
pub(crate) const CAP_NET_BIND_SERVICE: u32 = 10;
pub(crate) const CAP_NET_ADMIN: u32 = 12;
pub(crate) const CAP_NET_RAW: u32 = 13;
pub(crate) const CAP_IPC_LOCK: u32 = 14;
pub(crate) const CAP_IPC_OWNER: u32 = 15;
pub(crate) const CAP_SYS_PTRACE: u32 = 19;
pub(crate) const CAP_SYS_ADMIN: u32 = 21;
pub(crate) const CAP_SYS_NICE: u32 = 23;
pub(crate) const CAP_SYS_RESOURCE: u32 = 24;
pub(crate) fn caps(p: &Proc) -> Caps {
    p.identity.caps.unwrap_or_else(|| Caps::of(creds(p)[0]))
}

pub(crate) fn capable(p: &Proc, cap: u32) -> bool {
    caps(p).effective.checked_shr(cap).unwrap_or(0) & 1 != 0
}

// Whether the change of ids from old to new takes back what a thread asked of its parent's exit: one of an effective or a file-system id does
// (commit_creds).
fn moved(old: [Cred; 2], new: [Cred; 2]) -> bool {
    old.iter().zip(&new).any(|(old, new)| (old.eff, old.fs) != (new.eff, new.fs))
}

// The credentials, the priority and the limits of one process beyond Proc::uid and Proc::gid: Proc::identity. The child of a fork gets a copy (the
// groups are charged to the budget of host memory), and execve keeps it, except that the saved and the file-system ids become the effective ones and
// that Caps::exec may give the real ids back.
#[derive(Default, Clone)]
pub(crate) struct Process {
    // None until a call sets an id: all four ids of each kind are then the effective one, which Proc::uid and Proc::gid hold.
    creds: Option<[Cred; 2]>,
    // None until a call changes an id or a set: the sets then follow from the user ids (Caps::of).
    pub caps: Option<Caps>,
    // AT_SECURE of the program that the last execve started.
    secure: bool,
    groups: Vec<u32>,
    nice: i32,
    // None is the default of the resource (default_limit).
    limits: [Option<(u64, u64)>; NLIMITS],
    // What prctl and personality keep (calls/processes.rs): the zero value is the state a process starts with.
    pub undumpable: bool,
    pub subreaper: bool,
    pub timer_slack: Option<u64>,
    pub persona: u32,
}

pub(crate) struct Group;
impl Hooks for Group {
    fn fork(parent: &Proc, child: &mut Proc) -> Result<(), i64> {
        if !child.charge(group_bytes(parent.identity.groups.len())) {
            return Err(Errno::ENOMEM.negated());
        }
        child.identity = parent.identity.clone();
        child.identity.subreaper = false;
        Ok(())
    }
    // A program started by execve has the effective ids as its saved and file-system ids: it cannot come back to an id it gave up before.
    fn exec(p: &mut Proc) {
        p.identity.undumpable = false;
        let mut sets = caps(p);
        let held = sets.permitted;
        let old = creds(p);
        let mut ids = old;
        let privileges = if p.no_new_privs { Privileges::NoNew } else { Privileges::Normal };
        let secure = sets.exec(&mut ids, &p.identity.groups, privileges);
        for k in &mut ids {
            (k.saved, k.fs) = (k.eff, k.eff);
        }
        // A program that may hold more than its parent gave it cannot be signalled by the parent's exit (begin_new_exec, commit_creds).
        if secure || moved(old, ids) || sets.permitted & !held != 0 {
            p.th.pdeathsig = 0;
        }
        p.identity.secure = secure;
        p.identity.caps = Some(sets);
        (p.uid, p.gid) = (ids[0].eff, ids[1].eff);
        if p.identity.creds.is_some() {
            p.identity.creds = Some(ids);
        }
    }
    fn exit(p: &mut Proc, _wstatus: i32) {
        p.h.state().release(group_bytes(p.identity.groups.len()));
    }
    fn kernel(k: &mut ArmuLinux, name: &str, a: Args) -> Option<(i64, After)> {
        let handler = match name {
            "setpriority" => set_priority,
            "getpriority" => get_priority,
            _ => return None,
        };
        let result = Priority::parse(a).and_then(|request| handler(k, request));
        Some((result.map_or_else(Errno::negated, i64::from), After::Return))
    }
}

fn group_bytes(n: usize) -> u64 {
    byte_count(n).saturating_mul(4)
}

// The kind of call that changes ids: what it does to the capability sets depends on it, not on the ids it changes.
#[derive(Clone, Copy)]
pub(crate) enum SetId {
    // The setuid, setreuid and setresuid families.
    Ids,
    // setfsuid and setfsgid.
    FileSystem,
}

// The user ids [0] and the group ids [1] of p.
pub(crate) fn creds(p: &Proc) -> [Cred; 2] {
    p.identity.creds.unwrap_or([Cred { real: p.uid, eff: p.uid, saved: p.uid, fs: p.uid }, Cred { real: p.gid, eff: p.gid, saved: p.gid, fs: p.gid }])
}
pub(crate) fn set_creds(p: &mut Proc, c: [Cred; 2], by: SetId) {
    if moved(creds(p), c) {
        p.th.pdeathsig = 0;
    }
    let mut sets = caps(p);
    match by {
        SetId::Ids => sets.setuid(creds(p)[0], c[0]),
        SetId::FileSystem => sets.setfsuid(creds(p)[0].fs, c[0].fs),
    }
    p.identity.caps = Some(sets);
    (p.uid, p.gid) = (c[0].eff, c[1].eff);
    p.identity.creds = Some(c);
}
pub(crate) fn secure(p: &Proc) -> bool {
    p.identity.secure
}
// Runs f with the identity that access(2) tests with (access_override_creds): the real ids as the file-system ids, and as the effective set the
// permitted one of a real user 0 and none of another, unless SECBIT_NO_SETUID_FIXUP keeps the set.
pub(crate) fn as_real<T>(p: &mut Proc, f: impl FnOnce(&mut Proc) -> T) -> T {
    let kept = (p.identity.creds, p.identity.caps);
    let (mut ids, mut sets) = (creds(p), caps(p));
    if sets.securebits & SECBIT_NO_SETUID_FIXUP == 0 {
        sets.effective = if ids[0].real == 0 { sets.permitted } else { 0 };
    }
    for k in &mut ids {
        k.fs = k.real;
    }
    (p.identity.creds, p.identity.caps) = (Some(ids), Some(sets));
    let r = f(p);
    (p.identity.creds, p.identity.caps) = kept;
    r
}
// Whether `sender` may signal `target`: with the privilege, or when the real or the effective user of the sender is the real or the saved user of
// the target (kill(2)).
pub(crate) fn may_signal(sender: &Proc, target: &Proc, sig: u64) -> bool {
    if sig == 18 && sender.sid == target.sid {
        return true;
    }
    let (s, t) = (creds(sender)[0], creds(target)[0]);
    capable(sender, CAP_KILL) || [s.real, s.eff].iter().any(|u| *u == t.real || *u == t.saved)
}
// The sets capget reports: effective, permitted and inheritable.
pub(crate) fn capabilities(p: &Proc) -> [u64; 3] {
    let c = caps(p);
    [c.effective, c.permitted, c.inheritable]
}

pub(crate) fn groups(p: &Proc) -> &[u32] {
    &p.identity.groups
}
// Replaces the groups, sorted as a kernel keeps them. False when the budget of host memory does not have room for them.
pub(crate) fn set_groups(p: &mut Proc, mut list: Vec<u32>) -> bool {
    list.sort_unstable();
    let old = group_bytes(p.identity.groups.len());
    // The new list is charged before the old one is given back, so a refusal changes nothing.
    if !p.charge(group_bytes(list.len())) {
        return false;
    }
    p.h.state().release(old);
    p.identity.groups = list;
    true
}

// The limits of the resources a kernel gives a new process by itself; the others are unlimited.
pub(crate) fn default_limit(p: &Proc, resource: usize) -> (u64, u64) {
    match resource {
        RLIMIT_STACK => (crate::default_stack_limit(p.size), INFINITY),
        4 => (0, INFINITY),                                          // RLIMIT_CORE
        RLIMIT_NOFILE => (byte_count(MAX_FDS), byte_count(MAX_FDS)), // the layer's table
        RLIMIT_MEMLOCK => (8 << 20, 8 << 20),
        RLIMIT_MSGQUEUE => (819200, 819200), // RLIMIT_MSGQUEUE
        RLIMIT_NICE | 14 => (0, 0),          // RLIMIT_NICE, RLIMIT_RTPRIO
        _ => (INFINITY, INFINITY),
    }
}
// The soft and the hard limit of a resource below NLIMITS.
pub(crate) fn limit(p: &Proc, resource: usize) -> (u64, u64) {
    p.identity.limits.get(resource).copied().flatten().unwrap_or_else(|| default_limit(p, resource))
}
pub(crate) fn set_limit(p: &mut Proc, resource: usize, value: (u64, u64)) {
    if let Some(slot) = p.identity.limits.get_mut(resource) {
        *slot = Some(value);
    }
}

// The soft limit of open files (RLIMIT_NOFILE): no descriptor gets this number or a higher one. The layer never gives more than MAX_FDS.
pub(crate) fn nofile(p: &Proc) -> usize {
    usize::try_from(limit(p, RLIMIT_NOFILE).0).map_or(MAX_FDS, |n| n.min(MAX_FDS))
}

// The soft limit of the stack (RLIMIT_STACK) in bytes: the stack of the next program execve starts, which the layer keeps between one page and the default
// (Proc::stack_size). A quarter of it bounds the arguments and the environment.
pub(crate) fn stack(p: &Proc) -> u64 {
    limit(p, RLIMIT_STACK).0
}

// Whether the limit of the address space (RLIMIT_AS) lets p map `more` bytes more: asked before mmap, mremap and brk grow what p has mapped (the
// image and the heap up to Proc::brk, Proc::maps and the stack from Proc::stack_lo). False is ENOMEM, and for brk the unchanged break.
pub(crate) fn address_space(p: &Proc, more: u64) -> bool {
    let soft = limit(p, RLIMIT_AS).0;
    if soft == INFINITY {
        return true;
    }
    if p.mem.paged() {
        return p.mem.lazy_bytes().saturating_add(more) <= soft;
    }
    let top = crate::GUEST_LO.saturating_add(p.size);
    let stack = if p.stack_lo == 0 { 0 } else { top.saturating_sub(p.stack_lo) };
    let used = p.image.hi.saturating_sub(p.image.lo).saturating_add(p.brk.saturating_sub(p.brk_lo)).saturating_add(stack);
    let used = p.maps.iter().fold(used, |sum, m| sum.saturating_add(m.1.saturating_sub(m.0))).saturating_add(p.mem.lazy_bytes());
    used.saturating_add(more) <= soft
}

fn named(k: &ArmuLinux, target: PriorityTarget) -> Result<Vec<usize>, Errno> {
    let me = k.procs.get(k.cur).ok_or(Errno::EINVAL)?;
    let matches = |p: &Proc| match target {
        PriorityTarget::Process(id) => p.pid == id || p.each_thread().any(|t| t.tid == id),
        PriorityTarget::Group(id) => p.pgid == if id == 0 { me.pgid } else { id },
        PriorityTarget::User(uid) => uid != NO_ID && creds(p)[0].real == if uid == 0 { creds(me)[0].real } else { uid },
    };
    if matches!(target, PriorityTarget::Process(0)) {
        return Ok(vec![k.cur]);
    }
    Ok(k.procs.iter().enumerate().filter_map(|(i, p)| matches(p).then_some(i)).collect())
}

fn priority(nice: i32) -> u32 {
    20i32.saturating_sub(nice).cast_unsigned()
}

// Apply every permitted change. Later failures replace earlier errors, successes do not.
fn set_priority(k: &mut ArmuLinux, Priority { target, nice }: Priority) -> Result<u32, Errno> {
    let targets = named(k, target)?;
    let me = k.procs.get(k.cur).ok_or(Errno::ESRCH)?;
    let (euid, may) = (me.uid, capable(me, CAP_SYS_NICE));
    let mut result = Err(Errno::ESRCH);
    for i in targets {
        let Some(p) = k.procs.get_mut(i) else { continue };
        let c = creds(p)[0];
        if !may && c.real != euid && c.eff != euid {
            result = Err(Errno::EPERM);
        } else if !may && nice < p.identity.nice && u64::from(priority(nice)) > limit(p, RLIMIT_NICE).0 {
            result = Err(Errno::EACCES);
        } else {
            p.identity.nice = nice;
            if result == Err(Errno::ESRCH) {
                result = Ok(0);
            }
        }
    }
    result
}

fn get_priority(k: &mut ArmuLinux, request: Priority) -> Result<u32, Errno> {
    named(k, request.target)?.into_iter().filter_map(|i| k.procs.get(i)).map(|p| p.identity.nice).min().map(priority).ok_or(Errno::ESRCH)
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use crate::host::Shared;

    #[test]
    fn group_priority_visits_targets_after_denial() -> Result<(), i32> {
        let state = Shared::new(Default::default());
        let p = Proc::new(state.host(), 16 << 20, 0, 0, 32)?;
        let mut k = ArmuLinux::test_run(state, p);
        assert_eq!(k.kernel("clone", [17, 0, 0, 0, 0, 0]).0, 101);
        assert_eq!(k.kernel("clone", [17, 0, 0, 0, 0, 0]).0, 102);
        for (p, id) in k.procs.iter_mut().zip([17, 18, 17]) {
            assert_eq!(p.test_call(146, [id, 0, 0, 0, 0, 0]), 0);
        }
        let group = (1 << 40) | 1;
        assert_eq!(k.kernel("setpriority", [group, 0, 3, 0, 0, 0]).0, Errno::EPERM.negated());
        assert_eq!(k.procs.iter().map(|p| nice(p)).collect::<Vec<_>>(), [3, 0, 3]);
        assert_eq!(k.kernel("setpriority", [group, 0, u64::MAX, 0, 0, 0]).0, Errno::EACCES.negated());
        assert_eq!(k.kernel("getpriority", [group, 0, 0, 0, 0, 0]).0, 20);
        Ok(())
    }
}
