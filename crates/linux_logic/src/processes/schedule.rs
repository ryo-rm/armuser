use crate::args::{int, uint, Args};
use crate::errno::Errno;

pub struct Parameters {
    pub policy: i32,
    pub address: u64,
}

impl Parameters {
    pub fn parse(name: &str, [pid, arg, param, ..]: Args) -> Result<Self, Errno> {
        let (policy, address) = if name == "sched_setscheduler" { (int(arg), param) } else { (0, arg) };
        if policy < 0 || address == 0 || int(pid) < 0 {
            return Err(Errno::EINVAL);
        }
        Ok(Self { policy, address })
    }

    // The policy number is checked only after reading the priority.
    pub fn check(&self, priority: u32) -> Result<(), Errno> {
        const RESET_ON_FORK: u32 = 0x4000_0000;
        policy(self.policy.cast_unsigned() & !RESET_ON_FORK, priority)?;
        if self.policy != 0 {
            return Err(Errno::EPERM);
        }
        Ok(())
    }
}

fn policy(number: u32, priority: u32) -> Result<(), Errno> {
    match number {
        0 | 3 | 5 if priority == 0 => Ok(()),
        1 | 2 if (1..=99).contains(&priority) => Ok(()),
        _ => Err(Errno::EINVAL),
    }
}

pub const ATTR_SIZE: u32 = 56;
const VERSION_ZERO: u32 = 48;
const MAX_SIZE: u32 = 4096;

pub fn attr_size(size: u32) -> Result<u32, Errno> {
    match size {
        0 => Ok(VERSION_ZERO),
        VERSION_ZERO..=MAX_SIZE => Ok(size),
        _ => Err(Errno::E2BIG),
    }
}

pub fn get_attr([pid, attr, size, flags, ..]: Args) -> Result<(u64, u32), Errno> {
    let size = uint(size);
    if attr == 0 || int(pid) < 0 || !(VERSION_ZERO..=MAX_SIZE).contains(&size) || uint(flags) != 0 {
        return Err(Errno::EINVAL);
    }
    Ok((attr, size.min(ATTR_SIZE)))
}

pub fn set_attr([pid, attr, flags, ..]: Args) -> Result<u64, Errno> {
    if attr == 0 || int(pid) < 0 || uint(flags) != 0 {
        return Err(Errno::EINVAL);
    }
    Ok(attr)
}

pub fn check_attr(bytes: &[u8; 56]) -> Result<(), Errno> {
    let [_, number, lo, hi, nice, priority, _, _, deadline_lo, deadline_hi, ..] = bytes.as_chunks::<4>().0 else { return Err(Errno::EINVAL) };
    let number = u32::from_le_bytes(*number);
    let priority = u32::from_le_bytes(*priority);
    let flags = u32::from_le_bytes(*lo);
    if flags & !0x7f != 0 || *hi != [0; 4] {
        return Err(Errno::EINVAL);
    }
    if number == 6 {
        if priority != 0 || (*deadline_lo == [0; 4] && *deadline_hi == [0; 4]) {
            return Err(Errno::EINVAL);
        }
    } else {
        policy(number, priority)?;
    }
    if number != 0 || flags != 0 || *nice != [0; 4] {
        return Err(Errno::EPERM);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    Process(i64),
    Group(i64),
    User(u32),
}

impl Target {
    fn parse([which, who, ..]: Args) -> Result<Self, Errno> {
        match int(which) {
            1 => Ok(Self::Process(i64::from(int(who)))),
            2 => Ok(Self::Group(i64::from(int(who)))),
            3 => Ok(Self::User(uint(who))),
            _ => Err(Errno::EINVAL),
        }
    }
}

pub enum IoPriority {
    Get(Target),
    Set(Target, i32),
}

impl IoPriority {
    pub fn parse(name: &str, args: Args) -> Result<Self, Errno> {
        if name == "ioprio_get" {
            return Ok(Self::Get(Target::parse(args)?));
        }
        let value = int(args[2]);
        // Class zero has no level.
        match (value.cast_unsigned() >> 13) & 7 {
            0 if value & 7 == 0 => (),
            1..=3 => (),
            _ => return Err(Errno::EINVAL),
        }
        let target = Target::parse(args)?;
        if matches!(target,Target::Process(id) if id < 0) {
            return Err(Errno::ESRCH);
        }
        Ok(Self::Set(target, value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn realtime_priority_range_precedes_permission() {
        let param = Parameters::parse("sched_setscheduler", [0, (1 << 44) | 2, 1, 0, 0, 0]).unwrap();
        assert_eq!(param.check(0), Err(Errno::EINVAL));
        assert_eq!(param.check(99), Err(Errno::EPERM));
        assert_eq!(param.check(100), Err(Errno::EINVAL));
    }

    #[test]
    fn zero_size_is_version_zero_only_on_input() {
        assert_eq!(attr_size(0), Ok(48));
        assert_eq!(get_attr([0, 1, 0, 0, 0, 0]), Err(Errno::EINVAL));
        assert_eq!(get_attr([0, 1, (1 << 41) | 64, 1 << 45, 0, 0]), Ok((1, 56)));
        let mut attr = [0; 56];
        attr[4] = 6;
        assert_eq!(check_attr(&attr), Err(Errno::EINVAL));
        attr[39] = 1;
        assert_eq!(check_attr(&attr), Err(Errno::EPERM));
    }
}
