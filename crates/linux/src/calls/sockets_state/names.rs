#![forbid(unsafe_code)]

use super::*;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rename {
    Move,
    Exchange,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Usage {
    Bind,
    Listen,
}

impl Global {
    fn tidy(&mut self) {
        self.names.retain(|(_, s)| s.strong_count() != 0);
        self.ports.retain(|s| s.upgrade().is_some_and(|socket| socket.port() != 0));
    }
    // The socket bound to the file with this inode number, while it lives.
    pub(crate) fn at_inode(&self, ino: u64) -> Option<Rc<Sock>> {
        self.paths.iter().find(|(i, _, _)| *i == ino).and_then(|(_, _, s)| s.upgrade())
    }
    // Whether the file with this inode number is the name of a socket, one that is closed included: the file stays a socket until it is removed.
    pub(crate) fn names(&self, ino: u64) -> bool {
        self.paths.iter().any(|(i, _, _)| *i == ino)
    }
    pub(crate) fn has_paths(&self) -> bool {
        !self.paths.is_empty()
    }
    // Records the name the caller made, whose cost (NAME_COST) the caller charged.
    pub(crate) fn add_path(&mut self, (ino, path): (u64, Vec<u8>), s: &Rc<Sock>, state: &HostState) {
        // A number that is here already was a file the host removed without the layer.
        self.forget_inode(ino, state);
        self.paths.push((ino, path, Rc::downgrade(s)));
    }
    // What a name costs: the entry and the path it keeps.
    pub(crate) fn name_cost(path: &[u8]) -> u64 {
        NAME_COST.saturating_add(byte_count(path.len()))
    }
    // Whether every name still is the file it was: `number_at` answers the inode number the host reports for a path, if it reports one. After a restore
    // a name whose path holds another file (or none) would make that file a socket to the guest, so the caller stops the run instead.
    pub(crate) fn all_named_files_stand(&self, number_at: impl Fn(&[u8]) -> Option<u64>) -> bool {
        self.paths.iter().all(|(ino, path, _)| number_at(path) == Some(*ino))
    }
    // The path the names of sockets take when from is renamed to to (a file, or a directory with what it holds): what the cost of the longer paths is more than
    // the cost of the shorter ones. exchange swaps the two instead. The paths are only what a restore looks the files up by.
    fn moved_path(path: &[u8], from: &[u8], to: &[u8], operation: Rename) -> Option<Vec<u8>> {
        place::moved_path(path, from, to).or_else(|| (operation == Rename::Exchange).then(|| place::moved_path(path, to, from)).flatten())
    }
    // Whether a path that names a socket answers to.
    pub(crate) fn any_path(&self, to: impl Fn(&[u8]) -> bool) -> bool {
        self.paths.iter().any(|(_, path, _)| to(path))
    }
    #[expect(clippy::fn_params_excessive_bools, reason = "the rename dispatcher supplies its exchange flag")]
    pub(crate) fn moved_cost(&self, from: &[u8], to: &[u8], exchange: bool) -> u64 {
        self.growth(from, to, if exchange { Rename::Exchange } else { Rename::Move })
    }
    fn growth(&self, from: &[u8], to: &[u8], operation: Rename) -> u64 {
        self.paths
            .iter()
            .filter_map(|(_, path, _)| {
                Self::moved_path(path, from, to, operation).map(|m| byte_count(m.len()).saturating_sub(byte_count(path.len())))
            })
            .fold(0u64, u64::saturating_add)
    }
    #[expect(
        clippy::too_many_arguments,
        clippy::fn_params_excessive_bools,
        reason = "the rename dispatcher supplies paths and its exchange flag separately"
    )]
    pub(crate) fn moved(&mut self, from: &[u8], to: &[u8], exchange: bool, state: &HostState) {
        state.release(self.rename(from, to, if exchange { Rename::Exchange } else { Rename::Move }))
    }
    fn rename(&mut self, from: &[u8], to: &[u8], operation: Rename) -> u64 {
        let mut freed = 0u64;
        for (_, path, _) in self.paths.iter_mut() {
            if let Some(moved) = Self::moved_path(path, from, to, operation) {
                freed = freed.saturating_add(byte_count(path.len()).saturating_sub(byte_count(moved.len())));
                *path = moved;
            }
        }
        freed
    }
    // A second name of the file of a socket (link), whose cost (name_cost) the caller charged: kept beside the first, so that a restore finds the
    // file by a name that is left when the first is removed. False when the number names no socket.
    pub(crate) fn add_link(&mut self, ino: u64, path: Vec<u8>) -> bool {
        let Some(s) = self.paths.iter().find(|(i, _, _)| *i == ino).map(|(_, _, s)| s.clone()) else { return false };
        self.paths.push((ino, path, s));
        true
    }
    // One name of the file with this inode number is removed and others are left (unlink of a file with links): its entry goes when another
    // entry keeps the socket's name. Without one the entry stays, as the one way the layer still finds the socket.
    pub(crate) fn forget_path(&mut self, ino: u64, path: &[u8], state: &HostState) {
        if self.paths.iter().filter(|(i, _, _)| *i == ino).count() < 2 {
            return;
        }
        if let Some(at) = self.paths.iter().position(|(i, p, _)| *i == ino && p == path) {
            let (_, gone, _) = self.paths.remove(at);
            state.release(Self::name_cost(&gone));
        }
    }
    // The file with this inode number is removed: it names no socket any more, and its number may come back for another file.
    pub(crate) fn forget_inode(&mut self, ino: u64, state: &HostState) {
        let mut freed = 0u64;
        self.paths.retain(|(i, path, _)| {
            if *i == ino {
                freed = freed.saturating_add(Self::name_cost(path));
            }
            *i != ino
        });
        state.release(freed);
    }
    pub(crate) fn at_name(&self, name: &[u8], kind: u8) -> Option<Rc<Sock>> {
        self.names.iter().filter(|(n, _)| n == name).filter_map(|(_, s)| s.upgrade()).find(|s| s.kind == kind)
    }
    // Gives the socket an abstract name of five hexadecimal digits that no socket has, as a kernel does for a socket with SO_PASSCRED that
    // connects without a name.
    pub(crate) fn autobind(&mut self, s: &Rc<Sock>) {
        let name = loop {
            self.chosen = (self.chosen.wrapping_add(1)) & 0xfffff;
            let name = format!("{:05x}", self.chosen).into_bytes();
            if self.at_name(&name, s.kind).is_none() {
                break name;
            }
        };
        self.add_name(name.clone(), s);
        s.with(|st| st.local = Addr::Abstract(name));
    }
    pub(crate) fn add_name(&mut self, name: Vec<u8>, s: &Rc<Sock>) {
        self.tidy();
        self.names.push((name, Rc::downgrade(s)));
    }
    // The listener a connection to the address of an internet family reaches: one bound to that address, else one bound to a wildcard address
    // that covers it.
    fn listener_at(&self, at: &Addr) -> Option<Rc<Sock>> {
        let Addr::Inet(ip, port) = at else { return None };
        let listeners = || self.ports.iter().filter_map(|s| s.upgrade()).filter(|s| s.listening() && s.port() == *port);
        let bound = |s: &Rc<Sock>| s.view(|st| (st.local.parts(s.family).0, st.stack()));
        listeners().find(|s| bound(s).0 == *ip).or_else(|| {
            listeners().find(|s| {
                let (own, only) = bound(s);
                (own == ANY4 || own == ANY6) && overlap(&own, only, ip, Stack::Dual)
            })
        })
    }
    // Whether another socket holds the port for an address that overlaps: one that listens always does, one that does not only unless both
    // sockets have SO_REUSEADDR. listens asks only for the sockets that listen, which is what stands in the way of a listen.
    fn in_use(&self, me: &Rc<Sock>, Inet { ip, port }: Inet, usage: Usage) -> bool {
        let (reuse, only) = me.view(|st| (st.reuseaddr, st.stack()));
        self.ports.iter().filter_map(|s| s.upgrade()).filter(|s| !Rc::ptr_eq(s, me) && s.port() == port).any(|s| {
            let (other, other_only, other_reuse) = s.view(|st| (st.local.parts(s.family).0, st.stack(), st.reuseaddr));
            overlap(&ip, only, &other, other_only) && (s.listening() || (usage == Usage::Bind && !(reuse && other_reuse)))
        })
    }
    // A port no socket has, the next after the one chosen last.
    fn free_port(&mut self) -> Option<u16> {
        let used: Vec<u16> = self.ports.iter().filter_map(|s| s.upgrade()).map(|s| s.port()).collect();
        let port = armuser_linux_logic::sockets::address::free_port(self.last_port, |p| used.contains(&p))?;
        self.last_port = port;
        Some(port)
    }
    // Gives the socket the address, with a port the layer chooses when it is 0. Err is the errno.
    pub(crate) fn bind_inet(&mut self, s: &Rc<Sock>, Inet { ip, port }: Inet) -> Result<(), Errno> {
        self.tidy();
        let port = match port {
            0 => self.free_port().ok_or(Errno::EADDRINUSE)?,
            port if self.in_use(s, Inet { ip, port }, Usage::Bind) => return Err(Errno::EADDRINUSE),
            port => port,
        };
        s.with(|st| st.local = Addr::Inet(ip, port));
        self.ports.push(Rc::downgrade(s));
        Ok(())
    }
    // Whether a listener stands in the way of this socket's listen: two sockets with SO_REUSEADDR can share a port until one of them listens.
    pub(crate) fn listen_clash(&self, s: &Rc<Sock>) -> bool {
        let (ip, port) = s.view(|st| st.local.parts(s.family));
        self.in_use(s, Inet { ip, port }, Usage::Listen)
    }
}

// What connect found for a socket of an internet family.
pub(crate) enum Connect {
    Done,
    Refused,
    // The queue of the listener is full.
    Full,
    Fail(Errno),
}

impl Global {
    // Connects the socket to the address `to`, which is of the run. A nonblocking call leaves a connect that finds no room in progress (Phase::Connecting),
    // for the listener to make, with the cost of the other side already charged by the caller.
    pub(crate) fn connect_inet(&mut self, s: &Rc<Sock>, Inet { ip, port }: Inet, mode: Mode) -> Connect {
        // The wildcard address means this machine: the loopback address of its family.
        let ip = match ip {
            ANY4 => LOOPBACK4,
            ANY6 => LOOPBACK6,
            ip => ip,
        };
        let at = Addr::Inet(ip, port);
        self.tidy();
        let Some(listener) = self.listener_at(&at) else { return Connect::Refused };
        // The client's own name: the port it was bound to or one chosen now, at the loopback address of the family it connects to unless it was
        // bound to an address of its own.
        let home = if is_v4(&ip) { LOOPBACK4 } else { LOOPBACK6 };
        let (own, own_port) = s.view(|st| st.local.parts(s.family));
        let from_ip = if own == ANY4 || own == ANY6 { home } else { own };
        if own_port == 0 {
            let Some(chosen) = self.free_port() else { return Connect::Fail(Errno::EADDRNOTAVAIL) };
            s.with(|st| st.local = Addr::Inet(from_ip, chosen));
            self.ports.push(Rc::downgrade(s));
        } else {
            s.with(|st| st.local = Addr::Inet(from_ip, own_port));
        }
        if !listener.has_room() {
            if mode == Mode::Nonblocking {
                s.with(|st| {
                    st.phase = Phase::Connecting(at);
                    st.prepaid = true;
                });
                listener.with(|l| {
                    if let Phase::Listening { knocking, .. } = &mut l.phase {
                        knocking.retain(|k| k.strong_count() != 0);
                        knocking.push_back(Rc::downgrade(s));
                    }
                });
            }
            return Connect::Full;
        }
        let from = s.view(|st| st.local.clone());
        Sock::establish(s, &listener, at, from);
        Connect::Done
    }
}

// Connects a socket of the local family to a listener of it. False when the queue of the listener is full.
pub(crate) fn connect_local(client: &Rc<Sock>, listener: &Rc<Sock>) -> bool {
    if !listener.has_room() {
        return false;
    }
    let (at, from) = (listener.view(|l| l.local.clone()), client.view(|c| c.local.clone()));
    Sock::establish(client, listener, at, from);
    true
}

// A socket of the local family that is connected takes a name: a peer that is connected back to it shows it from then on.
pub(crate) fn renamed(s: &Rc<Sock>) {
    let (name, peer) = s.view(|st| (st.local.clone(), st.peer.upgrade()));
    if let Some(peer) = peer {
        peer.with(|st| {
            if st.peer.upgrade().is_some_and(|back| Rc::ptr_eq(&back, s)) {
                st.remote = name;
            }
        });
    }
}
