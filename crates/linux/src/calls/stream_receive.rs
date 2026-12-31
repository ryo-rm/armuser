#![forbid(unsafe_code)]

use super::*;
use crate::answer::Halt;
use crate::syscall::calls::sockets::{MSG_PEEK, MSG_WAITALL};
use crate::syscall::IO_MAX;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::sockets::message::{Msg, ReceiveFrom, Vector};
use armuser_linux_logic::sockets::transfer::{remaining, total, Parts};
use armuser_linux_logic::sockets::{Access, Direction};

pub(in crate::syscall::calls) struct ReadRequest<'a> {
    pub parts: Parts<'a>,
    pub mode: ReceiveMode,
    pub call: Receive,
}

impl ReadRequest<'_> {
    pub(in crate::syscall::calls) fn access(&self) -> Access {
        if self.call.flags() & MSG_PEEK != 0 {
            Access::Peek
        } else {
            Access::Consume
        }
    }
    pub(in crate::syscall::calls) fn truncate(&self) -> bool {
        self.call.flags() & crate::syscall::calls::sockets::MSG_TRUNC != 0
    }
}

impl Receive {
    pub(super) fn flags(self) -> u64 {
        match self {
            Self::Read => 0,
            Self::Message(Msg { flags, .. }) | Self::From(ReceiveFrom { flags, .. }) | Self::Batch { args: Vector { flags, .. }, .. } => flags,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Receive {
    Read,
    From(ReceiveFrom),
    Message(Msg),
    Batch { args: Vector, slot: u64 },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReceiveMode {
    Blocking,
    Nonblocking,
    Interrupted,
}

enum Stop {
    Complete,
    End,
    Pending,
    Interrupted,
    Error(Errno),
}

enum Chunk {
    Copied,
    Wait,
    Finish(Stop),
}

enum Source {
    Host,
    Queue(Option<Cred>),
}

struct Taken {
    bytes: u64,
    source: Source,
    files: Vec<Rc<File>>,
}

pub(crate) struct StreamWait {
    pub(in crate::syscall::calls) socket: Rc<Sock>,
    pub(in crate::syscall::calls) call: Receive,
    access: Access,
    wanted: u64,
    taken: Option<Taken>,
    destination: Option<Box<[(u64, u64)]>>,
}

impl StreamWait {
    pub(crate) fn bytes(&self) -> u64 {
        self.taken.as_ref().map_or(0, |t| t.bytes)
    }

    fn zero_tcp(&self) -> bool {
        self.wanted == 0 && !self.socket.local()
    }

    pub(crate) fn restartable(&self) -> bool {
        self.bytes() == 0 && !self.zero_tcp()
    }

    pub(crate) fn can_resume(&self, p: &Proc, fd: u64) -> bool {
        let Some(parts) = &self.destination else { return true };
        let file = p.th.send.as_ref().map(|held| &held.sender).or_else(|| p.file(fd));
        if !file.and_then(|f| f.socket()).is_some_and(|s| Rc::ptr_eq(s, &self.socket)) {
            return false;
        }
        self.socket.discards(self.call.flags()) || remaining(parts, self.bytes()).all(|(base, len)| p.mem.reach_to_write(base, len) == len)
    }

    pub(crate) fn changed_vector(&self, parts: Option<&[(u64, u64)]>) -> bool {
        self.destination.as_deref().is_some_and(|saved| parts != Some(saved))
    }

    pub(in crate::syscall::calls) fn interrupt(self) -> ReceiveResult {
        let stop = if self.zero_tcp() { Stop::Complete } else { Stop::Interrupted };
        self.finish(stop)
    }

    fn finish(self, stop: Stop) -> ReceiveResult {
        match self.taken {
            Some(taken) => Self::delivered(&self.socket, self.access, taken, stop),
            None => self.empty(stop),
        }
    }

    fn delivered(s: &Sock, access: Access, taken: Taken, stop: Stop) -> ReceiveResult {
        let mut got = Delivery::default();
        if access == Access::Peek {
            s.move_peek(Access::Peek, usize::try_from(taken.bytes).unwrap_or(usize::MAX));
        }
        // Linux ends an interrupted consuming Unix read with the bytes but an empty control buffer.
        if !matches!(stop, Stop::Interrupted) || access == Access::Peek {
            got.cred = match taken.source {
                Source::Host => s.view(|st| st.passcred).then_some(HOST_PEER),
                Source::Queue(sender) => sender,
            };
            got.files = taken.files;
        }
        // Crossing the unread-close boundary of a local peer ends the short read at EOF.
        // The next receive must still report a host failure or a TCP reset.
        if matches!(stop, Stop::Pending) && access == Access::Consume {
            s.with(|st| {
                if st.unix_reset && st.err == Errno::ECONNRESET.get() {
                    st.err = 0;
                }
            });
        }
        Ok((taken.bytes, got))
    }
    fn empty(&self, stop: Stop) -> ReceiveResult {
        let s = &self.socket;
        let later = matches!(self.call, Receive::Batch { slot: 1.., .. });
        let mut got = Delivery::default();
        match stop {
            Stop::Complete => Ok((0, got)),
            Stop::End => {
                got.cred = s.view(|st| st.passcred).then(Cred::default);
                Ok((0, got))
            }
            Stop::Pending => Err(Halt::from_error(i64::from(s.with(|st| if later { st.err } else { core::mem::take(&mut st.err) })).wrapping_neg())),
            Stop::Interrupted => Err(Errno::EINTR.into()),
            Stop::Error(e) => Err(e.into()),
        }
    }
}

impl Sock {
    fn drained(&self) -> Option<Stop> {
        self.view(|st| match &st.phase {
            Phase::Connected if st.fin && (st.err == 0 || !self.local()) => Some(Stop::End),
            Phase::Connected if st.err != 0 => Some(Stop::Pending),
            Phase::Connected if st.rd_shut || st.broken => Some(Stop::End),
            Phase::Connected => None,
            Phase::Fresh if st.refused => Some(Stop::End),
            Phase::Fresh | Phase::Listening { .. } | Phase::Connecting(_) => {
                Some(Stop::Error(if self.local() { Errno::EINVAL } else { Errno::ENOTCONN }))
            }
        })
    }
}

impl Proc {
    pub(super) fn stream_receive(&mut self, s: &Rc<Sock>, q: ReadRequest<'_>) -> ReceiveResult {
        let (parts, call) = (q.parts, q.call);
        let access = q.access();
        let wanted = total(parts).min(IO_MAX);
        let start = self.th.stream.is_none();
        let mut read = match self.th.stream.take() {
            Some(saved) if saved.destination.is_some() => saved,
            Some(_) | None => StreamWait { socket: s.clone(), call, access, wanted, taken: None, destination: None },
        };
        let stop = if start && matches!(call, Receive::Batch { slot: 0, .. }) && s.view(|st| st.err != 0) {
            Stop::Pending
        } else if wanted == 0 && matches!(call, Receive::Read) {
            Stop::Complete
        } else {
            match self.fill_stream(&mut read, q) {
                Ok(stop) => stop,
                Err(halt) => {
                    if access == Access::Consume && read.bytes() != 0 && read.destination.is_none() {
                        read.destination = Some(parts.into());
                    }
                    self.th.stream = Some(read);
                    return Err(halt);
                }
            }
        };
        read.finish(stop)
    }

    fn fill_stream(&mut self, read: &mut StreamWait, q: ReadRequest<'_>) -> Result<Stop, Halt> {
        let (mode, flags) = (q.mode, q.call.flags());
        let wanted = read.wanted;
        let threshold = if flags & MSG_WAITALL != 0 { wanted } else { wanted.min(u64::from(read.socket.kept_value(1, 18, 1).cast_unsigned())) };
        loop {
            let done = read.bytes();
            if read.taken.is_some() && done >= threshold {
                return Ok(Stop::Complete);
            }
            match self.stream_chunk(read, q.parts, wanted.saturating_sub(done)) {
                Chunk::Finish(stop) => return Ok(stop),
                Chunk::Copied => {
                    let s = &read.socket;
                    if read.bytes() >= threshold || read.bytes() == done || read.taken.as_ref().is_some_and(|t| !t.files.is_empty()) {
                        return Ok(Stop::Complete);
                    }
                    match read.access {
                        // Only a consuming read can make room for the writer.
                        Access::Peek if s.local() || s.held() >= s.capacity() || s.drained().is_some() => return Ok(Stop::Complete),
                        Access::Consume if s.held() != 0 => return Ok(Stop::Complete),
                        Access::Consume if mode != ReceiveMode::Nonblocking => continue,
                        Access::Consume | Access::Peek => {}
                    }
                }
                Chunk::Wait => {}
            }
            let s = &read.socket;
            return match mode {
                ReceiveMode::Nonblocking => Ok(s.drained().unwrap_or(Stop::Error(Errno::EAGAIN))),
                ReceiveMode::Interrupted => Ok(Stop::Interrupted),
                ReceiveMode::Blocking => match self.socket_pause(s, Direction::Receive) {
                    Halt::Errno(e) => Ok(if read.zero_tcp() { Stop::Complete } else { Stop::Error(e) }),
                    halt @ (Halt::FetchFirst | Halt::Park { .. } | Halt::Stop(_)) => Err(halt),
                },
            };
        }
    }
    fn stream_chunk(&mut self, read: &mut StreamWait, parts: Parts<'_>, wanted: u64) -> Chunk {
        let flags = read.call.flags();
        let s = &read.socket;
        let skip = s.peek_skip(read.access);
        if let Some(fd) = s.live(&self.h) {
            if read.access == Access::Consume && !s.discards(flags) && s.held() == 0 && wanted != 0 {
                let n = match self.host_chunk(s, fd, remaining(parts, read.bytes())) {
                    Ok(n) => n,
                    Err(chunk) => return chunk,
                };
                s.move_peek(Access::Consume, n);
                read.taken = Some(Taken { bytes: read.bytes().saturating_add(byte_count(n)), source: Source::Host, files: Vec::new() });
                return Chunk::Copied;
            }
            let want = skip.saturating_add(usize::try_from(wanted.max(1)).unwrap_or(usize::MAX)).min(s.capacity());
            if !s.buffer_host(&self.h, fd, want) || (skip >= s.capacity() && s.held() == s.capacity()) {
                return Chunk::Finish(Stop::Error(Errno::ENOBUFS));
            }
        }
        self.read_queue(read, parts, skip)
    }
    fn read_queue(&mut self, read: &mut StreamWait, parts: Parts<'_>, skip: usize) -> Chunk {
        let s = &read.socket;
        if s.held() <= skip {
            return s.drained().map_or(Chunk::Wait, Chunk::Finish);
        }
        let (span, sender) = s.view(|st| {
            let (span, sender) = st.rx.span(if st.passcred { Credentials::Report } else { Credentials::Ignore }, skip);
            (span, sender.filter(|_| st.passcred))
        });
        if matches!(&read.taken, Some(Taken { source: Source::Queue(first), .. }) if *first != sender) {
            return Chunk::Finish(Stop::Complete);
        }
        let (total, fault) = self.copy_stream(read, remaining(parts, read.bytes()), skip..skip.saturating_add(span));
        if total == 0 && fault {
            return Chunk::Finish(Stop::Error(Errno::EFAULT));
        }
        let files = self.stream_files(read, skip, total);
        read.taken = Some(Taken { bytes: read.bytes().saturating_add(byte_count(total)), source: Source::Queue(sender), files });
        if fault || (read.access == Access::Peek && span.saturating_add(skip) < s.held()) {
            return Chunk::Finish(Stop::Complete);
        }
        Chunk::Copied
    }

    fn stream_files(&self, read: &StreamWait, skip: usize, total: usize) -> Vec<Rc<File>> {
        let (s, access) = (&read.socket, read.access);
        if access == Access::Peek {
            return s.view(|st| st.rx.peek_files(skip, total.max(1)));
        }
        s.move_peek(Access::Consume, total);
        let sent = s.with(|st| if total == 0 { st.rx.detach() } else { st.rx.take(total) });
        let files = sent.iter().map(|f| f.file().clone()).collect();
        self.h.state().release(byte_count(total));
        passing_state::release(self.h.state(), sent);
        files
    }

    fn copy_stream(&mut self, read: &StreamWait, parts: impl Iterator<Item = (u64, u64)>, range: core::ops::Range<usize>) -> (usize, bool) {
        let s = &read.socket;
        let (skip, span) = (range.start, range.len());
        let discard = s.discards(read.call.flags());
        let mut total = 0usize;
        let mut fault = false;
        for (base, len) in parts {
            if total == span {
                break;
            }

            let asked = len.min(byte_count(span.saturating_sub(total)));
            let fits = if discard { asked } else { self.mem.reach_to_write(base, asked) };
            let want = usize::try_from(if discard { asked } else { self.mem.room(base, fits) }).unwrap_or(0);
            if !discard && want != 0 && s.view(|st| self.put(base, &st.rx.window(skip.saturating_add(total), want)?)).is_none() {
                fault = true;
                break;
            }
            if fits < asked {
                // A kernel's TCP socket joins sends into one buffer, and takes nothing of a buffer it cannot copy.
                (total, fault) = (if s.local() { s.view(|st| st.rx.boundary(total.saturating_add(want))) } else { 0 }, true);
                break;
            }
            total = total.saturating_add(want);
            if byte_count(want) < len {
                break;
            }
        }
        (total, fault)
    }

    fn host_chunk(&mut self, s: &Sock, fd: i32, parts: impl Iterator<Item = (u64, u64)>) -> Result<usize, Chunk> {
        if let Some(stop) = s.drained() {
            return Err(Chunk::Finish(stop));
        }
        let mut total = 0usize;
        for (base, len) in parts {
            let fits = self.mem.reach_to_write(base, len.min(byte_count(CAP)));
            let want = usize::try_from(self.mem.room(base, fits)).unwrap_or(0);
            if want == 0 {
                if total == 0 {
                    return Err(Chunk::Finish(Stop::Error(Errno::EFAULT)));
                }
                break;
            }
            let mut buf = vec![0u8; want];
            let r = self.h.read(fd, &mut buf);
            if r <= 0 {
                self.host_read_stopped(s, fd, r);
                if total == 0 {
                    return Err(s.drained().map_or(Chunk::Wait, Chunk::Finish));
                }
                break;
            }
            let got = buf.get(..usize::try_from(r).unwrap_or(0)).unwrap_or_default();
            if self.put(base, got).is_none() {
                if total == 0 {
                    return Err(Chunk::Finish(Stop::Error(Errno::EFAULT)));
                }
                break;
            }
            total = total.saturating_add(got.len());
            if byte_count(got.len()) < len {
                break;
            }
        }
        Ok(total)
    }
    fn host_read_stopped(&self, s: &Sock, fd: i32, r: i32) {
        if r == 0 {
            s.with(|st| st.fin = true);
        } else if r == Errno::EAGAIN.get().saturating_neg() {
            self.h.state().host_wait.set(true);
        } else {
            self.h.close(fd);
            s.over_host(r);
        }
    }
}
