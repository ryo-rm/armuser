#![forbid(unsafe_code)]

use crate::answer::{Answer, Halt};
use crate::host::Clock;
use crate::syscall::{clock_id, ClockId, TIMER_ABSTIME};
use crate::thread::Until;
use crate::{Proc, Wait};
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;

const SECOND: i64 = 1_000_000_000;

const CLOCK_REALTIME: u64 = 0;
const CLOCK_PROCESS_CPUTIME: u64 = 2;
const CLOCK_THREAD_CPUTIME: u64 = 3;
const CLOCK_MONOTONIC_RAW: u64 = 4;
const CLOCK_REALTIME_COARSE: u64 = 5;
const CLOCK_MONOTONIC_COARSE: u64 = 6;

enum Sleep {
    For { rem: u64 },
    Until(Clock),
}

impl Proc {
    pub(crate) fn nanosleep(&mut self, [req, rem, ..]: Args) -> Answer {
        self.sleep(self.read_timespec(req)?, Sleep::For { rem })
    }

    pub(crate) fn clock_nanosleep(&mut self, [clock, flags, req, rem, ..]: Args) -> Answer {
        let id = match clock_id(clock) {
            ClockId::None if armuser_linux_logic::args::int(clock) < 0 => {
                self.read_timespec(req)?;
                return Err(Errno::EINVAL.into());
            }
            ClockId::None => return Err(Errno::EINVAL.into()),
            // The kernel sleeps only on clocks with timers. Thread CPU time and the raw
            // and coarse clocks return EOPNOTSUPP (tests/e2e/linux/async_events.c).
            ClockId::Cpu { per_thread: true, .. }
            | ClockId::Table(CLOCK_THREAD_CPUTIME | CLOCK_MONOTONIC_RAW | CLOCK_REALTIME_COARSE | CLOCK_MONOTONIC_COARSE) => {
                return Err(Errno::EOPNOTSUPP.into())
            }
            ClockId::Cpu { per_thread: false, .. } => CLOCK_PROCESS_CPUTIME,
            ClockId::Table(id) => id,
        };
        let asked = self.read_timespec(req)?;
        Self::check_arg("clock_nanosleep", "clock", id)?;
        Self::check_arg("clock_nanosleep", "flags", flags)?;
        let mode = match (flags & TIMER_ABSTIME, id) {
            (0, _) => Sleep::For { rem },
            (_, CLOCK_REALTIME) => Sleep::Until(Clock::Realtime),
            _ => Sleep::Until(Clock::Monotonic),
        };
        self.sleep(asked, mode)
    }

    pub(crate) fn read_timespec(&self, addr: u64) -> Result<i64, Errno> {
        let [sec, nsec] = crate::abi!(self, self.arm_timespec(addr), {
            let sec = self.mem.read_u64(addr);
            let nsec = addr.checked_add(8).and_then(|at| self.mem.read_u64(at));
            sec.zip(nsec).map(|(s, ns)| [s.cast_signed(), ns.cast_signed()])
        })
        .ok_or(Errno::EFAULT)?;
        if sec < 0 || !(0..SECOND).contains(&nsec) {
            return Err(Errno::EINVAL);
        }
        Ok(sec.saturating_mul(SECOND).saturating_add(nsec))
    }

    fn sleep(&self, asked: i64, mode: Sleep) -> Answer {
        match mode {
            Sleep::For { rem } => self.sleep_for(asked, rem, None),
            Sleep::Until(clock) => {
                let deadline = match clock {
                    Clock::Monotonic => asked.saturating_add(self.h.state().start_ns.get()),
                    Clock::Realtime => asked,
                };
                let left = deadline.saturating_sub(self.h.now(clock)?);
                let wall = (clock == Clock::Realtime).then_some(asked);
                self.sleep_for(left, 0, wall)
            }
        }
    }

    fn sleep_for(&self, left: i64, rem: u64, wall: Option<i64>) -> Answer {
        if left <= 0 {
            return Ok(0);
        }
        let mono = self.h.now(Clock::Monotonic)?.saturating_add(left);
        Err(Halt::Park { wait: Wait::Sleep { rem }, until: Some(Until { mono, wall }) })
    }

    pub(crate) fn sleep_remaining(&mut self, rem: u64, deadline: i64) {
        let left = deadline.saturating_sub(self.h.clock(crate::host::ARMU_HOST_CLOCK_MONOTONIC)).max(0);
        if rem != 0 {
            // An inaccessible remainder does not replace EINTR.
            let _ = self.put_timespec(rem, left);
        }
    }

    fn put_timespec(&mut self, addr: u64, ns: i64) -> Result<(), Errno> {
        let mut raw = [0; 16];
        let (sec, nsec) = raw.split_at_mut(8);
        sec.copy_from_slice(&(ns / SECOND).to_le_bytes());
        nsec.copy_from_slice(&(ns % SECOND).to_le_bytes());
        let put = crate::abi!(self, self.put_arm_time(addr, &raw).ok().map(|_| ()), self.put(addr, &raw));
        put.ok_or(Errno::EFAULT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{ArmuHost, HostState, Shared};
    use crate::{After, GUEST_LO, PAGE};
    use core::ffi::c_void;

    extern "C" fn clock(_: *mut c_void, _: i32) -> i64 {
        100
    }

    const NANOSLEEP: u64 = 101;
    const CLOCK_NANOSLEEP: u64 = 115;

    fn process(test: impl FnOnce(&mut Proc)) {
        let host = Shared::new(HostState { table: ArmuHost { clock: Some(clock), ..Default::default() }, ..Default::default() });
        let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        assert!(p.mem.take(GUEST_LO, PAGE));
        test(&mut p);
    }

    #[test]
    fn zero_completes_without_waiting() {
        process(|p| {
            assert_eq!(p.test_call(NANOSLEEP, [GUEST_LO, 0, 0, 0, 0, 0]), 0);
            assert!(matches!(p.after, After::Return));
        });
    }

    #[test]
    fn unsupported_clock_precedes_flags_and_request() {
        process(|p| {
            assert_eq!(p.test_call(CLOCK_NANOSLEEP, [CLOCK_THREAD_CPUTIME, 2, 0, 0, 0, 0]), Errno::EOPNOTSUPP.negated());
            assert!(p.stopped.is_none());
        });
    }

    #[test]
    fn clock_and_flag_limits_follow_the_request_read() {
        for (clock, flags, argument) in [(CLOCK_PROCESS_CPUTIME, 2, "clock"), (CLOCK_REALTIME, 2, "flags")] {
            process(|p| {
                assert_eq!(p.test_call(CLOCK_NANOSLEEP, [clock, flags, 0, 0, 0, 0]), Errno::EFAULT.negated());
                assert_eq!(p.test_call(CLOCK_NANOSLEEP, [clock, flags, GUEST_LO, 0, 0, 0]), 0);
                let (reason, why) = p.stopped.as_ref().unwrap();
                assert_eq!(*reason, crate::ARMU_STOP_UNIMPLEMENTED);
                assert!(why.starts_with(&format!("unimplemented clock_nanosleep {argument} ")));
            });
        }
    }

    #[test]
    fn both_words_must_be_readable_before_validation() {
        process(|p| {
            let last = GUEST_LO + PAGE - 8;
            p.put(last, &(-1i64).to_le_bytes()).unwrap();
            assert_eq!(p.test_call(NANOSLEEP, [last, 0, 0, 0, 0, 0]), Errno::EFAULT.negated());
        });
    }

    #[test]
    fn invalid_fraction_is_refused() {
        process(|p| {
            p.put(GUEST_LO + 8, &SECOND.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(NANOSLEEP, [GUEST_LO, 0, 0, 0, 0, 0]), Errno::EINVAL.negated());
        });
    }

    #[test]
    fn interrupted_relative_sleep_reports_only_time_left() {
        process(|p| {
            p.put(GUEST_LO, &2i64.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(NANOSLEEP, [GUEST_LO, GUEST_LO, 0, 0, 0, 0]), 0);
            assert!(matches!(p.after, After::Block));
            assert_eq!(p.th.deadline, Some(2 * SECOND + 100));
            assert!(matches!(p.th.wait, Wait::Sleep { rem: GUEST_LO }));
            p.sleep_remaining(GUEST_LO, SECOND + 123);
            assert_eq!(p.read_timespec(GUEST_LO), Ok(SECOND + 23));
        });
    }

    #[cfg(feature = "aarch32")]
    #[test]
    fn time32_remainder_preserves_the_next_eight_bytes() {
        const ARM_NANOSLEEP: u32 = 162;
        process(|p| {
            p.make_arm().unwrap();
            assert!(p.mem.take(GUEST_LO, PAGE));
            p.mem.protect(GUEST_LO, GUEST_LO + PAGE, 3);
            let mut regs = [0; 16];
            let addr = u32::try_from(GUEST_LO).unwrap();
            regs[..2].fill(addr);
            let call = crate::a32::calls::decode(ARM_NANOSLEEP, &regs);
            p.th.call = Some(call);
            p.put(GUEST_LO, &2u64.to_le_bytes()).unwrap();
            p.put(GUEST_LO + 8, &[0xa5; 8]).unwrap();
            assert_eq!(p.dispatch_arm(call.original, call.args), 0);
            assert!(matches!(p.th.wait, Wait::Sleep { rem: GUEST_LO }));
            p.sleep_remaining(GUEST_LO, SECOND + 123);
            assert_eq!(p.mem.read_array(GUEST_LO), Some([1, 0, 0, 0, 23, 0, 0, 0]));
            assert_eq!(p.mem.read_array(GUEST_LO + 8), Some([0xa5; 8]));
        });
    }

    #[test]
    fn absolute_realtime_tracks_the_wall_clock_without_a_remainder() {
        process(|p| {
            p.put(GUEST_LO, &2i64.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(CLOCK_NANOSLEEP, [0, TIMER_ABSTIME, GUEST_LO, GUEST_LO, 0, 0]), 0);
            assert_eq!(p.th.wall, Some(2 * SECOND));
            assert_eq!(p.th.deadline, Some(2 * SECOND));
            assert!(matches!(p.th.wait, Wait::Sleep { rem: 0 }));
        });
    }
}
