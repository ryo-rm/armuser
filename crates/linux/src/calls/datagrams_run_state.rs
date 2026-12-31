#![forbid(unsafe_code)]

use super::datagrams_state::PacketInfo;
use super::sockets_state::{Addr, Sock};
use crate::host::HostState;
use crate::Proc;
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::sockets::address::is_v4;
use armuser_linux_logic::sockets::queue::{datagram_size, Route};
use armuser_linux_logic::sockets::Access;

struct Queued {
    from: Addr,
    bytes: Vec<u8>,
    size: u64,
    info: Option<PacketInfo>,
}

#[derive(Default)]
pub(super) struct Inbox {
    items: VecDeque<Queued>,
    size: u64,
}

impl Sock {
    // SO_RCVBUF counts allocation buckets. The run pays only for stored bytes.
    pub(super) fn enqueue(&self, p: &Proc, from: Addr, data: (Vec<u8>, Option<PacketInfo>)) -> bool {
        let Some(d) = &self.datagram else { return false };
        let limit = self.view(|st| {
            let [_, receive] = st.bufs;
            u64::try_from(receive).unwrap_or_default()
        });
        let (bytes, info) = data;
        let size = datagram_size(bytes.len());
        let Ok(mut inbox) = d.inbox.try_borrow_mut() else { return false };
        let next = inbox.size.saturating_add(size);
        if next > limit || !p.charge(byte_count(bytes.len())) {
            return false;
        }
        inbox.size = next;
        inbox.items.push_back(Queued { from, bytes, size, info });
        self.wake_readers();
        true
    }

    pub(super) fn queued_length(&self) -> Option<usize> {
        self.datagram.as_ref()?.inbox.try_borrow().ok()?.items.front().map(|q| q.bytes.len())
    }

    pub(super) fn has_queued(&self) -> bool {
        self.queued_length().is_some()
    }

    pub(super) fn dequeue(&self, state: &HostState, access: Access, mut skip: usize) -> Option<(Addr, Vec<u8>)> {
        let d = self.datagram.as_ref()?;
        let mut inbox = d.inbox.try_borrow_mut().ok()?;
        if access == Access::Peek {
            for q in &inbox.items {
                if skip == 0 || skip < q.bytes.len() {
                    d.info.set(q.info);
                    return Some((q.from.clone(), q.bytes.get(skip..)?.to_vec()));
                }
                skip = skip.saturating_sub(q.bytes.len());
            }
            return None;
        }
        let q = inbox.items.pop_front()?;
        d.info.set(q.info);
        inbox.size = inbox.size.saturating_sub(q.size);
        state.release(byte_count(q.bytes.len()));
        Some((q.from, q.bytes))
    }

    pub(super) fn empty_queue(&self, state: &HostState) {
        if let Some(d) = &self.datagram {
            d.closed.set(true);
            if let Ok(mut inbox) = d.inbox.try_borrow_mut() {
                state.release(inbox.items.iter().fold(0u64, |n, q| n.saturating_add(byte_count(q.bytes.len()))));
                *inbox = Inbox::default();
            }
        }
    }
}

impl Proc {
    // A full queue drops a datagram without reporting a missing destination.
    pub(super) fn deliver(&self, s: &Rc<Sock>, to: &Addr, bytes: Vec<u8>) -> bool {
        let Some(route) = s.view(|st| Route::local(&st.local, to)) else { return false };
        let Ok(global) = self.h.state().datagrams.try_borrow() else { return false };
        let best = global
            .bound()
            .filter(|r| r.datagram.as_ref().is_some_and(|d| !d.closed.get()) && r.netlink().is_none())
            .filter_map(|r| r.view(|st| route.score(&st.local, &st.remote, st.stack())).map(|score| (score, r)))
            .max_by_key(|(score, _)| *score);
        let Some((_, receiver)) = best else { return false };
        let dst = route.to.ip;
        let (ttl, tos) =
            if is_v4(&dst) { (s.kept_value(0, 2, 64), s.kept_value(0, 1, 0)) } else { (s.kept_value(41, 16, 64), s.kept_value(41, 67, 0)) };
        let info = PacketInfo { dst, port: route.to.port, ttl, tos };
        receiver.enqueue(self, route.from, (bytes, Some(info)));
        true
    }
}
