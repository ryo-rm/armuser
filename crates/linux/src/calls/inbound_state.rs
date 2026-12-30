#![forbid(unsafe_code)]

// An incoming connection shares the guest's socket queues. Restoring the run
// resets its client end because the holder of the handle is outside the snapshot.
use super::passing_state::{Attachment, Fragment};
use super::sockets_state::{Connect, Cred, Phase, Sock, AF_INET, AF_INET6, CAP, LOOPBACK4, LOOPBACK6, POLLERR, POLLHUP, POLLRDHUP, SOCKET_COST};
use crate::events::{POLLIN, POLLOUT};
use crate::host::*;
use alloc::rc::Rc;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{byte_count, Mode};
use armuser_linux_logic::sockets::{address::Inet, create::Shutdown};
use core::mem::MaybeUninit;

// The most ends that are open at a time.
const ENDS: usize = 1024;
// Who made the connection, for the socket the guest accepts: no process of the run, which is what tells such a socket from the others (watch).
const NOBODY: Cred = Cred { pid: 0, uid: 0, gid: 0 };

enum End {
    Open(Rc<Sock>),
    // A reset remains visible until the handle closes.
    Reset,
}

#[derive(Default)]
pub(crate) struct Inbound {
    ends: Vec<Option<End>>,
}

// The socket of an end. Err is the answer of the call: the end is not open, or was reset here.
fn open(state: &HostState, end: i32) -> Result<Rc<Sock>, Errno> {
    let Ok(table) = state.inbound.try_borrow() else { return Err(Errno::EIO) };
    match usize::try_from(end).ok().and_then(|i| table.ends.get(i)) {
        Some(Some(End::Open(s))) => Ok(s.clone()),
        Some(Some(End::Reset)) => Err(Errno::ECONNRESET),
        _ => Err(Errno::EBADF),
    }
}

// The socket closes as one that lingers for 0 seconds does: its peer reads a reset.
fn reset(s: &Sock, state: &HostState) {
    s.with(|st| st.linger = [1, 0]);
    s.close(state);
}

// The host can wake a listener or a peer of an incoming connection. A wait here need not be a deadlock.
pub(crate) fn watch(s: &Sock, state: &HostState) {
    let outside = s.view(|st| match &st.phase {
        Phase::Listening { .. } => !s.local(),
        Phase::Connected => st.peer_cred.is_some_and(|c| c.pid == NOBODY.pid),
        Phase::Fresh | Phase::Connecting(_) => false,
    });
    if outside {
        state.host_wait.set(true);
    }
}

pub(crate) fn connect(state: &HostState, size: u64, port: u16) -> Result<i32, Errno> {
    let mut table = state.inbound.try_borrow_mut().map_err(|_| Errno::EIO)?;
    let index = table.ends.iter().position(Option::is_none).unwrap_or(table.ends.len());
    if index >= ENDS {
        return Err(Errno::EMFILE);
    }
    let handle = i32::try_from(index).map_err(|_| Errno::EMFILE)?;
    if index == table.ends.len() {
        table.ends.push(None)
    }
    let slot = table.ends.get_mut(index).ok_or(Errno::EIO)?;
    // Charge both endpoints before the listener can observe the connection.
    if !state.charge(size, 2 * SOCKET_COST) {
        return Err(Errno::ENOMEM);
    }
    match loopback(state, port) {
        Ok(s) => {
            *slot = Some(End::Open(s));
            Ok(handle)
        }
        Err(e) => {
            state.release(2 * SOCKET_COST);
            Err(e)
        }
    }
}

fn loopback(state: &HostState, port: u16) -> Result<Rc<Sock>, Errno> {
    let mut global = state.sockets.try_borrow_mut().map_err(|_| Errno::EIO)?;
    for (family, ip) in [(AF_INET, LOOPBACK4), (AF_INET6, LOOPBACK6)] {
        let s = Sock::new(family, NOBODY);
        match global.connect_inet(&s, Inet { ip, port }, Mode::Blocking) {
            Connect::Done => return Ok(s),
            Connect::Refused => continue,
            Connect::Full => return Err(Errno::EAGAIN),
            Connect::Fail(e) => return Err(e),
        }
    }
    Err(Errno::ECONNREFUSED)
}

pub(crate) fn read(state: &HostState, end: i32, buf: &mut [MaybeUninit<u8>]) -> Result<i32, Errno> {
    let s = open(state, end)?;
    let n = s.with(|st| Some(receive(st, buf))).unwrap_or(Ok(0))?;
    if n > 0 {
        state.release(u64::from(n.cast_unsigned()));
    }
    Ok(n)
}

fn receive(st: &mut super::sockets_state::State, buf: &mut [MaybeUninit<u8>]) -> Result<i32, Errno> {
    // What the guest wrote before its reset is read first, then the reset, as the guest's own side of a socket does.
    if st.broken && (st.rx.is_empty() || buf.is_empty()) {
        return Err(Errno::ECONNRESET);
    }
    let n = buf.len().min(st.rx.len()).min(CAP);
    if n == 0 {
        return if buf.is_empty() || st.fin || st.rd_shut { Ok(0) } else { Err(Errno::EAGAIN) };
    }
    let Some(bytes) = st.rx.window(0, n) else { return Err(Errno::EIO) };
    for (to, &from) in buf.iter_mut().zip(bytes.iter()) {
        to.write(from);
    }
    // Internet sockets carry no descriptor, so the bytes leave nothing behind.
    let _ = st.rx.take(n);
    Ok(i32::try_from(n).unwrap_or_default())
}

pub(crate) fn write(state: &HostState, size: u64, end: i32, bytes: &[u8]) -> Result<i32, Errno> {
    let s = open(state, end)?;
    let whole = bytes.len().min(CAP);
    let peer = s
        .with(|st| {
            Some(match st.peer.upgrade() {
                _ if st.broken => Err(Errno::ECONNRESET),
                Some(peer) if !st.wr_shut && !st.gone && !st.peer_rd_shut => Ok(Some(peer)),
                // A guest that shut its reading down drops what arrives.
                Some(_) if !st.wr_shut && !st.gone => Ok(None),
                _ => Err(Errno::EPIPE),
            })
        })
        .transpose()?;
    let peer = match peer {
        Some(Some(peer)) => peer,
        Some(None) => return Ok(i32::try_from(whole).unwrap_or_default()),
        None => return Ok(0),
    };
    let n = whole.min(peer.capacity().saturating_sub(peer.held()));
    if n == 0 {
        return if whole == 0 { Ok(0) } else { Err(Errno::EAGAIN) };
    }
    if !state.charge(size, byte_count(n)) {
        return Err(Errno::ENOMEM);
    }
    let _ = peer.with(|st| st.rx.push(bytes.get(..n).unwrap_or_default(), Attachment::default(), Fragment::First));
    Ok(i32::try_from(n).unwrap_or_default())
}

pub(crate) fn poll(state: &HostState, end: i32, events: u32) -> Result<i32, Errno> {
    let asked = u16::try_from(events & u32::from(POLLIN | POLLOUT)).unwrap_or_default();
    match open(state, end) {
        Ok(s) => Ok(i32::from(s.poll(asked | POLLRDHUP))),
        Err(Errno::ECONNRESET) => Ok(i32::from(asked | POLLERR | POLLHUP)),
        Err(e) => Err(e),
    }
}

pub(crate) fn shutdown(state: &HostState, end: i32, how: u32) -> Result<i32, Errno> {
    if how > ARMU_HOST_SHUT_RESET {
        return Err(Errno::EINVAL);
    }
    let s = match open(state, end) {
        Ok(s) => s,
        Err(Errno::ECONNRESET) => return Ok(0),
        Err(e) => return Err(e),
    };
    if how != ARMU_HOST_SHUT_RESET {
        let direction = Shutdown::parse(u64::from(how))?;
        s.shut_down(direction.bits());
        return Ok(0);
    }
    reset(&s, state);
    if let Ok(mut table) = state.inbound.try_borrow_mut() {
        if let Some(e) = usize::try_from(end).ok().and_then(|i| table.ends.get_mut(i)) {
            *e = Some(End::Reset);
        }
    }
    Ok(0)
}

pub(crate) fn close(state: &HostState, end: i32) -> Result<i32, Errno> {
    let Ok(mut table) = state.inbound.try_borrow_mut() else { return Err(Errno::EIO) };
    let taken = usize::try_from(end).ok().and_then(|i| table.ends.get_mut(i)).and_then(|e| e.take());
    drop(table);
    match taken {
        Some(End::Open(s)) => s.close(state),
        Some(End::Reset) => {}
        None => return Err(Errno::EBADF),
    }
    Ok(0)
}

// The run has ended (ARMU_LINUX_EXIT, ARMU_LINUX_SIGNAL or ARMU_LINUX_STOP): the guest is gone as after the close of its sockets, so every end reads what was
// written to it and then the end of the stream.
pub(crate) fn over(state: &HostState) {
    let Ok(table) = state.inbound.try_borrow() else { return };
    for end in table.ends.iter().flatten() {
        if let End::Open(s) = end {
            s.peer_closed(super::sockets_state::Close::End);
        }
    }
}

// The run was restored from a snapshot: the clients are not there, so every connection of theirs is reset and no end is open.
pub(crate) fn after_restore(state: &HostState) {
    let ends = state.inbound.try_borrow_mut().map(|mut table| core::mem::take(&mut table.ends)).unwrap_or_default();
    for end in ends.into_iter().flatten() {
        if let End::Open(s) = end {
            reset(&s, state);
        }
    }
}
