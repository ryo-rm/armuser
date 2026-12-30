use super::info::Instance;
use super::Signo;
use alloc::collections::VecDeque;

const MAX_QUEUED: usize = 1024;
pub const QUEUED_COST: u64 = 64;

/// One process or thread's pending set and the first instance of each number.
pub struct Slot<'a> {
    pub pending: &'a mut u64,
    pub info: &'a mut [[u32; 3]; 65],
    pub tails: &'a mut [Option<[u8; 16]>; 65],
}

impl Slot<'_> {
    #[inline]
    pub fn take(&mut self, want: u64) -> Option<(Signo, Instance)> {
        let sig = Signo::first(*self.pending & want)?;
        let info = *self.info.get(sig.index())?;
        let tail = self.tails.get_mut(sig.index())?.take();
        *self.pending &= !sig.bit();
        Some((sig, Instance { info, tail }))
    }

    #[inline]
    pub fn head(&self, sig: Signo) -> Option<Instance> {
        if *self.pending & sig.bit() == 0 {
            return None;
        }
        Some(Instance { info: *self.info.get(sig.index())?, tail: *self.tails.get(sig.index())? })
    }

    #[inline]
    pub fn set(&mut self, sig: Signo, instance: Instance) {
        if let (Some(words), Some(tail)) = (self.info.get_mut(sig.index()), self.tails.get_mut(sig.index())) {
            (*words, *tail) = (instance.info, instance.tail);
            *self.pending |= sig.bit();
        }
    }

    #[inline]
    pub fn clear(&mut self, sig: Signo) {
        *self.pending &= !sig.bit();
        if let Some(tail) = self.tails.get_mut(sig.index()) {
            *tail = None;
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Target {
    pub tid: i64,
    pub sig: Signo,
}

struct Queued {
    target: Target,
    instance: Instance,
}

/// Instances waiting behind the pending head of the same number and target.
#[derive(Default)]
pub struct Process {
    queued: VecDeque<Queued>,
    posted: u64,
}

impl Process {
    pub fn queued(&self) -> bool {
        !self.queued.is_empty()
    }

    #[inline]
    pub fn posted(&self) -> u64 {
        self.posted
    }

    // Edge-triggered readers compare successive generations for inequality.
    #[inline]
    pub fn arrived(&mut self) {
        self.posted = self.posted.wrapping_add(1);
    }

    pub fn full(&self) -> bool {
        self.queued.iter().filter(|q| !q.instance.is_timer()).count() >= MAX_QUEUED
    }

    pub fn push(&mut self, target: Target, instance: Instance) {
        self.arrived();
        self.queued.push_back(Queued { target, instance });
    }

    #[inline]
    pub fn pop(&mut self, target: Target) -> Option<Instance> {
        let at = self.queued.iter().position(|q| q.target == target)?;
        Some(self.queued.remove(at)?.instance)
    }

    pub fn timer(&mut self, target: Target, id: i32) -> Option<&mut Instance> {
        self.queued.iter_mut().find(|q| q.target == target && q.instance.of_timer(id)).map(|q| &mut q.instance)
    }

    // A timer is already charged for its one pending instance.
    pub fn remove(&mut self, gone: impl Fn(Target, Instance) -> bool) -> u64 {
        let mut freed = 0u64;
        self.queued.retain(|q| {
            if !gone(q.target, q.instance) {
                return true;
            }
            if !q.instance.is_timer() {
                freed = freed.saturating_add(QUEUED_COST);
            }
            false
        });
        freed
    }

    pub fn exec(&mut self, tid: i64, pid: i64) -> u64 {
        let freed = self.remove(|t, _| t.tid != 0 && t.tid != tid);
        for q in self.queued.iter_mut().filter(|q| q.target.tid == tid) {
            q.target.tid = pid;
        }
        freed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_keeps_the_callers_queue_in_order_and_releases_only_charged_entries() {
        let mut p = Process::default();
        let sig = Signo::new(32).unwrap();
        for tid in [2, 3] {
            p.push(Target { tid, sig }, Instance::user(-1, 4, 5));
            p.push(Target { tid, sig }, Instance::timer([0; 16]));
        }
        assert_eq!(p.exec(2, 1), QUEUED_COST);
        let target = Target { tid: 1, sig };
        assert_eq!(p.pop(target), Some(Instance::user(-1, 4, 5)));
        assert_eq!(p.pop(target), Some(Instance::timer([0; 16])));
        assert!(!p.queued());
    }
}
