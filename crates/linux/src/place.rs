#![forbid(unsafe_code)]
//! The names the layer keeps for the working directories and the open files of the host, rewritten at each rename and removal the run makes, so
//! that a descriptor or a working directory names its file, and not whatever has the old name. A change from outside the run is not seen.
use alloc::rc::{Rc, Weak};
use core::cell::{Cell, RefCell};

use crate::host::Host;
use crate::syscall::PATH_MAX;
use armuser_linux_logic::io::byte_count;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum State {
    // The path names the file.
    Named,
    // The name is gone. The path is the last one, and its parent is where ".." leads.
    Removed,
    // Neither the file nor its parent has a name (or the path would reach PATH_MAX).
    Unnamed,
}

// Whether path is dir or lies below it: a whole component, "/a" is not above "/ab".
fn within(path: &[u8], dir: &[u8]) -> bool {
    path.starts_with(dir) && (path.len() == dir.len() || path.get(dir.len()) == Some(&b'/'))
}

// The path that a path at or below from takes when from is renamed to to; None for any other.
pub(crate) fn moved_path(path: &[u8], from: &[u8], to: &[u8]) -> Option<Vec<u8>> {
    within(path, from).then(|| [to, path.get(from.len()..).unwrap_or_default()].concat())
}

// What a name is after from (another name than to) was renamed to to: None when it stays as it is.
fn after_rename(path: &[u8], state: State, from: &[u8], to: &[u8]) -> Option<(State, Vec<u8>)> {
    match state {
        State::Unnamed => None,
        // The file that had the target name is replaced; what was removed from a replaced directory loses its parent.
        State::Named if path == to => Some((State::Removed, path.to_vec())),
        State::Removed if path != to && within(path, to) => Some((State::Unnamed, path.to_vec())),
        // A name removed earlier is not the file that moves now; one removed from below it goes along.
        State::Removed if path == from => None,
        State::Named | State::Removed => {
            moved_path(path, from, to).map(|moved| if byte_count(moved.len()) >= PATH_MAX { (State::Unnamed, Vec::new()) } else { (state, moved) })
        }
    }
}

// What the state of a name is after the entry at `at` was removed.
fn after_removal(path: &[u8], state: State, at: &[u8]) -> State {
    match state {
        State::Named if path == at => State::Removed,
        State::Removed if path != at && within(path, at) => State::Unnamed,
        State::Named | State::Removed | State::Unnamed => state,
    }
}

pub(crate) struct Place {
    host: Host,
    path: RefCell<Vec<u8>>,
    state: Cell<State>,
    moves: Cell<u32>, // counts the renames that took the file elsewhere
    // The path has no symbolic link in it, so that a renamed directory is a prefix of it. A path as the walk of an open left it is made so
    // before the first rename or removal (Proc::settle).
    settled: Cell<bool>,
    pub entry: bool,  // the name of a symbolic link itself: its last component is not followed
    given: usize,     // the length of the path when the place was made, which whoever made it charged
    grown: Cell<u64>, // the bytes charged since, for a longer path
}

impl Place {
    #[expect(clippy::fn_params_excessive_bools, reason = "descriptor, cwd and restore callers supply the two path properties")]
    pub fn new(host: Host, path: Vec<u8>, settled: bool, entry: bool) -> Rc<Place> {
        Self::register(Place {
            host,
            given: path.len(),
            path: RefCell::new(path),
            state: Cell::new(State::Named),
            moves: Cell::new(0),
            settled: Cell::new(settled),
            entry,
            grown: Cell::new(0),
        })
    }

    fn register(self) -> Rc<Self> {
        let place = Rc::new(self);
        place.host.state().places.borrow_mut().add(&place);
        place
    }
    pub fn path(&self) -> Vec<u8> {
        self.path.borrow().clone()
    }
    pub fn state(&self) -> State {
        self.state.get()
    }
    // The path as the host and the guest name the file now: None once the name is gone.
    pub fn named(&self) -> Option<Vec<u8>> {
        (self.state() == State::Named).then(|| self.path())
    }
    // What a link to the file reads as, as a kernel prints it.
    pub fn link_text(&self) -> Vec<u8> {
        match self.state() {
            State::Named => self.path(),
            State::Removed | State::Unnamed => [self.path().as_slice(), b" (deleted)"].concat(),
        }
    }
    pub fn moves(&self) -> u32 {
        self.moves.get()
    }
    pub fn settled(&self) -> bool {
        self.settled.get()
    }
    // The path without the links the given one went through: the same file.
    pub fn settle(&self, real: Vec<u8>) {
        *self.path.borrow_mut() = real;
        self.settled.set(true);
    }
    // The host says the path names another file.
    pub fn lose(&self) {
        self.state.set(State::Unnamed);
    }
    // The bytes that a rename of from to to makes the path need beyond those charged.
    pub fn growth(&self, from: &[u8], to: &[u8]) -> u64 {
        match after_rename(&self.path.borrow(), self.state(), from, to) {
            Some((_, path)) => byte_count(path.len().saturating_sub(self.given)).saturating_sub(self.grown.get()),
            None => 0,
        }
    }
    // The host renamed from to to (two files). The caller charged growth(from, to).
    pub fn renamed(&self, from: &[u8], to: &[u8]) {
        let Some((state, path)) = after_rename(&self.path.borrow(), self.state(), from, to) else { return };
        let need = byte_count(path.len().saturating_sub(self.given));
        self.host.state().release(self.grown.get().saturating_sub(need));
        self.grown.set(need);
        if *self.path.borrow() != path {
            self.moves.set(self.moves.get().wrapping_add(1));
        }
        *self.path.borrow_mut() = path;
        self.state.set(state);
    }
    pub fn removed(&self, at: &[u8]) {
        self.state.set(after_removal(&self.path.borrow(), self.state(), at));
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.host.state().release(self.grown.get());
    }
}

// Every place of the run that is still held.
#[derive(Default)]
pub(crate) struct Places {
    all: Vec<Weak<Place>>,
    tasks: alloc::collections::BTreeMap<i64, Vec<Weak<Place>>>,
}

impl Places {
    fn add(&mut self, place: &Rc<Place>) {
        // The entries of places that are gone are dropped before the list would grow.
        if self.all.len() == self.all.capacity() {
            self.all.retain(|p| p.strong_count() != 0);
            self.tasks.retain(|_, names| {
                names.retain(|p| p.strong_count() != 0);
                !names.is_empty()
            });
        }
        self.all.push(Rc::downgrade(place));
    }
    // An open /proc directory or file belongs to the original task even after its number is reused.
    pub fn track_task(&mut self, place: &Rc<Place>, id: i64) {
        if id != 0 {
            self.tasks.entry(id).or_default().push(Rc::downgrade(place));
        }
    }
    pub fn reuse_task(&mut self, id: i64) {
        if let Some(names) = self.tasks.remove(&id) {
            for place in names.iter().filter_map(Weak::upgrade) {
                place.lose();
            }
        }
    }
    pub fn live(&self) -> Vec<Rc<Place>> {
        self.all.iter().filter_map(Weak::upgrade).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [&[u8]; 3] = [b"a", b"ab", b"b"];
    const DEPTH: usize = 3;

    // The reference: directories as nodes with parent links, as a kernel's entries. A removed one keeps its parent and its name.
    #[derive(Clone)]
    struct Node {
        parent: usize,
        name: &'static [u8],
        linked: bool,
    }
    // A directory with the place the layer keeps for it.
    #[derive(Clone)]
    struct Tracked {
        node: Node,
        state: State,
        path: Vec<u8>,
    }
    type Tree = Vec<Tracked>; // the first is the root

    fn path_of(t: &Tree, i: usize) -> Vec<u8> {
        if i == 0 {
            return Vec::new();
        }
        [path_of(t, t[i].node.parent).as_slice(), b"/", t[i].node.name].concat()
    }
    fn ancestors_linked(t: &Tree, i: usize) -> bool {
        i == 0 || t[i].node.linked && ancestors_linked(t, t[i].node.parent)
    }
    fn expected(t: &Tree, i: usize) -> State {
        match (t[i].node.linked, ancestors_linked(t, t[i].node.parent)) {
            (true, true) => State::Named,
            (false, true) => State::Removed,
            _ => State::Unnamed,
        }
    }
    fn below_node(t: &Tree, i: usize, top: usize) -> bool {
        i == top || i != 0 && below_node(t, t[i].node.parent, top)
    }
    fn height(t: &Tree, i: usize) -> usize {
        (1..t.len()).filter(|&c| t[c].node.linked && t[c].node.parent == i).map(|c| height(t, c).saturating_add(1)).max().unwrap_or(0)
    }
    fn child(t: &Tree, parent: usize, name: &[u8]) -> Option<usize> {
        (1..t.len()).find(|&c| t[c].node.linked && t[c].node.parent == parent && t[c].node.name == name)
    }

    fn mkdir(t: &Tree, parent: usize, name: &'static [u8]) -> Option<Tree> {
        if !ancestors_linked(t, parent) || child(t, parent, name).is_some() || path_of(t, parent).iter().filter(|&&c| c == b'/').count() >= DEPTH {
            return None;
        }
        let mut next = t.clone();
        let path = [path_of(t, parent).as_slice(), b"/", name].concat();
        next.push(Tracked { node: Node { parent, name, linked: true }, state: State::Named, path });
        Some(next)
    }
    fn rmdir(t: &Tree, i: usize) -> Option<Tree> {
        if !ancestors_linked(t, i) || height(t, i) != 0 {
            return None;
        }
        let at = path_of(t, i);
        let mut next = t.clone();
        next[i].node.linked = false;
        for p in &mut next {
            p.state = after_removal(&p.path, p.state, &at);
        }
        Some(next)
    }
    fn rename(t: &Tree, i: usize, parent: usize, name: &'static [u8]) -> Option<Tree> {
        let target = child(t, parent, name);
        let deep = path_of(t, parent).iter().filter(|&&c| c == b'/').count().saturating_add(1).saturating_add(height(t, i)) > DEPTH;
        if !ancestors_linked(t, i) || !ancestors_linked(t, parent) || below_node(t, parent, i) || deep {
            return None;
        }
        if target == Some(i) || target.is_some_and(|x| height(t, x) != 0 || below_node(t, i, x)) {
            return None;
        }
        let (from, to) = (path_of(t, i), [path_of(t, parent).as_slice(), b"/", name].concat());
        let mut next = t.clone();
        if let Some(x) = target {
            next[x].node.linked = false;
        }
        (next[i].node.parent, next[i].node.name) = (parent, name);
        for p in &mut next {
            if let Some((state, path)) = after_rename(&p.path, p.state, &from, &to) {
                (p.state, p.path) = (state, path);
            }
        }
        Some(next)
    }

    fn steps(t: &Tree) -> Vec<Tree> {
        let dirs = 0..t.len();
        let made = dirs.clone().flat_map(|p| NAMES.iter().filter_map(move |n| mkdir(t, p, n)));
        let removed = dirs.clone().skip(1).filter_map(|i| rmdir(t, i));
        let moved = dirs.clone().skip(1).flat_map(|i| (0..t.len()).flat_map(move |p| NAMES.iter().filter_map(move |n| rename(t, i, p, n))));
        made.chain(removed).chain(moved).collect()
    }
    fn check(t: &Tree, left: u32) {
        for i in 1..t.len() {
            assert_eq!(t[i].state, expected(t, i), "{:?}", t.iter().map(|p| (&p.path, p.state)).collect::<Vec<_>>());
            if t[i].state != State::Unnamed {
                assert_eq!(t[i].path, path_of(t, i));
            }
        }
        if left > 0 {
            for next in steps(t) {
                check(&next, left.saturating_sub(1));
            }
        }
    }

    #[test]
    fn every_sequence_of_three_operations_keeps_each_name_of_the_reference_tree() {
        let root = vec![Tracked { node: Node { parent: 0, name: b"", linked: true }, state: State::Named, path: Vec::new() }];
        check(&root, 3);
        // A tree with a directory below another and a name that is the prefix of a second.
        let grown = [(0, &b"a"[..]), (1, b"a"), (0, b"ab"), (0, b"b")].iter().fold(root, |t, &(p, n)| mkdir(&t, p, n).unwrap_or(t));
        assert_eq!(grown.len(), 5);
        check(&grown, 3);
    }

    #[test]
    fn a_path_that_would_reach_path_max_loses_its_name() {
        let long = vec![b'x'; usize::try_from(PATH_MAX).unwrap().saturating_sub(3)];
        let to = [&b"/"[..], &long].concat();
        assert_eq!(after_rename(b"/a/b", State::Named, b"/a", &to), Some((State::Unnamed, Vec::new())));
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    // For all paths of up to 8 bytes: a name moves only when it is the renamed one or lies below it at a component, and takes the new prefix
    // with its own rest.
    #[kani::proof]
    #[kani::unwind(10)]
    fn a_moved_name_is_the_new_prefix_and_its_own_rest() {
        let (p, f, t): ([u8; 8], [u8; 8], [u8; 8]) = (kani::any(), kani::any(), kani::any());
        let (pn, fn_, tn): (usize, usize, usize) = (kani::any(), kani::any(), kani::any());
        kani::assume(pn <= 8 && fn_ <= 8 && tn <= 8);
        let (path, from, to) = (p.get(..pn).unwrap_or_default(), f.get(..fn_).unwrap_or_default(), t.get(..tn).unwrap_or_default());
        match moved_path(path, from, to) {
            Some(moved) => {
                assert!(pn >= fn_ && path.get(..fn_) == Some(from) && (pn == fn_ || path.get(fn_) == Some(&b'/')));
                assert!(moved.len() == tn.saturating_add(pn.abs_diff(fn_)) && moved.get(..tn) == Some(to) && moved.get(tn..) == path.get(fn_..));
            }
            None => assert!(pn < fn_ || path.get(..fn_) != Some(from) || (pn > fn_ && path.get(fn_) != Some(&b'/'))),
        }
        kani::cover!(moved_path(path, from, to).is_some() && pn > fn_);
    }
}
