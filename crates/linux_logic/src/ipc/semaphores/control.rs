use super::{Access, Blocked, Caller, Condition, Entry, Id, Invalid, Semaphores, Set, Sets, MAX_VALUE};
use crate::args::{int, Args};
use crate::errno::Errno;
use crate::ipc::{count, low, Change, Perm};
use alloc::vec::Vec;

pub enum Command {
    Remove,
    Set,
    Stat,
    One(Numbered),
    GetAll,
    SetAll,
}

pub struct Control {
    pub id: Id,
    pub cmd: Command,
    pub arg: u64,
    number: i32,
}

pub enum Input {
    None,
    Change(Change),
    Values(Vec<u16>),
}

pub enum Output {
    Value(u64),
    Pid(i32),
    Stat([u8; 88]),
    Values(Vec<u8>),
}

impl Control {
    pub fn parse([id, num, cmd, arg, ..]: Args) -> Result<Self, Invalid> {
        let cmd = match int(cmd) {
            0 => Command::Remove,
            1 => Command::Set,
            2 => Command::Stat,
            11 => Command::One(Numbered::Pid),
            12 => Command::One(Numbered::Value),
            13 => Command::GetAll,
            14 => Command::One(Numbered::Waiting(Condition::Decrement)),
            15 => Command::One(Numbered::Waiting(Condition::Zero)),
            16 => Command::One(Numbered::Set(u16::try_from(int(arg)).ok().filter(|&v| v <= MAX_VALUE).ok_or(Errno::ERANGE))),
            17 => Command::SetAll,
            3 | 18..=20 => return Err(Invalid::Command(low(cmd))),
            _ => return Err(Errno::EINVAL.into()),
        };
        Ok(Self { id: Id::parse(id)?, cmd, number: int(num), arg })
    }

    // SETVAL checks the signed word before looking up the set. SETALL needs the size first.
    pub fn size(&self, sets: &Sets) -> Result<u64, Errno> {
        if let Command::One(Numbered::Set(Err(error))) = self.cmd {
            return Err(error);
        }
        Ok(sets.get(self.id).ok_or(Errno::EINVAL)?.data.count())
    }

    pub fn execute(self, namespace: &mut Semaphores, who: &Caller, input: Input) -> Result<Output, Errno> {
        let Semaphores { sets, waiters } = namespace;
        let Entry { perm, data: set } = sets.get_mut(self.id).ok_or(Errno::EINVAL)?;
        let result = match self.cmd {
            Command::Remove => {
                perm.owner(who)?;
                sets.remove(self.id);
                0
            }
            Command::Set => set.change(perm, input, who)?,
            Command::Stat => {
                perm.check(who, Access::READ)?;
                return Ok(Output::Stat(set.stat(perm)));
            }
            Command::GetAll => {
                perm.check(who, Access::READ)?;
                return Ok(Output::Values(set.vals.iter().flat_map(|v| v.to_le_bytes()).collect()));
            }
            Command::SetAll => {
                perm.check(who, Access::WRITE)?;
                set.replace(input, who)?;
                0
            }
            Command::One(op) => {
                let number = u16::try_from(self.number).ok().filter(|&n| usize::from(n) < set.len()).ok_or(Errno::EINVAL)?;
                perm.check(who, op.access())?;
                match op {
                    Numbered::Waiting(condition) => {
                        let blocked = Blocked { id: self.id, number, condition };
                        count(waiters.iter().filter(|w| w.blocked == blocked).count())
                    }
                    Numbered::Pid => return Ok(Output::Pid(*set.pids.get(usize::from(number)).ok_or(Errno::EINVAL)?)),
                    Numbered::Value => u64::from(*set.vals.get(usize::from(number)).ok_or(Errno::EINVAL)?),
                    Numbered::Set(value) => set.assign(number, value?, who)?,
                }
            }
        };
        Ok(Output::Value(result))
    }
}

impl Input {
    pub fn values(raw: &[u8]) -> Result<Self, Errno> {
        let vals = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&word| {
                let value = u16::from_le_bytes(word);
                if value > MAX_VALUE {
                    Err(Errno::ERANGE)
                } else {
                    Ok(value)
                }
            })
            .collect::<Result<_, _>>()?;
        Ok(Self::Values(vals))
    }
}

pub enum Numbered {
    Pid,
    Value,
    Waiting(Condition),
    Set(Result<u16, Errno>),
}

impl Numbered {
    fn access(&self) -> Access {
        match self {
            Self::Pid | Self::Value | Self::Waiting(_) => Access::READ,
            Self::Set(_) => Access::WRITE,
        }
    }
}

impl Set {
    fn change(&mut self, perm: &mut Perm, input: Input, who: &Caller) -> Result<u64, Errno> {
        perm.owner(who)?;
        let Input::Change(change) = input else { return Err(Errno::EFAULT) };
        perm.update(change);
        self.ctime = who.now;
        Ok(0)
    }

    fn replace(&mut self, input: Input, who: &Caller) -> Result<(), Errno> {
        let Input::Values(vals) = input else { return Err(Errno::EFAULT) };
        if vals.len() != self.len() {
            return Err(Errno::EFAULT);
        }
        self.vals = vals;
        self.pids.fill(who.sender());
        self.ctime = who.now;
        Ok(())
    }

    fn assign(&mut self, number: u16, v: u16, who: &Caller) -> Result<u64, Errno> {
        let n = usize::from(number);
        let value = self.vals.get_mut(n).ok_or(Errno::EINVAL)?;
        let pid = self.pids.get_mut(n).ok_or(Errno::EINVAL)?;
        *value = v;
        *pid = who.sender();
        self.ctime = who.now;
        Ok(0)
    }

    fn stat(&self, perm: &Perm) -> [u8; 88] {
        let mut b = [0; 88];
        b[..48].copy_from_slice(&perm.encode());
        b[48..56].copy_from_slice(&self.otime.to_le_bytes());
        b[56..64].copy_from_slice(&self.ctime.to_le_bytes());
        b[64..72].copy_from_slice(&self.count().to_le_bytes());
        b
    }
}
