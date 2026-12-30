//! Guest accessors select the layout of the call that is still pending.
#![forbid(unsafe_code)]
use super::{calls::Layout, Proc};
use crate::answer::Answer;
use armuser_linux_logic::a32::layout;
use armuser_linux_logic::a32::time::{self, Time};
use armuser_linux_logic::a32::wire;
use armuser_linux_logic::errno::Errno;
pub(crate) use layout::{sigaction, stack, sysinfo, wait_info, widen_action, widen_stack};

pub(crate) fn widen_info(arm: &[u8]) -> Vec<u8> {
    arm.try_into().map_or_else(|_| Vec::new(), |input| layout::widen_info(input).to_vec())
}

impl Proc {
    fn put_record<const N: usize>(&mut self, addr: u64, record: Result<[u8; N], Errno>) -> Answer {
        self.put(addr, &record?).ok_or(Errno::EFAULT)?;
        Ok(0)
    }

    pub(crate) fn read_flock(&self, addr: u64) -> Option<[u8; 32]> {
        if self.layout() == Some(Layout::Flock) {
            self.mem.read_array(addr).map(layout::widen_flock)
        } else {
            self.mem.read_array(addr)
        }
    }

    pub(crate) fn put_flock(&mut self, addr: u64, full: &[u8; 32]) -> Answer {
        if self.layout() == Some(Layout::Flock) {
            self.put_record(addr, layout::flock(full))
        } else {
            self.put_record(addr, Ok(*full))
        }
    }

    pub(crate) fn put_arm_statfs(&mut self, addr: u64, native: &[u8; 120]) -> Answer {
        if matches!(self.arm_number(), Some(99 | 100)) {
            self.put_record(addr, layout::statfs32(native))
        } else {
            self.put_record(addr, layout::statfs64(native))
        }
    }
    pub(crate) fn put_arm_stat(&mut self, addr: u64, native: &[u8; 128]) -> Answer {
        self.put_record(addr, layout::stat64(native))
    }

    pub(crate) fn arm_message(&self, addr: u64) -> Option<[u8; 56]> {
        self.mem.read_array(addr).map(layout::message)
    }

    pub(crate) fn arm_message_name(&self, addr: u64) -> Option<[u8; 16]> {
        self.mem.read_array(addr).map(layout::message_name)
    }

    pub(crate) fn arm_iovec(&self, iov: u64, i: u64) -> Result<Option<(u64, u64)>, Errno> {
        let entry = i.checked_mul(8).and_then(|offset| iov.checked_add(offset)).and_then(|at| self.mem.read_array(at));
        entry.map(layout::iovec).transpose()
    }

    pub(crate) fn arm_rlimit(&self, addr: u64) -> Option<[u8; 16]> {
        if self.layout() == Some(Layout::Rlimit) {
            self.mem.read_array(addr).map(layout::wide_rlimit)
        } else {
            self.mem.read_array(addr)
        }
    }

    #[expect(clippy::too_many_arguments, reason = "prlimit64 passes both limits and their native record separately")]
    pub(crate) fn put_arm_rlimit(&mut self, addr: u64, soft: u64, hard: u64, native: &[u8; 16]) -> Option<()> {
        if self.layout() == Some(Layout::Rlimit) {
            self.put(addr, &layout::rlimit(soft, hard))
        } else {
            self.put(addr, native)
        }
    }

    pub(crate) fn put_arm_time(&mut self, addr: u64, native: &[u8; 16]) -> Answer {
        if self.layout() == Some(Layout::Time32) {
            self.put_record(addr, time::time32(native))
        } else {
            self.put_record(addr, Ok(*native))
        }
    }

    pub(crate) fn arm_itimer(&self, addr: u64) -> Option<[u8; 32]> {
        self.arm_timer_pair(addr).ok().map(time::longs)
    }
    pub(crate) fn arm_time_bytes(&self, addr: u64) -> Option<[u8; 16]> {
        self.arm_timespec(addr).map(time::longs)
    }
    pub(crate) fn arm_timer_pair(&self, addr: u64) -> Result<[i64; 4], Errno> {
        let stride = if self.layout() == Some(Layout::Time32) { 8 } else { 16 };
        let [a, b] = self.arm_timespec(addr).ok_or(Errno::EFAULT)?;
        let [c, d] = addr.checked_add(stride).and_then(|at| self.arm_timespec(at)).ok_or(Errno::EFAULT)?;
        Ok([a, b, c, d])
    }

    pub(crate) fn put_arm_timer_pair(&mut self, addr: u64, native: &[u8; 32]) -> Option<()> {
        self.put_arm_longs::<16>(addr, native)
    }
    pub(crate) fn put_arm_longs<const N: usize>(&mut self, addr: u64, native: &[u8]) -> Option<()> {
        self.put(addr, &wire::words::<N>(native)?)
    }

    pub(crate) fn arm_wait_time(&mut self, addr: u64, ts: &mut [u8; 16]) -> Option<()> {
        if self.layout() == Some(Layout::Poll) {
            return None;
        }
        if self.arm_number() == Some(142) {
            time::select_remaining(ts);
        }
        self.put_arm_time(addr, ts).ok().map(|_| ())
    }

    pub(crate) fn arm_timespec(&self, addr: u64) -> Option<[i64; 2]> {
        if self.layout() != Some(Layout::Time32) {
            return self.mem.read_array(addr).map(time::time64);
        }
        let format = match self.arm_number() {
            Some(142) => Time::Select,
            Some(269) => Time::Utimes,
            _ => Time::Timespec,
        };
        format.read(self.mem.read_array(addr)?)
    }
}

#[cfg(test)]
mod tests;
