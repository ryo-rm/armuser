#![forbid(unsafe_code)]
use super::*;

type Sets = [Vec<u8>; 3];

fn bit(set: &[u8], i: usize) -> bool {
    set.get(i / 8).is_some_and(|b| b >> (i % 8) & 1 != 0)
}

struct Selection {
    out: Sets,
    ready: u64,
    looked: Looked,
}

impl Proc {
    pub(crate) fn event_span(&self, at: u64) -> Result<Option<i64>, Errno> {
        (at != 0).then(|| self.read_timespec(at)).transpose()
    }

    pub(crate) fn pselect6(&mut self, args: Args) -> Answer {
        let events::Select { count, sets, timeout, mask } = events::Select::parse(args)?;
        let limit = self.event_span(timeout)?;
        if mask != 0 && !self.th.resumed() {
            self.select_mask(mask)?;
        }
        let bytes = crate::abi!(self, count.div_ceil(32).saturating_mul(4), count.div_ceil(64).saturating_mul(8));
        let mut input: Sets = Default::default();
        for (set, at) in input.iter_mut().zip(sets) {
            if at != 0 {
                *set = self.mem.read_vec(at, byte_count(bytes)).ok_or(Errno::EFAULT)?;
            }
        }
        let deadline = limit.map(|span| self.deadline(span));
        let Selection { out, ready, looked } = self.select_ready(&input, count, bytes)?;
        if ready == 0 && matches!(self.park_for_signal(deadline), Parked::Waiting) {
            self.th.timer_wait = looked.timer_wait;
            return Ok(0);
        }
        for (set, at) in out.iter().zip(sets) {
            if at != 0 {
                self.put(at, set).ok_or(Errno::EFAULT)?;
            }
        }
        if let Some(d) = deadline.filter(|_| timeout != 0) {
            self.leave_time(timeout, d);
        }
        Ok(ready)
    }

    fn select_mask(&mut self, mask: u64) -> Result<(), Errno> {
        let (Some(ptr), Some(size)) = crate::arm_only!(
            (self.user_word(mask), mask.checked_add(self.pointer_size()).and_then(|a| self.user_word(a))),
            (self.mem.read_u64(mask), mask.checked_add(8).and_then(|a| self.mem.read_u64(a)))
        ) else {
            return Err(Errno::EFAULT);
        };
        self.wait_sigmask(ptr, size)
    }

    fn select_ready(&self, input: &Sets, n: usize, bytes: usize) -> Result<Selection, Errno> {
        let mut out: Sets = core::array::from_fn(|_| vec![0; bytes]);
        let mut ready = 0u64;
        let who = self.asker();
        let mut looked = Looked::default();
        let tests = [(POLLIN, POLLIN | POLLHUP | POLLERR), (POLLOUT, POLLOUT | POLLERR), (POLLPRI, POLLPRI)];
        for fd in 0..n {
            if !input.iter().any(|s| bit(s, fd)) {
                continue;
            }
            let f = self.file(byte_count(fd)).cloned().ok_or(Errno::EBADF)?;
            for ((set, asked), (request, accept)) in out.iter_mut().zip(input).zip(tests) {
                if bit(asked, fd) && readiness_in(&f, request, who, &mut looked) & accept != 0 {
                    if let Some(b) = set.get_mut(fd / 8) {
                        *b |= 1 << (fd % 8);
                    }
                    ready = ready.saturating_add(1);
                }
            }
        }
        Ok(Selection { out, ready, looked })
    }
}
