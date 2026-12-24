// The state of the identity: the calls that set user and group ids, groups, priorities and resource limits (rows in identity.rs).
// The shared code holds one value of the type below and calls the hooks (hooks.rs describes the seam).
//
// A process may give up the privilege it started with and the kernel's answers follow from the ids it has left, so the ids
// are kept as a kernel keeps them: real, effective, saved and file-system, for users and for groups. Proc::uid and Proc::gid stay the effective ids that
// the rest of the layer reads. A process is privileged (may set any id, any priority and any limit) when its effective user id is 0; the layer has no
// other capabilities, so a process that keeps a saved id of 0 can come back to it, as under a kernel, and capset stays out of scope.
//
// The priority (nice value) belongs to the process: a kernel keeps one per thread, so a program that gives one thread a priority of its own sees all
// of its threads change.
use super::hooks::Hooks;
use crate::syscall::{err, CAP_LAST_CAP, MAX_FDS};
use crate::{After, ArmuLinux, Proc};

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
// The number of groups setgroups takes (NGROUPS_MAX).
pub(crate) const MAX_GROUPS: u64 = 65536;
// The id that setuid and its kin take to mean "no change".
pub(crate) const NO_ID: u32 = u32::MAX;
const ESRCH: i32 = 3;

pub(crate) fn nice(p: &Proc) -> i32 {
    p.identity.nice
}

// The ids of one kind, users or groups, as a kernel keeps them.
#[derive(Clone, Copy)]
pub(crate) struct Cred {
    pub real: u32,
    pub eff: u32,
    pub saved: u32,
    pub fs: u32,
}

// The credentials, the priority and the limits of one process beyond Proc::uid and Proc::gid: Proc::identity. The child of a fork gets a copy (the
// groups are charged to the budget of host memory), and execve keeps it, except that the saved and the file-system ids become the effective ones.
#[derive(Default, Clone)]
pub(crate) struct Process {
    // None until a call sets an id: all four ids of each kind are then the effective one, which Proc::uid and Proc::gid hold.
    creds: Option<[Cred; 2]>,
    groups: Vec<u32>,
    nice: i32,
    // None is the default of the resource (default_limit).
    limits: [Option<(u64, u64)>; NLIMITS],
    // What prctl and personality keep (calls/processes.rs): the zero value is the state a process starts with.
    pub undumpable: bool,
    pub keepcaps: bool,
    pub subreaper: bool,
    pub timer_slack: Option<u64>,
    pub persona: u32,
}

pub(crate) struct Group;
impl Hooks for Group {
    fn fork(parent: &Proc, child: &mut Proc) -> Result<(), String> {
        if !child.charge(group_bytes(parent.identity.groups.len())) {
            return Err("unimplemented fork of a process whose supplementary groups do not fit the memory of the guest".to_string());
        }
        child.identity = parent.identity.clone();
        child.identity.subreaper = false;
        Ok(())
    }
    // A program started by execve has the effective ids as its saved and file-system ids: it cannot come back to an id it gave up before.
    fn exec(p: &mut Proc) {
        (p.identity.undumpable, p.identity.keepcaps) = (false, false);
        if let Some(mut c) = p.identity.creds {
            for k in &mut c {
                (k.saved, k.fs) = (k.eff, k.eff);
            }
            p.identity.creds = Some(c);
        }
    }
    fn exit(p: &mut Proc, _wstatus: i32) {
        p.h.state().release(group_bytes(p.identity.groups.len()));
    }
    fn kernel(k: &mut ArmuLinux, name: &str, a: [u64; 6]) -> Option<(i64, After)> {
        match name {
            "setpriority" => Some((set_priority(k, a), After::Return)),
            "getpriority" => Some((get_priority(k, a), After::Return)),
            _ => None,
        }
    }
}

fn group_bytes(n: usize) -> u64 {
    n as u64 * 4
}

// The user ids [0] and the group ids [1] of p.
pub(crate) fn creds(p: &Proc) -> [Cred; 2] {
    p.identity.creds.unwrap_or([Cred { real: p.uid, eff: p.uid, saved: p.uid, fs: p.uid }, Cred { real: p.gid, eff: p.gid, saved: p.gid, fs: p.gid }])
}
pub(crate) fn set_creds(p: &mut Proc, c: [Cred; 2]) {
    (p.uid, p.gid) = (c[0].eff, c[1].eff);
    p.identity.creds = Some(c);
}
// Whether `sender` may signal `target`: with the privilege, or when the real or the effective user of the sender is the real or the saved user of
// the target (kill(2)).
pub(crate) fn may_signal(sender: &Proc, target: &Proc) -> bool {
    let (s, t) = (creds(sender)[0], creds(target)[0]);
    privileged(sender) || [s.real, s.eff].iter().any(|u| *u == t.real || *u == t.saved)
}
// The capability sets capget reports, (effective, permitted), as bit masks, as a kernel keeps them for a process without file capabilities: the
// permitted set is every capability while one of the user ids is 0 and none when none is, and the effective set is the permitted set while the
// effective user is 0. The file-system user moves the capabilities of files on their own (capabilities(7)): they leave the effective set while it
// is another than 0, and are there, as far as the permitted set has them, while it is 0.
pub(crate) fn capabilities(p: &Proc) -> (u64, u64) {
    const ALL: u64 = (1 << (CAP_LAST_CAP + 1)) - 1;
    // CHOWN, DAC_OVERRIDE, DAC_READ_SEARCH, FOWNER, FSETID, LINUX_IMMUTABLE, MKNOD and MAC_OVERRIDE.
    const FILES: u64 = 0x1f | (1 << 9) | (1 << 27) | (1 << 32);
    let u = creds(p)[0];
    let permitted = if u.real == 0 || u.eff == 0 || u.saved == 0 { ALL } else { 0 };
    let effective = if u.eff == 0 { permitted } else { 0 };
    let effective = if u.fs == 0 { effective | (permitted & FILES) } else { effective & !FILES };
    (effective, permitted)
}
pub(crate) fn privileged(p: &Proc) -> bool {
    p.uid == 0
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
        4 => (0, INFINITY),                                // RLIMIT_CORE
        RLIMIT_NOFILE => (MAX_FDS as u64, MAX_FDS as u64), // the layer's table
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
    let top = crate::GUEST_LO + p.size;
    let stack = if p.stack_lo == 0 { 0 } else { top.saturating_sub(p.stack_lo) };
    let used = p.image.hi.saturating_sub(p.image.lo).saturating_add(p.brk.saturating_sub(p.brk_lo)).saturating_add(stack);
    let used = p.maps.iter().fold(used, |sum, m| sum.saturating_add(m.1.saturating_sub(m.0))).saturating_add(p.mem.lazy_bytes());
    used.saturating_add(more) <= soft
}

// The processes a priority call names, as indices of k.procs: None for a kind that is not one. The caller is k.procs[k.cur].
fn named(k: &ArmuLinux, which: i32, who: i32) -> Option<Vec<usize>> {
    let me = k.procs.get(k.cur)?;
    let pick = |f: &dyn Fn(&Proc) -> bool| Some(k.procs.iter().enumerate().filter(|(_, p)| f(p)).map(|(i, _)| i).collect());
    match which {
        // A process id or the id of any of its threads; 0 is the caller.
        0 if who == 0 => Some(vec![k.cur]),
        0 => pick(&|p| p.pid == who as i64 || p.each_thread().any(|t| t.tid == who as i64)),
        1 => {
            let group = if who == 0 { me.pgid } else { who as i64 };
            pick(&|p| p.pgid == group)
        }
        // The real user id: 0 is the caller's. An id of -1 names no user.
        2 => {
            let user = if who == 0 { creds(me)[0].real } else { who as u32 };
            pick(&|p| user != NO_ID && creds(p)[0].real == user)
        }
        _ => None,
    }
}

// setpriority. The loop keeps the first failure, as a kernel does: a process it may not change does not stop it from changing the others.
fn set_priority(k: &mut ArmuLinux, a: [u64; 6]) -> i64 {
    let Some(targets) = named(k, a[0] as i32, a[1] as i32) else { return err(crate::host::ARMU_ERRNO_EINVAL) };
    let nice = (a[2] as i32).clamp(-20, 19);
    let Some(me) = k.procs.get(k.cur) else { return err(ESRCH) };
    let (euid, may) = (me.uid, privileged(me));
    let mut result = err(ESRCH);
    for i in targets {
        let p = &mut k.procs[i];
        let c = creds(p)[0];
        if !may && c.real != euid && c.eff != euid {
            result = err(crate::host::ARMU_ERRNO_EPERM);
        } else if !may && nice < p.identity.nice && (20 - nice) as u64 > limit(p, RLIMIT_NICE).0 {
            result = err(crate::host::ARMU_ERRNO_EACCES);
        } else {
            p.identity.nice = nice;
            if result == err(ESRCH) {
                result = 0;
            }
        }
    }
    result
}

// getpriority: 20 minus the lowest nice value of the processes named, which is 1 to 40.
fn get_priority(k: &mut ArmuLinux, a: [u64; 6]) -> i64 {
    let Some(targets) = named(k, a[0] as i32, a[1] as i32) else { return err(crate::host::ARMU_ERRNO_EINVAL) };
    match targets.iter().map(|&i| k.procs[i].identity.nice).min() {
        Some(nice) => (20 - nice) as i64,
        None => err(ESRCH),
    }
}
