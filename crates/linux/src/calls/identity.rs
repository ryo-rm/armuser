#![forbid(unsafe_code)]

use super::identity_state::{self, capable, creds, groups, limit, set_creds, set_groups, set_limit, SetId, MAX_GROUPS, NLIMITS, NO_ID};
use crate::answer::{Answer, Halt};
use crate::host::{ArmuHostStat, ARMU_HOST_AT_SYMLINK_NOFOLLOW};
use crate::syscall::*;
use crate::{Proc, ARMU_STOP_HOST};
use armuser_linux_logic::args::{int, Args};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::processes::identity::{Authority, Change, Kind, Limits, Update};
use Kind::{Group, User};
use Named::{By, Bytes};

const THREE: &[Named] = &[Bytes(0, 4), Bytes(1, 4), Bytes(2, 4)];
const GROUPS: &[Named] = &[By(|p, &[n, list, ..]| p.mem.name(list, u64::from(int(n).cast_unsigned()).saturating_mul(4)))];
const CAPS: &[Named] = &[Bytes(0, 8), Bytes(1, 24)];
const RLIMIT: u64 = 16;

pub(crate) const ROWS: &[Call] = &[
    typed("getresuid", "", &[], &[], THREE, |p, a| p.getres_ids(User, a)),
    typed("getresgid", "", &[], &[], THREE, |p, a| p.getres_ids(Group, a)),
    typed("getgroups", "", &[], &[], GROUPS, Proc::getgroups),
    typed("setgroups", "", &[], &[], GROUPS, Proc::setgroups),
    typed("capget", "", &[], &[], CAPS, kernel!("capget")),
    typed("getuid", "", &[], &[], &[], |p, _| Ok(u64::from(creds(p)[0].real))),
    typed("geteuid", "", &[], &[], &[], |p, _| Ok(u64::from(p.uid))),
    typed("getgid", "", &[], &[], &[], |p, _| Ok(u64::from(creds(p)[1].real))),
    typed("getegid", "", &[], &[], &[], |p, _| Ok(u64::from(p.gid))),
    typed("setuid", "", &[], &[], &[], |p, a| p.change_ids(User, Change::set(a))),
    typed("setgid", "", &[], &[], &[], |p, a| p.change_ids(Group, Change::set(a))),
    typed("setreuid", "", &[], &[], &[], |p, a| p.change_ids(User, Change::pair(a))),
    typed("setregid", "", &[], &[], &[], |p, a| p.change_ids(Group, Change::pair(a))),
    typed("setresuid", "", &[], &[], &[], |p, a| p.change_ids(User, Change::triple(a))),
    typed("setresgid", "", &[], &[], &[], |p, a| p.change_ids(Group, Change::triple(a))),
    typed("setfsuid", "", &[], &[], &[], |p, a| p.change_ids(User, Change::file(a))),
    typed("setfsgid", "", &[], &[], &[], |p, a| p.change_ids(Group, Change::file(a))),
    typed("setpriority", "", &[], &[], &[], kernel!("setpriority")),
    typed("getpriority", "", &[], &[], &[], kernel!("getpriority")),
    typed("getrlimit", "", &[], &[], &[Bytes(1, RLIMIT)], |p, [r, old, ..]| p.prlimit64(Limits::parse([0, r, 0, old, 0, 0]))),
    typed("setrlimit", "", &[], &[UNENFORCED], &[Bytes(1, RLIMIT)], |p, [r, new, ..]| p.prlimit64(Limits::parse([0, r, new, 0, 0, 0]))),
    typed("prlimit64", "", &[], &[UNENFORCED], &[Bytes(2, RLIMIT), Bytes(3, RLIMIT)], |p, a| p.prlimit64(Limits::parse(a))),
    typed("capset", "", &[], &[], CAPS, |p, [header, data, ..]| p.capset(header, data)),
    out_of_scope("add_key", Errno::ENOSYS.get()),
    out_of_scope("request_key", Errno::ENOSYS.get()),
    out_of_scope("keyctl", Errno::ENOSYS.get()),
];
// Who owns what a process creates, and whether a directory it creates keeps the set-group-id bit. The kernel's rule: the file-system ids of the creator, except
// that in a directory with the set-group-id bit the group is the directory's and a new directory has the bit too. A host gives a file it creates the owner 0:0
// (host.h), so only a creation that differs from that is followed by a chown.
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
    pub(crate) fn own_new_fd(&self, fd: i32, b: &Birth) -> Result<(), Halt> {
        if self.chown_new_fd(fd, b) {
            Ok(())
        } else {
            Err(Halt::host("the host did not set the owner of a file it created"))
        }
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

    fn getres_ids(&mut self, kind: Kind, [real, eff, saved, ..]: Args) -> Answer {
        let [user, group] = creds(self);
        let c = match kind {
            User => user,
            Group => group,
        };
        for (at, id) in [(real, c.real), (eff, c.eff), (saved, c.saved)] {
            self.put(at, &id.to_le_bytes()).ok_or(Errno::EFAULT)?;
        }
        Ok(0)
    }

    fn change_ids(&mut self, kind: Kind, request: Change) -> Answer {
        let mut ids = creds(self);
        let [user, group] = &mut ids;
        let (slot, cap) = match kind {
            User => (user, identity_state::CAP_SETUID),
            Group => (group, identity_state::CAP_SETGID),
        };
        let authority = if capable(self, cap) { Authority::Privileged } else { Authority::Ordinary };
        // setfsuid and setfsgid always return the previous id, including on denial.
        let value = if matches!(request, Change::FileSystem(_)) { u64::from(slot.fs) } else { 0 };
        let by = match slot.change(request, authority)? {
            Update::Same => return Ok(value),
            Update::Ids(next) => {
                *slot = next;
                SetId::Ids
            }
            Update::FileSystem(next) => {
                *slot = next;
                SetId::FileSystem
            }
        };
        set_creds(self, ids, by);
        Ok(value)
    }

    fn getgroups(&mut self, [size, list, ..]: Args) -> Answer {
        let n = groups(self).len();
        let size = usize::try_from(int(size)).map_err(|_| Errno::EINVAL)?;
        if size == 0 {
            return Ok(byte_count(n));
        }
        if size < n {
            return Err(Errno::EINVAL.into());
        }
        let bytes: Vec<u8> = groups(self).iter().flat_map(|g| g.to_le_bytes()).collect();
        self.put(list, &bytes).ok_or(Errno::EFAULT)?;
        Ok(byte_count(n))
    }

    // Check each id before trying the next address, so the first error wins.
    fn setgroups(&mut self, [count, list, ..]: Args) -> Answer {
        if !capable(self, identity_state::CAP_SETGID) {
            return Err(Errno::EPERM.into());
        }
        let count = u64::try_from(int(count)).map_err(|_| Errno::EINVAL)?;
        if count > MAX_GROUPS {
            return Err(Errno::EINVAL.into());
        }
        let mut ids = Vec::with_capacity(usize::try_from(count).map_err(|_| Errno::EINVAL)?);
        for i in 0..count {
            let at = i.checked_mul(4).and_then(|offset| list.checked_add(offset)).ok_or(Errno::EFAULT)?;
            let id = self.mem.read_u32(at).ok_or(Errno::EFAULT)?;
            if id == NO_ID {
                return Err(Errno::EINVAL.into());
            }
            ids.push(id);
        }
        if !set_groups(self, ids) {
            return Err(Errno::ENOMEM.into());
        }
        Ok(0)
    }

    fn prlimit64(&mut self, request: Limits) -> Answer {
        let wanted = if request.new == 0 {
            None
        } else {
            let addr = request.new;
            let bytes = crate::abi!(self, self.arm_rlimit(addr), self.mem.read_array::<16>(addr)).ok_or(Errno::EFAULT)?;
            let [soft, hard] = bytes.as_chunks::<8>().0 else { return Err(Errno::EFAULT.into()) };
            Some((u64::from_le_bytes(*soft), u64::from_le_bytes(*hard)))
        };
        if request.pid != 0 && request.pid != self.pid {
            return Err(if self.task(request.pid).is_none() { Errno::ESRCH } else { Errno::EPERM }.into());
        }
        let resource = request.index(NLIMITS)?;
        let (soft, hard) = limit(self, resource);
        if let Some(pair) = wanted {
            self.change_limit(resource, hard, pair)?;
        }
        // A fault writing the old pair leaves the new limits installed.
        if request.old != 0 {
            let mut bytes = [0; 16];
            put_u64(&mut bytes, 0, soft);
            put_u64(&mut bytes, 8, hard);
            crate::abi!(self, self.put_arm_rlimit(request.old, soft, hard, &bytes), self.put(request.old, &bytes)).ok_or(Errno::EFAULT)?;
        }
        Ok(0)
    }

    fn change_limit(&mut self, resource: usize, hard: u64, (cur, max): (u64, u64)) -> Result<(), Halt> {
        use identity_state::{RLIMIT_CPU, RLIMIT_DATA, RLIMIT_FSIZE, RLIMIT_NOFILE, RLIMIT_NPROC, RLIMIT_SIGPENDING};
        if cur > max {
            return Err(Errno::EINVAL.into());
        }
        if resource == RLIMIT_NOFILE && (max > MAX_OPEN_LIMIT || cur > byte_count(MAX_FDS))
            || max > hard && !capable(self, identity_state::CAP_SYS_RESOURCE)
        {
            return Err(Errno::EPERM.into());
        }
        if matches!(resource, RLIMIT_CPU | RLIMIT_FSIZE | RLIMIT_DATA | RLIMIT_NPROC | RLIMIT_SIGPENDING)
            && cur < identity_state::default_limit(self, resource).0
        {
            return Err(self.limit_halt("prlimit64", UNENFORCED, ""));
        }
        set_limit(self, resource, (cur, max));
        Ok(())
    }
}
const UNENFORCED: &str = "that lowers a limit the layer does not enforce";

// The most a hard limit of open files may be: the default of fs.nr_open of a kernel.
const MAX_OPEN_LIMIT: u64 = 1 << 20;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GUEST_LO, PAGE};

    fn process(state: &Shared) -> Result<Box<Proc>, i32> {
        let mut p = Proc::new(state.host(), 16 << 20, 0, 0, 32)?;
        assert!(p.mem.take(GUEST_LO, PAGE));
        Ok(p)
    }

    #[test]
    fn copy_in_precedes_resource_check_and_copy_out_follows_installation() -> Result<(), i32> {
        let state = Shared::new(Default::default());
        let mut p = process(&state)?;
        let high = 1 << 40;
        assert_eq!(p.test_call(261, [0, 99, 1, 0, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(261, [999999, 7, 1, 0, 0, 0]), Errno::EFAULT.negated());
        let mut bytes = [0; 16];
        put_u64(&mut bytes, 0, 42);
        put_u64(&mut bytes, 8, 43);
        assert!(p.put(GUEST_LO, &bytes).is_some());
        assert_eq!(p.test_call(261, [high, high | 7, GUEST_LO, 1, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(limit(&p, 7), (42, 43));
        assert_eq!(p.test_call(261, [0, 0, GUEST_LO, 0, 0, 0]), 0);
        assert!(p.stopped.is_some());
        assert_eq!(limit(&p, 0), identity_state::default_limit(&p, 0));
        Ok(())
    }

    #[test]
    fn partial_ids_and_denied_filesystem_id() -> Result<(), i32> {
        let state = Shared::new(Default::default());
        let mut p = process(&state)?;
        p.th.pdeathsig = 9;
        assert_eq!(p.test_call(146, [(1 << 42) | 17, 0, 0, 0, 0, 0]), 0);
        assert_eq!(p.th.pdeathsig, 0);
        assert_eq!(p.test_call(151, [18, 0, 0, 0, 0, 0]), 17);
        assert_eq!(creds(&p)[0].fs, 17);
        assert_eq!(p.test_call(148, [GUEST_LO, 1, GUEST_LO + 8, 0, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.mem.read_u32(GUEST_LO), Some(17));
        assert_eq!(p.mem.read_u32(GUEST_LO + 8), Some(0));
        assert_eq!(p.test_call(159, [u64::MAX, 1, 0, 0, 0, 0]), Errno::EPERM.negated());
        Ok(())
    }

    #[test]
    fn invalid_group_precedes_unreadable_following_group() -> Result<(), i32> {
        let state = Shared::new(Default::default());
        let mut p = process(&state)?;
        assert_eq!(p.test_call(159, [1 << 32, 1, 0, 0, 0, 0]), 0);
        let last = GUEST_LO + PAGE - 4;
        assert!(p.put(last, &NO_ID.to_le_bytes()).is_some());
        assert_eq!(p.test_call(159, [2, last, 0, 0, 0, 0]), Errno::EINVAL.negated());
        assert!(p.put(last, &17u32.to_le_bytes()).is_some());
        assert_eq!(p.test_call(159, [2, last, 0, 0, 0, 0]), Errno::EFAULT.negated());
        assert!(groups(&p).is_empty());
        Ok(())
    }
}
