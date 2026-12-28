// Who a process is and what it may do: user and group ids, capabilities, priorities, resource limits and keys. A process starts as root and may give up the privilege: it then
// sets an id only as a kernel lets a process do it that has given it up, and the file calls check its ids (identity_state.rs says what is privileged).
// The rows of the call table (table.rs) that belong to this group, one each. The state of
// the calls that set an id, a priority or a limit is in identity_state.rs.
use super::identity_state::{self, capable, creds, groups, limit, set_creds, set_groups, set_limit, Cred, SetId, MAX_GROUPS, NLIMITS, NO_ID};
use crate::host::{ArmuHostStat, ARMU_HOST_AT_SYMLINK_NOFOLLOW};
use crate::syscall::*;
use crate::Proc;
use crate::ARMU_STOP_HOST;

pub(crate) const ROWS: &[Call] = &[
    call("getresuid", "", &[], &[], |p, a| p.getres_ids(0, [a[0], a[1], a[2]])),
    call("getresgid", "", &[], &[], |p, a| p.getres_ids(1, [a[0], a[1], a[2]])),
    call("getgroups", "", &[], &[], |p, a| p.getgroups(a[0] as i32, a[1])),
    call("setgroups", "", &[], &[], |p, a| p.setgroups(a[0] as i32 as u32 as u64, a[1])),
    call("capget", "", &[], &[], kernel!("capget")),
    call("getuid", "", &[], &[], |p, _| creds(p)[0].real as i64),
    call("geteuid", "", &[], &[], IDS),
    call("getgid", "", &[], &[], |p, _| creds(p)[1].real as i64),
    call("getegid", "", &[], &[], |p, _| p.gid as i64),
    call("setuid", "", &[], &[], |p, a| p.setid(0, a[0])),
    call("setgid", "", &[], &[], |p, a| p.setid(1, a[0])),
    call("setreuid", "", &[], &[], |p, a| p.setreid(0, a[0], a[1])),
    call("setregid", "", &[], &[], |p, a| p.setreid(1, a[0], a[1])),
    call("setresuid", "", &[], &[], |p, a| p.setresid(0, a[0], a[1], a[2])),
    call("setresgid", "", &[], &[], |p, a| p.setresid(1, a[0], a[1], a[2])),
    call("setfsuid", "", &[], &[], |p, a| p.setfsid(0, a[0])),
    call("setfsgid", "", &[], &[], |p, a| p.setfsid(1, a[0])),
    // The priority is the process's, for every thread: identity_state.rs.
    call("setpriority", "", &[], &[], kernel!("setpriority")),
    call("getpriority", "", &[], &[], kernel!("getpriority")),
    // The limits of the process, as prlimit64 gives and sets them.
    call("getrlimit", "", &[], &[], |p, a| p.prlimit64(0, a[0], 0, a[1])),
    call("setrlimit", "", &[], &[UNENFORCED], |p, a| p.prlimit64(0, a[0], a[1], 0)),
    call("prlimit64", "", &[], &[UNENFORCED], |p, a| p.prlimit64(a[0], a[1], a[2], a[3])),
    call("capset", "", &[], &[], |p, a| p.capset(a[0], a[1])),
    // Administration and privilege: a kernel built without keys.
    out_of_scope("add_key", ARMU_ERRNO_ENOSYS),
    out_of_scope("request_key", ARMU_ERRNO_ENOSYS),
    out_of_scope("keyctl", ARMU_ERRNO_ENOSYS),
];

// Who owns what a process creates, and whether a directory it creates keeps the set-group-id bit. The kernel's rule: the file-system ids of the creator, except
// that in a directory with the set-group-id bit the group is the directory's and a new directory has the bit too. A host gives a file it creates the owner 0:0
// (host.h), so only a creation that differs from that is followed by a chown.
// The capability that lets a process set any id of the kind (0 users, 1 groups).
fn may_set(kind: usize) -> u32 {
    if kind == 0 {
        identity_state::CAP_SETUID
    } else {
        identity_state::CAP_SETGID
    }
}

pub(crate) struct Birth {
    uid: u32,
    gid: u32,
    setgid: bool,
}

impl Birth {
    // Whether the host's own answer is the right one.
    pub(crate) fn plain(&self) -> bool {
        self.uid == 0 && self.gid == 0 && !self.setgid
    }
}

impl Proc {
    // The owner of a file or directory this process creates at path (an absolute path). A parent the host cannot show has no set-group-id bit.
    pub(crate) fn birth(&self, path: &[u8]) -> Birth {
        let (uid, gid) = (creds(self)[0].fs, creds(self)[1].fs);
        let cut = path.iter().rposition(|&c| c == b'/').unwrap_or(0);
        let parent = if cut == 0 { &b"/"[..] } else { path.get(..cut).unwrap_or(b"/") };
        let mut s = ArmuHostStat::default();
        if self.h.stat(parent, 0, &mut s) >= 0 && s.mode & 0o170000 == 0o040000 && s.mode & 0o2000 != 0 {
            return Birth { uid, gid: s.gid, setgid: true };
        }
        Birth { uid, gid, setgid: false }
    }

    // Gives the file just created at host descriptor fd its owner. False when the host cannot: every host table has chown.
    pub(crate) fn chown_new_fd(&self, fd: i32, b: &Birth) -> bool {
        self.h.fchown(fd, b.uid, b.gid) >= 0
    }
    // The same, and the run stops by name when the host cannot.
    pub(crate) fn own_new_fd(&mut self, fd: i32, b: &Birth) -> bool {
        let done = self.chown_new_fd(fd, b);
        if !done {
            self.stop(ARMU_STOP_HOST, "the host did not set the owner of a file it created");
        }
        done
    }

    // The same for the entry just created at path (a directory, or a symbolic link that is not followed). perm is the permission bits a directory is
    // given again when the set-group-id bit comes with them.
    pub(crate) fn own_new_path(&mut self, path: &[u8], b: &Birth, perm: Option<u32>) -> bool {
        let chowned = self.h.chown(path, ARMU_HOST_AT_SYMLINK_NOFOLLOW, b.uid, b.gid) >= 0;
        if !chowned || perm.is_some_and(|m| b.setgid && self.h.chmod(path, 0, m | 0o2000) < 0) {
            self.stop(ARMU_STOP_HOST, "the host did not set the owner of an entry it created");
            return false;
        }
        true
    }

    // The ids one kind at a time, as a kernel keeps them: kind 0 is users and 1 is groups.
    fn kind(&self, kind: usize) -> Cred {
        creds(self)[kind]
    }
    fn keep(&mut self, kind: usize, c: Cred, by: SetId) {
        let mut all = creds(self);
        all[kind] = c;
        set_creds(self, all, by);
    }

    // getresuid and getresgid: the real, effective and saved id, stored one after the other.
    fn getres_ids(&mut self, kind: usize, addrs: [u64; 3]) -> i64 {
        let c = self.kind(kind);
        for (at, id) in addrs.into_iter().zip([c.real, c.eff, c.saved]) {
            if self.put(at, &id.to_le_bytes()).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
        }
        0
    }

    // setuid and setgid. With the privilege all three ids change; without it the effective id may take the real or the saved one.
    fn setid(&mut self, kind: usize, id: u64) -> i64 {
        let id = id as u32;
        if id == NO_ID {
            return err(ARMU_ERRNO_EINVAL);
        }
        let mut c = self.kind(kind);
        if capable(self, may_set(kind)) {
            (c.real, c.eff, c.saved) = (id, id, id);
        } else if id == c.real || id == c.saved {
            c.eff = id;
        } else {
            return err(ARMU_ERRNO_EPERM);
        }
        c.fs = c.eff;
        self.keep(kind, c, SetId::Ids);
        0
    }

    // setreuid and setregid: -1 leaves an id as it is. The saved id follows the effective one when the real id is set or the effective id leaves the old real one.
    fn setreid(&mut self, kind: usize, real: u64, eff: u64) -> i64 {
        let (real, eff) = (real as u32, eff as u32);
        let (mut c, may) = (self.kind(kind), capable(self, may_set(kind)));
        let old = c;
        if real != NO_ID {
            if !may && real != old.real && real != old.eff {
                return err(ARMU_ERRNO_EPERM);
            }
            c.real = real;
        }
        if eff != NO_ID {
            if !may && eff != old.real && eff != old.eff && eff != old.saved {
                return err(ARMU_ERRNO_EPERM);
            }
            c.eff = eff;
        }
        if real != NO_ID || (eff != NO_ID && eff != old.real) {
            c.saved = c.eff;
        }
        c.fs = c.eff;
        self.keep(kind, c, SetId::Ids);
        0
    }

    // setresuid and setresgid: without the privilege each id given must be one of the three the process has.
    fn setresid(&mut self, kind: usize, real: u64, eff: u64, saved: u64) -> i64 {
        let given = [real as u32, eff as u32, saved as u32];
        let (mut c, may) = (self.kind(kind), capable(self, may_set(kind)));
        if !may && given.iter().any(|&g| g != NO_ID && g != c.real && g != c.eff && g != c.saved) {
            return err(ARMU_ERRNO_EPERM);
        }
        // A call that changes nothing also leaves the file-system id, which follows an effective id only when one is given.
        let [real, eff, saved] = given;
        let same = |g: u32, id: u32| g == NO_ID || g == id;
        if same(real, c.real) && same(saved, c.saved) && (eff == NO_ID || (eff == c.eff && eff == c.fs)) {
            return 0;
        }
        for (slot, g) in [&mut c.real, &mut c.eff, &mut c.saved].into_iter().zip(given) {
            if g != NO_ID {
                *slot = g;
            }
        }
        c.fs = c.eff;
        self.keep(kind, c, SetId::Ids);
        0
    }

    // setfsuid and setfsgid answer the id they had before, whether they changed it or not.
    fn setfsid(&mut self, kind: usize, id: u64) -> i64 {
        let id = id as u32;
        let mut c = self.kind(kind);
        let before = c.fs;
        if id != NO_ID && (capable(self, may_set(kind)) || id == c.real || id == c.eff || id == c.saved || id == c.fs) {
            c.fs = id;
            self.keep(kind, c, SetId::FileSystem);
        }
        before as i64
    }

    // getgroups: a size of 0 asks only for the count.
    fn getgroups(&mut self, size: i32, list: u64) -> i64 {
        let n = groups(self).len();
        if size < 0 {
            return err(ARMU_ERRNO_EINVAL);
        }
        if size == 0 {
            return n as i64;
        }
        if n > size as usize {
            return err(ARMU_ERRNO_EINVAL);
        }
        let bytes: Vec<u8> = groups(self).iter().flat_map(|g| g.to_le_bytes()).collect();
        if self.put(list, &bytes).is_none() {
            return err(ARMU_ERRNO_EFAULT);
        }
        n as i64
    }

    // setgroups: the privilege first, then the count (at most MAX_GROUPS), then the list, one id at a time: a bad address is
    // EFAULT and the id that stands for no change EINVAL, whichever comes first. The list is kept sorted, duplicates and all.
    fn setgroups(&mut self, count: u64, list: u64) -> i64 {
        if !capable(self, identity_state::CAP_SETGID) {
            return err(ARMU_ERRNO_EPERM);
        }
        if count > MAX_GROUPS {
            return err(ARMU_ERRNO_EINVAL);
        }
        let mut ids = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Some(id) = list.checked_add(i * 4).and_then(|at| self.mem.read_u32(at)) else { return err(ARMU_ERRNO_EFAULT) };
            if id == u32::MAX {
                return err(ARMU_ERRNO_EINVAL);
            }
            ids.push(id);
        }
        if set_groups(self, ids) {
            0
        } else {
            err(ARMU_ERRNO_ENOMEM)
        }
    }

    // prlimit64 of this process, which getrlimit and setrlimit are too. The new limit is read first (a bad address is EFAULT before a bad resource is
    // EINVAL), then checked as a kernel does: the soft limit does not pass the hard one, the hard limit of the descriptors stays within the 1 << 20 a kernel
    // allows by default, and only a privileged process raises a hard limit. The old limit is written last, after a new one took effect.
    // The limits the layer acts on are the descriptors, the stack of the next program and the address space (identity_state.rs), the bytes of the message queues (mq_open) and the locked bytes of one call (memory.rs, lock_range).
    // Lowering RLIMIT_CPU, FSIZE, DATA, NPROC or SIGPENDING below its default stops the run, and the others are kept for the guest to read back.
    pub(crate) fn prlimit64(&mut self, pid: u64, resource: u64, new: u64, old: u64) -> i64 {
        if pid != 0 && pid != self.pid as u64 {
            return err(ARMU_ERRNO_EPERM);
        }
        let wanted = if new != 0 {
            match crate::abi!(self, self.arm_rlimit(new), self.mem.read_array::<16>(new)) {
                Some(k) => Some((
                    u64::from_le_bytes([k[0], k[1], k[2], k[3], k[4], k[5], k[6], k[7]]),
                    u64::from_le_bytes([k[8], k[9], k[10], k[11], k[12], k[13], k[14], k[15]]),
                )),
                None => return err(ARMU_ERRNO_EFAULT),
            }
        } else {
            None
        };
        if resource >= NLIMITS as u64 {
            return err(ARMU_ERRNO_EINVAL);
        }
        let resource = resource as usize;
        let (soft, hard) = limit(self, resource);
        if let Some((cur, max)) = wanted {
            if cur > max {
                return err(ARMU_ERRNO_EINVAL);
            }
            // The layer's table of descriptors is its fs.nr_open: a soft limit past it is refused as one past that is.
            if (resource == identity_state::RLIMIT_NOFILE && (max > MAX_OPEN_LIMIT || cur > MAX_FDS as u64))
                || (max > hard && !capable(self, identity_state::CAP_SYS_RESOURCE))
            {
                return err(ARMU_ERRNO_EPERM);
            }
            // A limit that is only stored would be a wrong answer for a program that relies on it.
            if matches!(
                resource,
                identity_state::RLIMIT_CPU
                    | identity_state::RLIMIT_FSIZE
                    | identity_state::RLIMIT_DATA
                    | identity_state::RLIMIT_NPROC
                    | identity_state::RLIMIT_SIGPENDING
            ) && cur < identity_state::default_limit(self, resource).0
            {
                return self.limit("prlimit64", UNENFORCED, "");
            }
            set_limit(self, resource, (cur, max));
        }
        if old != 0 {
            let mut k = [0u8; 16];
            put_u64(&mut k, 0, soft);
            put_u64(&mut k, 8, hard);
            if crate::abi!(self, self.put_arm_rlimit(old, soft, hard, &k), self.put(old, &k)).is_none() {
                return err(ARMU_ERRNO_EFAULT);
            }
        }
        0
    }
}

const UNENFORCED: &str = "that lowers a limit the layer does not enforce";

// The most a hard limit of open files may be: the default of fs.nr_open of a kernel.
const MAX_OPEN_LIMIT: u64 = 1 << 20;
