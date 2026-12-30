#![forbid(unsafe_code)]

use super::*;
use crate::answer::Answer;
use crate::events::{readiness_in, Asker, Looked, Parked};
use crate::guest::GuestAddr;
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::poll::{Interest, Poll};

const POLLNVAL: u16 = 32;

impl Proc {
    pub(super) fn name_poll(&self, args: &Args) {
        let q = Poll::parse(*args);
        self.mem.prefetch(GuestAddr::new(q.table), q.bytes());
    }

    pub(super) fn ppoll(&mut self, q: Poll) -> Answer {
        let span = crate::wire!(self, Poll, armuser_linux_logic::poll::milliseconds(q.timeout), self.event_span(q.timeout)?);
        self.wait_sigmask(q.mask.addr, q.mask.size)?;
        let n = q.checked_size(self.max_fds())?;
        let mut table = self.mem.read_vec(q.table, n).ok_or(Errno::EFAULT)?;
        let deadline = span.map(|ns| self.deadline(ns));
        let who = self.asker();
        let mut looked = Looked::default();
        let mut ready = 0u64;
        // Keep the snapshot until every set has been examined, even if guest memory changes.
        let (entries, _) = table.as_chunks_mut::<8>();
        for entry in &mut *entries {
            let revents = self.poll_one(*entry, who, &mut looked);
            let [_, _, _, _, _, _, answer @ ..] = entry;
            *answer = revents.to_le_bytes();
            ready = ready.saturating_add(u64::from(revents != 0));
        }
        if ready == 0 {
            let waits = if crate::wire!(self, Poll, false, q.timeout == 0) { self.park(None) } else { self.park_for_signal(deadline) };
            if let Parked::Waiting = waits {
                self.th.timer_wait = looked.timer_wait;
                return Ok(0);
            }
        }
        // Other CPUs may have changed fd or events. A fault leaves earlier revents visible.
        for (i, [_, _, _, _, _, _, answer @ ..]) in (0u64..).zip(entries) {
            self.put(q.answer(i)?, answer).ok_or(Errno::EFAULT)?;
        }
        if let Some(end) = deadline.filter(|_| q.timeout != 0) {
            self.leave_time(q.timeout, end);
        }
        Ok(ready)
    }

    fn poll_one(&self, entry: [u8; 8], who: Asker, looked: &mut Looked) -> u16 {
        let Some(q) = Interest::parse(entry) else { return 0 };
        let Some(f) = self.file(u64::from(q.fd.get())) else { return POLLNVAL };
        readiness_in(f, q.events, who, looked)
    }

    pub(super) fn name_events(&self, args: &Args) {
        let (at, bytes) = armuser_linux_logic::events::Wait::buffer(*args);
        self.mem.prefetch(GuestAddr::new(at), bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GUEST_LO, PAGE};

    fn process(test: impl FnOnce(&mut Proc)) {
        let shared = crate::host::Shared::new(Default::default());
        let mut p = Proc::bare(shared.host(), 16 << 20, 0, 0, 32).unwrap();
        assert!(p.mem.take(GUEST_LO, 2 * PAGE));
        test(&mut p);
    }

    #[test]
    fn poll_fault_keeps_earlier_revents_and_skips_negative_entries() {
        process(|p| {
            let first = GUEST_LO + PAGE - 16;
            p.put(first, &[255; 24]).unwrap();
            p.put(first + 8, &123u32.to_le_bytes()).unwrap();
            p.mem.guard(GUEST_LO + PAGE, GUEST_LO + PAGE * 2, 1);
            assert_eq!(p.test_call(73, [first, 3, 0, 0, 0, 0]), Errno::EFAULT.negated());
            assert_eq!(p.mem.read_u64(first), Some(0xffff_ffff_ffff));
            assert_eq!(p.mem.read_u64(first + 8), Some(0x0020_ffff_0000_007b));
            assert_eq!(p.mem.read_u64(first + 16), Some(u64::MAX));
        });
    }

    #[test]
    fn poll_width_and_mask_precedence() {
        process(|p| {
            let high = 1 << 32;
            p.put(GUEST_LO, &101u64.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(73, [GUEST_LO, high | 1, 0, 0, 0, 0]), 1);
            assert_eq!(p.test_call(73, [0, 8192, u64::MAX, 1, 1, 0]), Errno::EFAULT.negated());
            p.put(GUEST_LO, &2u64.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(73, [0, 8192, 0, GUEST_LO, 8, 0]), Errno::EINVAL.negated());
            assert_eq!(p.th.sigmask, 2);
        });
    }

    #[test]
    fn epoll_uses_low_words_and_checks_the_event_before_descriptors() {
        process(|p| {
            let high = 1 << 32;
            assert_eq!(p.test_call(21, [u64::MAX, high | 1, u64::MAX, 0, 0, 0]), Errno::EFAULT.negated());
            assert_eq!(p.test_call(20, [high, 0, 0, 0, 0, 0]), 0);
            assert_eq!(p.test_call(19, [1, 0, 0, 0, 0, 0]), 1);
            p.put(GUEST_LO, &1u64.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(21, [high, high | 1, high | 1, GUEST_LO, 0, 0]), 0);
            assert_eq!(p.test_call(22, [high, GUEST_LO, high | 1, 0, 0, 8]), 1);
            assert_eq!(p.test_call(441, [high, GUEST_LO, high | 1, 0, 0, 8]), 1);
            assert_eq!(p.test_call(441, [u64::MAX, GUEST_LO, 0, u64::MAX, 0, 8]), Errno::EFAULT.negated());
        });
    }
}
