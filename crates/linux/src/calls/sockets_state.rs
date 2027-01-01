#![forbid(unsafe_code)]

use super::hooks::Kind;
use super::passing_state::{self, Attachment, Credentials, Delivery, Fragment, Queue};
use crate::events::{POLLIN, POLLOUT};
use crate::host::*;
use crate::place;
use crate::{File, Proc};
use alloc::collections::VecDeque;
use alloc::rc::{Rc, Weak};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{byte_count, Mode};
pub(crate) use armuser_linux_logic::sockets::address::{is_v4, overlap, Addr, AF_INET, AF_INET6, AF_UNIX, ANY4, ANY6, LOOPBACK4, LOOPBACK6};
use armuser_linux_logic::sockets::address::{Inet, Stack};
use core::cell::{Cell, RefCell};

mod connections;
mod data;
mod file;
mod names;
mod procnet;
mod readiness;
#[path = "stream_receive.rs"]
mod receive;
#[path = "stream_send.rs"]
mod send;

pub(crate) use super::inbound_state;
pub(super) use data::Destination;
pub(crate) use names::{connect_local, renamed, Connect};
pub(crate) use procnet::UnixSocket;
pub(super) use receive::ReadRequest;
pub(crate) use receive::{Receive, ReceiveMode, StreamWait};
pub(super) use send::SendRequest;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Close {
    Reset,
    End,
}

pub(crate) const SOCK_STREAM: u8 = 1;
pub(crate) const SOCK_DGRAM: u8 = 2;
pub(super) const POLLERR: u16 = 8;
pub(super) const POLLHUP: u16 = 16;
pub(super) const POLLRDHUP: u16 = 0x2000;
const S_IFSOCK: u32 = 0o140000;
const SOCKFS_MAGIC: u64 = 0x534f_434b;
pub(crate) const ECONNRESET: i32 = Errno::ECONNRESET.get();
pub(crate) const ECONNREFUSED: i32 = Errno::ECONNREFUSED.get();
// The bytes a connection holds in one direction between the write and the read.
pub(crate) const CAP: usize = 65536;
// What a socket costs the budget while it exists, whatever it holds: its state and its name, which is at most a path of 108 bytes.
pub(crate) const SOCKET_COST: u64 = 512;
// What a path name costs the budget from bind until its file is removed, which may be long after its socket closed.
pub(crate) const NAME_COST: u64 = 64;

#[derive(Default)]
pub(crate) enum Phase {
    #[default]
    // Neither listening nor connected.
    Fresh,
    // The connections that were made and that accept has not taken, at most limit of them, and the sockets whose connect did not wait and found
    // the queue full: the listener makes their connections when an accept leaves room (Sock::admit).
    Listening {
        limit: usize,
        queue: VecDeque<Rc<Sock>>,
        knocking: VecDeque<Weak<Sock>>,
    },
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

pub(super) type ReceiveResult = Result<(u64, Delivery), crate::answer::Halt>;

impl ReceiveMode {
    pub(super) fn for_file(f: &File, flags: u64) -> Self {
        use crate::syscall::{MSG_DONTWAIT, O_NONBLOCK};
        if u64::from(f.status.get()) & O_NONBLOCK != 0 || flags & MSG_DONTWAIT != 0 {
            Self::Nonblocking
        } else {
            Self::Blocking
        }
    }
}

#[derive(Default)]
pub(crate) struct State {
    pub mode: u32,
    pub phase: Phase,
    pub local: Addr,
    pub bound: Addr, // The address requested by bind, retained across a TCP disconnect.
    pub remote: Addr,
    pub(super) peer: Weak<Sock>,
    pub(super) rx: Queue,
    // SO_PASSCRED: the receives of the socket tell who sent what they take.
    pub passcred: bool,
    pub passsec: bool,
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
    // A datagram destination stays established in /proc/net/unix after its client closes.
    pub(super) dgram_destination: bool,
    // The open file of the socket closed.
    pub closed: bool,
    // A connect that did not wait was refused: the socket is not connected, and reads as one that ended.
    pub refused: bool,
    // A connect that did not wait made the connection: the next connect says so with 0, the ones after it with EISCONN.
    pub told: bool,
    // The error SO_ERROR reports and clears, which a read or a write finds first.
    pub err: i32,
    unix_reset: bool,
    // The cost of the other side is charged already, by the connect that is in progress.
    prepaid: bool,
    // The stream of the host that carries a connection outside the run, and the epoch of the host that made it (HostState::epoch). None for a
    // connection of the run, and again once the stream is over.
    stream: Option<(i32, u32, u64)>,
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
    pub rcvbuf_locked: bool,
    pub bufs: [i32; 2], // SO_SNDBUF and SO_RCVBUF, as the kernel reports them
    // TCP_FASTOPEN_CONNECT: the first send opens the connection.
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
pub(crate) const TCP_ESTABLISHED: u8 = 1;
const TCP_SYN_SENT: u8 = 2;
const TCP_FIN_WAIT2: u8 = 5;
pub(crate) const TCP_CLOSE: u8 = 7;
const TCP_CLOSE_WAIT: u8 = 8;
pub(crate) const TCP_LISTEN: u8 = 10;

impl State {
    pub(super) fn stack(&self) -> Stack {
        if self.v6only {
            Stack::V6Only
        } else {
            Stack::Dual
        }
    }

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
        (self.rx.len().saturating_add(self.rx.count()), queued, flags.iter().fold(phase, |bits, &on| bits << 1 | u16::from(on)))
    }
    // struct tcp_info as far as the layer knows it: only the state, which a program tests to find a peer that went away (tcpi_state), and a listener's queue and
    // backlog (tcpi_unacked and tcpi_sacked there). The timers, sizes, windows and counters a kernel fills (tcpi_rto, tcpi_snd_mss, tcpi_pmtu, tcpi_rtt, tcpi_snd_cwnd and
    // the rest) stay zero here, so a program must not rely on them.
    // A connection whose two directions are done is TCP_CLOSE (the closer that waits in TIME_WAIT has no socket left to ask); one whose peer is done and which
    // writes still is TCP_CLOSE_WAIT; one that shut its writing and waits for the peer's is TCP_FIN_WAIT2 (a loopback peer acknowledges the FIN at once).
    pub(crate) fn tcp_info(&self) -> Vec<u8> {
        let mut info = vec![0u8; TCP_INFO_SIZE];
        let word = |info: &mut Vec<u8>, at: usize, v: u32| {
            if let Some(w) = info.get_mut(at..at.saturating_add(4)) {
                w.copy_from_slice(&v.to_le_bytes());
            }
        };
        let state = match &self.phase {
            Phase::Fresh => TCP_CLOSE,
            Phase::Listening { limit, queue, .. } => {
                word(&mut info, 24, u32::try_from(queue.len()).unwrap_or(u32::MAX));
                word(&mut info, 28, u32::try_from(limit.saturating_sub(1)).unwrap_or(u32::MAX));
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

impl Sock {
    pub(crate) fn new(family: u16, cred: Cred) -> Rc<Sock> {
        // The sizes a new socket reports: one of the local family, and the first two of the three numbers of net.ipv4.tcp_wmem and tcp_rmem.
        let bufs = if family == AF_UNIX { [212992; 2] } else { [16384, 131072] };
        Rc::new(Sock {
            family,
            kind: SOCK_STREAM,
            wmem: Cell::new(0),
            st: RefCell::new(State { cred, keep: [7200, 75, 9], bufs, mode: 0o777, ..State::default() }),
            datagram: None,
            woke: Cell::new((0, 0, 0)),
        })
    }
    // Read-only queries skip both wake snapshots (16-socket poll, 0.67× native and 0.82× wasm32).
    #[inline]
    pub(super) fn view<R: Default>(&self, f: impl FnOnce(&State) -> R) -> R {
        self.st.try_borrow().map_or_else(|_| R::default(), |st| f(&st))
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
        self.view(|st| matches!(st.phase, Phase::Listening { .. }))
    }
    // Whether a listener of the local family takes no more connections, after a shutdown of its reading side.
    pub(crate) fn refusing(&self) -> bool {
        self.view(|st| st.rd_shut)
    }
    pub(crate) fn broken(&self) -> bool {
        self.view(|st| st.broken)
    }
    pub(crate) fn connected(&self) -> bool {
        self.view(|st| matches!(st.phase, Phase::Connected))
    }
    fn port(&self) -> u16 {
        self.view(|st| if let Addr::Inet(_, port) = st.local { port } else { 0 })
    }
}

impl Proc {
    // The process as SO_PEERCRED names it.
    pub(crate) fn cred(&self) -> Cred {
        Cred { pid: armuser_linux_logic::args::int(self.pid.cast_unsigned()).cast_unsigned(), uid: self.uid, gid: self.gid }
    }

    // read and readv discard any ancillary data.
    pub(crate) fn socket_receive(&mut self, f: &File, s: &Rc<Sock>, parts: &[(u64, u64)]) -> crate::answer::Answer {
        self.socket_receive_with(s, ReadRequest { parts, mode: ReceiveMode::for_file(f, 0), call: Receive::Read }).map(|(n, _)| n)
    }

    pub(super) fn socket_receive_with(&mut self, s: &Rc<Sock>, q: ReadRequest<'_>) -> ReceiveResult {
        inbound_state::watch(s, self.h.state());
        if s.datagram.is_some() {
            return self.datagram_receive(s, q).map(|n| (n, Delivery::default()));
        }
        if s.packets() {
            return self.packet_receive(s, q);
        }
        self.stream_receive(s, q)
    }
}
