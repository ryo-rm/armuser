#![forbid(unsafe_code)]

use super::identity_state;
use super::packets_state::Packet;
use super::sockets_state::{Addr, Cred, Sock};
use crate::host::HostState;
use crate::{File, Proc};
use alloc::collections::BTreeMap;
use alloc::rc::{Rc, Weak};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::sockets::control::reach;
use core::cell::{Cell, RefCell};

mod ancillary;
pub(super) use ancillary::Install;
#[cfg(all(test, feature = "aarch32"))]
pub(crate) use ancillary::Scan;

const CONTROL_MAX: u64 = 131072;
const IN_FLIGHT_COST: u64 = 64;
const NOBODY: Cred = Cred { pid: 0, uid: 65534, gid: 65534 };
#[derive(Default)]
pub(crate) struct Flight {
    // How many descriptors each real user has sent that are still in flight.
    count: RefCell<BTreeMap<u32, u64>>,
    // A descriptor was closed or left a queue since the last sweep, so a socket may have become unreachable.
    loose: Cell<bool>,
    // The sockets that are or were in flight: the only files that can hold each other.
    sockets: RefCell<Vec<Weak<File>>>,
    // The descriptors being dropped, one at a time: a socket that holds a socket that holds a socket must not recurse.
    dropping: Cell<Vec<PassedFile>>,
    releasing: Cell<bool>,
}

impl Flight {
    pub(crate) fn loosen(&self) {
        self.loose.set(true);
    }
}

pub(crate) struct PassedFile {
    file: Rc<File>,
    // Only queued files count against the real user's limit.
    user: Option<u32>,
}

impl PassedFile {
    pub(crate) fn file(&self) -> &Rc<File> {
        &self.file
    }
}

impl Drop for PassedFile {
    fn drop(&mut self) {
        let state = self.file.host.state();
        state.flight.loosen();
        state.release(IN_FLIGHT_COST);
        let Some(user) = self.user else { return };
        if let Ok(mut count) = state.flight.count.try_borrow_mut() {
            if let Some(n) = count.get_mut(&user) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    count.remove(&user);
                }
            }
        }
    }
}

// Drops descriptors in flight. Not to be called while the state of a socket is borrowed: the close of a file changes its peer.
pub(crate) fn release(state: &HostState, files: Vec<PassedFile>) {
    if files.is_empty() {
        return;
    }
    let flight = &state.flight;
    let mut pending = flight.dropping.take();
    pending.extend(files);
    flight.dropping.set(pending);
    if flight.releasing.replace(true) {
        return;
    }
    loop {
        // Dropping a file can close another socket. Return the list before that drop.
        let mut pending = flight.dropping.take();
        let next = pending.pop();
        flight.dropping.set(pending);
        if next.is_none() {
            break;
        }
    }
    flight.releasing.set(false);
}

mod queue;
pub(crate) use queue::Queue;
pub(super) use queue::{Credentials, Fragment};

#[derive(Default)]
pub(crate) struct Attachment {
    pub files: Vec<PassedFile>,
    pub cred: Option<Cred>,
}

pub(crate) struct PendingSend {
    pub sender: Rc<File>,
    pub with: Attachment,
}

impl Drop for PendingSend {
    fn drop(&mut self) {
        // A closed sender can be the last root of a cycle of queued files.
        self.sender.host.state().flight.loosen();
    }
}

// What a receive got beside its bytes: the files, and the sender's credentials when the socket asks for them (SO_PASSCRED).
#[derive(Default)]
pub(crate) struct Delivery {
    pub files: Vec<Rc<File>>,
    pub cred: Option<Cred>,
    // Of a message: the address it came from, and whether it was longer than the room for it.
    pub from: Option<Addr>,
    pub cut: bool,
    pub control: Vec<(i32, i32, Vec<u8>)>,
}

impl Sock {
    // The files in the queue of the socket, and in the queues of the connections its listener has not handed out.
    fn queued_files(&self) -> Vec<Rc<File>> {
        let mut files: Vec<Rc<File>> = self.view(|st| st.rx.files().cloned().collect());
        for waiting in self.waiting() {
            files.extend(waiting.view(|st| st.rx.files().cloned().collect::<Vec<_>>()));
        }
        files
    }
    // Empties those queues: nothing can read them any more.
    fn purge(&self, state: &HostState) -> Vec<PassedFile> {
        let mut files = Vec::new();
        let drop_queue = |s: &Sock, files: &mut Vec<PassedFile>| {
            let (held, mut taken) = s.with(|st| (st.rx.cost(), st.rx.clear()));
            state.release(held);
            files.append(&mut taken);
        };
        drop_queue(self, &mut files);
        for waiting in self.waiting() {
            drop_queue(&waiting, &mut files);
        }
        files
    }
}

// A descriptor table or a blocked send keeps its sockets and their queued files reachable.
#[derive(Default)]
struct Graph {
    nodes: Vec<Rc<File>>,
    index: BTreeMap<*const File, usize>,
    held: Vec<bool>,
}

enum Owner {
    Root,
    Queue,
}

impl Graph {
    fn add(&mut self, file: &Rc<File>, owner: Owner) {
        if file.socket().is_none() {
            return;
        }
        let at = *self.index.entry(Rc::as_ptr(file)).or_insert_with(|| {
            let n = self.nodes.len();
            self.nodes.push(file.clone());
            self.held.push(false);
            n
        });
        if let Some(mark) = self.held.get_mut(at) {
            *mark |= matches!(owner, Owner::Root)
        }
    }

    fn collect(self, state: &HostState) {
        let Self { nodes, index, mut held } = self;
        let mut edges = Vec::new();
        for (from, file) in nodes.iter().enumerate() {
            let Some(s) = file.socket() else { continue };
            edges.extend(s.queued_files().iter().filter_map(|q| index.get(&Rc::as_ptr(q))).map(|&to| (from, to)));
        }
        reach(&mut held, &edges);
        let mut dropped = Vec::new();
        for (file, _) in nodes.iter().zip(&held).filter(|(_, keep)| !**keep) {
            if let Some(s) = file.socket() {
                dropped.extend(s.purge(state))
            }
        }
        let flying = edges.iter().filter(|(from, _)| held.get(*from) == Some(&true)).filter_map(|&(_, to)| nodes.get(to));
        let flying: BTreeMap<*const File, &Rc<File>> = flying.map(|f| (Rc::as_ptr(f), f)).collect();
        if let Ok(mut sockets) = state.flight.sockets.try_borrow_mut() {
            *sockets = flying.values().map(|f| Rc::downgrade(f)).collect()
        }
        release(state, dropped);
    }
}

fn socket_graph<'a>(procs: impl Iterator<Item = &'a Proc>, sockets: &[Weak<File>]) -> Graph {
    let mut graph = Graph::default();
    for p in procs.flat_map(|p| core::iter::once(p).chain(p.lent.as_deref())) {
        for f in p.fds.iter().filter_map(|d| d.file.as_ref()) {
            graph.add(f, Owner::Root)
        }
        for send in p.each_thread().filter_map(|t| t.send.as_ref()) {
            graph.add(&send.sender, Owner::Root);
            for file in &send.with.files {
                graph.add(file.file(), Owner::Root);
            }
        }
    }
    for f in sockets.iter().filter_map(Weak::upgrade) {
        graph.add(&f, Owner::Queue)
    }
    graph
}

impl Proc {
    // Include descriptors in transit even after the sender closed its last copy.
    pub(super) fn socket_files(&self) -> Result<Vec<Rc<File>>, Errno> {
        let sockets = self.h.state().flight.sockets.try_borrow().map_err(|_| Errno::EIO)?;
        Ok(socket_graph(self.processes(), &sockets).nodes)
    }
}

pub(crate) fn sweep(procs: &[Box<Proc>], state: &HostState) {
    let flight = &state.flight;
    if !flight.loose.get() {
        return;
    }
    let Ok(sockets) = flight.sockets.try_borrow() else { return };
    flight.loose.set(false);
    if sockets.is_empty() {
        return;
    }
    let graph = socket_graph(procs.iter().map(Box::as_ref), &sockets);
    drop(sockets);
    graph.collect(state)
}

pub(crate) fn abandon(state: &HostState) {
    let Ok(mut table) = state.flight.sockets.try_borrow_mut() else { return };
    let sockets = core::mem::take(&mut *table);
    drop(table);
    for f in sockets.iter().filter_map(Weak::upgrade) {
        if let Some(s) = f.socket() {
            release(state, s.purge(state))
        }
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;
    use armuser_linux_logic::sockets::control::{Control, Item, Policy, Width};

    // Any control buffer of up to 48 bytes, both word sizes: the walk ends, reads nothing outside (Kani checks every index), and never hands out
    // more descriptors than the limit.
    #[kani::proof]
    #[kani::unwind(6)]
    fn control_messages() {
        let raw: [u8; 48] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= raw.len());
        let width = if kani::any() { Width::Four } else { Width::Eight };
        let most: usize = kani::any();
        kani::assume(most <= 4);
        let policy = if kani::any() { Policy::Local } else { Policy::Internet };
        let scan = Control::new(&raw[..len], width, policy).limit(most);
        let (mut items, mut fds) = (0, 0);
        let mut refused = false;
        for item in scan {
            items += 1;
            match item {
                Ok(Item::Rights(data)) => {
                    assert!(data.len() % 4 == 0);
                    fds += data.len() / 4;
                }
                Ok(_) => {}
                Err(e) => {
                    assert!(e == Errno::EINVAL);
                    refused = true;
                }
            }
        }
        // Each item takes at least a header.
        assert!(items <= 48 / 12);
        assert!(fds <= most);
        kani::cover!(fds == 4);
        kani::cover!(refused);
        kani::cover!(items == 4);
    }

    // 4 nodes and 6 edges of any shape: a node is marked exactly when a path leads to it from a held one.
    #[kani::proof]
    #[kani::unwind(8)]
    fn sweep_marks_the_reachable() {
        const N: usize = 4;
        let held: [bool; N] = kani::any();
        let mut edges = [(0usize, 0usize); 6];
        for e in &mut edges {
            *e = (usize::from(kani::any::<u8>()) % N, usize::from(kani::any::<u8>()) % N);
        }
        // Paths by their length: after N rounds every simple path is counted.
        let mut path = [[false; N]; N];
        let mut i = 0;
        while i < N {
            path[i][i] = true;
            i += 1;
        }
        for &(a, b) in &edges {
            path[a][b] = true;
        }
        for via in 0..N {
            for a in 0..N {
                for b in 0..N {
                    path[a][b] |= path[a][via] && path[via][b];
                }
            }
        }
        let mut marked = held;
        reach(&mut marked, &edges);
        let mut to = 0;
        while to < N {
            let expected = (held[0] && path[0][to]) || (held[1] && path[1][to]) || (held[2] && path[2][to]) || (held[3] && path[3][to]);
            assert!(marked[to] == expected);
            to += 1;
        }
        kani::cover!(!marked[3] && edges[0] == (3, 3));
        kani::cover!(marked[3] && !held[3]);
    }
}
