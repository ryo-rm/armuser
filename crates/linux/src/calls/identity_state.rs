// The state of the identity: the calls that set user and group ids, groups, priorities and resource limits (rows in identity.rs).
// The shared code holds one value of the type below and calls the hooks (hooks.rs describes the seam).
//
// A process may give up the privilege it started with and the kernel's answers follow from the ids and capabilities it has left, so both
// are kept as a kernel keeps them: real, effective, saved and file-system ids for users and for groups, and the capability sets that every
// check of a privilege asks (capable). Proc::uid and Proc::gid stay the effective ids that the rest of the layer reads.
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
const ALL_CAPS: u64 = (1 << (CAP_LAST_CAP + 1)) - 1;
// The capabilities over files, which follow the file-system user (capabilities(7)): CHOWN, DAC_OVERRIDE, DAC_READ_SEARCH, FOWNER, FSETID,
// LINUX_IMMUTABLE, MKNOD and MAC_OVERRIDE.
const FILE_CAPS: u64 = 0x1f | (1 << 9) | (1 << 27) | (1 << 32);
const SECBIT_NOROOT: u32 = 1 << 0;
pub(crate) const SECBIT_NO_SETUID_FIXUP: u32 = 1 << 2;
pub(crate) const SECBIT_KEEP_CAPS: u32 = 1 << 4;
const SECBIT_KEEP_CAPS_LOCKED: u32 = 1 << 5;
const SECBIT_NO_CAP_AMBIENT_RAISE: u32 = 1 << 6;
// The bits of the reported release: the four flags, each followed by the bit that locks it.
pub(crate) const SECBITS: u32 = 0xff;
const SECBIT_LOCKS: u32 = 0xaa;

// The capability sets and securebits of a process, as a kernel keeps them for one without file capabilities.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Caps {
    pub effective: u64,
    pub permitted: u64,
    pub inheritable: u64,
    pub bounding: u64,
    pub ambient: u64,
    pub securebits: u32,
}

impl Caps {
    // What a process with these user ids starts with: every capability for root.
    pub(crate) fn of(u: Cred) -> Caps {
        let permitted = if [u.real, u.eff, u.saved].contains(&0) { ALL_CAPS } else { 0 };
        let effective = if u.eff == 0 { permitted } else { 0 };
        let effective = if u.fs == 0 { effective | (permitted & FILE_CAPS) } else { effective & !FILE_CAPS };
        Caps { effective, permitted, inheritable: 0, bounding: ALL_CAPS, ambient: 0, securebits: 0 }
    }

    // capset (cap_capset): false leaves the sets as they are. Bits past the last capability are not there to ask for.
    pub(crate) fn set(&mut self, effective: u64, permitted: u64, inheritable: u64) -> bool {
        let [effective, permitted, inheritable] = [effective, permitted, inheritable].map(|set| set & ALL_CAPS);
        let beyond = |set: u64, limit: u64| set & !limit != 0;
        if (self.effective >> CAP_SETPCAP & 1 == 0 && beyond(inheritable, self.inheritable | self.permitted))
            || beyond(inheritable, self.inheritable | self.bounding)
            || beyond(permitted, self.permitted)
            || beyond(effective, permitted)
        {
            return false;
        }
        (self.effective, self.permitted, self.inheritable) = (effective, permitted, inheritable);
        self.ambient &= permitted & inheritable;
        true
    }

    // PR_SET_SECUREBITS (cap_task_prctl): a locked flag stays, a lock stays, and only CAP_SETPCAP changes them.
    pub(crate) fn set_securebits(&mut self, bits: u64) -> bool {
        let old = u64::from(self.securebits);
        let locked = u64::from(self.securebits & SECBIT_LOCKS);
        if (locked >> 1) & (old ^ bits) != 0 || locked & !bits != 0 || bits & !u64::from(SECBITS) != 0 || self.effective >> CAP_SETPCAP & 1 == 0 {
            return false;
        }
        self.securebits = bits as u32;
        true
    }

    // PR_SET_KEEPCAPS: false once the flag is locked.
    pub(crate) fn set_keep_caps(&mut self, keep: bool) -> bool {
        if self.securebits & SECBIT_KEEP_CAPS_LOCKED != 0 {
            return false;
        }
        self.securebits = self.securebits & !SECBIT_KEEP_CAPS | if keep { SECBIT_KEEP_CAPS } else { 0 };
        true
    }

    // PR_CAP_AMBIENT_RAISE: false for a capability that is not both permitted and inheritable.
    pub(crate) fn raise_ambient(&mut self, cap: u64) -> bool {
        if (self.permitted & self.inheritable) >> cap & 1 == 0 || self.securebits & SECBIT_NO_CAP_AMBIENT_RAISE != 0 {
            return false;
        }
        self.ambient |= 1 << cap;
        true
    }

    // What execve of a file without set-id bits or file capabilities makes of the sets and the effective ids of a process with these ids and
    // supplementary groups (cap_bprm_creds_from_file). Root gets the bounding and the inheritable set, unless SECBIT_NOROOT. An effective group that the
    // process is not in counts as a change of id, which takes the ambient set; with no_new_privs that, or a capability that was not permitted, gives the
    // real ids back in place of the effective ones. Returns AT_SECURE.
    fn exec(&mut self, ids: &mut [Cred; 2], groups: &[u32], no_new_privs: bool) -> bool {
        let [user, group] = ids;
        let root = self.securebits & SECBIT_NOROOT == 0 && (user.real == 0 || user.eff == 0);
        // Taken before the ids are given back, as a kernel does.
        let effective = root && user.eff == 0;
        let mut permitted = if root { self.bounding | self.inheritable } else { 0 };
        let outside = group.eff != group.fs && !groups.contains(&group.eff);
        if no_new_privs {
            if outside || permitted & !self.permitted != 0 {
                (user.eff, group.eff) = (user.real, group.real);
            }
            permitted &= self.permitted;
        }
        if outside {
            self.ambient = 0;
        }
        self.permitted = permitted | self.ambient;
        self.effective = if effective { self.permitted } else { self.ambient };
        self.securebits &= !SECBIT_KEEP_CAPS;
        outside || user.eff != user.real || group.eff != group.real || (user.real != 0 && (effective || self.permitted & !self.ambient != 0))
    }

    // The sets a run started from a core may have: none that its user would not start with.
    pub(crate) fn within(mut self, user: Cred) -> Caps {
        let most = Caps::of(user).permitted;
        for set in [&mut self.effective, &mut self.permitted, &mut self.inheritable, &mut self.ambient] {
            *set &= most;
        }
        self.bounding &= ALL_CAPS;
        self.securebits &= SECBITS;
        self
    }

    // What setfsuid does to the sets (cap_task_fix_setuid, LSM_SETID_FS). The setuid family gives the file-system user back without this.
    fn setfsuid(&mut self, old: u32, new: u32) {
        if self.securebits & SECBIT_NO_SETUID_FIXUP != 0 {
            return;
        }
        if old == 0 && new != 0 {
            self.effective &= !FILE_CAPS;
        } else if old != 0 && new == 0 {
            self.effective |= self.permitted & FILE_CAPS;
        }
    }

    // What the setuid, setreuid and setresuid calls do to the sets when they change the user ids from old to new (cap_emulate_setxuid).
    fn setuid(&mut self, old: Cred, new: Cred) {
        if self.securebits & SECBIT_NO_SETUID_FIXUP != 0 {
            return;
        }
        if [old.real, old.eff, old.saved].contains(&0) && ![new.real, new.eff, new.saved].contains(&0) {
            if self.securebits & SECBIT_KEEP_CAPS == 0 {
                (self.permitted, self.effective) = (0, 0);
            }
            self.ambient = 0;
        }
        if old.eff == 0 && new.eff != 0 {
            self.effective = 0;
        } else if old.eff != 0 && new.eff == 0 {
            self.effective = self.permitted;
        }
    }
}

pub(crate) fn caps(p: &Proc) -> Caps {
    p.identity.caps.unwrap_or_else(|| Caps::of(creds(p)[0]))
}

pub(crate) fn capable(p: &Proc, cap: u32) -> bool {
    caps(p).effective >> cap & 1 != 0
}

// The ids of one kind, users or groups, as a kernel keeps them.
#[derive(Clone, Copy)]
pub(crate) struct Cred {
    pub real: u32,
    pub eff: u32,
    pub saved: u32,
    pub fs: u32,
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
        p.identity.undumpable = false;
        let mut sets = caps(p);
        let held = sets.permitted;
        let old = creds(p);
        let mut ids = old;
        let secure = sets.exec(&mut ids, &p.identity.groups, p.no_new_privs);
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
pub(crate) fn may_signal(sender: &Proc, target: &Proc) -> bool {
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
    let (euid, may) = (me.uid, capable(me, CAP_SYS_NICE));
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
