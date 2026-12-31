#![forbid(unsafe_code)]

mod interface;
use super::datagrams_state::Datagram;
use super::sockets_state::{Cred, Sock};
use crate::answer::Answer;
use crate::syscall::*;
use crate::Proc;
use alloc::collections::VecDeque;
use alloc::rc::{Rc, Weak};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::sockets::address::{NetlinkAddr, AF_NETLINK};
use armuser_linux_logic::sockets::create::NetlinkType;
pub(crate) use armuser_linux_logic::sockets::netlink::interface::{
    SIOCGIFADDR, SIOCGIFBRDADDR, SIOCGIFCONF, SIOCGIFDSTADDR, SIOCGIFFLAGS, SIOCGIFHWADDR, SIOCGIFINDEX, SIOCGIFMAP, SIOCGIFMETRIC, SIOCGIFMTU,
    SIOCGIFNAME, SIOCGIFNETMASK, SIOCGIFTXQLEN,
};
use armuser_linux_logic::sockets::netlink::{Dump, Requests, Waiting};
use armuser_linux_logic::sockets::transfer::{total, Parts};
use core::cell::{Cell, RefCell};

const SEND_MAX: u64 = 212992 - 32;
const WAITING_MAX: usize = 64;
#[derive(Default)]
pub(crate) struct Netlink {
    raw: bool,
    pub(crate) protocol: i32,
    portid: Cell<u32>,
    groups: Cell<u32>,
    queue: RefCell<VecDeque<Waiting>>,
}

// The sockets of the run, for the ports they hold.
#[derive(Default)]
pub(crate) struct Global {
    socks: Vec<Weak<Sock>>,
}

impl Global {
    fn live(&mut self) -> Vec<Rc<Sock>> {
        self.socks.retain(|s| s.strong_count() != 0);
        self.socks.iter().filter_map(|s| s.upgrade()).collect()
    }
    fn used(&mut self, portid: u32, protocol: i32) -> bool {
        self.live().iter().any(|s| s.netlink().is_some_and(|n| n.protocol == protocol && n.portid.get() == portid))
    }
    fn free(&mut self, pid: u32, protocol: i32) -> u32 {
        let mut candidate = pid.max(1);
        let mut rover = -4097i32;
        while self.used(candidate, protocol) {
            candidate = rover.cast_unsigned();
            rover = rover.wrapping_sub(1);
        }
        candidate
    }
}

impl Sock {
    pub(crate) fn new_netlink(kind: NetlinkType, protocol: i32, cred: Cred) -> Rc<Sock> {
        let mut s = Sock::new(AF_NETLINK, cred);
        if let Some(own) = Rc::get_mut(&mut s) {
            own.datagram = Some(Datagram::of_netlink(Netlink { protocol, raw: kind == NetlinkType::Raw, ..Default::default() }));
        }
        // net.core.wmem_default and rmem_default, which a datagram socket has.
        s.with(|st| st.bufs = [212992; 2]);
        s
    }
    pub(crate) fn netlink(&self) -> Option<&Netlink> {
        self.datagram.as_ref().and_then(|d| d.netlink.as_ref())
    }
    pub(crate) fn netlink_type(&self) -> Option<i32> {
        self.netlink().map(|n| if n.raw { 3 } else { 2 })
    }
    pub(crate) fn netlink_unread(&self) -> bool {
        self.netlink().is_some_and(|n| n.queue.try_borrow().is_ok_and(|q| !q.is_empty()))
    }
    pub(super) fn netlink_name(&self) -> Vec<u8> {
        let (port, groups) = match self.netlink() {
            Some(n) => (n.portid.get(), n.groups.get()),
            None => (0, 0),
        };
        NetlinkAddr { pid: port, groups }.encode()
    }
    pub(crate) fn drop_netlink(&self, state: &HostState) {
        if let Some(n) = self.netlink() {
            if let Ok(mut q) = n.queue.try_borrow_mut() {
                state.release(q.drain(..).fold(0u64, |total, w| total.saturating_add(w.cost())));
            }
        }
    }
}

impl Proc {
    pub(super) fn netlink_new(&mut self, kind: NetlinkType, protocol: i32) -> Rc<Sock> {
        let s = Sock::new_netlink(kind, protocol, self.cred());
        if let Ok(mut global) = self.h.state().netlink.try_borrow_mut() {
            global.live();
            global.socks.push(Rc::downgrade(&s));
        }
        s
    }

    fn netlink_autobind(&mut self, s: &Rc<Sock>) {
        let Some(n) = s.netlink() else { return };
        if n.portid.get() != 0 {
            return;
        }
        let pid = self.cred().pid;
        if let Ok(mut global) = self.h.state().netlink.try_borrow_mut() {
            n.portid.set(global.free(pid, n.protocol));
        }
    }

    pub(super) fn netlink_bind(&mut self, s: &Rc<Sock>, NetlinkAddr { pid, groups }: NetlinkAddr) -> Result<(), Errno> {
        let n = s.netlink().ok_or(Errno::EINVAL)?;
        if n.portid.get() != 0 {
            if pid != n.portid.get() {
                return Err(Errno::EINVAL);
            }
        } else if pid == 0 {
            self.netlink_autobind(s);
        } else {
            let Ok(mut global) = self.h.state().netlink.try_borrow_mut() else { return Err(Errno::EIO) };
            if global.used(pid, n.protocol) {
                return Err(Errno::EADDRINUSE);
            }
            n.portid.set(pid);
        }
        n.groups.set(groups);
        Ok(())
    }

    pub(super) fn netlink_connect(&mut self, s: &Rc<Sock>, raw: &[u8]) -> Answer {
        if raw.starts_with(&[0, 0]) {
            return Ok(0);
        }
        let peer = NetlinkAddr::parse(raw)?;
        if peer.pid != 0 || peer.groups != 0 {
            return Err(Errno::EPERM.into());
        }
        self.netlink_autobind(s);
        Ok(0)
    }

    pub(super) fn netlink_send(&mut self, s: &Rc<Sock>, parts: Parts<'_>, name: Option<(u64, u64)>) -> Answer {
        let socket = s.netlink().ok_or(Errno::EINVAL)?;
        if let Some((addr, len)) = name {
            let peer = NetlinkAddr::parse(&self.socket_bytes(addr, len)?)?;
            if peer.groups != 0 {
                return Err(Errno::EPERM.into());
            }
            if peer.pid != 0 {
                self.netlink_autobind(s);
                let held = self.h.state().netlink.try_borrow_mut().is_ok_and(|mut g| g.used(peer.pid, socket.protocol));
                return Err(if held { Errno::EPERM } else { Errno::ECONNREFUSED }.into());
            }
        }
        let total = total(parts);
        if total == 0 {
            return Err(Errno::ENODATA.into());
        }
        self.netlink_autobind(s);
        if total > SEND_MAX {
            return Err(Errno::EMSGSIZE.into());
        }
        let data = self.gather_message(parts, total)?;
        self.netlink_requests(socket, &data)?;
        Ok(total)
    }

    fn netlink_requests(&self, socket: &Netlink, data: &[u8]) -> Result<(), Errno> {
        let mut queue = socket.queue.try_borrow_mut().map_err(|_| Errno::EIO)?;
        for request in Requests(data) {
            if queue.len() >= WAITING_MAX {
                return Err(Errno::ENOBUFS);
            }
            let state = if queue.iter().any(|w| w.then.is_some()) { Dump::Busy } else { Dump::Ready };
            let port = socket.portid.get();
            let answer =
                if socket.protocol == 4 { request.diagnostic(state, port, |dump| self.unix_rows(0, Some(dump))) } else { request.reply(state, port) };
            if !self.charge(answer.cost()) {
                return Err(Errno::ENOBUFS);
            }
            answer.enqueue(&mut queue);
        }
        Ok(())
    }

    pub(crate) fn netlink_take(&mut self, s: &Rc<Sock>) -> Option<Vec<u8>> {
        let n = s.netlink()?;
        let mut q = n.queue.try_borrow_mut().ok()?;
        let first = q.pop_front()?;
        self.h.state().release(byte_count(first.bytes.len()));
        if let Some(done) = first.then {
            q.push_back(Waiting { bytes: done, then: None });
        }
        Some(first.bytes)
    }
}
