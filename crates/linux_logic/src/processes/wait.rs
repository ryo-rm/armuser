use crate::args::{int, uint, Args};
use crate::errno::Errno;
use crate::flags::flags;

flags! { Options: u32 {
    NOHANG = 1, STOPPED = 2, EXITED = 4, CONTINUED = 8, NOWAIT = 0x0100_0000,
    NOTHREAD = 0x2000_0000, ALL = 0x4000_0000, CLONE = 0x8000_0000,
} }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    Any,
    Process(i64),
    Group(i64),
    Descriptor(i64),
}

#[derive(Clone, Copy)]
pub struct Family {
    pub pid: i64,
    pub parent: i64,
    pub group: i64,
    pub clone_child: bool,
}

#[derive(Clone, Copy)]
pub enum Output {
    Status(u64),
    Info(u64),
}

#[derive(Clone, Copy)]
pub struct WaitFor {
    pub target: Target,
    pub options: Options,
    pub output: Output,
    pub usage: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Invalid {
    Error(Errno),
    NotThread(u32),
}

impl WaitFor {
    #[inline]
    pub fn wait4([pid, status, raw, usage, ..]: Args, group: i64) -> Result<Self, Invalid> {
        let bits = uint(raw);
        let options = Options::parse(u64::from(bits)).ok_or(Invalid::Error(Errno::EINVAL))?;
        if options.contains(Options::NOWAIT) || options.contains(Options::EXITED) {
            return Err(Invalid::Error(Errno::EINVAL));
        }
        if options.contains(Options::NOTHREAD) {
            return Err(Invalid::NotThread(bits));
        }
        let target = match int(pid) {
            i32::MIN => return Err(Invalid::Error(Errno::ESRCH)),
            -1 => Target::Any,
            0 => Target::Group(group),
            id if id < 0 => Target::Group(i64::from(id.unsigned_abs())),
            id => Target::Process(i64::from(id)),
        };
        Ok(Self { target, options: options.union(Options::EXITED), output: Output::Status(status), usage })
    }

    #[inline]
    pub fn waitid([kind, id, info, raw, usage, _]: Args, group: i64) -> Result<Self, Invalid> {
        let bits = uint(raw);
        let options = Options::parse(u64::from(bits)).ok_or(Invalid::Error(Errno::EINVAL))?;
        let events = Options::EXITED.union(Options::STOPPED).union(Options::CONTINUED);
        if bits & events.bits() == 0 || uint(kind) > 3 {
            return Err(Invalid::Error(Errno::EINVAL));
        }
        if options.contains(Options::NOTHREAD) {
            return Err(Invalid::NotThread(bits));
        }
        let id = i64::from(int(id));
        let target = match uint(kind) {
            0 => Target::Any,
            1 if id > 0 => Target::Process(id),
            2 if id >= 0 => Target::Group(if id == 0 { group } else { id }),
            3 => Target::Descriptor(id),
            _ => return Err(Invalid::Error(Errno::EINVAL)),
        };
        Ok(Self { target, options, output: Output::Info(info), usage })
    }

    #[inline]
    pub fn matches(self, me: i64, child: Family) -> bool {
        if child.parent != me || !self.options.contains(Options::ALL) && child.clone_child != self.options.contains(Options::CLONE) {
            return false;
        }
        match self.target {
            Target::Any => true,
            Target::Process(pid) => child.pid == pid,
            Target::Group(group) => child.group == group,
            Target::Descriptor(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait4_masks_high_words_and_selects_group_and_child_kind() {
        let child = Family { pid: 102, parent: 100, group: 42, clone_child: true };
        for pid in [0, u64::from((-42i32).cast_unsigned()), 102, u64::MAX] {
            let req = WaitFor::wait4([pid | 1 << 45, 0, 1 << 40 | 1 << 31, 0, 0, 0], 42).unwrap();
            assert!(req.matches(100, child));
            assert!(!req.matches(101, child));
            assert!(!req.matches(100, Family { clone_child: false, ..child }));
        }
    }

    #[test]
    fn option_refusal_precedes_target_validation() {
        let flags = 0x2000_0000;
        assert_eq!(WaitFor::wait4([1 << 31, 0, flags, 0, 0, 0], 1).err(), Some(Invalid::NotThread(0x2000_0000)));
        assert_eq!(WaitFor::waitid([1, 0, 0, flags, 0, 0], 1).err(), Some(Invalid::Error(Errno::EINVAL)));
        assert_eq!(WaitFor::waitid([1, 0, 0, flags | 4, 0, 0], 1).err(), Some(Invalid::NotThread(0x2000_0004)));
    }
}
