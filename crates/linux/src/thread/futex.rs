#![forbid(unsafe_code)]

use super::*;
use crate::answer::Halt;
use armuser_linux_logic::processes::futex::{Futex, Operation, Requeue, Scope, Sleep, Timeout, WakeOp};

struct Wake {
    key: FutexKey,
    bits: u32,
    count: u64,
    requeue: Option<(FutexKey, u64)>,
}

impl Proc {
    pub(crate) fn futex(&mut self, args: Args) -> Answer {
        let Futex { address, scope, operation } = Futex::parse(args)?;
        match operation {
            Operation::Wait(sleep) => self.futex_wait(address, scope, sleep),
            Operation::Wake { bits, count } => {
                self.probe_word(address, scope)?;
                let key = self.futex_key(address, scope);
                let woken = self.wake(Wake { key, bits, count, requeue: None });
                #[cfg(armuser_sched_trace)]
                self.trace_key(key, address, uint(woken));
                Ok(woken)
            }
            Operation::Requeue(request) => self.requeue(address, scope, request),
            Operation::WakeOp(request) => self.wake_op(address, scope, request),
        }
    }

    fn futex_wait(&mut self, address: u64, scope: Scope, sleep: Sleep) -> Answer {
        let until = if sleep.time == 0 { None } else { Some(self.futex_deadline(sleep.time, sleep.clock)?) };
        if sleep.bits == 0 || !address.is_multiple_of(4) {
            return Err(Errno::EINVAL.into());
        }
        let cur = self.mem.load_u32(address).or_else(|| self.mem.read_u32(address)).ok_or(Errno::EFAULT)?;
        if cur != sleep.expected {
            return Err(Errno::EAGAIN.into());
        }
        let key = self.futex_key(address, scope);
        let seq = self.next_futex_seq();
        #[cfg(armuser_sched_trace)]
        self.trace_key(key, address, u32::MAX);
        Err(Halt::Park { wait: Wait::Futex { key, bitset: sleep.bits, seq }, until })
    }

    fn futex_deadline(&self, time: u64, clock: Timeout) -> Result<Until, Halt> {
        let t = self.read_timespec(time)?;
        let now = self.h.now(Clock::Monotonic)?;
        let mono = match clock {
            Timeout::Relative => now.saturating_add(t),
            Timeout::Realtime => now.saturating_add(t.saturating_sub(self.h.now(Clock::Realtime)?)),
            Timeout::Monotonic => t.saturating_add(self.h.state().start_ns.get()),
        };
        Ok(Until { mono, wall: matches!(clock, Timeout::Realtime).then_some(t) })
    }

    fn probe_word(&self, word: u64, scope: Scope) -> Result<(), Errno> {
        if scope == Scope::Shared {
            self.mem.read_u32(word).ok_or(Errno::EFAULT)?;
        }
        Ok(())
    }

    fn requeue(&mut self, address: u64, scope: Scope, request: Requeue) -> Answer {
        self.probe_word(address, scope)?;
        self.probe_word(request.target, scope)?;
        if let Some(expected) = request.expected {
            if self.mem.read_u32(address).ok_or(Errno::EFAULT)? != expected {
                return Err(Errno::EAGAIN.into());
            }
        }
        let key = self.futex_key(address, scope);
        let target = self.futex_key(request.target, scope);
        Ok(self.wake(Wake { key, bits: !0, count: request.wake, requeue: Some((target, request.move_count)) }))
    }

    fn wake_op(&mut self, address: u64, scope: Scope, request: WakeOp) -> Answer {
        self.probe_word(address, scope)?;
        let old = self.mem.read_u32(request.target).ok_or(Errno::EFAULT)?;
        let new = request.update(old)?;
        self.put(request.target, &new.to_le_bytes()).ok_or(Errno::EFAULT)?;
        let passes = request.compare(old)?;
        let [first, second] = request.wake;
        let mut woken = self.wake_word(address, scope, first);
        if passes {
            woken = woken.saturating_add(self.wake_word(request.target, scope, second));
        }
        Ok(woken)
    }

    fn wake_word(&mut self, address: u64, scope: Scope, count: u64) -> u64 {
        let key = self.futex_key(address, scope);
        self.wake(Wake { key, bits: !0, count, requeue: None })
    }

    pub(super) fn wake_one(&mut self, addr: u64) {
        self.wake_word(addr, Scope::Shared, 1);
    }

    fn futex_key(&self, addr: u64, scope: Scope) -> FutexKey {
        let private = scope == Scope::Private;
        match self.mem.shared_word(addr).filter(|_| !private) {
            Some((object, offset)) => match &object.file {
                Some(f) => FutexKey::File { file: f.key, offset },
                None => FutexKey::Object { ino: object.ino, offset },
            },
            None => FutexKey::Address { space: self.space, addr, private },
        }
    }

    #[cfg(armuser_sched_trace)]
    fn trace_key(&self, key: FutexKey, addr: u64, woken: u32) {
        let kind = match key {
            FutexKey::Address { private: true, .. } => 0,
            FutexKey::Object { .. } | FutexKey::File { .. } => 1,
            FutexKey::Address { .. } => 2,
        };
        self.h.state().traced_key.set(Some([kind, uint(addr), uint(addr >> 32), woken]));
    }

    // Invariant: the futex_seq of a process is at least the seq of each of its waits.
    fn next_futex_seq(&mut self) -> u64 {
        let others = self.world.peers.iter().map(|p| p.futex_seq).max().unwrap_or(0);
        self.futex_seq = self.futex_seq.max(others).wrapping_add(1);
        self.futex_seq
    }

    fn expire_waiters(&mut self) {
        // A stopped waiter has no unpark turn to observe its deadline. Settle it before
        // selecting by sequence number, without completing the call on its registers.
        let mut now = None;
        let clock = self.h;
        let mut expire = |p: &mut Proc| {
            for t in p.each_thread_mut().filter(|t| t.done.is_none() && t.parked()) {
                if let Some(at) = t.deadline {
                    let time = *now.get_or_insert_with(|| clock.clock(crate::host::ARMU_HOST_CLOCK_MONOTONIC));
                    if time < 0 || time >= at {
                        t.done = Some(t.timed_out());
                    }
                }
            }
        };
        expire(self);
        for p in self.world.peers.iter_mut() {
            expire(p);
        }
    }

    fn waiters(&self, key: FutexKey, bits: u32) -> Vec<(u64, Option<usize>, usize)> {
        let matching = |t: &Thread| {
            let Wait::Futex { key: k, bitset, seq } = t.wait else { return None };
            (key == k && bitset & bits != 0 && t.done.is_none()).then_some(seq)
        };
        let mut waiters: Vec<(u64, Option<usize>, usize)> = Vec::new();
        waiters.extend(self.each_thread().enumerate().filter_map(|(thread, t)| Some((matching(t)?, None, thread))));
        for (peer, p) in self.world.peers.iter().enumerate() {
            waiters.extend(p.each_thread().enumerate().filter_map(|(thread, t)| Some((matching(t)?, Some(peer), thread))));
        }
        waiters.sort_unstable();
        waiters
    }

    // Both woken and requeued waiters count towards the result.
    fn wake(&mut self, Wake { key, bits, count: wake, requeue: to }: Wake) -> u64 {
        self.expire_waiters();
        let waiters = self.waiters(key, bits);
        let mut count = 0u64;
        for (_, peer, thread) in waiters {
            let moved = if count < wake {
                None
            } else {
                let Some((target, limit)) = to else { break };
                if count.saturating_sub(wake) >= limit {
                    break;
                }
                Some((target, self.next_futex_seq()))
            };
            let p = match peer {
                None => &mut *self,
                Some(peer) => match self.world.peers.get_mut(peer) {
                    Some(p) => p,
                    None => continue,
                },
            };
            if let Some((_, seq)) = moved {
                p.futex_seq = seq;
            }
            let Some(t) = p.each_thread_mut().nth(thread) else { continue };
            match moved {
                None => t.done = Some(0),
                Some((key, seq)) => {
                    let Wait::Futex { bitset, .. } = t.wait else { continue };
                    t.wait = Wait::Futex { key, bitset, seq };
                }
            }
            count = count.saturating_add(1);
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_op_writes_before_rejecting_the_comparison() -> Result<(), i32> {
        let state = Shared::new(Default::default());
        let mut p = Proc::new(state.host(), 16 << 20, 0, 0, 32)?;
        let addr = crate::GUEST_LO;
        assert!(p.mem.take(addr, crate::PAGE));
        assert_eq!(p.test_call(98, [addr, (1 << 40) | 5, 0, 0, addr, 0x0f00_7000]), Errno::ENOSYS.negated());
        assert_eq!(p.mem.read_u32(addr), Some(7));
        assert_eq!(p.test_call(98, [1, 9, 0, 1, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(98, [1, 9, 0, 0, 0, 0]), Errno::EINVAL.negated());
        Ok(())
    }
}
