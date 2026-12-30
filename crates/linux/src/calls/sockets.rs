#![forbid(unsafe_code)]

// Sockets: the rows of the call table (table.rs) that belong to this group, one each, and their handlers. What a socket is and holds is in
// sockets_state.rs, and what a datagram socket does in datagrams_state.rs. The kernel's answers are in tests/e2e/linux/sockets.c.
use super::datagrams_state::{IPV6_RECVERR, IP_RECVERR, NOTHING_SENT, TO_HOST_SOCKET, TO_OUTSIDE};
use super::passing_state::{Attachment, Delivery};
use super::sockets_state::*;
use crate::answer::{Answer, Halt};
use crate::fetch::Named;
use crate::host::ARMU_HOST_CLOCK_MONOTONIC;
use crate::syscall::*;
use crate::{After, File, Proc, Special};
use alloc::rc::Rc;
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{Fd, Mode};
use armuser_linux_logic::sockets::address::{Address, Inet, Local};
use armuser_linux_logic::sockets::message::{receive_flags, Msg, ReceiveFrom, Vector};
use armuser_linux_logic::sockets::transfer::{SendMode, SendTo};
use armuser_linux_logic::sockets::Direction;

const FROM_NAMES: &[Named] = &[Named::Io(1, 2), Named::LenAt(4, 5)];
const MSG_NAMES: &[Named] = &[Named::Msg(1)];
const BATCH_NAMES: &[Named] = &[Named::Mmsg(1, 2), Named::Bytes(4, crate::fetch::TIMESPEC)];

mod batch;
mod bind;
mod connect;
mod listen;
mod message;
mod open;

pub(super) fn host_failure(raw: i32) -> Halt {
    if (-4095..0).contains(&raw) {
        Halt::from_error(i64::from(raw))
    } else {
        Errno::EIO.into()
    }
}

const SO_REUSEADDR: u64 = 2;
const SO_KEEPALIVE: u64 = 9;
const SO_LINGER: u64 = 13;
const SO_PEERCRED: u64 = 17;
const SO_ACCEPTCONN: u64 = 30;
const TCP_NODELAY: u64 = 1;
const TCP_CORK: u64 = 3;
const TCP_INFO: u64 = 11;
const TCP_KEEPIDLE: u64 = 4;
const TCP_KEEPINTVL: u64 = 5;
const TCP_KEEPCNT: u64 = 6;
const TCP_FASTOPEN_CONNECT: u64 = 30;
const MSG_FASTOPEN: u64 = 0x2000_0000;
const FAST_OPEN_WAITS: &str = "with MSG_FASTOPEN on a socket that waits";
const FAST_OPEN_CONNECT: &str = "of a socket with TCP_FASTOPEN_CONNECT";
const IPV6_V6ONLY: u64 = 26;
const MSG_WAITFORONE: u64 = 0x10000;
pub(crate) const MSG_PEEK: u64 = 2;
const MSG_CTRUNC: u32 = 8;
const MSG_CMSG_CLOEXEC: u64 = 0x4000_0000;
pub(crate) const MSG_TRUNC: u64 = 0x20;
const TCP_KEPT: &[(&str, u64)] = &[
    ("TCP_NODELAY", TCP_NODELAY),
    ("TCP_CORK", TCP_CORK),
    ("TCP_INFO", TCP_INFO),
    ("TCP_KEEPIDLE", TCP_KEEPIDLE),
    ("TCP_KEEPINTVL", TCP_KEEPINTVL),
    ("TCP_KEEPCNT", TCP_KEEPCNT),
    ("TCP_FASTOPEN_CONNECT", TCP_FASTOPEN_CONNECT),
];
const OUTSIDE: &str = "to an address outside the run";
const NO_SHUTDOWN: &str = "of a connection outside the run on a host without shutdown";
const BOUND_OUTSIDE: &str = "of a socket bound to a loopback address to an address outside the run";
pub(super) const MSG_WAITALL: u64 = 0x100;

const SEND_HOST: &str = "stat readlink write close datagram send connect status clock";
const RECEIVE_HOST: &str = "read close datagram receive status clock";

pub(crate) const ROWS: &[Call] = &[
    typed("socketpair", "", &[], &[], &[Named::Bytes(3, 8)], Proc::socketpair),
    typed("shutdown", "status close shutdown", &[], &[NO_SHUTDOWN, "of a datagram socket"], &[], Proc::shutdown),
    typed("getsockname", "status close", &[], &[], &[Named::LenAt(1, 2)], Proc::getsockname),
    typed("getpeername", "status close", &[], &[], &[Named::LenAt(1, 2)], Proc::getpeername),
    typed("sendto", SEND_HOST, &[], &[TO_OUTSIDE, TO_HOST_SOCKET, FAST_OPEN_WAITS], &[Named::Io(1, 2), Named::Sized(4, 5, 1)], Proc::sendto),
    typed("sendmsg", SEND_HOST, &[], &["with ancillary data", TO_OUTSIDE, TO_HOST_SOCKET, FAST_OPEN_WAITS], MSG_NAMES, Proc::sendmsg),
    // The stops of a datagram socket name recvfrom, whichever call receives.
    typed("recvfrom", RECEIVE_HOST, &[], &[NOTHING_SENT, TO_OUTSIDE], FROM_NAMES, Proc::recvfrom),
    typed("recvmsg", RECEIVE_HOST, &[], &[], MSG_NAMES, Proc::recvmsg),
    // The host carries bytes and has no socket option interface. The layer enforces receive thresholds and timeouts.
    typed(
        "setsockopt",
        "",
        &[
            value(
                "option",
                10,
                &[
                    ("SO_SNDBUF", SO_SNDBUF),
                    ("SO_RCVBUF", SO_RCVBUF),
                    ("SO_REUSEADDR", SO_REUSEADDR),
                    ("SO_KEEPALIVE", SO_KEEPALIVE),
                    ("SO_LINGER", SO_LINGER),
                ],
                &[],
            ),
            value("TCP option", 10, TCP_KEPT, &[]),
            value("IPv6 option", 10, &[("IPV6_V6ONLY", IPV6_V6ONLY), ("IPV6_RECVERR", IPV6_RECVERR)], &[]),
            value("IP option", 10, &[("IP_RECVERR", IP_RECVERR)], &[]),
        ],
        &[],
        &[Named::Sized(3, 4, 1)],
        Proc::setsockopt,
    ),
    typed(
        "getsockopt",
        "status close",
        &[
            value(
                "option",
                10,
                &[
                    ("SO_TYPE", SO_TYPE),
                    ("SO_ERROR", SO_ERROR),
                    ("SO_SNDBUF", SO_SNDBUF),
                    ("SO_RCVBUF", SO_RCVBUF),
                    ("SO_PROTOCOL", SO_PROTOCOL),
                    ("SO_DOMAIN", SO_DOMAIN),
                    ("SO_REUSEADDR", SO_REUSEADDR),
                    ("SO_KEEPALIVE", SO_KEEPALIVE),
                    ("SO_LINGER", SO_LINGER),
                    ("SO_PEERCRED", SO_PEERCRED),
                    ("SO_ACCEPTCONN", SO_ACCEPTCONN),
                ],
                &[],
            ),
            value("TCP option", 10, TCP_KEPT, &[]),
            value("IPv6 option", 10, &[("IPV6_V6ONLY", IPV6_V6ONLY), ("IPV6_RECVERR", IPV6_RECVERR)], &[]),
            value("IP option", 10, &[("IP_RECVERR", IP_RECVERR)], &[]),
        ],
        &[],
        &[Named::LenAt(3, 4)],
        Proc::getsockopt,
    ),
    typed("socket", "", &[], &[], &[], Proc::socket),
    // OUTSIDE is the stop of a host table without streams; with them the host makes the connection.
    typed(
        "connect",
        "stat readlink connect status close clock",
        &[],
        &[TO_HOST_SOCKET, OUTSIDE, BOUND_OUTSIDE, "to the family AF_UNSPEC", FAST_OPEN_CONNECT],
        &[Named::Sized(1, 2, 1)],
        Proc::connect_call,
    ),
    typed("bind", "stat readlink open fchown fstat close unlink", &[], &[OUTSIDE], &[Named::Sized(1, 2, 1)], Proc::bind),
    typed("listen", "", &[], &[], &[], Proc::listen),
    typed("accept", "clock", &[], &[], &[Named::LenAt(1, 2)], Proc::accept),
    typed("accept4", "clock", &[], &[], &[Named::LenAt(1, 2)], Proc::accept4),
    typed("recvmmsg", RECEIVE_HOST, &[], &[], BATCH_NAMES, Proc::recvmmsg),
    typed("sendmmsg", SEND_HOST, &[], &["with ancillary data", TO_OUTSIDE, TO_HOST_SOCKET, FAST_OPEN_WAITS], &[Named::Mmsg(1, 2)], Proc::sendmmsg),
];

impl Proc {
    fn socket_at(&self, fd: Fd) -> Result<(Rc<File>, Rc<Sock>), Errno> {
        let file = self.data_file(u64::from(fd.get())).ok_or(Errno::EBADF)?;
        let sock = file.socket().cloned().ok_or(Errno::ENOTSOCK)?;
        Ok((file, sock))
    }

    fn recvfrom(&mut self, args: Args) -> Answer {
        let q = ReceiveFrom::parse(args)?;
        let (file, s) = self.socket_at(q.fd)?;
        receive_flags(q.flags)?;
        let mode = ReceiveMode::for_file(&file, q.flags);
        let [(base, len)] = q.parts;
        let read = ReadRequest { parts: &[(base, len.min(IO_MAX))], mode, call: Receive::From(q) };
        let result = self.socket_receive_with(&s, read);
        self.finish_from(&s, q, result)
    }

    fn finish_from(&mut self, s: &Rc<Sock>, q: ReceiveFrom, result: ReceiveResult) -> Answer {
        self.finish_receive(result, |p, got| {
            if q.addr != 0 && q.length != 0 {
                p.put_socket_name(q.addr, q.length, &Self::sender(s, &got))?;
            }
            Ok(())
        })
    }

    // A named stop still exposes the sender and message outputs. A copy fault
    // cannot replace the stop, and a parked or failed receive writes nothing.
    fn finish_receive(&mut self, result: ReceiveResult, output: impl FnOnce(&mut Self, Delivery) -> Result<(), Errno>) -> Answer {
        match result {
            Ok((n, got)) => {
                if matches!(self.after, After::Return) {
                    output(self, got)?;
                }
                Ok(n)
            }
            Err(stop @ Halt::Stop(_)) => {
                let _ = output(self, Delivery::default());
                Err(stop)
            }
            Err(other) => Err(other),
        }
    }

    // The name of the socket that sent what a receive on s took: on the local family the peer's, which is empty while the peer has none; a stream of
    // the internet families has no sender, and the length is 0.
    fn sender(s: &Rc<Sock>, got: &Delivery) -> Vec<u8> {
        if s.packets() {
            return got.from.as_ref().filter(|from| **from != Addr::None).map(|from| from.encode(AF_UNIX)).unwrap_or_default();
        }
        if s.datagram.is_some() {
            return s.datagram_source();
        }
        s.view(|st| if s.local() && st.remote != Addr::None { st.remote.encode(AF_UNIX) } else { Vec::new() })
    }
}

#[cfg(test)]
mod tests;
