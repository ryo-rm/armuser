#![forbid(unsafe_code)]

use super::*;
impl Sock {
    // The host fd of the stream of a connection outside the run, while the host that made it serves the run. After a restore that host is gone, and
    // its numbers are not this host's to use or to close (host.h): the socket is a connection the peer reset.
    pub(crate) fn stream(&self, state: &HostState) -> Option<i32> {
        let (fd, epoch, _) = self.view(|st| st.stream)?;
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
    pub(crate) fn carry(&self, fd: i32, p: &Proc, to: Addr) {
        self.with(|st| {
            st.stream = Some((fd, p.h.state().epoch.get(), p.size));
            st.phase = Phase::Connecting(to);
            (st.refused, st.err) = (false, 0);
        });
    }
    // The stream is over with the errno e, and its host fd is the caller's to close. A connect in progress was refused with e; a connection that was
    // made is one whose peer is gone and that tells e once, which is the state a reset leaves a connection of the run in.
    // r is what the host answered, a negative errno that the layer does not trust: a value no errno has is EIO, and INT32_MIN cannot be negated.
    pub(crate) fn over_host(&self, r: i32) {
        self.over(r.checked_neg().filter(|e| (1..4096).contains(e)).unwrap_or(Errno::EIO.get()));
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
            r if r == Errno::EAGAIN.get().saturating_neg() => {}
            r => {
                h.close(fd);
                self.over_host(r);
            }
        }
    }
    // The same for a connect in progress only: a connection that is made tells its failure to the read or the write that meets it.
    pub(crate) fn settle(&self, h: &Host) {
        if self.view(|st| st.stream.is_some() && matches!(st.phase, Phase::Connecting(_))) {
            self.check(h);
        }
    }
    // The stream fd of a connection outside the run that is made and lives.
    pub(super) fn live(&self, h: &Host) -> Option<i32> {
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
        let (connecting, no_reads, no_writes) = self.view(|st| (matches!(st.phase, Phase::Connecting(_)), st.fin || st.rd_shut, st.wr_shut));
        if connecting {
            return 0;
        }
        let mut got = h.poll(fd, (if no_reads { 0 } else { events & POLLIN }) | (if no_writes { 0 } else { events & POLLOUT }));
        let low = self.poll_threshold();
        if low > 1 && got & POLLIN != 0 && got & (POLLERR | POLLHUP | POLLRDHUP) == 0 {
            if !self.buffer_host(h, fd, low) {
                return POLLERR;
            }
            if self.stream(h.state()).is_none() {
                return self.poll(events);
            }
            got &= !POLLIN;
        }
        let no_reads = no_reads || self.view(|st| st.fin);
        if self.held() >= low || got & (POLLHUP | POLLRDHUP) != 0 {
            got |= events & POLLIN;
        }
        let failed = got & POLLERR != 0;
        let ended = no_reads || failed || got & POLLRDHUP != 0;
        (got & (POLLIN | POLLOUT | POLLERR))
            | (if no_reads || failed { events & POLLIN } else { 0 })
            | (if no_writes || failed { events & POLLOUT } else { 0 })
            | (if ended { events & POLLRDHUP } else { 0 })
            | (if failed || got & POLLHUP != 0 || (ended && no_writes) { POLLHUP } else { 0 })
    }
    // The socket closes: the stream of a connection outside the run closes with it, with a reset when the socket lingers for 0 seconds.
    pub(super) fn drop_stream(&self, h: &Host) {
        let Some(fd) = self.stream(h.state()) else { return };
        // A kernel resets on a close with unread data, and peeked bytes are unread.
        if self.held() != 0 || self.view(|st| st.linger == [1, 0]) {
            h.shutdown(fd, ARMU_HOST_SHUT_RESET);
        }
        h.close(fd);
        self.with(|st| st.stream = None);
    }

    pub(super) fn poll_threshold(&self) -> usize {
        if self.local() {
            1
        } else {
            usize::try_from(self.kept_value(1, 18, 1)).unwrap_or(1)
        }
    }

    pub(in crate::syscall::calls) fn capacity(&self) -> usize {
        self.poll_threshold().max(CAP)
    }

    // The poll events the socket is ready for, of those asked. An error and a hang-up are told whatever was asked.
    pub(crate) fn poll(&self, events: u16) -> u16 {
        let low = self.poll_threshold();
        let (bits, peer) = self.view(|st| match &st.phase {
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
                let bits = (if st.rx.len() >= low || no_reads { events & POLLIN } else { 0 })
                    | (if no_reads { events & POLLRDHUP } else { 0 })
                    | (if st.broken || (no_reads && no_writes) { POLLHUP } else { 0 })
                    | (if st.err != 0 { POLLERR } else { 0 });
                (bits, if st.gone || st.broken { None } else { Some(st.peer.clone()) })
            }
        });
        // Writable while the peer's queue has room, and when nobody reads: the write that finds that out does not wait.
        let room = match peer {
            Some(peer) => peer.upgrade().is_none_or(|p| p.held() < p.capacity()),
            None => self.connected(),
        };
        bits | if room { events & POLLOUT } else { 0 }
    }

    // MSG_TRUNC on a TCP socket drops the bytes it counts. A stream of the local family does not look at the flag.
    pub(super) fn discards(&self, flags: u64) -> bool {
        flags & crate::syscall::calls::sockets::MSG_TRUNC != 0 && !self.local()
    }

    // The host exposes neither a peek nor a byte count. Poll and receive share this queue so that
    // checking a threshold never loses data. Each read is charged against the run's memory budget.
    pub(in crate::syscall::calls) fn buffer_host(&self, h: &Host, fd: i32, want: usize) -> bool {
        let Some((_, _, size)) = self.view(|st| st.stream) else { return false };
        while self.held() < want && !self.view(|st| st.fin || st.rd_shut) {
            let room = (want.saturating_sub(self.held())).min(CAP);
            if !h.state().charge(size, byte_count(room)) {
                return false;
            }
            let mut buf = vec![0u8; room];
            let r = h.read(fd, &mut buf);
            let got = buf.get(..usize::try_from(r).unwrap_or(0)).unwrap_or_default();
            h.state().release(byte_count(room.saturating_sub(got.len())));
            if !got.is_empty() {
                let left = self.with(|st| st.rx.push(got, Attachment { cred: Some(HOST_PEER), files: Vec::new() }, Fragment::First));
                passing_state::release(h.state(), left);
            } else if r == Errno::EAGAIN.get().saturating_neg() {
                h.state().host_wait.set(true);
                break;
            } else if r == 0 {
                self.with(|st| st.fin = true);
            } else {
                h.close(fd);
                self.over_host(r);
                break;
            }
        }
        true
    }

    pub(crate) fn closed_state(&self) -> bool {
        self.view(|st| st.tcp_info().first() == Some(&TCP_CLOSE))
    }

    // TIOCOUTQ. A kernel counts nothing for TCP, whose peer acknowledges at once.
    pub(crate) fn unsent(&self) -> u64 {
        if self.packets() {
            return self.wmem.get();
        }
        let peer = self.local().then(|| self.view(|st| st.peer.upgrade())).flatten();
        peer.map_or(0, |p| p.view(|st| byte_count(st.rx.len())))
    }

    // The bytes a read would find (FIONREAD).
    pub(crate) fn held(&self) -> usize {
        let first_alone = self.kind == SOCK_DGRAM;
        self.view(|st| if first_alone { st.rx.first_len() } else { st.rx.len() })
    }
}
