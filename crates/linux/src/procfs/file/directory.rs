use super::{byte_count, Answer, Entry, Errno, File, Halt, Node, Proc, ProcFile, What};
use crate::host::{ArmuHostStat, ARMU_HOST_O_DIRECTORY};
use crate::procfs::{number, DIR, ROOT};
use crate::syscall::{host_dirent, record};

struct Listing {
    entries: Vec<Entry>,
    bytes: u64,
}

fn cost(name: &[u8]) -> u64 {
    byte_count(size_of::<Entry>()).saturating_add(byte_count(name.len()))
}

impl Listing {
    fn append_host(&mut self, p: &Proc, fd: i32) -> Result<(), Halt> {
        let mut buf = [0u8; 4096];
        loop {
            let n = p.h.readdir(fd, &mut buf);
            if n == 0 {
                return Ok(());
            }
            let n = usize::try_from(n).map_err(|_| Halt::from_error(i64::from(n)))?;
            let mut rest = buf.get(..n).ok_or_else(|| Halt::internal("directory count exceeds the buffer"))?;
            while !rest.is_empty() {
                let (ino, kind, name) = host_dirent(rest).map_err(Halt::host)?;
                rest = rest.get(11usize.saturating_add(name.len())..).unwrap_or_default();
                // Thread ids are owned by the run even when absent from the root listing.
                if ROOT.iter().any(|(n, _)| *n == name) || number(name).and_then(|id| p.task(id)).is_some() {
                    continue;
                }
                let extra = cost(name);
                let total = self.bytes.checked_add(extra).ok_or(Errno::ENOMEM)?;
                if !p.charge(extra) {
                    return Err(Errno::ENOMEM.into());
                }
                self.bytes = total;
                self.entries.push((name.to_vec(), ino, kind));
            }
        }
    }

    fn host_root(p: &Proc) -> Option<i32> {
        let mut stat = ArmuHostStat::default();
        if p.h.stat(b"/proc", 0, &mut stat) != 0 || stat.mode & 0o170000 != DIR || !p.permits_fs(&stat, 4) {
            return None;
        }
        let fd = p.h.open(b"/proc", ARMU_HOST_O_DIRECTORY, 0);
        (fd >= 0).then_some(fd)
    }

    fn merge(&mut self, p: &Proc, fd: i32) -> Result<(), Halt> {
        let result = self.append_host(p, fd);
        p.h.close(fd);
        if result.is_err() {
            p.h.state().release(self.bytes);
        }
        result
    }
}

struct Records<'a> {
    file: &'a File,
    out: &'a mut [u8],
    pos: &'a mut usize,
    old: bool,
}

impl Records<'_> {
    fn append(&mut self, ino: u64, kind: u8, name: &[u8]) -> bool {
        record(self.file, self.out, self.pos, self.old, ino, kind, name)
    }

    fn emit(&mut self, p: &Proc, node: Node, list: &[Entry]) -> Answer {
        let f = self.file;
        while f.dots.get() < 2 {
            let name: &[u8] = if f.dots.get() == 0 { b"." } else { b".." };
            if !self.append(p.ino_of(node), 4, name) {
                return self.finish();
            }
            f.dots.set(f.dots.get().saturating_add(1));
        }
        // The cursor indexes a host slice and retains the host word width on a seek.
        let cursor = usize::try_from(f.entries.get() & byte_count(usize::MAX)).unwrap_or(usize::MAX);
        for (name, ino, kind) in list.iter().skip(cursor) {
            if !self.append(*ino, *kind, name) {
                return self.finish();
            }
            f.entries.set(f.entries.get().saturating_add(1));
        }
        Ok(byte_count(*self.pos))
    }

    fn finish(&self) -> Answer {
        if *self.pos == 0 {
            Err(Errno::EINVAL.into())
        } else {
            Ok(byte_count(*self.pos))
        }
    }
}

impl ProcFile {
    fn listing(&self, p: &Proc, f: &File) -> Result<Vec<Entry>, Halt> {
        // Inode assignment precedes even a refused charge.
        let entries: Vec<_> =
            p.children(self.node).into_iter().map(|(name, node)| (name, p.ino_of(node), u8::try_from(node.kind() >> 12).unwrap_or(0))).collect();
        let bytes = entries.iter().try_fold(0u64, |n, (name, _, _)| n.checked_add(cost(name))).ok_or(Errno::ENOMEM)?;
        if !p.charge(bytes) {
            return Err(Errno::ENOMEM.into());
        }
        let mut list = Listing { entries, bytes };
        if self.node.what == What::Root {
            if let Some(fd) = Listing::host_root(p) {
                list.merge(p, fd)?;
            }
        }
        f.charged.set(list.bytes);
        Ok(list.entries)
    }

    fn records(&self, p: &Proc, mut buf: Records<'_>) -> Answer {
        if self.stale(buf.file) {
            return Err(Errno::ENOENT.into());
        }
        if p.dead_net(self.node) {
            return Err(Errno::EINVAL.into());
        }
        let list = match self.list.take() {
            Some(list) => list,
            None => self.listing(p, buf.file)?,
        };
        let answer = buf.emit(p, self.node, &list);
        self.list.set(Some(list));
        answer
    }

    #[expect(clippy::too_many_arguments, clippy::fn_params_excessive_bools, reason = "getdents passes the output slice, cursor and ABI separately")]
    pub(crate) fn dirents(&self, p: &mut Proc, f: &File, out: &mut [u8], pos: &mut usize, old: bool) -> i64 {
        self.records(p, Records { file: f, out, pos, old }).map_or_else(|halt| p.halt(halt), u64::cast_signed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{ArmuHost, HostState, Shared};
    use core::ffi::c_void;
    use core::sync::atomic::{AtomicI32, Ordering};

    #[test]
    fn bad_record_closes_the_host_directory_and_releases_both_charges() {
        static CLOSED: AtomicI32 = AtomicI32::new(-1);
        extern "C" fn close(_: *mut c_void, fd: i32) -> i32 {
            CLOSED.store(fd, Ordering::Relaxed);
            0
        }
        // The zeroed buffer contains an empty name followed by a partial record.
        extern "C" fn readdir(_: *mut c_void, _: i32, _: *mut c_void, _: usize) -> i32 {
            12
        }
        let table = ArmuHost { readdir: Some(readdir), close: Some(close), ..Default::default() };
        let host = Shared::new(HostState { table, ..Default::default() });
        let p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        let before = p.ipc_cap();
        assert!(p.charge(8));
        let mut list = Listing { bytes: 8, entries: Vec::new() };
        assert!(matches!(list.merge(&p, 45), Err(Halt::Stop(_))));
        assert_eq!(list.entries.len(), 1);
        assert_eq!(CLOSED.load(Ordering::Relaxed), 45);
        assert_eq!(p.ipc_cap(), before);
    }
}
