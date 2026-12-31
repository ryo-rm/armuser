#![forbid(unsafe_code)]

use super::*;
use crate::syscall::calls::passing_state::{Install, PendingSend};
use armuser_linux_logic::sockets::message::{Header, Transport};
use armuser_linux_logic::sockets::transfer::{total, Parts};

pub(super) struct Message {
    pub(super) parts: Vec<(u64, u64)>,
    header: Header,
}

pub(super) struct Outgoing<'a> {
    pub file: &'a Rc<File>,
    pub socket: &'a Rc<Sock>,
    pub call: &'static str,
}

struct Payload<'a> {
    parts: Parts<'a>,
    name: Option<(u64, u64)>,
    with: Attachment,
}

impl Sock {
    pub(super) fn transport(&self) -> Transport {
        if self.datagram.is_some() {
            Transport::Datagram
        } else if self.packets() {
            Transport::Packet
        } else {
            Transport::Stream
        }
    }
}

impl Proc {
    pub(super) fn sendto(&mut self, args: Args) -> Answer {
        let q = SendTo::parse(args)?;
        let (file, s) = self.sending(q.fd)?;
        let target = Outgoing { file: &file, socket: &s, call: "sendto" };
        let msg = Msg { fd: q.fd, flags: q.flags, at: 0 };
        let data = Payload { parts: &q.parts, name: q.name, with: Attachment::default() };
        self.transmit(&target, msg, data)
    }

    pub(super) fn sending(&self, fd: Fd) -> Result<(Rc<File>, Rc<Sock>), Errno> {
        let Some(send) = &self.th.send else {
            let (file, socket) = self.socket_at(fd)?;
            file.note_io();
            return Ok((file, socket));
        };
        let file = send.sender.clone();
        let socket = file.socket().cloned().ok_or(Errno::ENOTSOCK)?;
        Ok((file, socket))
    }

    pub(super) fn sendmsg(&mut self, args: Args) -> Answer {
        let q = Msg::parse(args)?;
        let (file, s) = self.sending(q.fd)?;
        self.send_message(&Outgoing { file: &file, socket: &s, call: "sendmsg" }, q).map(|(sent, _)| sent)
    }

    pub(super) fn send_message(&mut self, to: &Outgoing<'_>, q: Msg) -> Result<(u64, u64), Halt> {
        let m = self.message(q.at)?;
        let with = match &mut self.th.send {
            Some(saved) => core::mem::take(&mut saved.with),
            None => self.outgoing(to.socket, m.header.control, to.call)?,
        };
        let mut name = m.header.name;
        if to.socket.packets() {
            name = name.map(|(a, n)| (a, n.min(128)))
        }
        let sent = self.transmit(to, q, Payload { parts: &m.parts, name, with })?;
        Ok((sent, total(&m.parts)))
    }

    fn transmit(&mut self, to: &Outgoing<'_>, q: Msg, data: Payload<'_>) -> Answer {
        let s = to.socket;
        let transport = s.transport();
        transport.send_flags(q.flags)?;
        let mode = SendMode::new(to.file.status.get(), q.flags);
        let Payload { parts, name, mut with } = data;
        let request = SendRequest { parts, mode, with: &mut with };
        let result = match transport {
            Transport::Datagram => self.datagram_send(s, request, Destination { name, call: to.call }),
            Transport::Packet => self.packet_send(s, request, Destination { name, call: to.call }),
            Transport::Stream => {
                if let Some((addr, len)) = name {
                    if s.local() {
                        return Err(if s.connected() { Errno::EISCONN } else { Errno::EOPNOTSUPP }.into());
                    }
                    // Without a cached cookie a nonblocking fast open starts only the connection.
                    if q.flags & MSG_FASTOPEN != 0 && !s.connected() {
                        if mode.wait == Mode::Blocking {
                            return Err(self.limit_halt(to.call, FAST_OPEN_WAITS, ""));
                        }
                        return self.connect_to(s, Address { fd: q.fd, addr, len }, mode.wait);
                    }
                }
                self.send_socket(s, request)
            }
        };
        // The first byte takes the rights. The sender stays open through the last byte.
        if matches!(result, Err(Halt::Park { .. })) {
            let saved = self.th.send.get_or_insert_with(|| PendingSend { sender: to.file.clone(), with: Attachment::default() });
            saved.with = with;
        } else {
            self.th.send = None;
        }
        result
    }

    pub(super) fn message(&self, addr: u64) -> Result<Message, Errno> {
        let raw = crate::abi!(self, self.arm_message(addr), self.mem.read_array::<56>(addr)).ok_or(Errno::EFAULT)?;
        let header = Header::parse(&raw)?;
        let parts = self.read_iovec(header.iov, header.count)?;
        Ok(Message { parts, header })
    }

    pub(super) fn recvmsg(&mut self, args: Args) -> Answer {
        let q = Msg::parse(args)?;
        let (file, s) = self.socket_at(q.fd)?;
        let m = self.message(q.at);
        if self.changed_message(&m) {
            return Ok(self.stream_prefix());
        }
        let m = m?;
        receive_flags(q.flags)?;
        let mode = ReceiveMode::for_file(&file, q.flags);
        let read = ReadRequest { parts: &m.parts, mode, call: Receive::Message(q) };
        let result = self.socket_receive_with(&s, read);
        self.finish_receive(result, |p, got| {
            p.message_received(&s, &m, Received { q, got });
            Ok(())
        })
    }

    pub(super) fn changed_message(&self, m: &Result<Message, Errno>) -> bool {
        self.th.stream.as_ref().is_some_and(|w| w.changed_vector(m.as_ref().ok().map(|m| m.parts.as_slice())))
    }

    pub(super) fn message_received(&mut self, s: &Rc<Sock>, m: &Message, Received { q, mut got }: Received) {
        if s.datagram.is_some() {
            got.control = s.packet_control()
        }
        let name = Self::sender(s, &got);
        let long = if got.cut { 0x20 } else { 0 };
        let control = m.header.control;
        let install = if q.flags & MSG_CMSG_CLOEXEC != 0 { Install::CloseOnExec } else { Install::Keep };
        let (used, cut) = self.give_control(control, got, install);
        let cloexec = u32::try_from(q.flags & MSG_CMSG_CLOEXEC).unwrap_or_default();
        let flags = s.datagram_flags() | long | if cut { MSG_CTRUNC } else { 0 } | cloexec;
        self.output_message(q.at, &name, Output { used, flags })
    }

    fn output_message(&mut self, msg: u64, name: &[u8], output: Output) {
        // Control data can overlap the header. Read the output destination after writing it.
        let given = crate::abi!(self, self.arm_message_name(msg), self.mem.read_array::<16>(msg)).map(|h| Header::output_name(&h));
        let len = if let Some((at, n)) = given.filter(|&(at, _)| at != 0) {
            let n = usize::try_from(n).unwrap_or(usize::MAX);
            let data = name.get(..n).unwrap_or(name);
            if !data.is_empty() {
                let _ = self.put(at, data);
            }
            u32::try_from(name.len()).unwrap_or_default()
        } else {
            0
        };
        let _ = self.put(msg.saturating_add(crate::abi!(self, 4, 8)), &len.to_le_bytes());
        let _ = crate::abi!(self, self.put_word(msg.saturating_add(20), output.used), self.put(msg.saturating_add(40), &output.used.to_le_bytes()));
        let _ = self.put(msg.saturating_add(crate::abi!(self, 24, 48)), &output.flags.to_le_bytes());
    }
}

pub(super) struct Received {
    pub q: Msg,
    pub got: Delivery,
}
struct Output {
    used: u64,
    flags: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Shared;
    use crate::{GUEST_LO, PAGE};

    fn with_pair(test: impl FnOnce(&mut Proc, u64, u64)) {
        let host = Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        assert!(p.mem.take(GUEST_LO, PAGE));
        assert_eq!(p.test_call(199, [1, 1, 0, GUEST_LO, 0, 0]), 0);
        let a = p.mem.read_u32(GUEST_LO).unwrap();
        let b = p.mem.read_u32(GUEST_LO + 4).unwrap();
        test(&mut p, u64::from(a), u64::from(b))
    }

    #[test]
    fn a_refused_message_leaves_the_queue_untouched() {
        with_pair(|p, a, b| {
            let src = GUEST_LO + 128;
            p.put(src, b"ab").unwrap();
            assert_eq!(p.test_call(206, [a, src, 2, 0, 0, 0]), 2);
            assert_eq!(p.test_call(212, [b, 0, 1, 0, 0, 0]), Errno::EFAULT.negated());
            assert_eq!(p.test_call(207, [b, src, 1, 0x2001, 0, 0]), Errno::EOPNOTSUPP.negated());
            assert_eq!(p.test_call(207, [b, src + 8, 2, 0x40, 0, 0]), 2);
            assert_eq!(p.mem.read_array::<2>(src + 8), Some(*b"ab"));
        })
    }

    #[test]
    fn the_first_sendmmsg_length_survives_a_bad_second_header() {
        with_pair(|p, a, b| {
            let at = GUEST_LO + 64;
            p.put(at, &[0; 128]).unwrap();
            p.put(at + 16, &(at + 128).to_le_bytes()).unwrap();
            p.put(at + 24, &1u64.to_le_bytes()).unwrap();
            p.put(at + 128, &GUEST_LO.to_le_bytes()).unwrap();
            p.put(at + 136, &1u64.to_le_bytes()).unwrap();
            p.put(at + 88, &1025u64.to_le_bytes()).unwrap();
            p.put(at + 120, &99u32.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(269, [a, at, 1 << 32 | 2, 0, 0, 0]), 1);
            assert_eq!(p.mem.read_u32(at + 56), Some(1));
            assert_eq!(p.mem.read_u32(at + 120), Some(99));
            assert_eq!(p.test_call(207, [b, at, 2, 0x40, 0, 0]), 1);
        })
    }
}
