#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::io::Mode;
use armuser_linux_logic::sockets::address::Address;

enum PathKind {
    Missing,
    Socket,
}

struct HostPath<'a> {
    path: Vec<u8>,
    given: &'a [u8],
    kind: PathKind,
}

impl HostPath<'_> {
    fn unavailable(&self, p: &Proc) -> Halt {
        match self.kind {
            PathKind::Missing => Errno::ENOENT.into(),
            PathKind::Socket => p.limit_halt("connect", TO_HOST_SOCKET, ""),
        }
    }
}

impl Proc {
    pub(super) fn connect_call(&mut self, args: Args) -> Answer {
        let q = Address::parse(args)?;
        let (file, s) = self.socket_at(q.fd)?;
        if s.view(|st| st.fastopen && matches!(st.phase, Phase::Fresh)) {
            return Err(self.limit_halt("connect", FAST_OPEN_CONNECT, ""));
        }
        let mode = if u64::from(file.status.get()) & O_NONBLOCK == 0 { Mode::Blocking } else { Mode::Nonblocking };
        self.connect_to(&s, q, mode)
    }

    pub(super) fn connect_to(&mut self, s: &Rc<Sock>, q: Address, mode: Mode) -> Answer {
        if s.datagram.is_some() {
            return self.datagram_connect(s, q);
        }
        if s.kind == SOCK_DGRAM {
            return self.packet_connect(s, q);
        }
        if s.local() && !(3..=110).contains(&q.len) {
            return Err(Errno::EINVAL.into());
        }
        let raw = self.socket_bytes(q.addr, q.len)?;
        if s.local() {
            return self.connect_local_name(s, Local::parse(&raw)?, mode);
        }
        if raw.starts_with(&[0, 0]) {
            return Err(self.limit_halt("connect", "to the family AF_UNSPEC", ""));
        }
        let to = Inet::parse(s.family, &raw)?;
        if let Some(result) = self.connect_phase(s, mode) {
            return result;
        }
        if let Some(e) = s.destination_error(&Addr::from(to)) {
            return Err(e.into());
        }
        if Addr::from(to).outside() {
            self.connect_remote(s, to, mode)
        } else {
            self.connect_loopback(s, to, mode)
        }
    }

    // An asynchronous result is reported once. A second connect then sees an established
    // socket or can start over after a refusal.
    fn connect_phase(&self, s: &Sock, mode: Mode) -> Option<Answer> {
        s.settle(&self.h);
        // Probing an established stream after restore reports a reset. A nonblocking
        // connect still owes the caller the completion of the original attempt.
        let waits = mode == Mode::Blocking && (s.stream(self.h.state()).is_some() || !s.local());
        s.with(|st| match st.phase {
            Phase::Connected if core::mem::take(&mut st.told) => {
                let error = core::mem::take(&mut st.err);
                Some(if st.broken { Err(connection_error(error)) } else { Ok(0) })
            }
            Phase::Connected | Phase::Listening { .. } => Some(Err(Errno::EISCONN.into())),
            Phase::Connecting(_) if waits => Some(Err(Halt::RETRY)),
            Phase::Connecting(_) => Some(Err(Errno::EALREADY.into())),
            Phase::Fresh if st.refused => {
                st.refused = false;
                Some(Err(connection_error(core::mem::take(&mut st.err))))
            }
            Phase::Fresh => None,
        })
    }

    fn connect_remote(&self, s: &Rc<Sock>, to: Inet, mode: Mode) -> Answer {
        if s.view(|st| st.local.is_loopback()) {
            return Err(self.limit_halt("connect", BOUND_OUTSIDE, ""));
        }
        let unavailable = || self.limit_halt("connect", OUTSIDE, "");
        if !self.h.has_streams() {
            return Err(unavailable());
        }
        let stream = self.h.connect(ARMU_HOST_STREAM_TCP, &to.host_name());
        if stream == Errno::ENOSYS.get().saturating_neg() {
            return Err(unavailable());
        }
        if stream < 0 {
            return Err(host_failure(stream));
        }
        if self.h.connect_status(stream) == Errno::ENOSYS.get().saturating_neg() {
            self.h.close(stream);
            return Err(unavailable());
        }
        if s.view(|st| st.local == Addr::None) {
            let bound = self.h.state().sockets.try_borrow_mut().is_ok_and(|mut g| g.bind_inet(s, Inet { ip: Addr::any(s.family), port: 0 }).is_ok());
            if !bound {
                self.h.close(stream);
                return Err(Errno::EADDRNOTAVAIL.into());
            }
        }
        s.carry(stream, self, Addr::from(to));
        if mode == Mode::Nonblocking {
            return Err(Errno::EINPROGRESS.into());
        }
        self.connect_phase(s, mode).unwrap_or(Err(Halt::RETRY))
    }

    fn connect_loopback(&self, s: &Rc<Sock>, to: Inet, mode: Mode) -> Answer {
        if !self.charge(SOCKET_COST) {
            return Err(Errno::ENOBUFS.into());
        }
        let nonblock = mode == Mode::Nonblocking;
        let found = self.h.state().sockets.try_borrow_mut().map_err(|_| Errno::EIO)?.connect_inet(s, to, mode);
        match found {
            Connect::Done if nonblock => {
                s.with(|st| st.told = true);
                Err(Errno::EINPROGRESS.into())
            }
            Connect::Done => Ok(0),
            Connect::Full if nonblock => Err(Errno::EINPROGRESS.into()),
            Connect::Full => {
                self.h.state().release(SOCKET_COST);
                Err(Halt::RETRY)
            }
            Connect::Refused => {
                self.h.state().release(SOCKET_COST);
                if nonblock {
                    s.with(|st| (st.refused, st.err) = (true, Errno::ECONNREFUSED.get()));
                    Err(Errno::EINPROGRESS.into())
                } else {
                    Err(Errno::ECONNREFUSED.into())
                }
            }
            Connect::Fail(e) => {
                self.h.state().release(SOCKET_COST);
                Err(e.into())
            }
        }
    }

    fn connect_local_name(&mut self, s: &Rc<Sock>, name: Local<'_>, mode: Mode) -> Answer {
        self.name_for_credentials(s);
        if s.carried(self.h.state()) || s.view(|st| st.refused) {
            if let Some(result) = self.connect_phase(s, mode) {
                return result;
            }
        }
        if s.listening() {
            return Err(Errno::EINVAL.into());
        }
        if s.connected() {
            return Err(Errno::EISCONN.into());
        }
        match name {
            Local::Abstract(name) => {
                let listener = self.h.state().sockets.try_borrow().ok().and_then(|g| g.at_name(name, s.kind));
                self.join_listener(s, listener, mode)
            }
            Local::Path(given) => self.connect_path(s, given, mode),
        }
    }

    fn connect_path(&mut self, s: &Rc<Sock>, given: &[u8], mode: Mode) -> Answer {
        let path = self.resolve_name(i64::from(AT_FDCWD), given).map_err(Halt::from_error)?;
        let path = self.physical(&path)?;
        let mut found = ArmuHostStat::default();
        let r = self.h.stat(&path, 0, &mut found);
        let missing = r == Errno::ENOENT.get().saturating_neg();
        if r < 0 && !missing {
            return Err(host_failure(r));
        }
        if missing && tail_of(given) != Tail::Name {
            return Err(Errno::ENOENT.into());
        }
        // Write access precedes the file type check.
        if !missing && !self.permits_fs(&found, 2) {
            return Err(Errno::EACCES.into());
        }
        if missing || found.mode & 0o170000 == 0o140000 {
            let kind = if missing { PathKind::Missing } else { PathKind::Socket };
            return self.connect_unix(s, HostPath { path, given, kind }, mode);
        }
        let listener = self.h.state().sockets.try_borrow().ok().and_then(|g| g.at_inode(found.ino)).filter(|_| found.mode & 0o170000 == 0o100000);
        self.join_listener(s, listener, mode)
    }

    fn join_listener(&mut self, s: &Rc<Sock>, listener: Option<Rc<Sock>>, mode: Mode) -> Answer {
        let listener = listener.ok_or(Errno::ECONNREFUSED)?;
        if listener.kind != s.kind {
            return Err(Errno::EPROTOTYPE.into());
        }
        if !listener.listening() || listener.refusing() {
            return Err(Errno::ECONNREFUSED.into());
        }
        if !self.charge(SOCKET_COST) {
            return Err(Errno::ENOBUFS.into());
        }
        let cred = self.cred();
        s.with(|st| st.cred = cred);
        if connect_local(s, &listener) {
            return Ok(0);
        }
        self.h.state().release(SOCKET_COST);
        match mode {
            Mode::Nonblocking => Err(Errno::EAGAIN.into()),
            Mode::Blocking => Err(self.socket_pause(s, Direction::Send)),
        }
    }

    fn connect_unix(&self, s: &Sock, name: HostPath<'_>, mode: Mode) -> Answer {
        if s.packets() || !self.h.has_streams() {
            return Err(name.unavailable(self));
        }
        let stream = self.h.connect(ARMU_HOST_STREAM_UNIX, &name.path);
        if stream == Errno::ENOSYS.get().saturating_neg() {
            return Err(name.unavailable(self));
        }
        if stream == Errno::ENOENT.get().saturating_neg() || stream == Errno::ENETUNREACH.get().saturating_neg() {
            return Err(match name.kind {
                PathKind::Missing => Errno::ENOENT,
                PathKind::Socket => Errno::ECONNREFUSED,
            }
            .into());
        }
        if stream < 0 {
            return Err(host_failure(stream));
        }
        if self.h.connect_status(stream) == Errno::ENOSYS.get().saturating_neg() {
            self.h.close(stream);
            return Err(name.unavailable(self));
        }
        s.carry(stream, self, Addr::Path(name.given.to_vec()));
        if mode == Mode::Nonblocking {
            s.settle(&self.h);
            if s.view(|st| matches!(st.phase, Phase::Connecting(_))) {
                return Err(Errno::EINPROGRESS.into());
            }
        }
        self.connect_phase(s, mode).unwrap_or(Err(Halt::RETRY))
    }

    pub(in crate::syscall::calls) fn physical(&self, path: &[u8]) -> Result<Vec<u8>, Halt> {
        let Some(cut) = path.iter().rposition(|&c| c == b'/') else { return Ok(path.to_vec()) };
        let dir = path.get(..cut).unwrap_or_default();
        // The host can serve a path even if its directory is missing.
        let mut joined = if cut == 0 {
            Vec::new()
        } else {
            match self.canonical(dir) {
                Ok(dir) => dir,
                Err(e) if e == Errno::ENOENT.negated() => dir.to_vec(),
                Err(e) => return Err(Halt::from_error(e)),
            }
        };
        joined.extend_from_slice(path.get(cut..).unwrap_or_default());
        self.follow_end(&joined).map_err(Halt::from_error)
    }
}

fn connection_error(error: i32) -> Halt {
    if error == 0 {
        Errno::ECONNABORTED.into()
    } else {
        Halt::from_error(i64::from(error).wrapping_neg())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Shared;
    use crate::{GUEST_LO, PAGE};

    #[test]
    fn a_nonblocking_refusal_is_reported_once() {
        let host = Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        assert!(p.mem.take(GUEST_LO, PAGE));
        let fd = u64::try_from(p.test_call(198, [2, 1 | O_NONBLOCK, 0, 0, 0, 0])).unwrap();
        p.put(GUEST_LO, &Addr::Inet(LOOPBACK4, 8123).encode(AF_INET)).unwrap();
        let args = [fd, GUEST_LO, 16, 0, 0, 0];
        assert_eq!(p.test_call(203, args), Errno::EINPROGRESS.negated());
        assert_eq!(p.test_call(203, args), Errno::ECONNREFUSED.negated());
        assert_eq!(p.test_call(203, args), Errno::EINPROGRESS.negated());
    }
}
