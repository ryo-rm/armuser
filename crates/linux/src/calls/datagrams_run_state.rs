// Datagrams between the sockets of the run, a part of datagrams_state.rs. A datagram to a loopback address goes to the receive queue of the socket
// bound where it points, in the same process or in another process of the run, and the host is not asked. A queue holds datagrams while their
// truesize (what a kernel charges for the buffer of each) fits the socket's SO_RCVBUF; a datagram that does not fit is dropped, as a kernel drops it,
// and the send succeeds. A reader that finds the queue empty waits as the layer's other waits do (Wait::Retry), so that a send by any thread wakes it
// at its next turn. A connected socket whose destination has no socket gets ECONNREFUSED at its next send or receive, as the kernel's ICMP error does.
use super::{Addr, Datagram};
use crate::host::HostState;
use crate::syscall::calls::sockets_state::{is_v4, Sock, ANY4, ANY6, LOOPBACK4, LOOPBACK6};
use crate::Proc;
use std::collections::VecDeque;
use std::rc::Rc;

pub(super) struct Queued {
    from: Addr,
    bytes: Vec<u8>,
    size: u64,
}

#[derive(Default)]
pub(super) struct Inbox {
    items: VecDeque<Queued>,
    size: u64,
}

// What a kernel charges a receive queue for a datagram of n bytes, as the pinned kernel did on the machine that recorded it: the buffer comes in the
// sizes of the allocator up to one that holds 16789 bytes, and beyond that it is the bytes and 960. The first element is where the next size starts.
fn truesize(n: usize) -> u64 {
    const SIZES: [(usize, u64); 6] = [(326, 960), (646, 1280), (1670, 2304), (3718, 4352), (7814, 8448), (16790, 16640)];
    SIZES.iter().find(|s| n < s.0).map_or(n as u64 + 960, |s| s.1)
}

impl Sock {
    // How well the socket takes a datagram sent from src to the address dst (a loopback address) at the port: None when it does not, 2 for the
    // address it is bound to, 1 for the wildcard address.
    fn takes_datagram(&self, dst: &[u8; 16], port: u16, src: &Addr) -> Option<u8> {
        self.with(|st| {
            let Addr::Inet(local, bound) = &st.local else { return None };
            if *bound != port || (st.remote != Addr::None && st.remote != *src) {
                return None;
            }
            if local == dst {
                Some(2)
            } else if (*local == ANY4 && is_v4(dst)) || (*local == ANY6 && (*dst == LOOPBACK6 || (is_v4(dst) && !st.v6only))) {
                Some(1)
            } else {
                None
            }
        })
    }
    // The datagram goes into the queue, unless the socket's buffer has no room for it. True when it did.
    fn enqueue(&self, d: &Datagram, from: Addr, bytes: Vec<u8>, state: &HostState, budget: u64) -> bool {
        let limit = self.with(|st| st.bufs[1]).max(0) as u64;
        let size = truesize(bytes.len());
        let Ok(mut inbox) = d.inbox.try_borrow_mut() else { return false };
        if inbox.size + size > limit || !state.charge(budget, bytes.len() as u64) {
            return false;
        }
        inbox.size += size;
        inbox.items.push_back(Queued { from, bytes, size });
        self.wake_readers();
        true
    }
    // The length of the datagram a receive would take first.
    pub(super) fn queued_length(&self) -> Option<usize> {
        self.datagram.as_ref()?.inbox.try_borrow().ok()?.items.front().map(|q| q.bytes.len())
    }
    pub(super) fn has_queued(&self) -> bool {
        self.queued_length().is_some()
    }
    // The datagram that arrived first: taken out of the queue, or copied when the receive only peeks.
    pub(super) fn dequeue(&self, state: &HostState, peek: bool) -> Option<(Addr, Vec<u8>)> {
        let mut inbox = self.datagram.as_ref()?.inbox.try_borrow_mut().ok()?;
        if peek {
            return inbox.items.front().map(|q| (q.from.clone(), q.bytes.clone()));
        }
        let q = inbox.items.pop_front()?;
        inbox.size -= q.size;
        state.release(q.bytes.len() as u64);
        Some((q.from, q.bytes))
    }
    // The socket closes: what it holds goes back to the budget, and no datagram is queued for it from then on.
    pub(super) fn empty_queue(&self, state: &HostState) {
        if let Some(d) = &self.datagram {
            d.closed.set(true);
            if let Ok(mut inbox) = d.inbox.try_borrow_mut() {
                state.release(inbox.items.iter().map(|q| q.bytes.len() as u64).sum());
                *inbox = Inbox::default();
            }
        }
    }
}

impl Proc {
    // The datagram that socket s sends to the loopback address to goes to the socket of the run that is bound there. False when none is.
    pub(super) fn deliver(&mut self, s: &Rc<Sock>, to: &Addr, bytes: Vec<u8>) -> bool {
        let Addr::Inet(dst, port) = to else { return false };
        let dst = match *dst {
            ANY4 => LOOPBACK4,
            ANY6 => LOOPBACK6,
            ip => ip,
        };
        let Addr::Inet(local, from_port) = s.with(|st| st.local.clone()) else { return false };
        // The address a datagram leaves from is the one its socket is bound to, or the loopback address of the family when the socket is not.
        let source = match local {
            ANY4 | ANY6 if is_v4(&dst) => LOOPBACK4,
            ANY4 | ANY6 => LOOPBACK6,
            ip => ip,
        };
        let from = Addr::Inet(source, from_port);
        let Ok(global) = self.h.state().datagrams.try_borrow() else { return false };
        // The socket bound to the address itself takes it before one bound to the wildcard address, and of equals the one bound last.
        let best = global
            .bound()
            .filter(|r| r.datagram.as_ref().is_some_and(|d| !d.closed.get()) && r.netlink().is_none())
            .filter_map(|r| r.takes_datagram(&dst, *port, &from).map(|score| (score, r)))
            .max_by_key(|(score, _)| *score);
        let Some((_, receiver)) = best else { return false };
        if let Some(d) = &receiver.datagram {
            receiver.enqueue(d, from, bytes, self.h.state(), self.size);
        }
        true
    }
}
