#![forbid(unsafe_code)]

use super::walk::Lookup;
use super::*;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::path::Path;
pub(crate) use armuser_linux_logic::path::{tail_of, Tail, AT_FDCWD};

pub(crate) const PATH_MAX: u64 = armuser_linux_logic::path::PATH_MAX;
// The kinds of call that name an entry to take away: unlink, rmdir and the two ends of rename.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Entry {
    Unlink,
    Remove,
    Move,
}

impl Proc {
    // Reads the NUL-terminated guest path at addr.
    pub(crate) fn string(&self, addr: u64) -> Result<Vec<u8>, i64> {
        self.mem.string(crate::guest::GuestAddr::new(addr), PATH_MAX).map_err(Errno::negated)
    }

    // Reads the NUL-terminated guest string at addr. One of max bytes or more fails with too_long.
    pub(crate) fn string_max(&self, addr: u64, max: u64, too_long: i32) -> Result<Vec<u8>, i64> {
        self.mem.read_cstr(addr, max).map_err(|e| match e {
            CStrError::Fault => Errno::EFAULT.negated(),
            CStrError::TooLong => err(too_long),
        })
    }

    // The absolute normalized path of the guest path at addr, relative to dirfd, with the search permission of every directory it goes through checked and ".." taken in the directory the links lead to (walk). A path that
    // ends in "/", "." or ".." names a directory: a symbolic link at its end is followed and a file there is ENOTDIR (resolve_entry is for the calls that name an
    // entry instead).
    pub(crate) fn resolve(&self, dirfd: i64, addr: u64) -> Result<Vec<u8>, i64> {
        let rel = self.string(addr)?;
        self.resolve_name(dirfd, &rel)
    }
    // The same for a call that follows a symbolic link at the end of the path (or not, as follow says): the search permission of the directories the link leads
    // through is checked too (follows).
    #[expect(clippy::fn_params_excessive_bools, reason = "process and IPC path adapter")]
    pub(crate) fn resolve_following(&self, dirfd: i64, addr: u64, follow: bool) -> Result<Vec<u8>, i64> {
        let path = self.resolve(dirfd, addr)?;
        self.follows(&path, follow)?;
        if follow {
            self.follow_virtual(path)
        } else {
            Ok(path)
        }
    }
    // The same for a path the caller has read already.
    pub(crate) fn resolve_name(&self, dirfd: i64, rel: &[u8]) -> Result<Vec<u8>, i64> {
        let path = self.walk(Path::parse(dirfd.cast_unsigned(), rel).map_err(Errno::negated)?, Lookup::Normal)?;
        match tail_of(rel) {
            Tail::Name => Ok(path),
            Tail::Dot | Tail::DotDot | Tail::Root | Tail::Slash => self.must_be_dir(path, false),
        }
    }
    // The path and how it ends, for a call that names an entry (unlink, rmdir, rename, mkdir, symlink, link and the creation of a file): the final component is
    // the entry itself, and what the end of the path means is the call's to say (entry_refusal and create_refusal).
    pub(crate) fn resolve_entry(&self, dirfd: i64, addr: u64) -> Result<(Vec<u8>, Tail), i64> {
        let (path, tail, _) = self.resolve_named_entry(dirfd, addr)?;
        Ok((path, tail))
    }
    // The same for a call that renames or removes entries, with the path as given kept: real_name may have to walk it again.
    pub(super) fn resolve_named_entry(&self, dirfd: i64, addr: u64) -> Result<(Vec<u8>, Tail, Vec<u8>), i64> {
        let rel = self.string(addr)?;
        let path = self.walk(Path::parse(dirfd.cast_unsigned(), &rel).map_err(Errno::negated)?, Lookup::Normal)?;
        let tail = tail_of(&rel);
        Ok((path, tail, rel))
    }
    // The path of what rel names without its final "..".
    pub(super) fn before_dot_dot(&self, dirfd: i64, rel: &[u8]) -> Result<Vec<u8>, i64> {
        let end = rel.iter().rposition(|&c| c == b'.').unwrap_or(0).saturating_sub(1);
        let before = rel.get(..end).filter(|b| !b.is_empty()).unwrap_or(b".");
        self.walk(Path::parse(dirfd.cast_unsigned(), before).map_err(Errno::negated)?, Lookup::Normal)
    }
    // Whether a rename or a removal of the entry at path can be one of a name the layer keeps: its last component, which no walk resolves, is in
    // one of them (or is the root of a tree of the layer's). Any other needs no walk of its directories.
    pub(super) fn may_be_tracked(&self, path: &[u8]) -> bool {
        let name = path.rsplit(|&c| c == b'/').next().unwrap_or_default();
        let has = |kept: &[u8]| kept.split(|&c| c == b'/').any(|part| part == name);
        name == b"proc"
            || name == b"sys"
            || self.settled_places().iter().any(|p| has(&p.path()))
            || self.h.state().sockets.try_borrow().is_ok_and(|g| g.any_path(has))
    }
    // path, which a walk made of rel, without the links of its directories, as tracked names are; path itself when they do not all resolve, or
    // the walk was physical.
    pub(super) fn real_name(&self, dirfd: i64, rel: &[u8], path: Vec<u8>) -> Vec<u8> {
        if !self.searches_all() {
            return path;
        }
        Path::parse(dirfd.cast_unsigned(), rel).ok().and_then(|name| self.walk(name, Lookup::Physical).ok()).unwrap_or(path)
    }
    // Makes the name of a tracked file the one without links, while the path still leads to it. Err is the error of the walk of the path.
    pub(crate) fn settle_name(&self, place: &Place) -> Result<(), i64> {
        let Some(path) = place.named().filter(|_| !place.settled()) else { return Ok(()) };
        let mut real = match (place.entry, path.iter().rposition(|&c| c == b'/')) {
            (true, Some(cut)) => {
                let mut dir = self.canonical(path.get(..cut).unwrap_or_default())?;
                dir.extend_from_slice(path.get(cut..).unwrap_or_default());
                dir
            }
            _ => self.canonical_file(&path)?,
        };
        if real.is_empty() {
            real.push(b'/');
        }
        place.settle(real);
        Ok(())
    }
    // Every tracked name, settled: before a rename or a removal, which finds them by these names.
    pub(super) fn settled_places(&self) -> Vec<Rc<Place>> {
        let places = self.h.state().places.borrow().live();
        for place in &places {
            // A name that leads nowhere (the file was changed from outside the run) stays as it was given.
            let _ = self.settle_name(place);
        }
        places
    }
    // A path that ends in a slash, "." or ".." must name a directory, and follows a symbolic link there. A name that is not there is the call's to answer,
    // unless strict says that the directory has to exist.
    #[expect(clippy::fn_params_excessive_bools, reason = "openat adapter")]
    pub(super) fn must_be_dir(&self, path: Vec<u8>, strict: bool) -> Result<Vec<u8>, i64> {
        let mut s = ArmuHostStat::default();
        let r = self.lstat_path(&path, &mut s);
        if r < 0 {
            return if strict { Err(i64::from(r)) } else { Ok(path) };
        }
        match s.mode & 0o170000 {
            0o040000 => Ok(path),
            0o120000 => self.canonical_checked(&path),
            _ => Err(Errno::ENOTDIR.negated()),
        }
    }
    // What a call that removes an entry (unlink, or with rmdir true rmdir, and the move of rename) says to the end of the path: the root, "." and ".." are no
    // entries (EISDIR, EINVAL, ENOTEMPTY, EBUSY as the call has it), and a slash after a name asks for a directory.
    pub(crate) fn entry_refusal(&self, path: &[u8], tail: Tail, call: Entry) -> Option<i64> {
        if tail == Tail::Name {
            return None;
        }
        if tail == Tail::Slash {
            let mut s = ArmuHostStat::default();
            if self.lstat_path(path, &mut s) < 0 {
                return None;
            }
            return match (s.mode & 0o170000 == 0o040000, call) {
                (false, Entry::Move | Entry::Remove | Entry::Unlink) => Some(Errno::ENOTDIR.negated()),
                (true, Entry::Unlink) => Some(Errno::EISDIR.negated()),
                (true, Entry::Remove | Entry::Move) => None,
            };
        }
        if let Err(e) = self.must_be_dir(path.to_vec(), true) {
            return Some(e);
        }
        Some(
            match (tail, call) {
                (Tail::Name | Tail::Slash | Tail::Root | Tail::Dot | Tail::DotDot, Entry::Move) => Errno::EBUSY,
                (Tail::Root, Entry::Remove) => Errno::EBUSY,
                (Tail::Dot, Entry::Remove) => Errno::EINVAL,
                (Tail::DotDot, Entry::Remove) => Errno::ENOTEMPTY,
                (Tail::Name | Tail::Slash, Entry::Remove) | (_, Entry::Unlink) => Errno::EISDIR,
            }
            .negated(),
        )
    }
    // What a call that makes a name (symlink, link, mknod) says to a path that ends in a slash, "." or "..": the name has no entry to make there. A name that
    // is taken is EEXIST; one that is not, ENOENT.
    pub(crate) fn create_refusal(&self, path: &[u8], tail: Tail) -> Option<i64> {
        if tail == Tail::Name {
            return None;
        }
        let mut s = ArmuHostStat::default();
        if self.lstat_path(path, &mut s) < 0 {
            return Some(Errno::ENOENT.negated());
        }
        // A slash after a name that is taken is EEXIST whatever the name is.
        if tail == Tail::Slash {
            return Some(Errno::EEXIST.negated());
        }
        // The name is taken, unless "." or ".." asks for a directory and it is none (or a link to nothing).
        Some(match self.must_be_dir(path.to_vec(), true) {
            Ok(_) => Errno::EEXIST.negated(),
            Err(e) => e,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GUEST_LO, PAGE};

    fn process(test: impl FnOnce(&mut Proc)) {
        let host = crate::host::Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        assert!(p.mem.take(GUEST_LO, PAGE));
        test(&mut p);
    }

    #[test]
    fn path_fault_and_empty_name_precede_the_directory() {
        process(|p| {
            let end = GUEST_LO + PAGE - 1;
            p.put(end, b"x").unwrap();
            assert_eq!(p.test_call(56, [99, end, 0, 0, 0, 0]), Errno::EFAULT.negated());
            assert_eq!(p.test_call(56, [99, GUEST_LO, 0, 0, 0, 0]), Errno::ENOENT.negated());
            p.put(GUEST_LO, b"relative\0").unwrap();
            assert_eq!(p.test_call(56, [99, GUEST_LO, 0, 0, 0, 0]), Errno::EBADF.negated());
            assert!(p.fds.is_empty());
        });
    }

    #[test]
    fn dot_dot_reports_the_deferred_host_error() {
        process(|p| {
            let at = i64::from(AT_FDCWD);
            assert_eq!(p.resolve_name(at, b"/proc/no-such-directory/sub/file"), Ok(b"/proc/no-such-directory/sub/file".to_vec()));
            assert_eq!(p.resolve_name(at, b"/proc/no-such-directory/sub/../file"), Err(Errno::ENOSYS.negated()));
            assert_eq!(p.resolve_name(at, b"//a/./b///c"), Ok(b"/a/b/c".to_vec()));
        });
    }
}
