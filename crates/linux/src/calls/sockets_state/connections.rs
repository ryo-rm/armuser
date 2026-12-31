#![forbid(unsafe_code)]

use super::*;
impl Sock {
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

    fn inherit(&self, listener: &Sock) {
        listener.view(|l| {
            self.with(|s| {
                s.passcred = l.passcred;
                s.passsec = l.passsec;
                if !listener.local() {
                    s.congestion.clone_from(&l.congestion);
                    s.device.clone_from(&l.device);
                    s.timeouts = l.timeouts;
                    s.fastopen = l.fastopen;
                    s.rcvbuf_locked = l.rcvbuf_locked;
                    (s.reuseaddr, s.keepalive, s.nodelay, s.cork, s.keep, s.linger, s.v6only, s.bufs) =
                        (l.reuseaddr, l.keepalive, l.nodelay, l.cork, l.keep, l.linger, l.v6only, l.bufs);
                    s.kept.extend(l.kept.iter().filter(|&&(level, option, _)| armuser_linux_logic::sockets::scalar::inherited(level, option)));
                }
            })
        });
    }
    // Makes the connection of client to listener, which has room: the listener's side is a new socket in its queue, named `at` (the address the
    // client asked for), and the client is named `from`. The cost of the new socket is the caller's to charge.
    pub(super) fn establish(client: &Rc<Sock>, listener: &Rc<Sock>, at: Addr, from: Addr) {
        let cred = client.view(|c| c.cred);
        let server = match listener.family {
            AF_UNIX => Sock::new_local(listener.kind, cred),
            family => Sock::new(family, cred),
        };
        server.inherit(listener);
        server.with(|s| {
            s.unaccepted = true;
            s.phase = Phase::Connected;
            s.local = at.clone();
            s.remote = from.clone();
            s.peer = Rc::downgrade(client);
            s.peer_cred = Some(cred);
        });
        client.with(|c| {
            c.phase = Phase::Connected;
            c.local = from;
            c.remote = at;
            c.peer = Rc::downgrade(&server);
            c.peer_cred = Some(listener.view(|l| l.cred));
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
    pub(in crate::syscall::calls) fn waiting(&self) -> Vec<Rc<Sock>> {
        self.view(|st| if let Phase::Listening { queue, .. } = &st.phase { queue.iter().cloned().collect() } else { Vec::new() })
    }
    // Whether the queue of a listener has room for one more connection.
    pub(super) fn has_room(&self) -> bool {
        self.view(|st| matches!(&st.phase, Phase::Listening { limit, queue, .. } if queue.len() < *limit))
    }

    // The listener has room again, or may have: the connects in progress are made, the oldest first, while there is room.
    pub(crate) fn admit(self: &Rc<Sock>) {
        while self.has_room() {
            let next = self.with(|st| if let Phase::Listening { knocking, .. } = &mut st.phase { knocking.pop_front() } else { None });
            let Some(next) = next else { return };
            let Some(client) = next.upgrade() else { continue };
            let Some((at, from)) = client.view(|st| if let Phase::Connecting(at) = &st.phase { Some((at.clone(), st.local.clone())) } else { None })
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
            core::mem::take(&mut st.prepaid)
        });
        if prepaid {
            state.release(SOCKET_COST);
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
    pub(in crate::syscall::calls) fn peer_closed(&self, how: Close) {
        let reset = how == Close::Reset;
        let messages = self.packets();
        self.with(|st| {
            st.gone = true;
            if reset {
                st.broken = !messages;
                st.err = ECONNRESET;
                st.unix_reset = self.local() && !messages;
            }
            st.fin |= messages || !reset;
        });
    }

    // The connections that wait to be accepted are reset and the ones that wait for room are refused.
    pub(crate) fn stop_listening(&self, state: &HostState) {
        let (queue, knocking) = self.with(|st| match core::mem::replace(&mut st.phase, Phase::Fresh) {
            Phase::Listening { queue, knocking, .. } => (queue, knocking),
            other @ (Phase::Fresh | Phase::Connecting(_) | Phase::Connected) => {
                st.phase = other;
                Default::default()
            }
        });
        for waiting in queue {
            // The queue is dropped here, outside the borrow: the files in it close.
            let (peer, unread) = waiting.with(|st| (core::mem::take(&mut st.peer).upgrade(), core::mem::take(&mut st.rx)));
            state.release(unread.cost().saturating_add(SOCKET_COST));
            if let Some(peer) = peer {
                peer.peer_closed(Close::Reset);
            }
        }
        for client in knocking.iter().filter_map(|c| c.upgrade()) {
            client.refuse(state);
        }
    }
    pub(crate) fn disconnect_tcp(&self, h: &Host) {
        self.stop_listening(h.state());
        if let Some(fd) = self.stream(h.state()) {
            h.shutdown(fd, ARMU_HOST_SHUT_RESET);
            h.close(fd);
        }
        let (peer, unread, prepaid) = self.with(|st| {
            st.phase = Phase::Fresh;
            st.stream = None;
            st.local = st.bound.clone();
            st.remote = Addr::None;
            st.peer_cred = None;
            st.err = 0;
            (st.rd_shut, st.wr_shut, st.peer_rd_shut, st.fin) = (false, false, false, false);
            (st.gone, st.broken, st.refused, st.told) = (false, false, false, false);
            (core::mem::take(&mut st.peer).upgrade(), core::mem::take(&mut st.rx), core::mem::take(&mut st.prepaid))
        });
        h.state().release(unread.cost().saturating_add(if prepaid { SOCKET_COST } else { 0 }));
        if let Some(peer) = peer {
            // A later close of the old peer must not affect the next connection.
            peer.with(|st| st.peer = Weak::new());
            peer.peer_closed(Close::Reset);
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
            let peer = core::mem::take(&mut st.peer).upgrade().filter(|_| self.kind != SOCK_DGRAM);
            (peer, held, unreceived, reset, core::mem::take(&mut st.prepaid))
        });
        state.release(held.saturating_add(SOCKET_COST).saturating_add(if prepaid { SOCKET_COST } else { 0 }));
        if let Some(peer) = peer {
            peer.peer_closed(if reset { Close::Reset } else { Close::End });
        }
        passing_state::release(state, unreceived);
    }
}
