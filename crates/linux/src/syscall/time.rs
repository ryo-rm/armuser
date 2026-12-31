#![forbid(unsafe_code)]

use super::*;
use crate::answer::{Answer, Halt};
use armuser_linux_logic::{
    errno::Errno,
    itimer::{Setting, Which},
};

// A time of the host's clock that is no errno and no time: the clock passed the largest time it can report.
const CLOCK_WRAPPED: &str = "the clock of the host reads a negative time that is no error (it passed 2^63 ns)";
enum Unit {
    Microseconds,
    Nanoseconds,
}

impl Proc {
    // ITIMER_REAL uses the host clock. ITIMER_VIRTUAL and ITIMER_PROF both count cpu_ns because
    // the emulator cannot separate user and kernel time. A pending expiration reads as one
    // microsecond. Passing a null new value clears the timer.
    fn timer_value(&self, which: Which) -> [u8; 32] {
        let left = match which {
            Which::Real => self.itimer.map(|(at, interval)| (at.saturating_sub(self.h.clock(ARMU_HOST_CLOCK_MONOTONIC)).max(1000), interval)),
            Which::Virtual | Which::Profile => self
                .cpu_itimer
                .get(usize::from(which == Which::Profile))
                .copied()
                .flatten()
                .map(|(at, interval)| (at.saturating_sub(self.cpu_ns).max(1000).cast_signed(), interval.cast_signed())),
        };
        let mut out = [0u8; 32];
        if let Some((left, interval)) = left {
            for (i, ns) in [0usize, 16].into_iter().zip([interval, left]) {
                put_u64(&mut out, i, (ns / 1_000_000_000).cast_unsigned());
                put_u64(&mut out, i.saturating_add(8), (ns % 1_000_000_000 / 1000).cast_unsigned());
            }
        }
        out
    }

    pub(super) fn getitimer(&mut self, raw: u64, addr: u64) -> Answer {
        let which = Which::parse(raw)?;
        Self::check_arg("getitimer", "which", which.number())?;
        let value = self.timer_value(which);
        crate::abi!(self, self.put_arm_timer_pair(addr, &value), self.put(addr, &value)).ok_or(Errno::EFAULT)?;
        Ok(0)
    }

    pub(super) fn setitimer(&mut self, raw: u64, new: u64, old: u64) -> Answer {
        let which = Which::parse(raw)?;
        Self::check_arg("setitimer", "which", which.number())?;
        let setting = if new == 0 {
            Setting::default()
        } else {
            let bytes = crate::abi!(self, self.arm_itimer(new), self.mem.read_array::<32>(new)).ok_or(Errno::EFAULT)?;
            Setting::parse(bytes)?
        };
        let before = self.timer_value(which);
        self.replace_timer(which, setting);
        // The timer is already running if the old-value store faults.
        if old != 0 {
            crate::abi!(self, self.put_arm_timer_pair(old, &before), self.put(old, &before)).ok_or(Errno::EFAULT)?;
        }
        Ok(0)
    }

    fn replace_timer(&mut self, which: Which, Setting { interval, value }: Setting) {
        if which == Which::Real {
            let now = self.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
            self.itimer = (value != 0).then(|| (now.saturating_add(value), interval));
        } else if let Some(slot) = self.cpu_itimer.get_mut(usize::from(which == Which::Profile)) {
            *slot = (value != 0).then(|| (self.cpu_ns.saturating_add(value.cast_unsigned()), interval.cast_unsigned()));
        }
    }

    // The timers of ITIMER_VIRTUAL and ITIMER_PROF whose time has come send SIGVTALRM and SIGPROF, as the kernel's SI_KERNEL signals; the scheduler calls
    // this after each stretch the process ran. A timer with an interval is due again at the next multiple of it after now: the periods a long stretch
    // swallowed are one signal, as the signals of a kernel that is busy are.
    pub(crate) fn fire_cpu_timers(&mut self) {
        for (i, sig) in [(0usize, 26u64), (1, 27)] {
            let Some((at, interval)) = self.cpu_itimer.get(i).copied().flatten() else { continue };
            if self.cpu_ns < at {
                continue;
            }
            calls::timers_state::interval_signal(self, sig);
            let next = self
                .cpu_ns
                .saturating_sub(at)
                .checked_div(interval)
                .map(|n| (at.saturating_add(n.saturating_mul(interval)).saturating_add(interval), interval));
            if let Some(slot) = self.cpu_itimer.get_mut(i) {
                *slot = next;
            }
        }
    }

    // The time a process ran and the most memory it held, in the fields of struct rusage that the layer knows. The rest of the structure is zero: the
    // layer counts no faults, switches or blocks. The layer has one user, so the time is user time. ru_maxrss is in KiB: the most pages of its guest
    // memory the process held at a time (the direct region's that were taken, and the touched pages of the lazy areas), and for the children the
    // largest such number of a child that was waited for.
    pub(super) fn getrusage(&mut self, who: i32, addr: u64) -> Answer {
        let (ns, peak) = match who {
            0 => (self.cpu_ns, self.mem.peak_bytes()),
            -1 => (self.children_cpu_ns, self.children_peak),
            1 => (self.th.cpu_ns, self.mem.peak_bytes()),
            _ => return Err(Errno::EINVAL.into()),
        };
        self.put_rusage(addr, ns, peak).then_some(0).ok_or(Errno::EFAULT.into())
    }

    // struct rusage with the times and the peak the layer has: the other counters are zero.
    pub(crate) fn put_rusage(&mut self, addr: u64, ns: u64, peak: u64) -> bool {
        let mut k = [0u8; 144];
        put_u64(&mut k, 32, peak / 1024);
        put_u64(&mut k, 0, ns / 1_000_000_000);
        put_u64(&mut k, 8, ns % 1_000_000_000 / 1000);
        crate::abi!(self, self.put_arm_longs::<72>(addr, &k), self.put(addr, &k)).is_some()
    }

    // times: the ticks (AT_CLKTCK, 100 a second) of the monotonic clock, and the time of the process and of its waited-for children in ticks too.
    pub(super) fn times(&mut self, addr: u64) -> Answer {
        const TICK_NS: u64 = 10_000_000;
        if addr != 0 {
            let mut k = [0u8; 32];
            put_u64(&mut k, 0, self.cpu_ns / TICK_NS);
            put_u64(&mut k, 16, self.children_cpu_ns / TICK_NS);
            if crate::abi!(self, self.put_arm_longs::<16>(addr, &k), self.put(addr, &k)).is_none() {
                return Err(Errno::EFAULT.into());
            }
        }
        Ok(self.h.clock(ARMU_HOST_CLOCK_MONOTONIC).cast_unsigned() / TICK_NS)
    }

    fn clock_reading(&mut self, id: u64) -> Result<i64, Halt> {
        // The clocks of the cpu time that a process or a thread has used count the time it ran (lib.rs), not the time that passed.
        Ok(match clock_id(id) {
            ClockId::None => return Err(Errno::EINVAL.into()),
            ClockId::Cpu { per_thread: false, id } if id == 0 || id == self.pid => self.cpu_ns.cast_signed(),
            ClockId::Cpu { per_thread: true, id } => match self.each_thread().find(|t| id == 0 || t.tid == id) {
                Some(t) if id != 0 => t.cpu_ns.cast_signed(),
                Some(_) => self.th.cpu_ns.cast_signed(),
                // A thread clock names a thread of the calling process, or nothing.
                None => return Err(Errno::EINVAL.into()),
            },
            ClockId::Cpu { .. } => return Err(self.limit_halt("clock_gettime", "of the CPU time of another process", "")),
            ClockId::Table(id) => {
                Self::check_arg("clock_gettime", "clock", id)?;
                match id {
                    2 => self.cpu_ns.cast_signed(),
                    3 => self.th.cpu_ns.cast_signed(),
                    1 | 4 | 6 | 7 => {
                        let now = self.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
                        if now < 0 {
                            now
                        } else {
                            now.saturating_sub(self.h.state().start_ns.get()).max(0)
                        }
                    }
                    _ => self.h.clock(if id == 0 || id == 5 { ARMU_HOST_CLOCK_REALTIME } else { ARMU_HOST_CLOCK_MONOTONIC }),
                }
            }
        })
    }
    pub(super) fn clock_gettime(&mut self, id: u64, addr: u64) -> Answer {
        let ns = self.clock_reading(id)?;
        self.put_time(addr, ns, Unit::Nanoseconds)
    }

    fn put_time(&mut self, addr: u64, ns: i64, unit: Unit) -> Answer {
        if ns < -4095 {
            return Err(Halt::host(CLOCK_WRAPPED));
        }
        if ns < 0 {
            return Err(Halt::from_error(ns));
        }
        let mut time = [0u8; 16];
        put_u64(&mut time, 0, (ns / 1_000_000_000).cast_unsigned());
        let subsec = ns % 1_000_000_000;
        let fraction = match unit {
            Unit::Nanoseconds => subsec,
            Unit::Microseconds => subsec / 1000,
        };
        put_u64(&mut time, 8, fraction.cast_unsigned());
        crate::abi!(self, return self.put_arm_time(addr, &time), self.put(addr, &time)).ok_or(Errno::EFAULT)?;
        Ok(0)
    }

    pub(super) fn clock_getres(&mut self, id: u64, addr: u64) -> Answer {
        let id = match clock_id(id) {
            ClockId::None => return Err(Errno::EINVAL.into()),
            ClockId::Cpu { .. } => 2,
            ClockId::Table(id) => id,
        };
        Self::check_arg("clock_getres", "clock", id)?;
        if addr == 0 {
            return Ok(0);
        }
        // A tick at HZ 250 for the coarse clocks, one nanosecond otherwise.
        self.put_time(addr, if matches!(id, 5 | 6) { 4_000_000 } else { 1 }, Unit::Nanoseconds)
    }

    pub(super) fn gettimeofday(&mut self, tv: u64, tz: u64) -> Answer {
        if tv != 0 {
            self.put_time(tv, self.h.clock(ARMU_HOST_CLOCK_REALTIME), Unit::Microseconds)?;
        }
        if tz != 0 {
            self.put(tz, &[0; 8]).ok_or(Errno::EFAULT)?;
        }
        Ok(0)
    }
}
