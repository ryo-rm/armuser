#![forbid(unsafe_code)]

use crate::answer::{Answer, Halt};
use crate::syscall::{IO_MAX, O_NONBLOCK};
use crate::{File, Pipe, Proc};
use alloc::collections::VecDeque;
use armuser_linux_logic::args::Args;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{byte_count, Buffer, Mode, Read};
use core::cell::RefMut;

enum Plan {
    End,
    Copy(usize),
}

impl File {
    fn mode(&self) -> Mode {
        if u64::from(self.status.get()) & O_NONBLOCK == 0 {
            Mode::Blocking
        } else {
            Mode::Nonblocking
        }
    }
}

impl Pipe {
    fn queue(&self) -> Result<RefMut<'_, VecDeque<u8>>, Halt> {
        self.buf.try_borrow_mut().map_err(|_| Halt::internal("a pipe is in use by another call"))
    }

    // An empty pipe answers before a bad buffer does.
    fn plan_read(&self, mode: Mode, dst: Buffer, mem: &crate::GuestMem) -> Result<Plan, Halt> {
        let queued = self.queue()?.len();
        if queued == 0 {
            if self.writers.get() == 0 {
                return Ok(Plan::End);
            }
            return match mode {
                Mode::Blocking => Err(Halt::RETRY),
                Mode::Nonblocking => Err(Errno::EAGAIN.into()),
            };
        }
        let wanted = byte_count(queued).min(dst.len).min(IO_MAX);
        let fits = mem.reach_to_write(dst.addr, wanted);
        if fits == wanted {
            return Ok(Plan::Copy(usize::try_from(wanted).unwrap_or(queued)));
        }
        // A fault leaves the entire affected pipe buffer queued, including its accessible prefix.
        let slots = self.slots.try_borrow().map_err(|_| Halt::internal("pipe slots are in use by another call"))?;
        let mut count = 0usize;
        for &part in slots.iter() {
            let next = count.saturating_add(part);
            if byte_count(next) > fits {
                break;
            }
            count = next;
        }
        if count == 0 {
            return Err(Errno::EFAULT.into());
        }
        Ok(Plan::Copy(count))
    }
}

impl Proc {
    pub(crate) fn read_file(&mut self, [fd, addr, len, ..]: Args) -> Answer {
        let Read { fd, dst } = Read::parse(fd, addr, len)?;
        let file = self.io_file(u64::from(fd.get())).ok_or(Errno::EBADF)?;
        let Some(pipe) = &file.pipe else { return self.read_data(&file, dst) };
        if file.writes() {
            return Err(Errno::EBADF.into());
        }
        self.user_range(dst)?;
        if len == 0 {
            return Ok(0);
        }
        // Even a read that waits grows the stack. Only a copy needs the mapped extent.
        self.grow_down(addr);
        // F_SETFL affects the next read, not a reader already asleep on an empty pipe.
        let mode = if self.th.resumed() { Mode::Blocking } else { file.mode() };
        let plan = pipe.plan_read(mode, dst, &self.mem)?;
        self.apply_pipe_read(pipe, dst, plan)
    }

    fn user_range(&self, Buffer { addr, len }: Buffer) -> Result<(), Errno> {
        let inside = crate::abi!(self, crate::a32::user_buffer(addr, len), Self::user_buffer(addr, len));
        inside.then_some(()).ok_or(Errno::EFAULT)
    }

    // vmsplice checks each vector's mapped extent before asking the pipe.
    pub(crate) fn vmsplice_read(&mut self, pipe: &Pipe, mode: Mode, dst: Buffer) -> Answer {
        let plan = pipe.plan_read(mode, dst, &self.mem)?;
        self.apply_pipe_read(pipe, dst, plan)
    }

    fn apply_pipe_read(&mut self, pipe: &Pipe, dst: Buffer, plan: Plan) -> Answer {
        let Plan::Copy(count) = plan else { return Ok(0) };
        let len = byte_count(count);
        // The bytes leave the queue once the guest has them.
        let mut queue = pipe.queue()?;
        self.mem.put_pipe(Buffer { len, ..dst }, &queue)?;
        pipe.consume(count);
        queue.drain(..count);
        drop(queue);
        pipe.note();
        self.core.invalidate(dst.addr, len);
        Ok(len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Shared;
    use crate::thread::Wait;
    use crate::{After, GUEST_LO, PAGE};

    const READ: u64 = 63;
    const PIPE2: u64 = 59;
    const CLOSE: u64 = 57;
    const LAST: u64 = GUEST_LO + PAGE - 1;

    // A process with one page of memory and a pipe that holds the bytes.
    fn pipe(test: impl FnOnce(&mut Proc, u64, u64), bytes: &[u8]) {
        let host = Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        assert!(p.mem.take(GUEST_LO, PAGE));
        assert_eq!(p.test_call(PIPE2, [GUEST_LO, 0, 0, 0, 0, 0]), 0);
        let rd = u64::from(p.mem.read_u32(GUEST_LO).unwrap());
        let wr = u64::from(p.mem.read_u32(GUEST_LO + 4).unwrap());
        let pipe = p.file(rd).unwrap().pipe.as_ref().unwrap();
        pipe.queue().ok().unwrap().extend(bytes);
        pipe.append_pages(bytes.len(), true);
        test(&mut p, rd, wr);
    }

    #[test]
    fn interruption_preserves_a_partial_write() {
        pipe(
            |p, _, _| {
                p.th.wrote = 7;
                assert!(matches!(p.interrupted(), Ok(7)));
            },
            b"",
        );
    }

    #[test]
    fn interruption_before_progress_reports_eintr() {
        pipe(|p, _, _| assert!(matches!(p.interrupted(), Err(Errno::EINTR))), b"");
    }

    #[test]
    fn last_writer_closed_means_end_of_file() {
        pipe(
            |p, rd, wr| {
                assert_eq!(p.test_call(CLOSE, [wr, 0, 0, 0, 0, 0]), 0);
                assert_eq!(p.test_call(READ, [rd, 0, 1, 0, 0, 0]), 0);
                assert!(matches!(p.after, After::Return));
            },
            b"",
        );
    }

    #[test]
    fn empty_nonblocking_pipe_would_block() {
        pipe(
            |p, rd, _| {
                p.file(rd).unwrap().status.set(u32::try_from(O_NONBLOCK).unwrap());
                assert_eq!(p.test_call(READ, [rd, 0, 1, 0, 0, 0]), Errno::EAGAIN.negated());
            },
            b"",
        );
    }

    #[test]
    fn the_write_end_is_refused_before_the_buffer() {
        pipe(|p, _, wr| assert_eq!(p.test_call(READ, [wr, u64::MAX, 1, 0, 0, 0]), Errno::EBADF.negated()), b"");
    }

    #[test]
    fn an_empty_pipe_waits_even_with_a_bad_buffer() {
        pipe(
            |p, rd, _| {
                assert_eq!(p.test_call(READ, [rd, 0, 1, 0, 0, 0]), 0);
                assert!(matches!(p.after, After::Block) && p.th.wait == Wait::Retry);
            },
            b"",
        );
    }

    #[test]
    fn a_bad_buffer_takes_nothing() {
        pipe(
            |p, rd, _| {
                assert_eq!(p.test_call(READ, [rd, 0, 1, 0, 0, 0]), Errno::EFAULT.negated());
                assert_eq!(p.test_call(READ, [rd, GUEST_LO, 9, 0, 0, 0]), 2);
            },
            b"ab",
        );
    }

    #[test]
    fn a_fault_in_the_first_slot_takes_nothing() {
        pipe(
            |p, rd, _| {
                assert_eq!(p.test_call(READ, [rd, LAST, 2, 0, 0, 0]), Errno::EFAULT.negated());
                assert_eq!(p.test_call(READ, [rd, GUEST_LO, 2, 0, 0, 0]), 2);
            },
            b"ab",
        );
    }

    #[test]
    fn a_fault_in_a_later_slot_returns_complete_slots() {
        pipe(
            |p, rd, _| {
                let pipe = p.file(rd).unwrap().pipe.as_ref().unwrap();
                pipe.queue().ok().unwrap().extend(b"bc");
                pipe.append_pages(2, false);
                assert_eq!(p.test_call(READ, [rd, LAST - 1, 3, 0, 0, 0]), 1);
                assert_eq!(p.test_call(READ, [rd, GUEST_LO, 3, 0, 0, 0]), 2);
                assert_eq!(p.mem.read_u8(GUEST_LO), Some(b'b'));
            },
            b"a",
        );
    }

    #[test]
    fn a_short_request_leaves_the_rest() {
        pipe(
            |p, rd, _| {
                assert_eq!(p.test_call(READ, [rd, LAST, 1, 0, 0, 0]), 1);
                assert_eq!(p.mem.read_u8(LAST), Some(b'a'));
                assert_eq!(p.test_call(READ, [rd, GUEST_LO, 9, 0, 0, 0]), 1);
                assert_eq!(p.mem.read_u8(GUEST_LO), Some(b'b'));
            },
            b"ab",
        );
    }
}
