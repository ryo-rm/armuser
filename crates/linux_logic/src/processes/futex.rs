use crate::args::{int, uint, Args};
use crate::errno::Errno;

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Scope {
    Private,
    Shared,
}

#[derive(Clone, Copy)]
pub enum Timeout {
    Relative,
    Monotonic,
    Realtime,
}

pub struct Sleep {
    pub expected: u32,
    pub bits: u32,
    pub time: u64,
    pub clock: Timeout,
}

pub struct Requeue {
    pub wake: u64,
    pub move_count: u64,
    pub target: u64,
    pub expected: Option<u32>,
}

pub struct WakeOp {
    pub target: u64,
    pub wake: [u64; 2],
    encoded: u32,
}

pub enum Operation {
    Wait(Sleep),
    Wake { bits: u32, count: u64 },
    Requeue(Requeue),
    WakeOp(WakeOp),
}

pub struct Futex {
    pub address: u64,
    pub scope: Scope,
    pub operation: Operation,
}

fn count(raw: u64) -> u64 {
    // Wake checks its limit after waking the first waiter.
    u64::from(int(raw).max(1).cast_unsigned())
}

impl Futex {
    #[inline]
    pub fn parse([address, op, value, fourth, target, last]: Args) -> Result<Self, Errno> {
        const PRIVATE: u32 = 128;
        const REALTIME: u32 = 256;
        let op = uint(op);
        let cmd = op & !(PRIVATE | REALTIME);
        let realtime = op & REALTIME != 0;
        if realtime && cmd != 9 {
            return Err(Errno::ENOSYS);
        }
        let scope = if op & PRIVATE == 0 { Scope::Shared } else { Scope::Private };
        let operation = match cmd {
            0 | 9 => {
                // Validate the timeout in memory before the mask and alignment.
                let clock = if cmd == 0 {
                    Timeout::Relative
                } else if realtime {
                    Timeout::Realtime
                } else {
                    Timeout::Monotonic
                };
                Operation::Wait(Sleep { expected: uint(value), bits: if cmd == 0 { u32::MAX } else { uint(last) }, time: fourth, clock })
            }
            1 | 10 => {
                let bits = if cmd == 1 { u32::MAX } else { uint(last) };
                if bits == 0 || !address.is_multiple_of(4) {
                    return Err(Errno::EINVAL);
                }
                Operation::Wake { bits, count: count(value) }
            }
            3..=5 if !address.is_multiple_of(4) || !target.is_multiple_of(4) => return Err(Errno::EINVAL),
            3 | 4 => Operation::Requeue(Requeue {
                wake: u64::try_from(int(value)).map_err(|_| Errno::EINVAL)?,
                move_count: u64::try_from(int(fourth)).map_err(|_| Errno::EINVAL)?,
                target,
                expected: (cmd == 4).then_some(uint(last)),
            }),
            5 => Operation::WakeOp(WakeOp { target, wake: [count(value), count(fourth)], encoded: uint(last) }),
            _ => return Err(Errno::ENOSYS),
        };
        Ok(Self { address, scope, operation })
    }
}

fn signed12(value: u32) -> i32 {
    (value << 20).cast_signed() >> 20
}

impl WakeOp {
    pub fn update(&self, old: u32) -> Result<u32, Errno> {
        let arg = signed12(self.encoded >> 12).cast_unsigned();
        let arg = if self.encoded >> 31 != 0 { 1u32.wrapping_shl(arg) } else { arg };
        match self.encoded >> 28 & 7 {
            0 => Ok(arg),
            1 => Ok(old.wrapping_add(arg)),
            2 => Ok(old | arg),
            3 => Ok(old & !arg),
            4 => Ok(old ^ arg),
            _ => Err(Errno::ENOSYS),
        }
    }

    /// Linux checks the comparison only after changing the word.
    pub fn compare(&self, old: u32) -> Result<bool, Errno> {
        let (old, with) = (old.cast_signed(), signed12(self.encoded));
        match self.encoded >> 24 & 15 {
            0 => Ok(old == with),
            1 => Ok(old != with),
            2 => Ok(old < with),
            3 => Ok(old <= with),
            4 => Ok(old > with),
            5 => Ok(old >= with),
            _ => Err(Errno::ENOSYS),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_wait_preserves_the_whole_timeout_pointer() {
        let args = [7, 1 << 39, 1 << 35, 1 << 34, 0, 0];
        assert!(matches!(Futex::parse(args).map(|f| f.operation), Ok(Operation::Wait(Sleep { time, expected: 0, .. })) if time == 1 << 34));
    }

    #[test]
    fn wake_op_sign_extends_before_adding_and_comparing() {
        let op = WakeOp { target: 0, wake: [1; 2], encoded: 0x10ff_ffff };
        assert_eq!(op.update(0), Ok(u32::MAX));
        assert_eq!(op.compare(u32::MAX), Ok(true));
    }
}
