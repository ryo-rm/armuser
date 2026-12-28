// The state of the sockets: stream sockets of the local family and of the two internet families, and sequenced-packet sockets of the local family,
// where one process of the run listens and the processes of the same run connect (rows and handlers in sockets.rs). The shared code holds one Global and calls Kind for a descriptor (hooks.rs).
//
// A socket is the state of an open file (Special::Socket), shared by dup and fork. A connection is two sockets that name each other weakly; the bytes
// one writes go to the queue the other reads, which holds at most CAP bytes, each charged to the budget of hooks.rs while it waits. A connection that
// nobody accepted yet is a socket the queue of its listener owns. None of these holds a handle of the host, so a snapshot keeps every one of them.
//
// A connection outside the run is a socket with a stream of the host instead of a peer (State::stream; host.h, "Streams"): the layer keeps no byte of
// it but what a MSG_PEEK looked at, and its reads, writes and events are the host's. It is the one thing here a snapshot does not keep. The stream ends when the host reports a
// failure, and when a restore leaves it with a host that is gone: the socket is from then on a connection of the run whose peer reset it, and
// answers as one, so what a guest sees of a refusal and of a reset is the same inside and outside.
//
// The names. An abstract name and a port of the loopback addresses live in Global and go away with their socket. A path name is a file: bind creates
// an empty regular file through the host table (the table makes no socket files) and Global keeps its inode number, which is how connect finds the
// listener through any path that leads to the file. The layer shows the file as a socket to stat and refuses to open it, as a kernel does. A host
// that did not make the name (another run, or the host's own programs) sees an empty regular file, and a connect to it is refused, as a kernel
// refuses the path of a socket nobody listens at. A restore finds the name again if the file still has its inode number, which is what a file opened
// by its path needs too (File::handle).
//
// The addresses of the run are the loopback addresses and the wildcard address, which means them. Addr::outside is the one place that tells them
// from the addresses of the world: connect hands those to the host, and bind stops there by name.
use super::hooks::Kind;
use super::passing_state::{self, Attachment, Delivery, Queue};
use crate::events::{POLLIN, POLLOUT};
use crate::host::Host;
use crate::host::*;
use crate::place;
use crate::syscall::err;
use crate::thread::Wait;
use crate::{File, Proc};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::{Rc, Weak};

pub(crate) const AF_UNIX: u16 = 1;
pub(crate) const AF_INET: u16 = 2;
pub(crate) const AF_INET6: u16 = 10;
pub(crate) const SOCK_STREAM: u8 = 1;
pub(crate) const SOCK_DGRAM: u8 = 2;
pub(crate) const SOCK_SEQPACKET: u8 = 5;
const POLLERR: u16 = 8;
const POLLHUP: u16 = 16;
const POLLRDHUP: u16 = 0x2000;
const S_IFSOCK: u32 = 0o140000;
const SOCKFS_MAGIC: u64 = 0x534f_434b;
pub(crate) const EADDRINUSE: i32 = 98;
pub(crate) const EADDRNOTAVAIL: i32 = 99;
pub(crate) const ECONNRESET: i32 = 104;
pub(crate) const ENOBUFS: i32 = 105;
pub(crate) const EISCONN: i32 = 106;
pub(crate) const ENOTCONN: i32 = 107;
pub(crate) const ECONNREFUSED: i32 = 111;
const ETOOMANYREFS: i32 = 109;
pub(crate) const ECONNABORTED: i32 = 103;
pub(crate) const EALREADY: i32 = 114;
pub(crate) const EINPROGRESS: i32 = 115;
// The bytes a connection holds in one direction between the write and the read.
const CAP: usize = 65536;
// What a socket costs the budget while it exists, whatever it holds: its state and its name, which is at most a path of 108 bytes.
pub(crate) const SOCKET_COST: u64 = 512;
// What a path name costs the budget from bind until its file is removed, which may be long after its socket closed.
pub(crate) const NAME_COST: u64 = 64;
// The longest queue of connections a listener keeps (net.core.somaxconn of the pinned kernel): a longer backlog is cut to it.
pub(crate) const SOMAXCONN: u64 = 4096;
// The ports the layer chooses from, in order (net.ipv4.ip_local_port_range of the pinned kernel). A kernel chooses among them at random; the layer
// takes the next free one, so that two runs name the same ports.
const PORT_FIRST: u16 = 32768;
const PORT_LAST: u16 = 60999;
pub(crate) const LOOPBACK4: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 127, 0, 0, 1];
pub(crate) const LOOPBACK6: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
pub(crate) const ANY4: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0, 0, 0, 0];
pub(crate) const ANY6: [u8; 16] = [0; 16];

// The name of a socket. An address of the internet families is kept as 16 bytes, one of 4 bytes in the form ::ffff:a.b.c.d, so that a socket of either
// family can show the address of the other.
#[derive(Clone, PartialEq, Default)]
pub(crate) enum Addr {
    #[default]
    None,
    // The path as bind was given it, without the NUL: a relative one stays relative.
    Path(Vec<u8>),
    // The bytes after the leading NUL.
    Abstract(Vec<u8>),
    Inet([u8; 16], u16),
}

pub(crate) fn is_v4(ip: &[u8; 16]) -> bool {
    ip.get(..12) == ANY4.get(..12)
}

impl Addr {
    // The address of an internet family at the guest bytes raw, which hold a whole sockaddr of the family.
    pub(crate) fn inet(family: u16, raw: &[u8]) -> Option<Addr> {
        let port = u16::from_be_bytes([*raw.get(2)?, *raw.get(3)?]);
        let mut ip = ANY4;
        if family == AF_INET {
            ip.get_mut(12..)?.copy_from_slice(raw.get(4..8)?);
        } else {
            ip.copy_from_slice(raw.get(8..24)?);
        }
        Some(Addr::Inet(ip, port))
    }
    pub(crate) fn is_v4(&self) -> bool {
        matches!(self, Addr::Inet(ip, _) if is_v4(ip))
    }
    // Whether the address is a loopback address: one of the run that is not the wildcard address.
    pub(crate) fn is_loopback(&self) -> bool {
        matches!(self, Addr::Inet(ip, _) if *ip != ANY4 && *ip != ANY6) && !self.outside()
    }
    // The wildcard address of a family.
    pub(crate) fn any(family: u16) -> [u8; 16] {
        if family == AF_INET {
            ANY4
        } else {
            ANY6
        }
    }
    // Whether the address is outside the run: neither a loopback address (127.0.0.0/8, ::1) nor the wildcard address. A connect to such an address
    // is the host's to make, a bind to one stops by name, and nothing else in the layer asks.
    pub(crate) fn outside(&self) -> bool {
        match self {
            Addr::Inet(ip, _) if is_v4(ip) => !matches!(ip.get(12), Some(0 | 127)) || (ip.get(12) == Some(&0) && *ip != ANY4),
            Addr::Inet(ip, _) => *ip != LOOPBACK6 && *ip != ANY6,
            _ => false,
        }
    }
    // The sockaddr a socket of the family shows for the address.
    pub(crate) fn encode(&self, family: u16) -> Vec<u8> {
        let mut out = family.to_le_bytes().to_vec();
        match (self, family) {
            (Addr::Path(p), _) => {
                out.extend_from_slice(p);
                out.push(0);
            }
            (Addr::Abstract(n), _) => {
                out.push(0);
                out.extend_from_slice(n);
            }
            (Addr::None, AF_UNIX) => {}
            (_, AF_INET) => {
                let (ip, port) = self.parts(family);
                out.extend_from_slice(&port.to_be_bytes());
                out.extend_from_slice(ip.get(12..).unwrap_or_default());
                out.extend_from_slice(&[0; 8]);
            }
            _ => {
                let (ip, port) = self.parts(family);
                out.extend_from_slice(&port.to_be_bytes());
                out.extend_from_slice(&[0; 4]); // the flow label
                out.extend_from_slice(&ip);
                out.extend_from_slice(&[0; 4]); // the scope
            }
        }
        out
    }
    // The address and the port; a socket that has none shows the wildcard address of its family and the port 0.
    fn parts(&self, family: u16) -> ([u8; 16], u16) {
        match self {
            Addr::Inet(ip, port) => (*ip, *port),
            _ => (Addr::any(family), 0),
        }
    }
}

// Whether a socket bound to a (with IPV6_V6ONLY as a_only) and one bound to b would take the same connection.
pub(crate) fn overlap(a: &[u8; 16], a_only: bool, b: &[u8; 16], b_only: bool) -> bool {
    let covers = |wild: &[u8; 16], only: bool, other: &[u8; 16]| match *wild {
        ANY4 => is_v4(other),
        ANY6 => !is_v4(other) || !only,
        _ => false,
    };
    a == b || covers(a, a_only, b) || covers(b, b_only, a)
}

pub(crate) enum Phase {
    // Neither listening nor connected.
    Fresh,
    // The connections that were made and that accept has not taken, at most limit of them, and the sockets whose connect did not wait and found
    // the queue full: the listener makes their connections when an accept leaves room (Sock::admit).
    Listening { limit: usize, queue: VecDeque<Rc<Sock>>, knocking: VecDeque<Weak<Sock>> },
    // A connect that did not wait, in progress: the socket is among those the listener of the address will admit.
    Connecting(Addr),
    Connected,
}

// The process that made a socket listen or connect, as SO_PEERCRED tells the other side.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Cred {
    pub pid: u32,
    pub uid: u32,
    pub gid: u32,
}

// The process on the other end of a local stream the host serves, as SO_PEERCRED tells it: no process of this run, so the process id 0 and the
// overflow user and group a kernel shows for a process it cannot map. The same for every host (host.h, ARMU_HOST_STREAM_UNIX).
const HOST_PEER: Cred = Cred { pid: 0, uid: 65534, gid: 65534 };

pub(crate) struct State {
    pub phase: Phase,
    pub local: Addr,
    pub remote: Addr,
    pub(super) peer: Weak<Sock>,
    pub(super) rx: Queue,
    // SO_PASSCRED: the receives of the socket tell who sent what they take.
    pub passcred: bool,
    // The side of a connection that accept has not handed out: what is sent to it records its sender, whatever it will ask for.
    pub unaccepted: bool,
    // Each direction a shutdown of this socket or of its peer ended.
    pub(super) rd_shut: bool,
    pub(super) wr_shut: bool,
    pub(super) peer_rd_shut: bool,
    // The peer will send no more: it shut its writing down or closed. The reads end when the queue is empty.
    pub(super) fin: bool,
    // The peer is closed.
    pub(super) gone: bool,
    // The connection was reset, or refused: nothing more is read or written.
    pub(super) broken: bool,
    // A datagram socket of the local family that a connect or a socketpair gave a destination, which may have closed since.
    pub linked: bool,
    // The open file of the socket closed.
    pub closed: bool,
    // A connect that did not wait was refused: the socket is not connected, and reads as one that ended.
    pub refused: bool,
    // A connect that did not wait made the connection: the next connect says so with 0, the ones after it with EISCONN.
    pub told: bool,
    // The error SO_ERROR reports and clears, which a read or a write finds first.
    pub err: i32,
    // The cost of the other side is charged already, by the connect that is in progress.
    prepaid: bool,
    // The stream of the host that carries a connection outside the run, and the epoch of the host that made it (HostState::epoch). None for a
    // connection of the run, and again once the stream is over.
    stream: Option<(i32, u32)>,
    pub cred: Cred,
    pub peer_cred: Option<Cred>,
    // The options that are only kept, and inherited by the sockets a listener accepts.
    pub reuseaddr: bool,
    pub keepalive: bool,
    pub nodelay: bool,
    // TCP_CORK holds bytes back until it is cleared; the layer and its hosts never hold bytes back, so the option is only kept.
    pub cork: bool,
    pub keep: [i32; 3],   // TCP_KEEPIDLE, TCP_KEEPINTVL, TCP_KEEPCNT
    pub linger: [i32; 2], // l_onoff, l_linger: a close that lingers 0 seconds resets the connection
    pub v6only: bool,
    pub bufs: [i32; 2], // SO_SNDBUF and SO_RCVBUF, as the kernel reports them
    // TCP_FASTOPEN_CONNECT: the first send opens the connection (Proc::fast_open in sockets.rs).
    pub fastopen: bool,
    // The options that are only kept (options_state.rs): the level, the option and the value as the guest set it, and the other values of options that have more
    // than an int: the timeouts of a receive and a send in nanoseconds (None is none), the device the socket is bound to, and the congestion control of a stream.
    pub kept: Vec<(u16, u16, i32)>,
    pub timeouts: [Option<i64>; 2],
    pub device: Vec<u8>,
    pub congestion: Vec<u8>,
}

// The size of struct tcp_info of the pinned kernel (include/uapi/linux/tcp.h): what getsockopt TCP_INFO returns at most, a longer buffer included.
pub(crate) const TCP_INFO_SIZE: usize = 280;
// The states of a TCP socket (tcp(7), and the TCP_* state numbers of linux/tcp.h), which are the first byte of tcpi_state.
const TCP_ESTABLISHED: u8 = 1;
const TCP_SYN_SENT: u8 = 2;
const TCP_FIN_WAIT2: u8 = 5;
const TCP_CLOSE: u8 = 7;
const TCP_CLOSE_WAIT: u8 = 8;
const TCP_LISTEN: u8 = 10;

impl State {
    // What a wake-up is counted from (Sock::with): the bytes queued, the connections queued, and the states a poll reports.
    fn shape(&self) -> (usize, usize, u16) {
        let (phase, queued) = match &self.phase {
            Phase::Fresh => (0, 0),
            Phase::Listening { queue, .. } => (1, queue.len()),
            Phase::Connecting(_) => (2, 0),
            Phase::Connected => (3, 0),
        };
        let flags =
            [self.rd_shut, self.wr_shut, self.peer_rd_shut, self.fin, self.gone, self.broken, self.refused, self.err != 0, self.stream.is_some()];
        (self.rx.len() + self.rx.count(), queued, flags.iter().fold(phase, |bits, &on| bits << 1 | on as u16))
    }
    // struct tcp_info as far as the layer knows it: only the state, which a program tests to find a peer that went away (tcpi_state), and a listener's queue and
    // backlog (tcpi_unacked and tcpi_sacked there). The timers, sizes, windows and counters a kernel fills (tcpi_rto, tcpi_snd_mss, tcpi_pmtu, tcpi_rtt, tcpi_snd_cwnd and
    // the rest) stay zero here, so a program must not rely on them.
    // A connection whose two directions are done is TCP_CLOSE (the closer that waits in TIME_WAIT has no socket left to ask); one whose peer is done and which
    // writes still is TCP_CLOSE_WAIT; one that shut its writing and waits for the peer's is TCP_FIN_WAIT2 (a loopback peer acknowledges the FIN at once).
    pub(crate) fn tcp_info(&self) -> Vec<u8> {
        let mut info = vec![0u8; TCP_INFO_SIZE];
        let word = |info: &mut Vec<u8>, at: usize, v: u32| {
            if let Some(w) = info.get_mut(at..at + 4) {
                w.copy_from_slice(&v.to_le_bytes());
            }
        };
        let state = match &self.phase {
            Phase::Fresh => TCP_CLOSE,
            Phase::Listening { limit, queue, .. } => {
                word(&mut info, 24, queue.len() as u32);
                word(&mut info, 28, limit.saturating_sub(1) as u32);
                TCP_LISTEN
            }
            Phase::Connecting(_) => TCP_SYN_SENT,
            Phase::Connected if self.broken || (self.wr_shut && self.fin) => TCP_CLOSE,
            Phase::Connected if self.fin => TCP_CLOSE_WAIT,
            Phase::Connected if self.wr_shut => TCP_FIN_WAIT2,
            Phase::Connected => TCP_ESTABLISHED,
        };
        if let Some(b) = info.first_mut() {
            *b = state;
        }
        info
    }
}

// A socket. Global and a peer name it weakly; the open file, or the queue of a listener, owns it.
pub(crate) struct Sock {
    pub family: u16,
    // SOCK_STREAM, SOCK_DGRAM or SOCK_SEQPACKET of a socket of the local family; SOCK_STREAM for every other socket, whose datagram field
    // says what else it may be.
    pub kind: u8,
    // What the messages this socket sent and nobody received yet take of its send buffer (packets_state.rs).
    pub(super) wmem: Cell<u64>,
    st: RefCell<State>,
    // The wake-ups of the socket so far (events::wakes): what woke its readers (bytes or a connection arrived, the peer shut down or closed, a
    // connect ended), what woke its writers (the same changes of state), and the times bytes left its queue, which is room for the peer's writers.
    woke: Cell<(u64, u64, u64)>,
    // What a datagram socket has of its own (datagrams_state.rs). None for a stream socket.
    pub(crate) datagram: Option<super::datagrams_state::Datagram>,
}

// A socket as the state of an open file.
pub(crate) struct Socket(pub Rc<Sock>);

// What every process shares: HostState::sockets. It owns no socket.
#[derive(Default)]
pub(crate) struct Global {
    // The path names: the inode number of the file bind made, the absolute path bind made it at, and the socket. A name outlives its socket, as the
    // file does. The path is what a restore checks the number against: the host table reports no device, and another host numbers its files its own way.
    paths: Vec<(u64, Vec<u8>, Weak<Sock>)>,
    // The abstract names, which each kind of socket has of its own.
    names: Vec<(Vec<u8>, Weak<Sock>)>,
    // The sockets of the internet families that have a port.
    ports: Vec<Weak<Sock>>,
    // The port chosen last.
    last_port: u16,
    // The abstract names the layer has chosen.
    chosen: u32,
}

// What a write finds.
enum Gate {
    Fail(i64),
    // Nobody reads, and the writer is not told yet: the bytes go nowhere.
    Discard,
    Room(Rc<Sock>, usize),
}

impl Sock {
    pub(crate) fn new(family: u16, cred: Cred) -> Rc<Sock> {
        // The sizes a new socket reports: one of the local family, and the first two of the three numbers of net.ipv4.tcp_wmem and tcp_rmem.
        let bufs = if family == AF_UNIX { [212992; 2] } else { [16384, 131072] };
        Rc::new(Sock {
            family,
            kind: SOCK_STREAM,
            wmem: Cell::new(0),
            st: RefCell::new(State {
                phase: Phase::Fresh,
                local: Addr::None,
                remote: Addr::None,
                peer: Weak::new(),
                rx: Queue::default(),
                passcred: false,
                unaccepted: false,
                rd_shut: false,
                wr_shut: false,
                peer_rd_shut: false,
                fin: false,
                gone: false,
                broken: false,
                linked: false,
                closed: false,
                refused: false,
                told: false,
                err: 0,
                prepaid: false,
                stream: None,
                cred,
                peer_cred: None,
                reuseaddr: false,
                keepalive: false,
                nodelay: false,
                cork: false,
                keep: [7200, 75, 9],
                linger: [0, 0],
                v6only: false,
                bufs,
                fastopen: false,
                kept: Vec::new(),
                timeouts: [None, None],
                device: Vec::new(),
                congestion: Vec::new(),
            }),
            datagram: None,
            woke: Cell::new((0, 0, 0)),
        })
    }
    // The state of the socket, for one step that touches no other socket of the same borrow. A borrow that is already taken would be a mistake of
    // this file, and gives the default of the answer instead of a panic.
    // Every change of the socket goes through here, so this is where its wake-ups are counted: the state before the step is compared with the
    // state after it.
    pub(crate) fn with<R: Default>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        match self.st.try_borrow_mut() {
            Ok(mut st) => {
                let was = st.shape();
                let r = f(&mut st);
                let now = st.shape();
                if now != was {
                    let (mut reads, mut writes, mut drains) = self.woke.get();
                    if now.0 > was.0 || now.1 > was.1 || now.2 != was.2 {
                        reads = reads.wrapping_add(1);
                    }
                    if now.2 != was.2 {
                        writes = writes.wrapping_add(1);
                    }
                    if now.0 < was.0 {
                        drains = drains.wrapping_add(1);
                    }
                    self.woke.set((reads, writes, drains));
                }
                r
            }
            Err(_) => R::default(),
        }
    }
    // A datagram arrived in the queue of the socket (datagrams_run_state.rs): its readers wake.
    pub(crate) fn wake_readers(&self) {
        let (reads, writes, drains) = self.woke.get();
        self.woke.set((reads.wrapping_add(1), writes, drains));
    }
    // The wake-ups of the readers and of the writers of the socket (Kind::wakes). Room for a writer is bytes that left the queue of the peer.
    fn wakes(&self) -> (u64, u64) {
        let (reads, writes, _) = self.woke.get();
        let peer = self.st.try_borrow().ok().and_then(|st| st.peer.upgrade());
        (reads, writes.wrapping_add(peer.map_or(0, |p| p.woke.get().2)))
    }
    pub(crate) fn local(&self) -> bool {
        self.family == AF_UNIX
    }
    pub(crate) fn new_local(kind: u8, cred: Cred) -> Rc<Sock> {
        let mut s = Sock::new(AF_UNIX, cred);
        if let Some(own) = Rc::get_mut(&mut s) {
            own.kind = kind;
        }
        s
    }
    pub(crate) fn packets(&self) -> bool {
        self.kind != SOCK_STREAM
    }
    pub(super) fn wake_writers(&self) {
        let (reads, writes, drains) = self.woke.get();
        self.woke.set((reads, writes.wrapping_add(1), drains));
    }
    pub(crate) fn listening(&self) -> bool {
        self.with(|st| matches!(st.phase, Phase::Listening { .. }))
    }
    // Whether a listener of the local family takes no more connections, after a shutdown of its reading side.
    pub(crate) fn refusing(&self) -> bool {
        self.with(|st| st.rd_shut)
    }
    pub(crate) fn broken(&self) -> bool {
        self.with(|st| st.broken)
    }
    pub(crate) fn connected(&self) -> bool {
        self.with(|st| matches!(st.phase, Phase::Connected))
    }
    fn port(&self) -> u16 {
        self.with(|st| if let Addr::Inet(_, port) = st.local { port } else { 0 })
    }

    // The host fd of the stream of a connection outside the run, while the host that made it serves the run. After a restore that host is gone, and
    // its numbers are not this host's to use or to close (host.h): the socket is a connection the peer reset.
    pub(crate) fn stream(&self, state: &HostState) -> Option<i32> {
        let (fd, epoch) = self.with(|st| st.stream)?;
        if epoch == state.epoch.get() {
            return Some(fd);
        }
        self.over(ECONNRESET);
        None
    }
    // Whether a stream of the host carries the socket, whichever host made it.
    pub(crate) fn carried(&self, state: &HostState) -> bool {
        // What arrives at a datagram socket waits in the host too. A stream of a host that a restore ended is no stream: the socket is reset.
        self.stream(state).is_some() || self.datagram.is_some()
    }
    pub(crate) fn leaves_the_run(&self, state: &HostState) -> bool {
        self.stream(state).is_some() || self.datagram.as_ref().is_some_and(|d| d.reached_outside())
    }
    // The connection outside the run starts: the host makes it on the stream fd, to the address `to`.
    pub(crate) fn carry(&self, fd: i32, state: &HostState, to: Addr) {
        self.with(|st| {
            st.stream = Some((fd, state.epoch.get()));
            st.phase = Phase::Connecting(to);
            (st.refused, st.err) = (false, 0);
        });
    }
    // The stream is over with the errno e, and its host fd is the caller's to close. A connect in progress was refused with e; a connection that was
    // made is one whose peer is gone and that tells e once, which is the state a reset leaves a connection of the run in.
    // r is what the host answered, a negative errno that the layer does not trust: a value no errno has is EIO, and INT32_MIN cannot be negated.
    pub(crate) fn over_host(&self, r: i32) {
        self.over(r.checked_neg().filter(|e| (1..4096).contains(e)).unwrap_or(ARMU_ERRNO_EIO));
    }
    fn over(&self, e: i32) {
        self.with(|st| {
            st.stream = None;
            if matches!(st.phase, Phase::Connecting(_)) {
                st.phase = Phase::Fresh;
                st.refused = true;
            } else {
                (st.gone, st.broken) = (true, true);
            }
            st.err = e;
        });
    }
    // Asks the host how the stream stands: a connect in progress that the host made is a connection, and a stream that failed is over.
    pub(crate) fn check(&self, h: &Host) {
        let Some(fd) = self.stream(h.state()) else { return };
        match h.connect_status(fd) {
            r if r >= 0 => self.with(|st| {
                if let Phase::Connecting(to) = &st.phase {
                    st.remote = to.clone();
                    st.phase = Phase::Connected;
                    st.told = true;
                    if self.family == AF_UNIX {
                        st.peer_cred = Some(HOST_PEER);
                    }
                }
            }),
            r if r == -ARMU_ERRNO_EAGAIN => {}
            r => {
                h.close(fd);
                self.over_host(r);
            }
        }
    }
    // The same for a connect in progress only: a connection that is made tells its failure to the read or the write that meets it.
    pub(crate) fn settle(&self, h: &Host) {
        if self.with(|st| st.stream.is_some() && matches!(st.phase, Phase::Connecting(_))) {
            self.check(h);
        }
    }
    // The stream fd of a connection outside the run that is made and lives.
    fn live(&self, h: &Host) -> Option<i32> {
        self.settle(h);
        self.stream(h.state()).filter(|_| self.connected())
    }
    // The poll events of a socket, a connection outside the run included: the host says what its stream is ready for, and the layer adds what it
    // knows itself (the directions the guest shut down, the end it has read). A stream the host reports as failed is ready for everything, as a
    // connection that was reset is; the read or the write that follows learns the errno.
    pub(crate) fn poll_host(&self, h: &Host, events: u16) -> u16 {
        inbound_state::watch(self, h.state());
        if self.datagram.is_some() {
            return self.poll_datagram(h, events);
        }
        if self.packets() {
            return self.poll_packets(events);
        }
        self.settle(h);
        let Some(fd) = self.stream(h.state()) else { return self.poll(events) };
        // The host can end a wait for this descriptor, whatever was asked of it.
        h.state().host_wait.set(true);
        let (connecting, no_reads, no_writes) = self.with(|st| (matches!(st.phase, Phase::Connecting(_)), st.fin || st.rd_shut, st.wr_shut));
        if connecting {
            return 0;
        }
        let got = h.poll(fd, (if no_reads { 0 } else { events & POLLIN }) | (if no_writes { 0 } else { events & POLLOUT }));
        let got = got | (if self.held() != 0 { events & POLLIN } else { 0 });
        let failed = got & POLLERR != 0;
        let ended = no_reads || failed || got & POLLRDHUP != 0;
        (got & (POLLIN | POLLOUT | POLLERR))
            | (if no_reads || failed { events & POLLIN } else { 0 })
            | (if no_writes || failed { events & POLLOUT } else { 0 })
            | (if ended { events & POLLRDHUP } else { 0 })
            | (if failed || got & POLLHUP != 0 || (ended && no_writes) { POLLHUP } else { 0 })
    }
    // The socket closes: the stream of a connection outside the run closes with it, with a reset when the socket lingers for 0 seconds.
    fn drop_stream(&self, h: &Host) {
        let Some(fd) = self.stream(h.state()) else { return };
        // A kernel resets on a close with unread data, and peeked bytes are unread.
        if self.held() != 0 || self.with(|st| st.linger == [1, 0]) {
            h.shutdown(fd, ARMU_HOST_SHUT_RESET);
        }
        h.close(fd);
        self.with(|st| st.stream = None);
    }

    // Two connected sockets of the local family, as socketpair makes them.
    pub(crate) fn pair(kind: u8, cred: Cred) -> (Rc<Sock>, Rc<Sock>) {
        let (a, b) = (Sock::new_local(kind, cred), Sock::new_local(kind, cred));
        for (this, other) in [(&a, &b), (&b, &a)] {
            this.with(|st| {
                if kind == SOCK_DGRAM {
                    st.linked = true;
                } else {
                    st.phase = Phase::Connected;
                }
                st.peer = Rc::downgrade(other);
                st.peer_cred = Some(cred);
            });
        }
        (a, b)
    }

    // Makes the connection of client to listener, which has room: the listener's side is a new socket in its queue, named `at` (the address the
    // client asked for), and the client is named `from`. The cost of the new socket is the caller's to charge.
    fn establish(client: &Rc<Sock>, listener: &Rc<Sock>, at: Addr, from: Addr) {
        let cred = client.with(|c| c.cred);
        let server = match listener.family {
            AF_UNIX => Sock::new_local(listener.kind, cred),
            family => Sock::new(family, cred),
        };
        let inherited = listener.with(|l| (l.reuseaddr, l.keepalive, l.nodelay, l.cork, l.keep, l.linger, l.v6only, l.bufs, l.cred));
        let passcred = listener.with(|l| l.passcred);
        server.with(|s| {
            (s.passcred, s.unaccepted) = (passcred, true);
            s.phase = Phase::Connected;
            s.local = at.clone();
            s.remote = from.clone();
            s.peer = Rc::downgrade(client);
            s.peer_cred = Some(cred);
            (s.reuseaddr, s.keepalive, s.nodelay, s.cork, s.keep, s.linger, s.v6only, s.bufs, _) = inherited;
        });
        client.with(|c| {
            c.phase = Phase::Connected;
            c.local = from;
            c.remote = at;
            c.peer = Rc::downgrade(&server);
            c.peer_cred = Some(inherited.8);
            c.refused = false;
            c.prepaid = false;
        });
        listener.with(|l| {
            if let Phase::Listening { queue, .. } = &mut l.phase {
                queue.push_back(server);
            }
        });
    }
    // The connections that wait for an accept.
    pub(super) fn waiting(&self) -> Vec<Rc<Sock>> {
        self.with(|st| if let Phase::Listening { queue, .. } = &st.phase { queue.iter().cloned().collect() } else { Vec::new() })
    }
    // Whether the queue of a listener has room for one more connection.
    fn has_room(&self) -> bool {
        self.with(|st| matches!(&st.phase, Phase::Listening { limit, queue, .. } if queue.len() < *limit))
    }

    // The listener has room again, or may have: the connects in progress are made, the oldest first, while there is room.
    pub(crate) fn admit(self: &Rc<Sock>) {
        while self.has_room() {
            let next = self.with(|st| if let Phase::Listening { knocking, .. } = &mut st.phase { knocking.pop_front() } else { None });
            let Some(next) = next else { return };
            let Some(client) = next.upgrade() else { continue };
            let Some((at, from)) = client.with(|st| if let Phase::Connecting(at) = &st.phase { Some((at.clone(), st.local.clone())) } else { None })
            else {
                continue;
            };
            Sock::establish(&client, self, at, from);
            client.with(|st| st.told = true);
        }
    }
    // The connect in progress of this socket is refused: its listener closed.
    fn refuse(&self, state: &HostState) {
        let prepaid = self.with(|st| {
            if matches!(st.phase, Phase::Connecting(_)) {
                st.phase = Phase::Fresh;
                (st.refused, st.err) = (true, ECONNREFUSED);
            }
            std::mem::take(&mut st.prepaid)
        });
        if prepaid {
            state.release(SOCKET_COST);
        }
    }

    // The poll events the socket is ready for, of those asked. An error and a hang-up are told whatever was asked.
    pub(crate) fn poll(&self, events: u16) -> u16 {
        let (bits, peer) = self.with(|st| match &st.phase {
            Phase::Listening { .. } if st.rd_shut => ((events & (POLLIN | POLLRDHUP)) | if st.wr_shut { POLLHUP } else { 0 }, None),
            Phase::Listening { queue, .. } => (if queue.is_empty() { 0 } else { events & POLLIN }, None),
            Phase::Connecting(_) => (0, None),
            // A socket that is not connected can be written to and is hung up, as both families report it; one whose connection was refused can be
            // read too, and has the error until SO_ERROR takes it.
            Phase::Fresh => {
                ((events & POLLOUT) | POLLHUP | if st.refused { events & POLLIN } else { 0 } | if st.err != 0 { POLLERR } else { 0 }, None)
            }
            Phase::Connected => {
                let no_reads = st.fin || st.rd_shut || st.broken;
                // A socket of the local family knows at once that its peer reads no more; one of the internet families learns it from a write.
                let no_writes = st.wr_shut || (self.local() && (st.gone || st.peer_rd_shut));
                let bits = (if !st.rx.is_empty() || no_reads { events & POLLIN } else { 0 })
                    | (if no_reads { events & POLLRDHUP } else { 0 })
                    | (if st.broken || (no_reads && no_writes) { POLLHUP } else { 0 })
                    | (if st.err != 0 { POLLERR } else { 0 });
                (bits, if st.gone || st.broken { None } else { Some(st.peer.clone()) })
            }
        });
        // Writable while the peer's queue has room, and when nobody reads: the write that finds that out does not wait.
        let room = match peer {
            Some(peer) => peer.upgrade().is_none_or(|p| p.with(|st| st.rx.len() < CAP)),
            None => self.connected(),
        };
        bits | if room { events & POLLOUT } else { 0 }
    }

    // MSG_TRUNC on a TCP socket drops the bytes it counts. A stream of the local family does not look at the flag.
    fn discards(&self, flags: u64) -> bool {
        flags & super::sockets::MSG_TRUNC != 0 && !self.local()
    }

    // What a read finds when the queue is empty: Some is the answer, None is a wait.
    fn drained(&self) -> Option<i64> {
        self.with(|st| match &st.phase {
            // A TCP socket that was told the end stays there; a stream of the local family tells a reset that came after it.
            Phase::Connected if st.fin && (st.err == 0 || !self.local()) => Some(0),
            // A reset that waits is told before the end that shutdown of the reading side makes.
            Phase::Connected if st.err != 0 => Some(err(std::mem::take(&mut st.err))),
            Phase::Connected if st.rd_shut => Some(0),
            Phase::Connected if st.broken => Some(0),
            Phase::Connected => None,
            Phase::Fresh if st.refused => Some(0),
            // A socket of the local family that is not connected has nothing to read; one of the internet families says it is not connected.
            _ => Some(err(if self.local() { ARMU_ERRNO_EINVAL } else { ENOTCONN })),
        })
    }

    // Whether a receive of n bytes of a connected stream would wait for some of them: fewer are held and the peer may send more. What a connection
    // outside the run holds the host does not say, so it counts as none.
    pub(crate) fn short_of(&self, n: u64, host: &crate::host::Host) -> bool {
        let outside = self.live(host).is_some();
        self.with(|st| {
            let open = matches!(st.phase, Phase::Connected) && !st.fin && !st.rd_shut && !st.broken && st.err == 0;
            open && (outside || (st.rx.len() as u64) < n)
        })
    }

    pub(crate) fn closed_state(&self) -> bool {
        self.with(|st| st.tcp_info().first() == Some(&TCP_CLOSE))
    }

    // TIOCOUTQ. A kernel counts nothing for TCP, whose peer acknowledges at once.
    pub(crate) fn unsent(&self) -> u64 {
        if self.packets() {
            return self.wmem.get();
        }
        let peer = self.local().then(|| self.with(|st| st.peer.upgrade())).flatten();
        peer.map_or(0, |p| p.with(|st| st.rx.len() as u64))
    }

    // The bytes a read would find (FIONREAD).
    pub(crate) fn held(&self) -> usize {
        let first_alone = self.kind == SOCK_DGRAM;
        self.with(|st| if first_alone { st.rx.first_len() } else { st.rx.len() })
    }

    fn gate(&self) -> Gate {
        let (answer, peer) = self.with(|st| match &st.phase {
            Phase::Connected if st.wr_shut => (Some(Gate::Fail(err(ARMU_ERRNO_EPIPE))), None),
            // A reset, or the failure of a stream outside the run (ETIMEDOUT, EHOSTUNREACH, ...), is told once by its own name, with no SIGPIPE.
            Phase::Connected if st.broken && st.err != 0 && st.err != ARMU_ERRNO_EPIPE => (Some(Gate::Fail(err(std::mem::take(&mut st.err)))), None),
            Phase::Connected if st.broken => (Some(Gate::Fail(err(ARMU_ERRNO_EPIPE))), None),
            Phase::Connected if self.local() && (st.gone || st.peer_rd_shut) => (Some(Gate::Fail(err(ARMU_ERRNO_EPIPE))), None),
            // The internet families: the first write to a peer that closed goes out, and the answer to it breaks the connection.
            Phase::Connected if st.gone => {
                st.broken = true;
                st.err = ARMU_ERRNO_EPIPE;
                (Some(Gate::Discard), None)
            }
            // A peer that shut its reading down drops what arrives.
            Phase::Connected if st.peer_rd_shut => (Some(Gate::Discard), None),
            Phase::Connected => (None, st.peer.upgrade()),
            // Not connected: the local family says so, the internet families answer as a connection that is over.
            _ => (Some(Gate::Fail(err(if self.local() { ENOTCONN } else { ARMU_ERRNO_EPIPE }))), None),
        });
        match (answer, peer) {
            (Some(answer), _) => answer,
            (None, Some(peer)) => {
                let room = peer.with(|st| CAP.saturating_sub(st.rx.len()));
                Gate::Room(peer, room)
            }
            (None, None) => Gate::Fail(err(ARMU_ERRNO_EPIPE)),
        }
    }

    // shutdown of a connected socket: way has 1 for the reading and 2 for the writing.
    pub(crate) fn shut_down(&self, way: u8) {
        let alone = self.kind == SOCK_DGRAM;
        let peer = self.with(|st| {
            st.rd_shut |= way & 1 != 0;
            st.wr_shut |= way & 2 != 0;
            st.peer.upgrade().filter(|_| !alone)
        });
        if let Some(peer) = peer {
            peer.with(|st| {
                st.peer_rd_shut |= way & 1 != 0;
                st.fin |= way & 2 != 0;
            });
        }
    }

    // The peer of this socket closed: with a reset, or as the end of what it sends.
    fn peer_closed(&self, reset: bool) {
        let messages = self.packets();
        self.with(|st| {
            st.gone = true;
            if reset {
                st.broken = !messages;
                st.err = ECONNRESET;
            }
            st.fin |= messages || !reset;
        });
    }

    // The connections that wait to be accepted are reset and the ones that wait for room are refused.
    pub(crate) fn stop_listening(&self, state: &HostState) {
        let (queue, knocking) = self.with(|st| match std::mem::replace(&mut st.phase, Phase::Fresh) {
            Phase::Listening { queue, knocking, .. } => (queue, knocking),
            other => {
                st.phase = other;
                Default::default()
            }
        });
        for waiting in queue {
            // The queue is dropped here, outside the borrow: the files in it close.
            let (peer, unread) = waiting.with(|st| (std::mem::take(&mut st.peer).upgrade(), std::mem::take(&mut st.rx)));
            state.release(unread.cost() + SOCKET_COST);
            if let Some(peer) = peer {
                peer.peer_closed(true);
            }
        }
        for client in knocking.iter().filter_map(|c| c.upgrade()) {
            client.refuse(state);
        }
    }
    // The socket goes away: its open file closed, or accept took it out of the queue and failed, or its listener closed before any accept took it.
    // What it holds returns to the budget, a peer learns that it closed, the connections of a listener that nobody accepted are reset and the
    // connects in progress to it are refused.
    pub(crate) fn close(&self, state: &HostState) {
        self.stop_listening(state);
        let (peer, held, unreceived, reset, prepaid) = self.with(|st| {
            st.phase = Phase::Fresh;
            st.closed = true;
            let held = st.rx.cost();
            // A close with data nobody read is a reset, and so is one that lingers for 0 seconds on a connection of the internet families.
            let reset = !st.rx.is_empty() || (!self.local() && st.linger == [1, 0]);
            let unreceived = st.rx.clear();
            let peer = std::mem::take(&mut st.peer).upgrade().filter(|_| self.kind != SOCK_DGRAM);
            (peer, held, unreceived, reset, std::mem::take(&mut st.prepaid))
        });
        state.release(held + SOCKET_COST + if prepaid { SOCKET_COST } else { 0 });
        if let Some(peer) = peer {
            peer.peer_closed(reset);
        }
        passing_state::release(state, unreceived);
    }
}

impl Global {
    fn tidy(&mut self) {
        self.names.retain(|(_, s)| s.strong_count() != 0);
        self.ports.retain(|s| s.strong_count() != 0);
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
    pub(crate) fn add_path(&mut self, ino: u64, path: Vec<u8>, s: &Rc<Sock>, state: &HostState) {
        // A number that is here already was a file the host removed without the layer.
        self.forget_inode(ino, state);
        self.paths.push((ino, path, Rc::downgrade(s)));
    }
    // What a name costs: the entry and the path it keeps.
    pub(crate) fn name_cost(path: &[u8]) -> u64 {
        NAME_COST + path.len() as u64
    }
    // Whether every name still is the file it was: `number_at` answers the inode number the host reports for a path, if it reports one. After a restore
    // a name whose path holds another file (or none) would make that file a socket to the guest, so the caller stops the run instead.
    pub(crate) fn all_named_files_stand(&self, number_at: impl Fn(&[u8]) -> Option<u64>) -> bool {
        self.paths.iter().all(|(ino, path, _)| number_at(path) == Some(*ino))
    }
    // The path the names of sockets take when from is renamed to to (a file, or a directory with what it holds): what the cost of the longer paths is more than
    // the cost of the shorter ones. exchange swaps the two instead. The paths are only what a restore looks the files up by.
    fn moved_path(path: &[u8], from: &[u8], to: &[u8], exchange: bool) -> Option<Vec<u8>> {
        place::moved_path(path, from, to).or_else(|| exchange.then(|| place::moved_path(path, to, from)).flatten())
    }
    // Whether a path that names a socket answers to.
    pub(crate) fn any_path(&self, to: impl Fn(&[u8]) -> bool) -> bool {
        self.paths.iter().any(|(_, path, _)| to(path))
    }
    pub(crate) fn moved_cost(&self, from: &[u8], to: &[u8], exchange: bool) -> u64 {
        self.paths
            .iter()
            .filter_map(|(_, path, _)| Self::moved_path(path, from, to, exchange).map(|m| (m.len() as u64).saturating_sub(path.len() as u64)))
            .sum()
    }
    pub(crate) fn moved(&mut self, from: &[u8], to: &[u8], exchange: bool, state: &HostState) {
        let mut freed = 0u64;
        for (_, path, _) in self.paths.iter_mut() {
            if let Some(moved) = Self::moved_path(path, from, to, exchange) {
                freed += (path.len() as u64).saturating_sub(moved.len() as u64);
                *path = moved;
            }
        }
        state.release(freed);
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
        let mut freed = 0;
        self.paths.retain(|(i, path, _)| {
            if *i == ino {
                freed += Self::name_cost(path);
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
            self.chosen = (self.chosen + 1) & 0xfffff;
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
        let bound = |s: &Rc<Sock>| s.with(|st| (st.local.parts(s.family).0, st.v6only));
        listeners().find(|s| bound(s).0 == *ip).or_else(|| {
            listeners().find(|s| {
                let (own, only) = bound(s);
                (own == ANY4 || own == ANY6) && overlap(&own, only, ip, false)
            })
        })
    }
    // Whether another socket holds the port for an address that overlaps: one that listens always does, one that does not only unless both
    // sockets have SO_REUSEADDR. listens asks only for the sockets that listen, which is what stands in the way of a listen.
    fn in_use(&self, me: &Rc<Sock>, ip: &[u8; 16], port: u16, listens: bool) -> bool {
        let (reuse, only) = me.with(|st| (st.reuseaddr, st.v6only));
        self.ports.iter().filter_map(|s| s.upgrade()).filter(|s| !Rc::ptr_eq(s, me) && s.port() == port).any(|s| {
            let (other, other_only, other_reuse) = s.with(|st| (st.local.parts(s.family).0, st.v6only, st.reuseaddr));
            overlap(ip, only, &other, other_only) && (s.listening() || (!listens && !(reuse && other_reuse)))
        })
    }
    // A port no socket has, the next after the one chosen last.
    fn free_port(&mut self) -> Option<u16> {
        let span = (PORT_LAST - PORT_FIRST) as u32 + 1;
        let start = if (PORT_FIRST..=PORT_LAST).contains(&self.last_port) { (self.last_port - PORT_FIRST) as u32 + 1 } else { 0 };
        let used: Vec<u16> = self.ports.iter().filter_map(|s| s.upgrade()).map(|s| s.port()).collect();
        let port = (0..span).map(|i| PORT_FIRST + ((start + i) % span) as u16).find(|p| !used.contains(p))?;
        self.last_port = port;
        Some(port)
    }
    // Gives the socket the address, with a port the layer chooses when it is 0. Err is the errno.
    pub(crate) fn bind_inet(&mut self, s: &Rc<Sock>, ip: [u8; 16], port: u16) -> Result<(), i32> {
        self.tidy();
        let port = match port {
            0 => self.free_port().ok_or(EADDRINUSE)?,
            port if self.in_use(s, &ip, port, false) => return Err(EADDRINUSE),
            port => port,
        };
        s.with(|st| st.local = Addr::Inet(ip, port));
        self.ports.push(Rc::downgrade(s));
        Ok(())
    }
    // Whether a listener stands in the way of this socket's listen: two sockets with SO_REUSEADDR can share a port until one of them listens.
    pub(crate) fn listen_clash(&self, s: &Rc<Sock>) -> bool {
        let (ip, port) = s.with(|st| st.local.parts(s.family));
        self.in_use(s, &ip, port, true)
    }
}

// What connect found for a socket of an internet family.
pub(crate) enum Connect {
    Done,
    Refused,
    // The queue of the listener is full.
    Full,
    Fail(i32),
}

impl Global {
    // Connects the socket to the address `to`, which is of the run. `park` leaves a connect that finds no room in progress (Phase::Connecting),
    // for the listener to make, with the cost of the other side already charged by the caller.
    pub(crate) fn connect_inet(&mut self, s: &Rc<Sock>, to: &Addr, park: bool) -> Connect {
        let Addr::Inet(ip, port) = to else { return Connect::Fail(ARMU_ERRNO_EINVAL) };
        // The wildcard address means this machine: the loopback address of its family.
        let ip = match *ip {
            ANY4 => LOOPBACK4,
            ANY6 => LOOPBACK6,
            ip => ip,
        };
        let at = Addr::Inet(ip, *port);
        self.tidy();
        let Some(listener) = self.listener_at(&at) else { return Connect::Refused };
        // The client's own name: the port it was bound to or one chosen now, at the loopback address of the family it connects to unless it was
        // bound to an address of its own.
        let home = if is_v4(&ip) { LOOPBACK4 } else { LOOPBACK6 };
        let (own, own_port) = s.with(|st| st.local.parts(s.family));
        let from_ip = if own == ANY4 || own == ANY6 { home } else { own };
        if own_port == 0 {
            let Some(chosen) = self.free_port() else { return Connect::Fail(EADDRNOTAVAIL) };
            s.with(|st| st.local = Addr::Inet(from_ip, chosen));
            self.ports.push(Rc::downgrade(s));
        } else {
            s.with(|st| st.local = Addr::Inet(from_ip, own_port));
        }
        if !listener.has_room() {
            if park {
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
        let from = s.with(|st| st.local.clone());
        Sock::establish(s, &listener, at, from);
        Connect::Done
    }
}

// Connects a socket of the local family to a listener of it. False when the queue of the listener is full.
pub(crate) fn connect_local(client: &Rc<Sock>, listener: &Rc<Sock>) -> bool {
    if !listener.has_room() {
        return false;
    }
    let (at, from) = (listener.with(|l| l.local.clone()), client.with(|c| c.local.clone()));
    Sock::establish(client, listener, at, from);
    true
}

// A socket of the local family that is connected takes a name: a peer that is connected back to it shows it from then on.
pub(crate) fn renamed(s: &Rc<Sock>) {
    let (name, peer) = s.with(|st| (st.local.clone(), st.peer.upgrade()));
    if let Some(peer) = peer {
        peer.with(|st| {
            if st.peer.upgrade().is_some_and(|back| Rc::ptr_eq(&back, s)) {
                st.remote = name;
            }
        });
    }
}

impl Proc {
    // The process as SO_PEERCRED names it.
    pub(crate) fn cred(&self) -> Cred {
        Cred { pid: self.pid as u32, uid: self.uid, gid: self.gid }
    }

    // read, recvfrom, recvmsg: the bytes the peer sent, into the guest ranges parts. An empty queue is a wait unless nonblock, and the end once the
    // peer sends no more.
    // flags are those of the call: MSG_PEEK, and on a datagram socket MSG_TRUNC.
    pub(crate) fn socket_receive(&mut self, s: &Rc<Sock>, parts: &[(u64, u64)], nonblock: bool, flags: u64) -> i64 {
        // A receive with nowhere to put descriptors closes those it meets.
        self.socket_receive_with(s, parts, nonblock, flags, &mut Delivery::default())
    }
    pub(crate) fn socket_receive_with(&mut self, s: &Rc<Sock>, parts: &[(u64, u64)], nonblock: bool, flags: u64, got: &mut Delivery) -> i64 {
        inbound_state::watch(s, self.h.state());
        if s.datagram.is_some() {
            return self.datagram_receive(s, parts, nonblock, flags);
        }
        if s.packets() {
            return self.packet_receive(s, parts, nonblock, flags, got);
        }
        let passcred = s.with(|st| st.passcred);
        if let Some(fd) = s.live(&self.h) {
            // MSG_PEEK needs the bytes kept, and MSG_TRUNC on a TCP socket takes them from the host without giving them to the guest.
            if flags & super::sockets::MSG_PEEK != 0 || s.discards(flags) {
                if let Some(answer) = self.stream_fill(s, fd, parts, nonblock) {
                    got.cred = (passcred && answer >= 0).then_some(HOST_PEER);
                    return answer;
                }
            } else if s.held() == 0 {
                let r = self.stream_receive(s, fd, parts, nonblock);
                got.cred = (passcred && r >= 0).then_some(HOST_PEER);
                return r;
            }
        }
        if s.held() == 0 {
            return match s.drained() {
                Some(answer) => {
                    // The end of a stream has no writer to name.
                    got.cred = (passcred && answer == 0).then(Cred::default);
                    answer
                }
                None if nonblock => err(ARMU_ERRNO_EAGAIN),
                None => self.socket_wait(s, false),
            };
        }
        let (span, sender) = s.with(|st| (st.rx.span(passcred), Some(st.rx.sender())));
        let mut total = 0usize;
        let mut fault = false;
        for &(base, len) in parts {
            if total == span {
                break;
            }
            if len == 0 {
                continue;
            }
            let discard = s.discards(flags);
            let asked = len.min((span - total) as u64);
            let fits = if discard { asked } else { self.mem.reach_to_write(base, asked) };
            let want = if discard { asked as usize } else { self.mem.room(base, fits) as usize };
            if !discard {
                let bytes = s.with(|st| st.rx.copy(total, want));
                if !bytes.is_empty() && self.put(base, &bytes).is_none() {
                    fault = true;
                    break;
                }
            }
            if fits < asked {
                // A kernel's TCP socket joins sends into one buffer, and takes nothing of a buffer it cannot copy.
                (total, fault) = (if s.local() { s.with(|st| st.rx.boundary(total + want)) } else { 0 }, true);
                break;
            }
            total += want;
            if (want as u64) < len {
                break;
            }
        }
        if total == 0 && fault {
            return err(ARMU_ERRNO_EFAULT);
        }
        // With no room for a byte, what rides on the first message still comes, and its bytes stay.
        got.cred = sender.filter(|_| passcred);
        // MSG_PEEK leaves the bytes and the descriptors, of which the caller gets its own.
        if flags & super::sockets::MSG_PEEK != 0 {
            got.files = s.with(|st| st.rx.peek_files(total.max(1)));
        } else {
            let sent = s.with(|st| if total == 0 { st.rx.detach() } else { st.rx.take(total) });
            got.files = sent.iter().map(|f| f.file().clone()).collect();
            self.h.state().release(total as u64);
            passing_state::release(self.h.state(), sent);
        }
        total as i64
    }

    // write, sendto, sendmsg: the guest ranges parts go to the peer as one write. What does not fit waits for room unless nonblock:
    // self.th.wrote counts the bytes that went, so the call continues after them when it runs again. A write nobody will read fails with EPIPE and,
    // unless silent, SIGPIPE.
    pub(crate) fn socket_send(&mut self, s: &Rc<Sock>, parts: &[(u64, u64)], nonblock: bool, silent: bool) -> i64 {
        self.socket_send_with(s, parts, nonblock, silent, Attachment::default())
    }
    pub(crate) fn socket_send_with(&mut self, s: &Rc<Sock>, parts: &[(u64, u64)], nonblock: bool, silent: bool, mut with: Attachment) -> i64 {
        inbound_state::watch(s, self.h.state());
        // The parts of a write to a datagram socket are one datagram to the destination of its connect.
        if s.datagram.is_some() {
            return self.datagram_send(s, parts, None, nonblock, "sendto");
        }
        if s.packets() {
            return self.packet_send(s, parts, None, nonblock, with, "sendto");
        }
        let total = parts.iter().fold(0u64, |t, p| t.saturating_add(p.1)).min(1 << 30);
        if let Some(fd) = s.live(&self.h).filter(|_| !s.with(|st| st.wr_shut)) {
            // A stream of the host carries no descriptor.
            if !with.files.is_empty() {
                return err(ETOOMANYREFS);
            }
            return self.stream_send(s, fd, parts, total, nonblock, silent);
        }
        let mut done = std::mem::take(&mut self.th.wrote).min(total);
        let (peer, room) = match s.gate() {
            Gate::Fail(e) => {
                // Bytes that went before the peer was gone make the call a success: the signal belongs to the call that sent nothing.
                if e == err(ARMU_ERRNO_EPIPE) && !silent && done == 0 {
                    self.broken_pipe();
                }
                return if done != 0 { done as i64 } else { e };
            }
            Gate::Discard => return total as i64,
            Gate::Room(peer, room) => (peer, room as u64),
        };
        let mut room = room.min(total - done);
        let mut skip = done;
        // The ranges of one call are one send.
        let mut more = false;
        for &(base, len) in parts {
            if skip >= len {
                skip -= len;
                continue;
            }
            let from = base.checked_add(skip).unwrap_or(0);
            let want = (len - skip).min(room);
            if want == 0 {
                break;
            }
            let k = self.mem.room(from, want);
            let bytes = if k == 0 { None } else { self.mem.read_vec(from, k) };
            let Some(bytes) = bytes else { return if done != 0 { done as i64 } else { err(ARMU_ERRNO_EFAULT) } };
            // The bytes wait outside guest memory until they are read: the budget must have them.
            if !self.charge(k) {
                return if done != 0 { done as i64 } else { err(ENOBUFS) };
            }
            let cred = with.cred.or_else(|| self.stamp(s, &peer));
            let files = std::mem::take(&mut with.files);
            let left = peer.with(|st| st.rx.push(&bytes, cred, files, std::mem::replace(&mut more, true)));
            passing_state::release(self.h.state(), left);
            done += k;
            room -= k;
            skip = 0;
            if k < want {
                return done as i64;
            }
        }
        if done == total || nonblock {
            return if done != 0 || total == 0 { done as i64 } else { err(ARMU_ERRNO_EAGAIN) };
        }
        self.th.wrote = done;
        self.socket_wait(s, true)
    }

    // The credentials bytes from s to peer are sent with: the sender's while either end asks for them.
    fn stamp(&self, s: &Sock, peer: &Sock) -> Option<Cred> {
        (s.with(|st| st.passcred) || peer.with(|st| st.passcred || st.unaccepted)).then(|| self.sender_cred())
    }

    // A read of a connection outside the run: the bytes the host has, into the guest ranges parts. The host's "not now" is a wait unless nonblock,
    // its 0 the end, and its errno the end of the stream, which the socket then tells as a connection of the run does.
    fn stream_receive(&mut self, s: &Rc<Sock>, fd: i32, parts: &[(u64, u64)], nonblock: bool) -> i64 {
        if s.with(|st| st.fin || st.rd_shut) {
            return 0;
        }
        let mut total = 0usize;
        for &(base, len) in parts {
            if len == 0 {
                continue;
            }
            // The range is checked before the host is asked, so that no byte leaves the stream that the guest cannot take.
            let fits = self.mem.reach_to_write(base, len.min(CAP as u64));
            let want = self.mem.room(base, fits) as usize;
            if want == 0 {
                return if total != 0 { total as i64 } else { err(ARMU_ERRNO_EFAULT) };
            }
            let mut buf = vec![0u8; want];
            let r = self.h.read(fd, &mut buf);
            if r > 0 {
                let got = buf.get(..r as usize).unwrap_or_default();
                if self.put(base, got).is_none() {
                    return if total != 0 { total as i64 } else { err(ARMU_ERRNO_EFAULT) };
                }
                total += got.len();
                if (got.len() as u64) < len {
                    break;
                }
                continue;
            }
            // Bytes that came are the answer: the host says the same again to the call after this one.
            if total != 0 {
                break;
            }
            if r == 0 {
                s.with(|st| st.fin = true);
                return 0;
            }
            if r == -ARMU_ERRNO_EAGAIN {
                if nonblock {
                    return err(ARMU_ERRNO_EAGAIN);
                }
                self.h.state().host_wait.set(true);
                return self.socket_wait(s, false);
            }
            self.h.close(fd);
            s.over_host(r);
            return s.drained().unwrap_or(0);
        }
        total as i64
    }

    // The host has no read that leaves the bytes, so MSG_PEEK keeps them in the queue of the socket. None: the queue has bytes. Some: the
    // answer of the call, when there is nothing to show.
    fn stream_fill(&mut self, s: &Rc<Sock>, fd: i32, parts: &[(u64, u64)], nonblock: bool) -> Option<i64> {
        let want = parts.iter().fold(0u64, |n, &(_, len)| n.saturating_add(len)).min(CAP as u64) as usize;
        if want == 0 || s.with(|st| st.fin || st.rd_shut) {
            return (s.held() == 0).then_some(0);
        }
        while s.held() < want {
            let room = want - s.held();
            if !self.charge(room as u64) {
                return (s.held() == 0).then(|| err(ENOBUFS));
            }
            let mut buf = vec![0u8; room];
            let r = self.h.read(fd, &mut buf);
            let got = buf.get(..usize::try_from(r).unwrap_or(0)).unwrap_or_default();
            let left = s.with(|st| st.rx.push(got, Some(HOST_PEER), Vec::new(), false));
            passing_state::release(self.h.state(), left);
            self.h.state().release((room - got.len()) as u64);
            if r > 0 {
                continue;
            }
            // Bytes that came are the answer: the host says the same again to the call after this one.
            if s.held() != 0 {
                break;
            }
            if r == 0 {
                s.with(|st| st.fin = true);
                return Some(0);
            }
            if r == -ARMU_ERRNO_EAGAIN {
                if nonblock {
                    return Some(err(ARMU_ERRNO_EAGAIN));
                }
                self.h.state().host_wait.set(true);
                return Some(self.socket_wait(s, false));
            }
            self.h.close(fd);
            s.over_host(r);
            return Some(s.drained().unwrap_or(0));
        }
        None
    }

    // A write to a connection outside the run: the guest ranges parts go to the host, at most CAP bytes a call. A host without room is a wait
    // unless nonblock, and self.th.wrote counts the bytes that went, as for a connection of the run. An errno of the host ends the stream, and the
    // socket then tells it as a connection of the run does (the bytes that went, or the error and SIGPIPE).
    fn stream_send(&mut self, s: &Rc<Sock>, fd: i32, parts: &[(u64, u64)], total: u64, nonblock: bool, silent: bool) -> i64 {
        let mut done = std::mem::take(&mut self.th.wrote).min(total);
        let mut skip = done;
        for &(base, len) in parts {
            if skip >= len {
                skip -= len;
                continue;
            }
            let mut at = std::mem::take(&mut skip);
            while at < len && done < total {
                let from = base.checked_add(at).unwrap_or(0);
                let want = (len - at).min(total - done).min(CAP as u64);
                let k = self.mem.room(from, want);
                let bytes = if k == 0 { None } else { self.mem.read_vec(from, k) };
                let Some(bytes) = bytes else { return if done != 0 { done as i64 } else { err(ARMU_ERRNO_EFAULT) } };
                let r = self.h.write(fd, &bytes);
                if r > 0 {
                    done += r as u64;
                    at += r as u64;
                    continue;
                }
                if r == 0 || r == -ARMU_ERRNO_EAGAIN {
                    if nonblock {
                        return if done != 0 { done as i64 } else { err(ARMU_ERRNO_EAGAIN) };
                    }
                    self.th.wrote = done;
                    self.h.state().host_wait.set(true);
                    return self.socket_wait(s, true);
                }
                self.h.close(fd);
                s.over_host(r);
                self.th.wrote = done;
                return self.socket_send(s, parts, nonblock, silent);
            }
        }
        done as i64
    }

    // sendfile to a socket: one read of the host file inf for what the peer's queue has room for, of at most n bytes. The caller sees a short
    // count and calls again.
    pub(crate) fn socket_sendfile(&mut self, f: &File, s: &Rc<Sock>, input: &File, inf: i32, n: u64) -> i64 {
        inbound_state::watch(s, self.h.state());
        if s.packets() {
            return self.limit("sendfile", "to a datagram or sequenced-packet socket", "");
        }
        if s.carried(self.h.state()) {
            return self.limit("sendfile", "to a connection outside the run", "");
        }
        let (peer, room) = match s.gate() {
            Gate::Fail(e) => {
                if e == err(ARMU_ERRNO_EPIPE) {
                    self.broken_pipe();
                }
                return e;
            }
            Gate::Discard => (None, CAP),
            Gate::Room(peer, room) => (Some(peer), room),
        };
        if room == 0 && n != 0 {
            if f.status.get() & 0o4000 != 0 {
                return err(ARMU_ERRNO_EAGAIN);
            }
            return self.wait_for(Wait::Retry, None);
        }
        let mut buf = vec![0u8; room.min(n.min(CAP as u64) as usize)];
        if !self.charge(buf.len() as u64) {
            return err(ENOBUFS);
        }
        let got = self.h.read(inf, &mut buf);
        input.read_done(got);
        let kept = if let (Some(peer), true) = (peer, got > 0) {
            let bytes = buf.get(..got as usize).unwrap_or_default();
            let cred = self.stamp(s, &peer);
            let left = peer.with(|st| st.rx.push(bytes, cred, Vec::new(), false));
            passing_state::release(self.h.state(), left);
            bytes.len()
        } else {
            0
        };
        self.h.state().release((buf.len() - kept) as u64);
        got as i64
    }
}

impl Kind for Socket {
    fn read(&self, p: &mut Proc, f: &File, addr: u64, n: u64) -> i64 {
        // A read of no bytes returns at once; a receive of none waits for something to receive.
        if n == 0 {
            return 0;
        }
        p.socket_receive(&self.0, &[(addr, n)], f.status.get() & 0o4000 != 0, 0)
    }
    fn write(&self, p: &mut Proc, f: &File, addr: u64, n: u64) -> i64 {
        p.socket_send(&self.0, &[(addr, n)], f.status.get() & 0o4000 != 0, false)
    }
    // A socket of the run counts its wake-ups. One the host carries or serves (a connection outside the run, a datagram socket) is known by its
    // level alone, so the calls the guest made on it count as well.
    fn wakes(&self, f: &File, _posted: u64) -> (u64, u64) {
        let (reads, writes) = self.0.wakes();
        let outside = if self.0.datagram.is_some() || self.0.stream(f.host.state()).is_some() { f.touched.get() } else { 0 };
        (reads.wrapping_add(outside), writes.wrapping_add(outside))
    }
    fn poll(&self, f: &File, events: u16, _pending: u64) -> u16 {
        self.0.poll_host(&f.host, events)
    }
    // A socket of sockfs: it has no time of its own to report, and the layer says now.
    fn stat(&self, p: &Proc, _f: &File) -> Option<ArmuHostStat> {
        let now = p.h.clock(ARMU_HOST_CLOCK_REALTIME).max(0);
        Some(ArmuHostStat {
            mode: S_IFSOCK | 0o777,
            nlink: 1,
            uid: p.uid,
            gid: p.gid,
            atime_ns: now,
            mtime_ns: now,
            ctime_ns: now,
            ..ArmuHostStat::default()
        })
    }
    fn fs_magic(&self) -> u64 {
        SOCKFS_MAGIC
    }
    fn close(&self, f: &File) {
        self.0.drop_stream(&f.host);
        self.0.drop_endpoint(&f.host);
        self.0.close(f.host.state());
    }
}

impl File {
    // The socket of the open file, when it is one.
    pub(crate) fn socket(&self) -> Option<&Rc<Sock>> {
        match &self.special {
            Some(crate::Special::Socket(s)) => Some(&s.0),
            _ => None,
        }
    }
}

// The connections from outside the run: a part of this file, kept in a file of its own.
#[path = "inbound_state.rs"]
pub(crate) mod inbound_state;
