#![forbid(unsafe_code)]

use super::*;
use crate::answer::{signed_answer, Answer, Halt};
use armuser_linux_logic::io::{byte_count, Buffer};
use armuser_linux_logic::sockets::transfer::{remaining, total, Parts, SendMode, Signal};
use armuser_linux_logic::sockets::Direction;

pub(in crate::syscall::calls) struct SendRequest<'a> {
    pub parts: Parts<'a>,
    pub mode: SendMode,
    pub with: &'a mut Attachment,
}

struct Queued<'a> {
    peer: Rc<Sock>,
    sender: &'a Sock,
    with: &'a mut Attachment,
    fragment: Fragment,
}

impl Proc {
    pub(crate) fn socket_send(&mut self, f: &File, s: &Rc<Sock>, parts: Parts<'_>) -> Answer {
        let wait = if f.status.get() & 0o4000 != 0 { Mode::Nonblocking } else { Mode::Blocking };
        let mode = SendMode { wait, signal: Signal::Pipe };
        self.send_socket(s, SendRequest { parts, mode, with: &mut Attachment::default() })
    }

    pub(in crate::syscall::calls) fn send_socket(&mut self, s: &Rc<Sock>, q: SendRequest<'_>) -> Answer {
        inbound_state::watch(s, self.h.state());
        if s.datagram.is_some() {
            return self.datagram_send(s, q, Destination::CONNECTED);
        }
        if s.packets() {
            return self.packet_send(s, q, Destination::CONNECTED);
        }
        if let Some(fd) = s.live(&self.h).filter(|_| !s.view(|st| st.wr_shut)) {
            if !q.with.files.is_empty() {
                return Err(Errno::ETOOMANYREFS.into());
            }
            return self.send_host(s, fd, q);
        }
        self.send_queued(s, q)
    }

    fn send_queued(&mut self, s: &Sock, q: SendRequest<'_>) -> Answer {
        let total = total(q.parts).min(1 << 30);
        let mut done = core::mem::take(&mut self.th.wrote);
        // A shorter vector on retry cannot undo bytes already queued.
        if done > total {
            return Ok(done);
        }
        let (peer, room) = match s.gate() {
            Gate::Fail(halt) => return self.send_failure(halt, q.mode.signal, done),
            Gate::Discard => return Ok(total),
            Gate::Room(peer, room) => (peer, byte_count(room)),
        };
        let mut queue = Queued { peer, sender: s, with: q.with, fragment: Fragment::First };
        let mut room = room.min(total.saturating_sub(done));
        for (addr, len) in remaining(q.parts, done) {
            let want = len.min(room);
            if want == 0 {
                break;
            }
            let n = match self.queue_part(&mut queue, Buffer { addr, len: want }) {
                Ok(n) => n,
                Err(_) if done != 0 => return Ok(done),
                Err(e) => return Err(e.into()),
            };
            done = done.saturating_add(n);
            room = room.saturating_sub(n);
            if n < want {
                return Ok(done);
            }
        }
        if done == total {
            return Ok(done);
        }
        self.send_blocked(s, q.mode.wait, done)
    }

    fn queue_part(&self, q: &mut Queued<'_>, src: Buffer) -> Result<u64, Errno> {
        let n = if q.sender.local() { self.mem.room(src.addr, src.len) } else { src.len };
        if n == 0 {
            return Err(Errno::EFAULT);
        }
        let bytes = self.mem.read_vec(src.addr, n).ok_or(Errno::EFAULT)?;
        if !self.charge(n) {
            return Err(Errno::ENOBUFS);
        }
        let cred = q.with.cred.or_else(|| self.stamp(q.sender, &q.peer));
        let files = self.queue_rights(q.with).inspect_err(|_| self.h.state().release(n))?;
        let left = q.peer.with(|st| st.rx.push(bytes, Attachment { cred, files }, q.fragment));
        passing_state::release(self.h.state(), left);
        q.fragment = Fragment::More;
        Ok(n)
    }

    pub(in crate::syscall::calls) fn stamp(&self, s: &Sock, peer: &Sock) -> Option<Cred> {
        (s.view(|st| st.passcred) || peer.view(|st| st.passcred || st.unaccepted)).then(|| self.sender_cred())
    }

    fn send_failure(&mut self, halt: Halt, signal: Signal, done: u64) -> Answer {
        // Only a call that sent nothing can raise SIGPIPE.
        if done != 0 {
            return Ok(done);
        }
        if matches!(halt, Halt::Errno(Errno::EPIPE)) && signal == Signal::Pipe {
            self.broken_pipe();
        }
        Err(halt)
    }

    fn send_blocked(&mut self, s: &Sock, mode: Mode, done: u64) -> Answer {
        match mode {
            Mode::Nonblocking if done == 0 => Err(Errno::EAGAIN.into()),
            Mode::Nonblocking => Ok(done),
            Mode::Blocking => {
                self.th.wrote = done;
                Err(self.socket_pause(s, Direction::Send))
            }
        }
    }

    fn send_host(&mut self, s: &Sock, fd: i32, q: SendRequest<'_>) -> Answer {
        let total = total(q.parts).min(1 << 30);
        let mut done = core::mem::take(&mut self.th.wrote);
        for (mut addr, mut len) in remaining(q.parts, done) {
            while len != 0 && done < total {
                let want = len.min(total.saturating_sub(done)).min(byte_count(CAP));
                let n = self.mem.room(addr, want);
                let Some(bytes) = (n != 0).then(|| self.mem.read_vec(addr, n)).flatten() else {
                    return if done != 0 { Ok(done) } else { Err(Errno::EFAULT.into()) };
                };
                let r = self.h.write(fd, &bytes);
                if r == 0 || r == Errno::EAGAIN.get().saturating_neg() {
                    if q.mode.wait == Mode::Blocking {
                        self.h.state().host_wait.set(true)
                    }
                    return self.send_blocked(s, q.mode.wait, done);
                }
                if r < 0 {
                    self.h.close(fd);
                    s.over_host(r);
                    self.th.wrote = done;
                    return self.send_queued(s, q);
                }
                let wrote = u64::from(r.cast_unsigned());
                addr = addr.saturating_add(wrote);
                len = len.saturating_sub(wrote);
                done = done.saturating_add(wrote);
            }
        }
        Ok(done)
    }

    pub(crate) fn send_file_to_socket(&mut self, s: &Sock, output: &File, (input, fd, limit): (&File, i32, u64)) -> Answer {
        inbound_state::watch(s, self.h.state());
        if s.packets() {
            return Err(self.limit_halt("sendfile", "to a datagram or sequenced-packet socket", ""));
        }
        if s.carried(self.h.state()) {
            return Err(self.limit_halt("sendfile", "to a connection outside the run", ""));
        }
        let (peer, room) = match s.gate() {
            Gate::Fail(halt) => return self.send_failure(halt, Signal::Pipe, 0),
            Gate::Discard => (None, CAP),
            Gate::Room(peer, room) => (Some(peer), room),
        };
        if room == 0 && limit != 0 {
            if u64::from(output.status.get()) & crate::syscall::O_NONBLOCK != 0 {
                return Err(Errno::EAGAIN.into());
            }
            return Err(Halt::RETRY);
        }
        let mut buf = vec![0u8; room.min(CAP).min(usize::try_from(limit).unwrap_or(usize::MAX))];
        if !self.charge(byte_count(buf.len())) {
            return Err(Errno::ENOBUFS.into());
        }
        let got = self.h.read(fd, &mut buf);
        input.read_done(got);
        let kept = if let (Some(peer), Ok(n)) = (peer, usize::try_from(got)) {
            let bytes = buf.get(..n).unwrap_or_default();
            if !bytes.is_empty() {
                let cred = self.stamp(s, &peer);
                let left = peer.with(|st| st.rx.push(bytes, Attachment { cred, files: Vec::new() }, Fragment::First));
                passing_state::release(self.h.state(), left);
            }
            bytes.len()
        } else {
            0
        };
        self.h.state().release(byte_count(buf.len().saturating_sub(kept)));
        signed_answer(i64::from(got))
    }
}
// What a write finds.
enum Gate {
    Fail(Halt),
    // Nobody reads, and the writer is not told yet: the bytes go nowhere.
    Discard,
    Room(Rc<Sock>, usize),
}

impl Sock {
    fn gate(&self) -> Gate {
        let (answer, peer) = self.with(|st| match &st.phase {
            Phase::Connected if st.wr_shut => (Some(Gate::Fail(Errno::EPIPE.into())), None),
            // A reset, or the failure of a stream outside the run (ETIMEDOUT, EHOSTUNREACH, ...), is told once by its own name, with no SIGPIPE.
            Phase::Connected if st.broken && st.err != 0 && st.err != Errno::EPIPE.get() => {
                (Some(Gate::Fail(Halt::from_error(i64::from(core::mem::take(&mut st.err)).wrapping_neg()))), None)
            }
            Phase::Connected if st.broken => (Some(Gate::Fail(Errno::EPIPE.into())), None),
            Phase::Connected if self.local() && (st.gone || st.peer_rd_shut) => (Some(Gate::Fail(Errno::EPIPE.into())), None),
            // The internet families: the first write to a peer that closed goes out, and the answer to it breaks the connection.
            Phase::Connected if st.gone => {
                st.broken = true;
                st.err = Errno::EPIPE.get();
                (Some(Gate::Discard), None)
            }
            // A peer that shut its reading down drops what arrives.
            Phase::Connected if st.peer_rd_shut => (Some(Gate::Discard), None),
            Phase::Connected => (None, st.peer.upgrade()),
            // Not connected: the local family says so, the internet families answer as a connection that is over.
            Phase::Fresh | Phase::Listening { .. } | Phase::Connecting(_) => {
                (Some(Gate::Fail(if self.local() { Errno::ENOTCONN.into() } else { Errno::EPIPE.into() })), None)
            }
        });
        match (answer, peer) {
            (Some(answer), _) => answer,
            (None, Some(peer)) => {
                let room = peer.capacity().saturating_sub(peer.held());
                Gate::Room(peer, room)
            }
            (None, None) => Gate::Fail(Errno::EPIPE.into()),
        }
    }
}
