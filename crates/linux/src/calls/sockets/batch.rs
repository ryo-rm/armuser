#![forbid(unsafe_code)]

use super::message::{Outgoing, Received};
use super::*;
use crate::thread::PartialSend;
use core::mem::{replace, take};

struct Batch {
    vector: Vector,
    slot: u64,
    deadline: Option<i64>,
    mode: ReceiveMode,
    first: Option<ReceiveResult>,
}

const ERESTARTSYS: i32 = 512;

impl Proc {
    fn slot(&self, v: Vector, index: u64) -> Msg {
        v.slot(index, crate::abi!(self, 32, 64))
    }
    fn length_at(&self, msg: Msg) -> u64 {
        msg.at.saturating_add(crate::abi!(self, 28, 56))
    }
    fn put_length(&mut self, at: u64, len: u64) -> Result<(), Errno> {
        let len = u32::try_from(len).map_err(|_| Errno::EMSGSIZE)?;
        self.put(at, &len.to_le_bytes()).ok_or(Errno::EFAULT)
    }

    pub(crate) fn finish_sendmmsg(&mut self, sent: u64, partial: PartialSend) -> Result<u64, Errno> {
        match self.put_length(partial.length_addr, partial.bytes) {
            Ok(()) => Ok(sent.saturating_add(1)),
            Err(_) if sent != 0 => Ok(sent),
            Err(e) => Err(e),
        }
    }

    pub(super) fn sendmmsg(&mut self, args: Args) -> Answer {
        let v = Vector::parse(args)?;
        let (file, s) = self.sending(v.fd)?;
        s.transport().send_flags(v.flags)?;
        let prefix = self.th.partial_send.take().map_or(0, |partial| partial.bytes);
        let mut sent = replace(&mut self.th.wrote, prefix);
        let target = Outgoing { file: &file, socket: &s, call: "sendmmsg" };
        while sent < v.count() {
            let msg = self.slot(v, sent);
            let length_addr = self.length_at(msg);
            let result = self.send_message(&target, msg);
            if self.th.wrote != 0
                || matches!(result, Err(Halt::Park { .. } | Halt::Stop(_)))
                || !matches!(self.after, After::Return)
                || self.stopped.is_some()
            {
                let bytes = replace(&mut self.th.wrote, sent);
                self.th.partial_send = (bytes != 0).then_some(PartialSend { length_addr, bytes });
                return result.map(|(n, _)| n);
            }
            let written = result.and_then(|(n, requested)| {
                self.put_length(length_addr, n)?;
                Ok(n < requested)
            });
            match written {
                Err(e) => return if sent != 0 { Ok(sent) } else { Err(e) },
                Ok(true) => return Ok(sent.saturating_add(1)),
                Ok(false) => sent = sent.saturating_add(1),
            }
        }
        Ok(sent)
    }

    pub(super) fn recvmmsg(&mut self, args @ [_, _, _, _, timeout, _]: Args) -> Answer {
        let slot = take(&mut self.th.wrote);
        let mut deadline = self.th.batch_deadline.take();
        // Linux copies the timeout before looking up even a negative descriptor.
        if !self.th.resumed() && timeout != 0 {
            let span = self.read_timespec(timeout)?;
            deadline = Some(self.h.clock(ARMU_HOST_CLOCK_MONOTONIC).saturating_add(span));
        }
        let vector = Vector::parse(args)?;
        let (file, s) = self.socket_at(vector.fd)?;
        receive_flags(vector.flags)?;
        let mode = ReceiveMode::for_file(&file, vector.flags);
        self.receive_batch(&s, Batch { vector, slot, deadline, mode, first: None })
    }

    fn receive_slot(&mut self, s: &Rc<Sock>, b: &mut Batch, m: &Result<super::message::Message, Errno>) -> ReceiveResult {
        match (b.first.take(), m) {
            (Some(result), _) => result,
            (None, Err(e)) => Err((*e).into()),
            (None, Ok(m)) => {
                let call = Receive::Batch { args: b.vector, slot: b.slot };
                self.socket_receive_with(s, ReadRequest { parts: &m.parts, mode: b.mode, call })
            }
        }
    }
    fn receive_batch(&mut self, s: &Rc<Sock>, mut b: Batch) -> Answer {
        while b.slot < b.vector.count() {
            let msg = self.slot(b.vector, b.slot);
            if b.slot != 0 && msg.flags & MSG_WAITFORONE != 0 {
                b.mode = ReceiveMode::Nonblocking
            }
            let m = self.message(msg.at);
            if self.changed_message(&m) {
                return Ok(self.stream_prefix());
            }
            let result = self.receive_slot(s, &mut b, &m);
            if matches!(result, Err(Halt::Park { .. } | Halt::Stop(_))) || !matches!(self.after, After::Return) || self.stopped.is_some() {
                (self.th.wrote, self.th.batch_deadline) = (b.slot, b.deadline);
                return result.map(|(n, _)| n);
            }
            let (n, got) = match result {
                Ok(pair) => pair,
                Err(e) if b.slot == 0 => return Err(e),
                Err(e) => {
                    b.save_error(s, e);
                    break;
                }
            };
            if let Err(e) = self.put_length(self.length_at(msg), n) {
                if b.slot == 0 {
                    return Err(e.into());
                }
                break;
            }
            if let Ok(m) = &m {
                self.message_received(s, m, Received { q: msg, got })
            }
            b.slot = b.slot.saturating_add(1);
            // Linux checks even a zero timeout only after a message arrives.
            if b.deadline.is_some_and(|end| self.h.clock(ARMU_HOST_CLOCK_MONOTONIC) >= end) {
                break;
            }
        }
        if let Some(end) = b.deadline.filter(|_| b.slot != 0) {
            self.leave_time(b.vector.timeout, end)
        }
        Ok(b.slot)
    }

    pub(crate) fn finish_stream_prefix(&mut self) -> i64 {
        self.stream_prefix().cast_signed()
    }

    pub(super) fn stream_prefix(&mut self) -> u64 {
        let Some(wait) = self.th.stream.take() else { return 0 };
        let bytes = wait.bytes();
        let Receive::Batch { args, slot } = wait.call else { return bytes };
        self.th.wrote = 0;
        self.th.batch_deadline = None;
        let _ = self.put_length(self.length_at(self.slot(args, slot)), bytes);
        slot.saturating_add(1)
    }

    pub(crate) fn name_stream_result(&self) {
        if let Some(partial) = &self.th.partial_send {
            self.mem.name(partial.length_addr, 4);
        }
        let Some(wait) = &self.th.stream else { return };
        match wait.call {
            Receive::Read => {}
            Receive::From(q) => self.name_call(FROM_NAMES, &q.args()),
            Receive::Message(q) => self.name_call(MSG_NAMES, &q.args()),
            Receive::Batch { args, .. } => self.name_call(BATCH_NAMES, &args.args()),
        }
    }

    pub(crate) fn interrupt_stream(&mut self, wait: StreamWait) -> i64 {
        match self.stream_interrupted(wait) {
            Ok(n) => n.cast_signed(),
            Err(h) => self.halt(h),
        }
    }
    fn stream_interrupted(&mut self, wait: StreamWait) -> Answer {
        let (s, call) = (wait.socket.clone(), wait.call);
        let result = wait.interrupt();
        match call {
            Receive::Batch { args, slot } => {
                let deadline = self.th.batch_deadline.take();
                self.receive_batch(&s, Batch { vector: args, slot, deadline, mode: ReceiveMode::Interrupted, first: Some(result) })
            }
            Receive::From(q) => self.finish_from(&s, q, result),
            Receive::Message(q) => {
                let (n, got) = result?;
                let m = match self.message(q.at) {
                    Ok(m) => m,
                    Err(_) if n > 0 => return Ok(n),
                    Err(e) => return Err(e.into()),
                };
                self.message_received(&s, &m, Received { q, got });
                Ok(n)
            }
            Receive::Read => result.map(|(n, _)| n),
        }
    }
}

impl Batch {
    // A completed prefix wins. Linux leaves the next error in SO_ERROR,
    // including its internal restart number for an interrupted slot.
    fn save_error(&self, s: &Sock, halt: Halt) {
        let code = match halt {
            Halt::Errno(Errno::EAGAIN) | Halt::Park { .. } | Halt::Stop(_) => return,
            Halt::Errno(Errno::EINTR) if self.mode == ReceiveMode::Interrupted => ERESTARTSYS,
            Halt::Errno(e) => e.get(),
            Halt::FetchFirst => ERESTARTSYS,
        };
        s.with(|st| st.err = code)
    }
}
