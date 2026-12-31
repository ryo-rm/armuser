#![forbid(unsafe_code)]
use super::*;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Privileges {
    NoNew,
    Normal,
}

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
        self.securebits = armuser_linux_logic::args::uint(bits);
        true
    }

    // PR_SET_KEEPCAPS: false once the flag is locked.
    #[expect(clippy::fn_params_excessive_bools, reason = "prctl in syscall dispatch passes the checked flag")]
    pub(crate) fn set_keep_caps(&mut self, keep: bool) -> bool {
        if self.securebits & SECBIT_KEEP_CAPS_LOCKED != 0 {
            return false;
        }
        self.securebits = self.securebits & !SECBIT_KEEP_CAPS | if keep { SECBIT_KEEP_CAPS } else { 0 };
        true
    }

    // PR_CAP_AMBIENT_RAISE: false for a capability that is not both permitted and inheritable.
    pub(crate) fn raise_ambient(&mut self, cap: u64) -> bool {
        let Some(bit) = u32::try_from(cap).ok().and_then(|shift| 1u64.checked_shl(shift)) else { return false };
        if self.permitted & self.inheritable & bit == 0 || self.securebits & SECBIT_NO_CAP_AMBIENT_RAISE != 0 {
            return false;
        }
        self.ambient |= bit;
        true
    }

    // What execve of a file without set-id bits or file capabilities makes of the sets and the effective ids of a process with these ids and
    // supplementary groups (cap_bprm_creds_from_file). Root gets the bounding and the inheritable set, unless SECBIT_NOROOT. An effective group that the
    // process is not in counts as a change of id, which takes the ambient set; with no_new_privs that, or a capability that was not permitted, gives the
    // real ids back in place of the effective ones. Returns AT_SECURE.
    pub(super) fn exec(&mut self, ids: &mut [Cred; 2], groups: &[u32], privileges: Privileges) -> bool {
        let [user, group] = ids;
        let root = self.securebits & SECBIT_NOROOT == 0 && (user.real == 0 || user.eff == 0);
        // Taken before the ids are given back, as a kernel does.
        let effective = root && user.eff == 0;
        let mut permitted = if root { self.bounding | self.inheritable } else { 0 };
        let outside = group.eff != group.fs && !groups.contains(&group.eff);
        if privileges == Privileges::NoNew {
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
    pub(super) fn setfsuid(&mut self, old: u32, new: u32) {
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
    pub(super) fn setuid(&mut self, old: Cred, new: Cred) {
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
