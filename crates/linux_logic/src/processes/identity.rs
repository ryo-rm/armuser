use crate::args::{int, uint, Args};
use crate::errno::Errno;

pub const NO_ID: u32 = u32::MAX;
pub const MAX_GROUPS: u64 = 65536;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cred {
    pub real: u32,
    pub eff: u32,
    pub saved: u32,
    pub fs: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Authority {
    Privileged,
    Ordinary,
}

#[derive(Clone, Copy)]
pub enum Kind {
    User,
    Group,
}

#[derive(Clone, Copy)]
pub enum Change {
    Set(u32),
    RealEffective(u32, u32),
    Res([u32; 3]),
    FileSystem(u32),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Update {
    Same,
    Ids(Cred),
    FileSystem(Cred),
}

impl Change {
    pub fn set([id, ..]: Args) -> Self {
        Self::Set(uint(id))
    }
    pub fn pair([r, e, ..]: Args) -> Self {
        Self::RealEffective(uint(r), uint(e))
    }
    pub fn triple([r, e, s, ..]: Args) -> Self {
        Self::Res([r, e, s].map(uint))
    }
    pub fn file([id, ..]: Args) -> Self {
        Self::FileSystem(uint(id))
    }
}

impl Cred {
    fn holds(self, id: u32) -> bool {
        [self.real, self.eff, self.saved].contains(&id)
    }

    pub fn change(self, request: Change, authority: Authority) -> Result<Update, Errno> {
        let privileged = authority == Authority::Privileged;
        let mut next = self;
        match request {
            Change::Set(NO_ID) => return Err(Errno::EINVAL),
            Change::Set(id) if privileged => (next.real, next.eff, next.saved) = (id, id, id),
            Change::Set(id) if id == self.real || id == self.saved => next.eff = id,
            Change::Set(_) => return Err(Errno::EPERM),
            Change::RealEffective(real, eff) => {
                if !privileged && ![NO_ID, self.real, self.eff].contains(&real) {
                    return Err(Errno::EPERM);
                }
                if !privileged && eff != NO_ID && !self.holds(eff) {
                    return Err(Errno::EPERM);
                }
                if real != NO_ID {
                    next.real = real;
                }
                if eff != NO_ID {
                    next.eff = eff;
                }
                if real != NO_ID || eff != NO_ID && eff != self.real {
                    next.saved = next.eff;
                }
            }
            Change::Res(given) => return self.res(given, authority),
            Change::FileSystem(id) => {
                if id == NO_ID || !(privileged || self.holds(id) || id == self.fs) {
                    return Ok(Update::Same);
                }
                next.fs = id;
                return Ok(Update::FileSystem(next));
            }
        }
        next.fs = next.eff;
        Ok(Update::Ids(next))
    }

    fn res(self, given: [u32; 3], authority: Authority) -> Result<Update, Errno> {
        if authority == Authority::Ordinary && given.iter().any(|&id| id != NO_ID && !self.holds(id)) {
            return Err(Errno::EPERM);
        }
        let mut next = self;
        for (slot, id) in [&mut next.real, &mut next.eff, &mut next.saved].into_iter().zip(given) {
            if id != NO_ID {
                *slot = id;
            }
        }
        // Omitting the effective id on a no-op leaves the file-system id alone.
        if next == self && (given[1] == NO_ID || self.eff == self.fs) {
            return Ok(Update::Same);
        }
        next.fs = next.eff;
        Ok(Update::Ids(next))
    }
}

pub struct Limits {
    pub pid: i64,
    resource: u32,
    pub new: u64,
    pub old: u64,
}

impl Limits {
    pub fn parse([pid, resource, new, old, ..]: Args) -> Self {
        Self { pid: i64::from(int(pid)), resource: uint(resource), new, old }
    }

    /// Check the resource only after copying the proposed limits.
    pub fn index(&self, count: usize) -> Result<usize, Errno> {
        usize::try_from(self.resource).ok().filter(|&index| index < count).ok_or(Errno::EINVAL)
    }
}

#[derive(Clone, Copy)]
pub enum PriorityTarget {
    Process(i64),
    Group(i64),
    User(u32),
}

pub struct Priority {
    pub target: PriorityTarget,
    pub nice: i32,
}

impl Priority {
    pub fn parse([which, who, nice, ..]: Args) -> Result<Self, Errno> {
        let target = match int(which) {
            0 => PriorityTarget::Process(i64::from(int(who))),
            1 => PriorityTarget::Group(i64::from(int(who))),
            2 => PriorityTarget::User(uint(who)),
            _ => return Err(Errno::EINVAL),
        };
        Ok(Self { target, nice: int(nice).clamp(-20, 19) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Authority::{Ordinary, Privileged};
    const ID: Cred = Cred { real: 1, eff: 2, saved: 3, fs: 4 };

    #[test]
    fn setid_needs_real_or_saved_unless_privileged() {
        assert_eq!(ID.change(Change::Set(2), Ordinary), Err(Errno::EPERM));
        assert_eq!(ID.change(Change::Set(3), Ordinary), Ok(Update::Ids(Cred { eff: 3, fs: 3, ..ID })));
        assert_eq!(ID.change(Change::Set(NO_ID), Privileged), Err(Errno::EINVAL));
        assert_eq!(ID.change(Change::set([1 << 40; 6]), Privileged), Ok(Update::Ids(Cred { real: 0, eff: 0, saved: 0, fs: 0 })));
    }

    #[test]
    fn saved_id_follows_the_effective_id_when_setting_real() {
        assert_eq!(ID.change(Change::RealEffective(3, 1), Ordinary), Err(Errno::EPERM));
        assert_eq!(ID.change(Change::RealEffective(2, 1), Ordinary), Ok(Update::Ids(Cred { real: 2, eff: 1, saved: 1, fs: 1 })));
        assert_eq!(ID.change(Change::RealEffective(NO_ID, 1), Ordinary), Ok(Update::Ids(Cred { eff: 1, fs: 1, ..ID })));
    }

    #[test]
    fn omitted_and_explicit_effective_ids_differ() {
        assert_eq!(ID.change(Change::Res([NO_ID; 3]), Ordinary), Ok(Update::Same));
        assert_eq!(ID.change(Change::Res([1, 2, 3]), Ordinary), Ok(Update::Ids(Cred { fs: 2, ..ID })));
        assert_eq!(ID.change(Change::Res([3, 2, 4]), Ordinary), Err(Errno::EPERM));
        assert_eq!(ID.change(Change::FileSystem(5), Ordinary), Ok(Update::Same));
        assert_eq!(ID.change(Change::FileSystem(3), Ordinary), Ok(Update::FileSystem(Cred { fs: 3, ..ID })));
    }
}
