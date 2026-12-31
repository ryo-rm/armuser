#![forbid(unsafe_code)]
use super::*;

// The lock word of a robust futex: the tid of the owner, and two flags.
const FUTEX_WAITERS: u32 = 0x8000_0000;
const FUTEX_OWNER_DIED: u32 = 0x4000_0000;
const FUTEX_TID_MASK: u32 = 0x3fff_ffff;
const ROBUST_LIST_LIMIT: usize = 2048; // entries the exit of a thread walks, the list is guest memory and may be a loop

#[derive(Clone, Copy, Eq, PartialEq)]
enum Lock {
    Ordinary,
    PriorityInheritance,
}

impl Lock {
    fn at(entry: u64) -> Self {
        if entry & 1 == 0 {
            Self::Ordinary
        } else {
            Self::PriorityInheritance
        }
    }
}

impl Proc {
    // Mark robust locks and clear the TID, waking a joiner only if the word was still mapped.
    pub(crate) fn thread_leaves(&mut self) {
        self.robust_walk(self.th.tid, self.th.robust);
        let addr = self.th.clear_tid;
        // The zero is filled in, not written: a page of a lazy area that has no memory reads as zero already, and takes none for it.
        if addr != 0
            && self.mapped(addr, addr.saturating_add(4))
            && self.mem.permits(addr, 4, crate::report::PROT_WRITE)
            && crate::abi!(self, self.mem.embedder_write(addr, &[0; 4]), self.mem.fill(addr, 4, 0)).is_some()
        {
            self.core.invalidate(addr, 4);
            self.wake_one(addr);
        }
    }

    // A lock that no other process and no file can see goes with the memory, so its list is not walked.
    pub(crate) fn walks_at_end(&self) -> bool {
        self.vforked == Vforked::Borrows || self.mem.any_shared(0, u64::MAX)
    }

    pub(crate) fn process_leaves(&mut self) {
        if !self.walks_at_end() {
            return;
        }
        // The waits end first, so that no wake of the walk is spent on a thread that is going.
        for t in self.each_thread_mut() {
            (t.wait, t.done) = (Wait::None, None);
        }
        let lists: Vec<(i64, u64)> = self.each_thread().map(|t| (t.tid, t.robust)).collect();
        for (tid, head) in lists {
            self.robust_walk(tid, head);
        }
    }

    pub(crate) fn name_process_leaves(&self) {
        if self.walks_at_end() {
            for t in self.each_thread() {
                self.name_robust_list(t.robust);
            }
        }
    }

    // Before the layer ends the process of its own accord, in a run that has a page source: whether what process_leaves needs is at hand. Where
    // it is not it is on the list of the step (linux.h, "Fetch").
    pub(crate) fn lists_at_hand(&self) -> bool {
        let fetch = &self.h.state().source.fetch;
        fetch.naming(self.pid);
        self.name_process_leaves();
        fetch.enter("the end of a process", crate::fetch::Mode::Strict);
        !fetch.wanting()
    }

    // Name the robust list and clear-tid word before thread exit.
    pub(crate) fn name_thread_leaves(&self) {
        if self.rest.is_empty() {
            return self.name_process_leaves();
        }
        self.mem.name(self.th.clear_tid, 4);
        self.name_robust_list(self.th.robust);
    }

    fn name_robust_list(&self, head: u64) {
        let m = &self.mem;
        m.name(head, crate::abi!(self, self.pointer_size().saturating_mul(3), 24));
        let Some([first, distance, pending]) = self.robust_head(head) else { return };
        let mut at = first;
        for _ in 0..ROBUST_LIST_LIMIT {
            let entry = at & !1;
            if entry == head || self.h.state().source.fetch.full() {
                break;
            }
            m.name(entry, crate::abi!(self, self.pointer_size(), 8));
            m.name(entry.wrapping_add(distance), 4);
            let Some(next) = crate::abi!(self, self.user_word(entry), m.read_u64(entry)) else { break };
            at = next;
        }
        m.name((pending & !1).wrapping_add(distance), 4);
    }

    // The robust-futex list of the exiting thread. The guest registered a head of three words: the first entry, the signed distance from an entry to its
    // lock word, and the entry of a lock operation that may have been cut short. The entries form a ring that returns to the head. The list is guest
    // memory and can lie, so the rules are:
    //   1. The entries are all read before any lock word is written, and at most ROBUST_LIST_LIMIT are taken: a ring that never closes costs a bounded walk.
    //   2. An entry that cannot be read is the last one taken; the entries before it still count, and the pending entry does not.
    //   3. Bit 0 of an entry pointer is not part of the address. It marks a priority-inheritance lock.
    //   4. The pending entry is not released as a list member: it is released once, last, by its own rule.
    //   5. A lock word that cannot be reached, as one truncated away from a memory file, ends the walk.
    fn robust_walk(&mut self, tid: i64, head: u64) {
        let Some([first, distance, pending]) = self.robust_head(head) else { return };
        let mut locks = Vec::new();
        let mut at = first;
        let mut cut_short = false;
        for _ in 0..ROBUST_LIST_LIMIT {
            let entry = at & !1;
            if entry == head {
                break;
            }
            if entry != pending & !1 {
                locks.push((entry.wrapping_add(distance), Lock::at(at)));
            }
            let Some(next) = crate::abi!(self, self.user_word(entry), self.mem.read_u64(entry)) else {
                cut_short = true;
                break;
            };
            at = next;
        }
        for (word, kind) in locks {
            if !self.robust_release(tid, word, kind) {
                return;
            }
        }
        if !cut_short && pending & !1 != 0 {
            self.robust_release_pending(tid, (pending & !1).wrapping_add(distance), Lock::at(pending));
        }
    }

    fn robust_head(&self, head: u64) -> Option<[u64; 3]> {
        if head == 0 {
            return None;
        }
        let word = |at: u64| head.checked_add(at).and_then(|a| crate::abi!(self, self.mem.read_u32(a).map(u64::from), self.mem.read_u64(a)));
        Some(crate::abi!(self, crate::a32::thread::head(word(0)?, word(4)?, word(8)?), [word(0)?, word(8)?, word(16)?]))
    }

    // The lock word of a robust lock, or None when the exiting thread has no say over it: the address must be aligned and readable.
    fn robust_word(&self, word: u64) -> Option<u32> {
        if !word.is_multiple_of(4) {
            return None;
        }
        self.mem.read_u32(word)
    }

    // A lock in the list. When the word names the exiting thread as owner, the owner is replaced by FUTEX_OWNER_DIED and the waiters bit stays; if
    // that bit was set, one waiter is woken to take the lock over. A priority-inheritance lock is marked but nobody is woken here. False when the
    // word cannot be read or written.
    fn robust_release(&mut self, tid: i64, word: u64, kind: Lock) -> bool {
        let Some(value) = self.robust_word(word) else { return false };
        if i64::from(value & FUTEX_TID_MASK) != tid {
            return true;
        }
        let marked = (value & FUTEX_WAITERS) | FUTEX_OWNER_DIED;
        if self.put(word, &marked.to_le_bytes()).is_none() {
            return false;
        }
        if kind == Lock::Ordinary && value & FUTEX_WAITERS != 0 {
            self.wake_one(word);
        }
        true
    }

    // The lock operation that was under way. If its word already names the exiting thread it is released as any other lock. If an unlock had cleared
    // the word (it holds 0) the wake that follows the clearing may not have happened, so one waiter is woken.
    fn robust_release_pending(&mut self, tid: i64, word: u64, kind: Lock) {
        if kind == Lock::Ordinary && self.robust_word(word) == Some(0) {
            self.wake_one(word);
            return;
        }
        self.robust_release(tid, word, kind);
    }
}

impl Proc {
    pub(crate) fn set_robust_list(&mut self, [head, size, ..]: Args) -> Answer {
        if size != crate::arm_only!(self.pointer_size().saturating_mul(3), 24) {
            return Err(Errno::EINVAL.into());
        }
        self.th.robust = head;
        Ok(0)
    }

    // Linux writes the size of struct robust_list_head first.
    pub(crate) fn get_robust_list(&mut self, [pid, head, size, ..]: Args) -> Answer {
        use super::identity_state::{capable, creds, CAP_SYS_PTRACE};
        use crate::procfs::Task;
        let pid = armuser_linux_logic::args::int(pid);
        let tid = if pid == 0 { self.th.tid } else { i64::from(pid) };
        let (ids, dumpable, robust) = match self.task(tid) {
            Some(Task::Live(target, t)) => (creds(target), !target.identity.undumpable, t.robust),
            Some(Task::Zombie(z)) => (z.ids, true, 0),
            None => return Err(Errno::ESRCH.into()),
        };
        let same = creds(self).iter().zip(ids).all(|(c, t)| [t.real, t.eff, t.saved].iter().all(|&id| id == c.real));
        if !(self.each_thread().any(|t| t.tid == tid) || dumpable && same || capable(self, CAP_SYS_PTRACE)) {
            return Err(Errno::EPERM.into());
        }
        crate::arm_only!(self.put_word(size, self.pointer_size().saturating_mul(3)), self.put(size, &24u64.to_le_bytes())).ok_or(Errno::EFAULT)?;
        crate::arm_only!(self.put_word(head, robust), self.put(head, &robust.to_le_bytes())).ok_or(Errno::EFAULT)?;
        Ok(0)
    }
}
