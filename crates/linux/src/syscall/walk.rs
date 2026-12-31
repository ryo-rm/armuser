#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::path::{Directory, Path};
use armuser_linux_logic::{errno::Errno, open::OpenFlags};

// Each directory may cost a stat and a readlink, plus a permission check on "..".
const WALK_MAX: u64 = 2 * armuser_linux_logic::path::PATH_MAX;

#[derive(Clone, Copy, PartialEq)]
enum End {
    Directory,
    Entry,
    Follow,
}

#[derive(Clone, Copy, PartialEq)]
enum Search {
    Check,
    AlreadyChecked,
}

#[derive(Clone, Copy, PartialEq)]
enum Missing {
    Defer,
    Fail,
}

pub(super) enum Lookup {
    Normal,
    Physical,
}

struct Step {
    part: Vec<u8>,
    end: End,
}

struct Walk {
    out: Vec<u8>,
    todo: VecDeque<Step>,
    search: Search,
    missing: Missing,
    deferred: Option<i64>,
    known: Option<ArmuHostStat>,
    lookups: u64,
    links: u32,
}

impl Walk {
    fn new(out: Vec<u8>, search: Search, missing: Missing) -> Self {
        Self { out, todo: VecDeque::new(), search, missing, deferred: None, known: None, lookups: 0, links: 0 }
    }

    // Keep empty components. The special case for /dev/pts looks at the very next component.
    fn prepend(&mut self, name: &[u8], end: End) {
        self.components(name, end, |part| part != b".");
    }

    fn components(&mut self, name: &[u8], mut end: End, keep: impl Fn(&[u8]) -> bool) {
        for part in name.rsplit(|&c| c == b'/') {
            let kind = if !part.is_empty() && keep(part) { core::mem::replace(&mut end, End::Directory) } else { End::Directory };
            self.todo.push_front(Step { part: part.to_vec(), end: kind });
        }
    }

    fn run(mut self, p: &Proc) -> Result<Vec<u8>, i64> {
        while let Some(Step { part, end }) = self.todo.pop_front() {
            match part.as_slice() {
                b"" | b"." => {}
                b".." => {
                    if let Some(error) = self.deferred {
                        return Err(error);
                    }
                    self.may_search(p)?;
                    self.out.truncate(self.out.iter().rposition(|&c| c == b'/').unwrap_or(0));
                    self.known = None;
                }
                part => self.descend(p, part, end)?,
            }
        }
        Ok(self.out)
    }

    fn lookup(&mut self) -> Result<(), i64> {
        self.lookups = self.lookups.saturating_add(1);
        if self.lookups > WALK_MAX {
            Err(Errno::ENAMETOOLONG.negated())
        } else {
            Ok(())
        }
    }

    fn may_search(&mut self, p: &Proc) -> Result<(), i64> {
        if self.search == Search::AlreadyChecked || p.searches_all() {
            return Ok(());
        }
        if self.known.is_none() {
            self.lookup()?;
            self.known = p.stat_of(if self.out.is_empty() { b"/" } else { &self.out }, true);
        }
        if self.known.as_ref().is_some_and(|s| !p.permits_fs(s, 1)) {
            return Err(Errno::EACCES.negated());
        }
        Ok(())
    }

    fn descend(&mut self, p: &Proc, part: &[u8], end: End) -> Result<(), i64> {
        if self.deferred.is_none() {
            self.may_search(p)?;
        }
        let parent = self.out.len();
        self.out.push(b'/');
        self.out.extend_from_slice(part);
        if self.deferred.is_some() || end == End::Entry {
            return Ok(());
        }
        self.lookup()?;
        let mut stat = ArmuHostStat::default();
        let r = p.lstat_component(&self.out, &mut stat);
        if r < 0 {
            return self.absent(p, i64::from(r));
        }
        match stat.kind() {
            FileKind::Directory => self.known = Some(stat),
            FileKind::Symlink if !p.object_link(&self.out) => self.expand(p, parent, end)?,
            FileKind::Symlink | FileKind::Regular | FileKind::Character | FileKind::Other => {
                if end != End::Follow {
                    return Err(Errno::ENOTDIR.negated());
                }
            }
        }
        Ok(())
    }

    fn absent(&mut self, p: &Proc, error: i64) -> Result<(), i64> {
        if error == Errno::ENOENT.negated()
            && self.out == b"/dev"
            && self.todo.front().is_some_and(|step| step.part == b"pts")
            && p.h.state().terminals.borrow().active()
        {
            self.known = None;
        } else if self.missing == Missing::Fail {
            return Err(error);
        } else {
            // Without a subsequent "..", the final operation decides what a missing prefix means.
            self.deferred = Some(error);
        }
        Ok(())
    }

    fn expand(&mut self, p: &Proc, parent: usize, end: End) -> Result<(), i64> {
        self.links = self.links.saturating_add(1);
        self.lookups = self.lookups.saturating_add(1);
        if self.links > 40 {
            return Err(Errno::ELOOP.negated());
        }
        let target = p.link_bytes(&self.out)?;
        if target.first() == Some(&b'/') {
            self.out.clear();
            self.known = None;
        } else {
            self.out.truncate(parent);
        }
        self.prepend(&target, end);
        Ok(())
    }
}

impl Proc {
    pub(super) fn link_bytes(&self, name: &[u8]) -> Result<Vec<u8>, i64> {
        let mut target = vec![0; usize::try_from(PATH_MAX).map_err(|_| Errno::ENAMETOOLONG.negated())?];
        let n = self.readlink_path(name, &mut target);
        target.truncate(usize::try_from(n).map_err(|_| i64::from(n))?);
        Ok(target)
    }

    fn start_place(&self, path: Path<'_>) -> Result<Option<Rc<Place>>, i64> {
        let place = match path.directory() {
            Directory::Root => return Ok(None),
            Directory::Working => self.cwd.clone(),
            Directory::Descriptor(fd) => self.directory_file(fd)?,
        };
        match place.state() {
            State::Named => Ok(Some(place)),
            State::Removed if path.goes_up() => Ok(Some(place)),
            State::Removed | State::Unnamed => Err(Errno::ENOENT.negated()),
        }
    }

    pub(super) fn walk(&self, path: Path<'_>, lookup: Lookup) -> Result<Vec<u8>, i64> {
        let place = self.start_place(path)?;
        let mut base = place.as_ref().map_or_else(Vec::new, |p| p.path());
        if base == b"/" {
            base.clear();
        }
        let mut out = if let Some(plain) = self.lexical(&base, path.bytes(), lookup) {
            plain
        } else {
            // A descriptor's directory may not yet have a physical name. It was searchable at open.
            if let Some(place) = place.filter(|p| matches!(path.directory(), Directory::Descriptor(_)) && p.state() == State::Named) {
                self.settle_name(&place)?;
                base = place.path();
                if base == b"/" {
                    base.clear();
                }
            }
            let mut walk = Walk::new(base, Search::Check, Missing::Defer);
            walk.prepend(path.bytes(), End::Entry);
            walk.run(self)?
        };
        if out.is_empty() {
            out.push(b'/');
        }
        if byte_count(out.len()) >= PATH_MAX {
            return Err(Errno::ENAMETOOLONG.negated());
        }
        Ok(out)
    }

    // A privileged walk outside the virtual trees needs no host lookups until it encounters "..".
    fn lexical(&self, base: &[u8], name: &[u8], lookup: Lookup) -> Option<Vec<u8>> {
        if matches!(lookup, Lookup::Physical) || !self.searches_all() {
            return None;
        }
        let mut plain = Vec::with_capacity(base.len().saturating_add(name.len()).saturating_add(1));
        plain.extend_from_slice(base);
        for component in name.split(|&c| c == b'/') {
            match component {
                b"" | b"." => continue,
                b".." => return None,
                part => {
                    plain.push(b'/');
                    plain.extend_from_slice(part);
                }
            }
        }
        if plain.starts_with(b"/proc")
            || plain.starts_with(b"/dev/fd")
            || plain.starts_with(b"/dev/std")
            || plain.starts_with(b"/dev/shm/")
            || (plain == b"/dev/shm" && name.ends_with(b"/"))
        {
            return None;
        }
        Some(plain)
    }

    pub(crate) fn canonical(&self, path: &[u8]) -> Result<Vec<u8>, i64> {
        self.canonical_as(path, Search::AlreadyChecked)
    }

    pub(super) fn canonical_checked(&self, path: &[u8]) -> Result<Vec<u8>, i64> {
        self.canonical_as(path, Search::Check)
    }

    fn canonical_as(&self, path: &[u8], search: Search) -> Result<Vec<u8>, i64> {
        let mut walk = Walk::new(Vec::new(), search, Missing::Fail);
        walk.prepend(path, End::Directory);
        walk.run(self)
    }

    pub(crate) fn canonical_file(&self, path: &[u8]) -> Result<Vec<u8>, i64> {
        let mut walk = Walk::new(Vec::new(), Search::AlreadyChecked, Missing::Fail);
        walk.components(path, End::Follow, |_| true);
        walk.run(self)
    }

    pub(crate) fn follow_end(&self, path: &[u8]) -> Result<Vec<u8>, i64> {
        let Some(cut) = path.iter().rposition(|&c| c == b'/') else { return Ok(path.to_vec()) };
        let (base, name) = path.split_at_checked(cut).ok_or(Errno::ENOENT.negated())?;
        let mut walk = Walk::new(base.to_vec(), Search::Check, Missing::Defer);
        walk.prepend(name.strip_prefix(b"/").unwrap_or(name), End::Follow);
        walk.run(self)
    }
    // Whether the process could open the file at the normalized absolute path for want (4 read, 2 write): a path shorter than PATH_MAX, the search
    // permission of every directory on the way, as the walk of an open asks it, and the permission of the file, which must be there. A run started
    // from a core asks it of the files the core names. Err is the negative errno.
    pub(crate) fn may_reopen(&self, path: &[u8], want: u32) -> Result<(), i64> {
        if byte_count(path.len()) >= PATH_MAX {
            return Err(Errno::ENAMETOOLONG.negated());
        }
        let mut walk = Walk::new(Vec::new(), Search::Check, Missing::Defer);
        walk.components(path, End::Entry, |_| true);
        let mut walked = walk.run(self)?;
        if walked.is_empty() {
            walked.push(b'/');
        }
        match self.stat_of(&walked, true) {
            None => Err(Errno::ENOENT.negated()),
            Some(s) => self.file_access(&s, want, OpenFlags::from_bits_truncate(0)).map_err(Errno::negated),
        }
    }
    // The path a symbolic link at path leads to, as the last link in a chain of at most 40 (or path itself when it is none).
    pub(crate) fn follow_last(&self, path: &[u8]) -> Result<Vec<u8>, i64> {
        let mut p = path.to_vec();
        for links in 0..=40 {
            let mut s = ArmuHostStat::default();
            let r = self.lstat_path(&p, &mut s);
            if r < 0 {
                return Err(i64::from(r));
            }
            if s.mode & 0o170000 != 0o120000 {
                return Ok(p);
            }
            if links == 40 {
                break;
            }
            let target = self.link_bytes(&p)?;
            let mut joined = Vec::new();
            if target.first() != Some(&b'/') {
                joined.extend_from_slice(p.get(..p.iter().rposition(|&c| c == b'/').unwrap_or(0)).unwrap_or_default());
                joined.push(b'/');
            }
            joined.extend_from_slice(&target);
            let cut = joined.iter().rposition(|&c| c == b'/').unwrap_or(0);
            let last = joined.get(cut.saturating_add(1)..).unwrap_or_default().to_vec();
            if last.is_empty() || last == b"." || last == b".." {
                return self.canonical(&joined);
            }
            p = self.canonical(joined.get(..cut).unwrap_or_default())?;
            p.push(b'/');
            p.extend_from_slice(&last);
        }
        Err(Errno::ELOOP.negated())
    }
}
