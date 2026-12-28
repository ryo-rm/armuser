// Record locks (fcntl F_GETLK, F_SETLK and F_SETLKW). A lock belongs to a process and to a file, which the layer names by the inode number of the host
// (host.h gives every file one, and no two files the same one): two names of one file, a symbolic link, a hard link, a path through a linked directory, or the
// name after a rename, meet the same locks. Only a file without a number (a host that reports 0) is named by its guest path. A process does not conflict with
// itself, its locks end with it, and a close of any descriptor of the file by the process drops them all (the rule of POSIX, which Linux follows). The locks
// of a process are kept apart from the other processes' and never merge with them. Files that are not host files (a pipe, a standard stream) take every lock
// and conflict with none. Each record is charged to the budget of host memory (Proc::charge) by the caller, at RECORD_BYTES and the length of its name.
// F_SETLKW waits for the lock in its way, and fails with EDEADLK when the wait would close a circle: the holder of that lock waits for a lock whose
// holder waits, and so on back to the caller. The table knows what every waiting thread asked for (Locks::waits), and a thread is in it only while
// it waits.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::place::Place;

// What names a file: its inode number, or for a number of 0 its guest path.
pub(crate) type Key = (u64, Vec<u8>);

// The budget one record takes, besides the bytes of a name: the record and its share of the maps that hold it.
pub(crate) const RECORD_BYTES: u64 = 128;

// One lock: the bytes start..=end of the file named by key. end is u64::MAX for a lock that runs to the end of the file and beyond.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Record {
    pub key: Key,
    pub pid: i64,
    pub write: bool,
    pub start: u64,
    pub end: u64,
}

// The budget of the most records one set of a lock can add (it splits one range in two, and adds its own), and of the one an unlock adds (a split).
pub(crate) fn worst_growth(key: &Key, unlock: bool) -> u64 {
    (RECORD_BYTES + key.1.len() as u64) * if unlock { 1 } else { 2 }
}

// A thread that waits in F_SETLKW, and the lock it asked for.
struct Waiting {
    tid: i64,
    wants: Record,
}

// The table of the run. The locks are kept by file, then by holder, then by first byte, so that a call looks at the locks of its file, and sets
// among the locks of its process there: its cost does not grow with the locks of the run. The locks of one holder on one file are disjoint, and two
// that touch and agree are one.
#[derive(Default)]
pub(crate) struct Locks {
    files: BTreeMap<Key, BTreeMap<i64, BTreeMap<u64, (u64, bool)>>>, // file -> pid -> first byte -> (last byte, write)
    // At most one entry for each thread of the run.
    waits: Vec<Waiting>,
    // The records the calls have looked at or built so far: what the cost of a call is counted in (the tests below), so that a bound does not depend
    // on the machine.
    work: Cell<u64>,
}

impl Locks {
    // The lock of another process that stands in the way of one by pid on start..=end: the first by position, and of two at one position that of the
    // lower pid. A read lock only meets a write lock.
    pub fn conflict(&self, key: &Key, pid: i64, write: bool, start: u64, end: u64) -> Option<Record> {
        let mut found: Option<Record> = None;
        for (&holder, locks) in self.files.get(key)?.iter().filter(|(&holder, _)| holder != pid) {
            // The lock that begins at or before start reaches it or not; the others in the way begin inside the range.
            let from = locks.range(..=start).next_back().filter(|(_, l)| l.0 >= start).map_or(start, |(&first, _)| first);
            let Some((&first, &(last, w))) = locks.range(from..=end).inspect(|_| self.work.set(self.work.get() + 1)).find(|(_, l)| write || l.1)
            else {
                continue;
            };
            if found.as_ref().is_none_or(|f| first < f.start) {
                found = Some(Record { key: key.clone(), pid: holder, write: w, start: first, end: last });
            }
        }
        found
    }

    // The first lock of pid itself on start..=end.
    pub fn own(&self, key: &Key, pid: i64, start: u64, end: u64) -> Option<Record> {
        let locks = self.files.get(key)?.get(&pid)?;
        let from = locks.range(..=start).next_back().filter(|(_, l)| l.0 >= start).map_or(start, |(&first, _)| first);
        locks.range(from..=end).next().map(|(&first, &(last, write))| Record { key: key.clone(), pid, write, start: first, end: last })
    }

    // The thread tid waits for the lock `wants`, which is its process's to hold.
    pub fn wait_begins(&mut self, tid: i64, wants: Record) {
        self.wait_ends(tid);
        self.waits.push(Waiting { tid, wants });
    }
    // The thread waits no more: it has the lock, a signal ended the call, or it is gone.
    pub fn wait_ends(&mut self, tid: i64) {
        self.waits.retain(|w| w.tid != tid);
    }
    // The threads of pid that waited are gone (execve keeps the calling thread alone, and it does not wait).
    pub fn process_waits_end(&mut self, pid: i64) {
        self.waits.retain(|w| w.wants.pid != pid);
    }
    // Whether a wait of pid for a lock that `holder` holds would never end: holder waits, through the locks the waiting threads asked for, for a lock
    // of pid. The walk follows one lock in the way of each wait, the first by position, and ends after as many steps as there are waits.
    pub fn deadlock(&self, pid: i64, holder: i64) -> bool {
        let mut at = holder;
        for _ in 0..=self.waits.len() {
            if at == pid {
                return true;
            }
            let next = self
                .waits
                .iter()
                .filter(|w| w.wants.pid == at)
                .find_map(|w| self.conflict(&w.wants.key, at, w.wants.write, w.wants.start, w.wants.end));
            match next {
                Some(r) => at = r.pid,
                None => return false,
            }
        }
        false
    }

    // Sets the lock of pid on start..=end, or clears it when write is None. The ranges pid held before are cut where the new one covers them, and the
    // pieces that stay and the new lock are joined with a neighbour of the same kind. Returns the change of the bytes the records take. Only the
    // locks of pid on the file that the range overlaps or touches are looked at.
    pub fn set(&mut self, key: &Key, pid: i64, write: Option<bool>, start: u64, end: u64) -> i64 {
        let each = (RECORD_BYTES + key.1.len() as u64) as i64;
        let locks = self.files.entry(key.clone()).or_default().entry(pid).or_default();
        let before = locks.len() as i64;
        // A lock that ends right before start, or begins right after end, touches the range: it may join the new lock. The one before is the last that
        // begins before start (a lock that begins at start is in the range itself, and the lock before it may touch it).
        let from = locks.range(..start).next_back().filter(|(_, l)| l.0 >= start.saturating_sub(1)).map_or(start, |(&first, _)| first);
        let hit: Vec<(u64, u64, bool)> = locks.range(from..=end.saturating_add(1)).map(|(&first, &(last, w))| (first, last, w)).collect();
        self.work.set(self.work.get() + hit.len() as u64 + 1);
        let mut pieces: Vec<(u64, u64, bool)> = Vec::with_capacity(hit.len() + 1);
        for (first, last, w) in hit {
            locks.remove(&first);
            if first < start {
                pieces.push((first, last.min(start - 1), w));
            }
            if last > end {
                pieces.push((first.max(end + 1), last, w));
            }
        }
        if let Some(w) = write {
            pieces.push((start, end, w));
        }
        pieces.sort_unstable();
        let mut joined: Vec<(u64, u64, bool)> = Vec::with_capacity(pieces.len());
        for (first, last, w) in pieces {
            match joined.last_mut() {
                Some(l) if l.2 == w && l.1.saturating_add(1) >= first => l.1 = l.1.max(last),
                _ => joined.push((first, last, w)),
            }
        }
        for (first, last, w) in joined {
            locks.insert(first, (last, w));
        }
        let after = locks.len() as i64;
        self.prune(key, pid);
        (after - before).saturating_mul(each)
    }

    // Drops the entries of a holder and of a file that have no lock left.
    fn prune(&mut self, key: &Key, pid: i64) {
        let Some(holders) = self.files.get_mut(key) else { return };
        if holders.get(&pid).is_some_and(|l| l.is_empty()) {
            holders.remove(&pid);
        }
        if holders.is_empty() {
            self.files.remove(key);
        }
    }

    // The process closed a descriptor of the file, or ended. Both return the bytes the records took, which the caller gives back to the budget.
    pub fn release_file(&mut self, key: &Key, pid: i64) -> u64 {
        let gone = self.files.get_mut(key).and_then(|holders| holders.remove(&pid)).map_or(0, |l| l.len() as u64);
        self.work.set(self.work.get() + gone);
        self.prune(key, pid);
        gone.saturating_mul(RECORD_BYTES + key.1.len() as u64)
    }
    // One pass over the files that have locks.
    pub fn release_process(&mut self, pid: i64) -> u64 {
        self.waits.retain(|w| w.wants.pid != pid);
        let mut freed = 0u64;
        self.files.retain(|key, holders| {
            if let Some(l) = holders.remove(&pid) {
                freed = freed.saturating_add((l.len() as u64).saturating_mul(RECORD_BYTES + key.1.len() as u64));
            }
            !holders.is_empty()
        });
        freed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u64) -> Key {
        (n, Vec::new())
    }

    fn ranges(locks: &Locks, n: u64, pid: i64) -> Vec<(bool, u64, u64)> {
        locks.files[&key(n)][&pid].iter().map(|(&first, &(last, w))| (w, first, last)).collect()
    }

    // A call costs in proportion to the caller's own records in its range, whatever the other files and the other holders of its file hold: counted in
    // records looked at.
    #[test]
    fn a_call_looks_only_at_the_own_records_in_its_range() {
        let mut locks = Locks::default();
        for n in 0..20_000u64 {
            locks.set(&key(n), 1, Some(true), 0, 0);
        }
        // 20000 files with one record each: a lock on another file, its unlock and a close of it touch a record or two, not 20000.
        let at = locks.work.get();
        locks.set(&key(30_000), 2, Some(false), 10, 20);
        locks.set(&key(30_000), 2, None, 10, 20);
        locks.release_file(&key(30_000), 2);
        assert!(locks.work.get() - at <= 8, "looked at {} records", locks.work.get() - at);
        // One file with 1000 records of one holder, none of which touch: a lock in the middle of them looks at the records next to it, not at all of them.
        for n in 0..1000u64 {
            locks.set(&key(40_000), 3, Some(true), 4 * n, 4 * n);
        }
        let at = locks.work.get();
        locks.set(&key(40_000), 3, Some(true), 2, 2);
        assert!(locks.work.get() - at <= 4, "looked at {} records", locks.work.get() - at);
        // Another holder of that file sets among its own records, and a conflict test meets the lock at the position, not the 1000 before it.
        let at = locks.work.get();
        locks.set(&key(40_000), 4, Some(true), 100_000, 100_001);
        assert!(locks.conflict(&key(40_000), 4, true, 3_000, 3_000).is_some_and(|r| r.pid == 3));
        assert!(locks.work.get() - at <= 6, "looked at {} records", locks.work.get() - at);
        // The records of the other files are as they were.
        assert!(locks.conflict(&key(7), 2, true, 0, 0).is_some());
    }

    // The ranges of a holder are cut and joined: a lock inside a longer one of the other kind splits it, and neighbours of one kind join.
    #[test]
    fn ranges_are_cut_and_joined() {
        let mut locks = Locks::default();
        locks.set(&key(1), 1, Some(true), 0, 99);
        locks.set(&key(1), 1, Some(false), 40, 59);
        assert_eq!(ranges(&locks, 1, 1), vec![(true, 0, 39), (false, 40, 59), (true, 60, 99)]);
        locks.set(&key(1), 1, Some(true), 40, 59);
        assert_eq!(ranges(&locks, 1, 1), vec![(true, 0, 99)]);
        locks.set(&key(1), 1, None, 0, u64::MAX);
        assert!(locks.files.is_empty());
    }

    // The bytes a set reports are those of the records it added or removed, so that the caller's charge balances to zero when the locks are gone.
    #[test]
    fn the_change_in_bytes_balances_on_release() {
        let mut locks = Locks::default();
        let k = (5, b"/a".to_vec());
        let each = (RECORD_BYTES + 2) as i64;
        assert_eq!(locks.set(&k, 1, Some(true), 0, 99), each);
        assert_eq!(locks.set(&k, 1, Some(false), 40, 59), 2 * each);
        assert_eq!(locks.set(&k, 1, None, 0, 10), 0);
        assert_eq!(locks.release_file(&k, 1), 3 * each as u64);
        assert!(locks.files.is_empty());
    }
}

// The files that a process maps MAP_SHARED. A shared mapping here is a copy made when mmap ran, so a write to the file
// that goes around it would leave it stale without a word: the layer stops at such a write instead.
#[derive(Default)]
pub(crate) struct SharedMaps {
    maps: Vec<(Mapped, i64, u64, u64)>, // the file, pid and the range [lo, hi) of the mapping
}

// A mapped file: its name, and its inode number and identity as the host gave them (0 when unknown).
#[derive(Clone)]
struct Mapped {
    name: Rc<Place>,
    ino: u64,
    identity: u64,
}

impl SharedMaps {
    pub fn add(&mut self, file: &crate::File, pid: i64, lo: u64, hi: u64) {
        let Some(name) = file.name.clone() else { return };
        let mapped = Mapped { name, ino: file.ino, identity: file.file_identity.unwrap_or(0) };
        self.maps.push((mapped, pid, lo, hi));
    }
    pub fn is_empty(&self) -> bool {
        self.maps.is_empty()
    }
    // Whether any process maps the file that has the name path.
    pub fn holds(&self, path: &[u8]) -> bool {
        self.maps.iter().any(|m| m.0.name.named().is_some_and(|named| named == path))
    }
    // Whether any process maps the file that is open, whatever name it has now. An inode number with another identity is another file; a host
    // without inode numbers leaves the names to tell.
    pub fn holds_file(&self, file: &crate::File) -> bool {
        let identity = file.file_identity.unwrap_or(0);
        self.maps.iter().map(|m| &m.0).any(|m| match file.ino {
            0 => file.name.as_ref().is_some_and(|name| Rc::ptr_eq(name, &m.name) || name.named().is_some_and(|n| m.name.named() == Some(n))),
            ino => ino == m.ino && (identity == m.identity || identity == 0 || m.identity == 0),
        })
    }
    // The process unmapped [lo, hi).
    pub fn cut(&mut self, pid: i64, lo: u64, hi: u64) {
        let mut kept = Vec::new();
        for m in self.maps.drain(..) {
            if m.1 != pid || m.3 <= lo || hi <= m.2 {
                kept.push(m);
                continue;
            }
            if m.2 < lo {
                kept.push((m.0.clone(), m.1, m.2, lo));
            }
            if hi < m.3 {
                kept.push((m.0, m.1, hi, m.3));
            }
        }
        self.maps = kept;
    }
    // A fork: the child holds the mappings of its parent. The process ended or ran another program: its mappings are gone.
    pub fn fork(&mut self, parent: i64, child: i64) {
        let copies: Vec<_> = self.maps.iter().filter(|m| m.1 == parent).map(|m| (m.0.clone(), child, m.2, m.3)).collect();
        self.maps.extend(copies);
    }
    pub fn release_process(&mut self, pid: i64) {
        self.maps.retain(|m| m.1 != pid);
    }
}

// The regular files that open descriptions of the run write, by inode number, and those its processes execute, by inode number and time of the last
// change of the content (a host may give the number of a removed program to a new file), for ETXTBSY. Each holder keeps the token of its entry: a
// file whose token nobody holds is free.
#[derive(Default)]
pub(crate) struct Busy {
    written: std::collections::BTreeMap<u64, std::rc::Weak<()>>,
    run: std::collections::BTreeMap<(u64, i64), std::rc::Weak<()>>,
}

fn hold<K: Ord>(map: &mut std::collections::BTreeMap<K, std::rc::Weak<()>>, key: K) -> std::rc::Rc<()> {
    map.retain(|_, token| token.strong_count() != 0);
    if let Some(token) = map.get(&key).and_then(std::rc::Weak::upgrade) {
        return token;
    }
    let token = std::rc::Rc::new(());
    map.insert(key, std::rc::Rc::downgrade(&token));
    token
}

impl Busy {
    pub fn write(&mut self, ino: u64) -> std::rc::Rc<()> {
        hold(&mut self.written, ino)
    }
    pub fn execute(&mut self, ino: u64, mtime_ns: i64) -> std::rc::Rc<()> {
        hold(&mut self.run, (ino, mtime_ns))
    }
    pub fn written(&self, ino: u64) -> bool {
        self.written.get(&ino).is_some_and(|token| token.strong_count() != 0)
    }
    pub fn executed(&self, ino: u64, mtime_ns: i64) -> bool {
        self.run.get(&(ino, mtime_ns)).is_some_and(|token| token.strong_count() != 0)
    }
    pub fn executes_any(&self) -> bool {
        self.run.values().any(|token| token.strong_count() != 0)
    }
}
