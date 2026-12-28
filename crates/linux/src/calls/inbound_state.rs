// The connections from outside the run (linux.h, "Connections from outside"): the embedder connects to a socket that a process of the run
// listens at, and holds the client's end. This file is a part of sockets_state.rs, which names it, so that the end is a socket like any other:
// the connection is one of the run (Sock::establish), its bytes wait in the queues of its two sockets, and what the guest sees of it (accept, the
// names, the events, the half-close, a reset, a listener that closes) is what it sees of a client that is a process of the run. Only the calls
// differ: the embedder's come through the entry points of crates/linux/src/inbound.rs, not through the call table, and reach no host function.
//
// The table of the ends is in HostState, inside the snapshot with the sockets. A restore closes every end with a reset and empties the table
// (after_restore): the client that held an end is not restored with the run, as the host of a stream is not.
use super::{
    Addr, Connect, Cred, Phase, Sock, AF_INET, AF_INET6, CAP, ECONNREFUSED, ECONNRESET, LOOPBACK4, LOOPBACK6, POLLERR, POLLHUP, POLLRDHUP,
    SOCKET_COST,
};
use crate::events::{POLLIN, POLLOUT};
use crate::host::*;
use std::rc::Rc;

// The most ends that are open at a time.
const ENDS: usize = 1024;
// Who made the connection, for the socket the guest accepts: no process of the run, which is what tells such a socket from the others (watch).
const NOBODY: Cred = Cred { pid: 0, uid: 0, gid: 0 };

enum End {
    Open(Rc<Sock>),
    // The embedder reset the connection: its socket is closed, and the end says so until it is closed too.
    Reset,
}

#[derive(Default)]
pub(crate) struct Inbound {
    ends: Vec<Option<End>>,
}

// Takes bytes of the budget of host memory, as Proc::charge does for a call of the guest: size is the guest memory of a process.
fn charge(state: &HostState, size: u64, bytes: u64) -> bool {
    state.charge(size, bytes)
}

// The socket of an end. Err is the answer of the call: the end is not open, or was reset here.
fn open(state: &HostState, end: i32) -> Result<Rc<Sock>, i32> {
    let Ok(table) = state.inbound.try_borrow() else { return Err(-ARMU_ERRNO_EIO) };
    match usize::try_from(end).ok().and_then(|i| table.ends.get(i)) {
        Some(Some(End::Open(s))) => Ok(s.clone()),
        Some(Some(End::Reset)) => Err(-ECONNRESET),
        _ => Err(-ARMU_ERRNO_EBADF),
    }
}

// The socket closes as one that lingers for 0 seconds does: its peer reads a reset.
fn reset(s: &Sock, state: &HostState) {
    s.with(|st| st.linger = [1, 0]);
    s.close(state);
}

// A call of the guest on the socket may wait for the embedder: a socket of an internet family that listens (for a connection), and one whose peer
// is an end (for its bytes, and for room). The wait is then one the host can end, and no deadlock (ArmuLinux::idle).
pub(crate) fn watch(s: &Sock, state: &HostState) {
    let outside = s.with(|st| match &st.phase {
        Phase::Listening { .. } => !s.local(),
        Phase::Connected => st.peer_cred.is_some_and(|c| c.pid == NOBODY.pid),
        _ => false,
    });
    if outside {
        state.host_wait.set(true);
    }
}

// armu_linux_conn_open: the connect of a client of this machine to the port, at the loopback address of each family in turn.
pub(crate) fn connect(state: &HostState, size: u64, port: u16) -> i32 {
    let Ok(mut table) = state.inbound.try_borrow_mut() else { return -ARMU_ERRNO_EIO };
    let slot = match table.ends.iter().position(|e| e.is_none()) {
        Some(slot) => slot,
        None if table.ends.len() < ENDS => {
            table.ends.push(None);
            table.ends.len() - 1
        }
        None => return -ARMU_ERRNO_EMFILE,
    };
    // The two sockets of the connection: the end, and the one the guest accepts.
    if !charge(state, size, 2 * SOCKET_COST) {
        return -ARMU_ERRNO_ENOMEM;
    }
    let found = match state.sockets.try_borrow_mut() {
        Ok(mut global) => [(AF_INET, LOOPBACK4), (AF_INET6, LOOPBACK6)].into_iter().find_map(|(family, ip)| {
            let s = Sock::new(family, NOBODY);
            match global.connect_inet(&s, &Addr::Inet(ip, port), false) {
                Connect::Done => Some(Ok(s)),
                Connect::Refused => None,
                Connect::Full => Some(Err(-ARMU_ERRNO_EAGAIN)),
                Connect::Fail(e) => Some(Err(-e)),
            }
        }),
        Err(_) => Some(Err(-ARMU_ERRNO_EIO)),
    };
    match found.unwrap_or(Err(-ECONNREFUSED)) {
        Ok(s) => {
            if let Some(e) = table.ends.get_mut(slot) {
                *e = Some(End::Open(s));
            }
            slot as i32
        }
        Err(e) => {
            state.release(2 * SOCKET_COST);
            e
        }
    }
}

// armu_linux_conn_read: the bytes the guest wrote, out of the queue of the end.
pub(crate) fn read(state: &HostState, end: i32, buf: &mut [u8]) -> i32 {
    let s = match open(state, end) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let n = s.with(|st| {
        // What the guest wrote before its reset is read first, then the reset, as the guest's own side of a socket does.
        if st.broken && (st.rx.is_empty() || buf.is_empty()) {
            return -ECONNRESET;
        }
        let n = buf.len().min(st.rx.len()).min(CAP);
        if n == 0 {
            return if buf.is_empty() || st.fin || st.rd_shut { 0 } else { -ARMU_ERRNO_EAGAIN };
        }
        for (to, from) in buf.iter_mut().zip(st.rx.copy(0, n)) {
            *to = from;
        }
        // Internet sockets carry no descriptor, so the bytes leave nothing behind.
        let _ = st.rx.take(n);
        n as i32
    });
    if n > 0 {
        state.release(n as u64);
    }
    n
}

// armu_linux_conn_write: bytes for the guest, into the queue of the socket it accepted (or will accept), while that has room.
pub(crate) fn write(state: &HostState, size: u64, end: i32, bytes: &[u8]) -> i32 {
    let s = match open(state, end) {
        Ok(s) => s,
        Err(e) => return e,
    };
    let whole = bytes.len().min(CAP);
    let (answer, peer) = s.with(|st| match st.peer.upgrade() {
        _ if st.broken => (-ECONNRESET, None),
        Some(peer) if !st.wr_shut && !st.gone && !st.peer_rd_shut => (0, Some(peer)),
        // A guest that shut its reading down drops what arrives.
        Some(_) if !st.wr_shut && !st.gone => (whole as i32, None),
        _ => (-ARMU_ERRNO_EPIPE, None),
    });
    let Some(peer) = peer else { return answer };
    let n = whole.min(peer.with(|st| CAP.saturating_sub(st.rx.len())));
    if n == 0 {
        return if whole == 0 { 0 } else { -ARMU_ERRNO_EAGAIN };
    }
    if !charge(state, size, n as u64) {
        return -ARMU_ERRNO_ENOMEM;
    }
    let _ = peer.with(|st| st.rx.push(bytes.get(..n).unwrap_or_default(), None, Vec::new(), false));
    n as i32
}

// armu_linux_conn_poll: the events of the end, in the bits of armu_host.poll, which are the socket's own.
pub(crate) fn poll(state: &HostState, end: i32, events: u32) -> i32 {
    let asked = events as u16 & (POLLIN | POLLOUT);
    match open(state, end) {
        Ok(s) => s.poll(asked | POLLRDHUP) as i32,
        Err(e) if e == -ECONNRESET => (asked | POLLERR | POLLHUP) as i32,
        Err(e) => e,
    }
}

// armu_linux_conn_shutdown: the end of a direction, or the reset of the connection.
pub(crate) fn shutdown(state: &HostState, end: i32, how: u32) -> i32 {
    if how > ARMU_HOST_SHUT_RESET {
        return -ARMU_ERRNO_EINVAL;
    }
    let s = match open(state, end) {
        Ok(s) => s,
        Err(e) if e == -ECONNRESET => return 0,
        Err(e) => return e,
    };
    if how != ARMU_HOST_SHUT_RESET {
        // The bits of Sock::shut_down are the value of Linux plus one.
        s.shut_down((how + 1) as u8);
        return 0;
    }
    reset(&s, state);
    if let Ok(mut table) = state.inbound.try_borrow_mut() {
        if let Some(e) = usize::try_from(end).ok().and_then(|i| table.ends.get_mut(i)) {
            *e = Some(End::Reset);
        }
    }
    0
}

// armu_linux_conn_close: the socket of the end closes as the socket of a process does, and the end is free for the next connect.
pub(crate) fn close(state: &HostState, end: i32) -> i32 {
    let Ok(mut table) = state.inbound.try_borrow_mut() else { return -ARMU_ERRNO_EIO };
    let taken = usize::try_from(end).ok().and_then(|i| table.ends.get_mut(i)).and_then(|e| e.take());
    drop(table);
    match taken {
        Some(End::Open(s)) => s.close(state),
        Some(End::Reset) => {}
        None => return -ARMU_ERRNO_EBADF,
    }
    0
}

// The run has ended (ARMU_LINUX_EXIT, ARMU_LINUX_SIGNAL or ARMU_LINUX_STOP): the guest is gone as after the close of its sockets, so every end reads what was
// written to it and then the end of the stream.
pub(crate) fn over(state: &HostState) {
    let Ok(table) = state.inbound.try_borrow() else { return };
    for end in table.ends.iter().flatten() {
        if let End::Open(s) = end {
            s.peer_closed(false);
        }
    }
}

// The run was restored from a snapshot: the clients are not there, so every connection of theirs is reset and no end is open.
pub(crate) fn after_restore(state: &HostState) {
    let ends = state.inbound.try_borrow_mut().map(|mut table| std::mem::take(&mut table.ends)).unwrap_or_default();
    for end in ends.into_iter().flatten() {
        if let End::Open(s) = end {
            reset(&s, state);
        }
    }
}
