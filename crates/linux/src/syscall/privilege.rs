#![forbid(unsafe_code)]

use super::*;
use crate::answer::Answer;
use armuser_linux_logic::args::{int, uint};
use armuser_linux_logic::errno::Errno;

const CAP_V1: u32 = 0x1998_0330;
const CAP_V2: u32 = 0x2007_1026;
const CAP_V3: u32 = 0x2008_0522;
const TIMER_SLACK: u64 = 50_000;

fn cap_bit(which: u64) -> Result<u64, Errno> {
    if which > CAP_LAST_CAP {
        return Err(Errno::EINVAL);
    }
    1u64.checked_shl(uint(which)).ok_or(Errno::EINVAL)
}

impl Proc {
    fn change_caps(&mut self, change: impl FnOnce(&mut Caps) -> bool) -> Answer {
        let mut sets = caps(self);
        if !change(&mut sets) {
            return Err(Errno::EPERM.into());
        }
        self.identity.caps = Some(sets);
        Ok(0)
    }

    pub(super) fn prctl(&mut self, option: i32, a: [u64; 4]) -> Answer {
        let [arg, b, c, d] = a;
        let zero = [b, c, d] == [0; 3];
        match option {
            1 if arg <= 64 => self.th.pdeathsig = arg.to_le_bytes()[0],
            2 => self.put(arg, &u32::from(self.th.pdeathsig).to_le_bytes()).ok_or(Errno::EFAULT)?,
            3 => return Ok(u64::from(!self.identity.undumpable)),
            4 if arg <= 1 => self.identity.undumpable = arg == 0,
            15 => self.set_thread_name(arg)?,
            16 => {
                let name = self.th.comm;
                self.put(arg, &name).ok_or(Errno::EFAULT)?;
            }
            29 => self.identity.timer_slack = (arg.cast_signed() > 0).then_some(arg),
            30 => return Ok(self.identity.timer_slack.unwrap_or(TIMER_SLACK)),
            36 => self.identity.subreaper = arg != 0,
            37 => self.put(arg, &u32::from(self.identity.subreaper).to_le_bytes()).ok_or(Errno::EFAULT)?,
            38 if arg == 1 && zero => self.no_new_privs = true,
            39 if a == [0; 4] => return Ok(u64::from(self.no_new_privs)),
            41 if zero => self.thp_disable = arg != 0,
            42 if a == [0; 4] => return Ok(u64::from(self.thp_disable)),
            0x5961_6d61 if matches!(arg, 0 | u64::MAX) || self.task(i64::from(int(arg))).is_some() => {}
            47 => return self.ambient_control(a),
            _ => return self.cap_control(option, arg),
        }
        Ok(0)
    }

    fn cap_control(&mut self, option: i32, arg: u64) -> Answer {
        match option {
            7 => Ok(u64::from(caps(self).securebits & SECBIT_KEEP_CAPS != 0)),
            8 if arg <= 1 => self.change_caps(|sets| sets.set_keep_caps(arg != 0)),
            23 => Ok(u64::from(caps(self).bounding & cap_bit(arg)? != 0)),
            24 if !capable(self, CAP_SETPCAP) => Err(Errno::EPERM.into()),
            24 => {
                let bit = cap_bit(arg)?;
                self.change_caps(|sets| {
                    sets.bounding &= !bit;
                    true
                })
            }
            27 => Ok(u64::from(caps(self).securebits)),
            28 => self.change_caps(|sets| sets.set_securebits(arg)),
            _ => Err(Errno::EINVAL.into()),
        }
    }

    fn ambient_control(&mut self, [op, cap, c, d]: [u64; 4]) -> Answer {
        if c != 0 || d != 0 {
            return Err(Errno::EINVAL.into());
        }
        let bit = cap_bit(cap)?;
        match op {
            1 => Ok(u64::from(caps(self).ambient & bit != 0)),
            2 => self.change_caps(|sets| sets.raise_ambient(cap)),
            3 => self.change_caps(|sets| {
                sets.ambient &= !bit;
                true
            }),
            4 if cap == 0 => self.change_caps(|sets| {
                sets.ambient = 0;
                true
            }),
            _ => Err(Errno::EINVAL.into()),
        }
    }

    fn set_thread_name(&mut self, addr: u64) -> Result<(), Errno> {
        let mut name = [0u8; 16];
        for (i, slot) in (0u64..).zip(name.iter_mut().take(15)) {
            let c = addr.checked_add(i).and_then(|at| self.mem.read_u8(at)).ok_or(Errno::EFAULT)?;
            if c == 0 {
                break;
            }
            *slot = c;
        }
        self.th.comm = name;
        Ok(())
    }

    fn cap_header(&self, header: u64) -> Result<(u32, u32), Errno> {
        let version = self.mem.read_u32(header);
        let pid = header.checked_add(4).and_then(|at| self.mem.read_u32(at));
        Ok((version.ok_or(Errno::EFAULT)?, pid.ok_or(Errno::EFAULT)?))
    }

    pub(crate) fn capget(&mut self, header: u64, data: u64, live: &[(i64, [u64; 3])]) -> Answer {
        let (version, pid) = self.cap_header(header)?;
        let len = match version {
            CAP_V1 => 12,
            CAP_V2 | CAP_V3 => 24,
            _ => {
                self.put(header, &CAP_V3.to_le_bytes()).ok_or(Errno::EFAULT)?;
                return if data == 0 { Ok(0) } else { Err(Errno::EINVAL.into()) };
            }
        };
        let pid = pid.cast_signed();
        if pid < 0 {
            return Err(Errno::EINVAL.into());
        }
        let sets =
            if pid == 0 { calls::identity_state::capabilities(self) } else { live.iter().find(|l| l.0 == i64::from(pid)).ok_or(Errno::ESRCH)?.1 };
        if data == 0 {
            return Ok(0);
        }
        let mut out = [0; 24];
        for (at, set) in [0usize, 4, 8].into_iter().zip(sets) {
            put_u32(&mut out, at, uint(set));
            put_u32(&mut out, at.saturating_add(12), uint(set >> 32));
        }
        self.put(data, out.get(..len).ok_or(Errno::EFAULT)?).ok_or(Errno::EFAULT)?;
        Ok(0)
    }

    pub(crate) fn capset(&mut self, header: u64, data: u64) -> Answer {
        let (version, pid) = self.cap_header(header)?;
        let len = match version {
            CAP_V1 => 12,
            CAP_V2 | CAP_V3 => 24,
            _ => {
                // Unlike capget, the version error takes precedence over failure of this store.
                let _ = self.put(header, &CAP_V3.to_le_bytes());
                return Err(Errno::EINVAL.into());
            }
        };
        if pid != 0 && i64::from(pid) != self.th.tid {
            return Err(Errno::EPERM.into());
        }
        let raw = self.mem.read_vec(data, len).ok_or(Errno::EFAULT)?;
        let mut sets = [0u64; 3];
        for (shift, chunk) in [0, 32].into_iter().zip(raw.as_chunks::<12>().0) {
            for (set, bytes) in sets.iter_mut().zip(chunk.as_chunks::<4>().0) {
                *set |= u64::from(u32::from_le_bytes(*bytes)) << shift;
            }
        }
        let [effective, permitted, inheritable] = sets;
        self.change_caps(|held| held.set(effective, permitted, inheritable))
    }
}
