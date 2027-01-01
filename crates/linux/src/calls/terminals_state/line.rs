#![forbid(unsafe_code)]

// The line discipline runs synchronously. Once a byte reaches the other
// end's input queue, flushing the sender's output can no longer recall it.
use super::io::Target;
use super::{Batch, Pair, Read, CAP, ECHO_ROOM, OUTPUT, O_NONBLOCK, PENDING};
use crate::answer::Answer;
use crate::events::Parked;
use crate::host::ARMU_HOST_CLOCK_MONOTONIC;
use crate::thread::{Until, Wait};
use crate::{File, Proc};
use alloc::collections::VecDeque;
use alloc::rc::Rc;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::terminal::line::{self, Action, Edit, FlowKey, Letter, Mark, Write, ECHO, ECHOCTL, ECHOK, ECHONL, ECHOPRT, NOFLSH};
use armuser_linux_logic::terminal::{Flow, FlowControl, Flush, Settings, Side, Termios};

pub(super) struct Input {
    buf: VecDeque<Letter>,
    // All complete lines, including EOF markers. Editing can only change the tail.
    committed: usize,
    eofs: usize,
    literal: bool,
    last: i64,
    // Tab erasure counts the echoed line from its starting column.
    // Output interleaved by the slave moves only the display column.
    column: usize,
}

impl Input {
    pub(super) fn new() -> Self {
        Self { buf: VecDeque::with_capacity(CAP), committed: 0, eofs: 0, literal: false, last: 0, column: 0 }
    }
    pub(super) fn clear(&mut self) {
        self.buf.clear();
        self.committed = 0;
        self.eofs = 0;
    }
    pub(super) fn count(&self) -> usize {
        self.committed.saturating_sub(self.eofs)
    }
    // Turning canonical mode on commits all bytes already waiting as a single record.
    pub(super) fn switch(&mut self, termios: &Termios) {
        self.literal = false;
        for c in &mut self.buf {
            if c.mark == Mark::Eof {
                c.byte = 0;
            }
            c.mark = Mark::Byte;
        }
        self.eofs = 0;
        self.committed = self.buf.len();
        if termios.canonical() {
            if let Some(c) = self.buf.back_mut() {
                c.mark = Mark::End;
            }
        }
    }

    fn copy(&mut self, p: &mut Proc, target: Target<'_>, n: usize) -> Result<u64, Errno> {
        let mut bytes = Vec::with_capacity(n.min(self.committed));
        let mut eof = false;
        for c in self.buf.iter().take(self.committed) {
            if c.mark == Mark::Eof {
                eof = true;
                break;
            }
            if bytes.len() == n {
                break;
            }
            bytes.push(c.byte);
            if c.mark == Mark::End {
                break;
            }
        }
        if !bytes.is_empty() {
            target.put(p, &bytes)?;
        }
        let used = bytes.len().saturating_add(usize::from(eof));
        self.buf.drain(..used);
        self.committed = self.committed.saturating_sub(used);
        self.eofs = self.eofs.saturating_sub(usize::from(eof));
        Ok(byte_count(bytes.len()))
    }
}

impl Pair {
    pub(super) fn packet_event(&mut self, status: u8) {
        if self.packet {
            self.status |= status;
            self.arrive(Side::Master);
        }
    }

    pub(super) fn flush(&mut self, side: Side, selector: Flush) {
        if !matches!(selector, Flush::Output) {
            if side == Side::Master {
                self.output.clear();
                self.delivered = self.stopped[0].then_some(0);
            } else {
                self.input.clear();
                self.pending.clear();
                self.erasing = false;
            }
        }
        if side == Side::Slave {
            self.packet_event(selector.packet());
        }
        self.wake();
    }

    pub(super) fn writable(&self) -> bool {
        !self.stopped[1] && self.pending.len() < PENDING
    }

    pub(super) fn readable(&self) -> bool {
        self.termios.read_settings().ready(self.input.committed, None)
    }

    pub(super) fn read_input(&mut self, p: &mut Proc, f: &Rc<File>, (target, n): (Target<'_>, usize)) -> Answer {
        let read = if let Wait::TerminalRead(Read { settings: Some(settings), .. }) = &p.th.wait { *settings } else { self.termios.read_settings() };
        let have = self.input.committed;
        if !read.ready(have, Some(n)) {
            if u64::from(f.status.get()) & O_NONBLOCK != 0 {
                if have == 0 {
                    return Err(Errno::EAGAIN.into());
                }
            } else if matches!(self.park_read(p, f, read), Parked::Waiting) {
                // The caller still refills pending input after parking the reader.
                return Ok(0);
            }
        }
        Ok(self.input.copy(p, target, n)?)
    }

    fn park_read(&self, p: &mut Proc, f: &Rc<File>, read: Settings) -> Parked {
        let wait = Wait::TerminalRead(Read { file: f.clone(), settings: Some(read), recheck: false });
        let Some(delay) = read.delay(self.input.committed) else {
            p.wait_for(wait, None);
            return Parked::Waiting;
        };
        // VMIN zero times the whole call. Otherwise start on the first
        // byte and extend the deadline on each subsequent arrival.
        let start = || p.h.clock(ARMU_HOST_CLOCK_MONOTONIC).saturating_add(delay);
        let mut until = p.th.deadline.unwrap_or_else(start);
        if read.min != 0 {
            until = until.max(self.input.last.saturating_add(delay));
        }
        p.park_call(wait, Some(Until { mono: until, wall: None }))
    }

    pub(super) fn available(&self) -> usize {
        self.delivered.unwrap_or(self.output.len())
    }

    // Once the master makes room, release deferred echoes ahead of new bytes.
    pub(super) fn start_output(&mut self) {
        if !self.stopped[0] {
            if self.available() >= OUTPUT {
                self.delivered.get_or_insert(self.output.len());
            } else if self.delivered.take().is_some() {
                self.arrive(Side::Master);
            }
        }
    }

    pub(super) fn suspend(&mut self, side: Side, flow: Flow) {
        let stop = flow == Flow::Stop;
        let stopped = side.select_mut(&mut self.stopped);
        if *stopped == stop {
            return;
        }
        *stopped = stop;
        if side == Side::Slave {
            self.delivered = stop.then(|| self.available());
            self.status &= !12;
            self.packet_event(if stop { 4 } else { 8 });
        }
        self.wake();
    }

    pub(super) fn flow(&mut self, p: &mut Proc, side: Side, control: FlowControl) -> Result<(), Errno> {
        match control {
            FlowControl::Local(flow) => self.suspend(side, flow),
            FlowControl::Send(flow) => {
                let c = self.termios.flow_byte(flow);
                if c != 0 {
                    self.inject(p, side.other(), c)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn inject(&mut self, p: &mut Proc, side: Side, c: u8) -> Result<(), Errno> {
        if side == Side::Master {
            // START and STOP can pass suspended output.
            if self.output.len() == OUTPUT + ECHO_ROOM {
                return Err(Errno::EAGAIN);
            }
            self.output.insert(self.available(), c);
            if let Some(n) = &mut self.delivered {
                *n = n.saturating_add(1);
            }
            self.arrive(Side::Master);
        } else {
            if self.pending.len() == PENDING {
                return Err(Errno::EAGAIN);
            }
            self.pending.push_back(c);
            self.refill(p);
        }
        Ok(())
    }

    pub(super) fn output_byte(&mut self, c: u8) -> bool {
        !self.stopped[0] && self.emit(c, Write::Output)
    }

    // A write consumes a byte only when its whole expansion fits. The
    // editor has reserved room before changing the line, even for a kill.
    #[inline]
    fn emit(&mut self, c: u8, write: Write) -> bool {
        let Some(out) = self.termios.expand(c, self.column) else { return true };
        let count = out.count.saturating_add(usize::from(out.cr));
        if write == Write::Output && self.output.len() > OUTPUT.saturating_sub(count) {
            return false;
        }
        if out.cr {
            self.output.push_back(b'\r');
        }
        if out.count == 1 {
            self.output.push_back(out.byte);
        } else {
            self.output.extend(core::iter::repeat_n(out.byte, out.count));
        }
        self.column = self.termios.advance(self.column, &out, write);
        if write == Write::Echo {
            self.input.column = self.termios.advance(self.input.column, &out, write);
        }
        true
    }

    fn echo(&mut self, c: u8) {
        if self.termios.local(ECHOCTL) && c.is_ascii_control() && c != b'\t' {
            self.emit(b'^', Write::Echo);
            self.emit(c ^ 64, Write::Echo);
        } else {
            self.emit(c, Write::Echo);
        }
    }

    fn finish_erasing(&mut self) {
        if self.erasing {
            self.emit(b'/', Write::Echo);
            self.erasing = false;
        }
    }

    fn echo_tail(&mut self, at: usize) {
        for i in at..self.input.buf.len() {
            if let Some(c) = self.input.buf.get(i) {
                self.echo(c.byte);
            }
        }
    }

    fn show_erase(&mut self, at: usize, c: u8, width: u8) {
        if self.termios.local(ECHOPRT) {
            if !self.erasing {
                self.emit(b'\\', Write::Echo);
                self.erasing = true;
            }
            self.echo_tail(at);
        } else {
            for _ in 0..width {
                self.emit(8, Write::Echo);
                if c != b'\t' {
                    self.emit(b' ', Write::Echo);
                    self.emit(8, Write::Echo);
                }
            }
        }
    }

    fn erase(&mut self, key: Edit, byte: u8) {
        let visual = key.visual(&self.termios);
        let mut word = false;
        let mut erased = false;
        while self.input.buf.len() > self.input.committed {
            let mut tail = self.input.buf.iter().enumerate().rev();
            let Some((at, letter)) = tail.find(|(i, c)| *i == self.input.committed || !self.termios.continuation(c.byte)) else { break };
            let c = letter.byte;
            // A run of continuation bytes at the start has no character to erase.
            if self.termios.continuation(c) && (key != Edit::Kill || visual) {
                break;
            }
            let alnum = line::word_byte(c);
            if key == Edit::Word && word && !alnum {
                break;
            }
            word |= alnum;
            if visual {
                self.show_erase(at, c, self.termios.erase_width(letter));
            }
            self.input.buf.truncate(at);
            erased = true;
            if key == Edit::Erase {
                break;
            }
        }
        if self.input.buf.len() == self.input.committed {
            self.finish_erasing();
        }
        if erased && !visual && self.termios.local(ECHO) {
            self.echo(byte);
            if key == Edit::Kill && self.termios.local(ECHOK) {
                self.emit(b'\n', Write::Echo);
            }
        }
    }

    fn signal_key(&mut self, p: &mut Proc, (sig, c): (u64, u8), batch: &Batch) {
        self.foreground_signal(p, sig);
        if !self.termios.local(NOFLSH) {
            self.output.truncate(batch.output);
            self.delivered = self.delivered.map(|n| n.min(self.output.len()));
            self.column = batch.column;
            self.input.clear();
            self.erasing = false;
            self.packet_event(3);
            self.wake();
        }
        if self.termios.ixon() {
            self.suspend(Side::Slave, Flow::Start);
        }
        if self.termios.local(ECHO) {
            self.echo(c);
        }
    }

    fn literal_next(&mut self) {
        self.input.literal = true;
        if self.termios.local(ECHO | ECHOCTL) {
            self.finish_erasing();
            self.emit(b'^', Write::Echo);
            self.emit(8, Write::Echo);
        }
    }

    pub(super) fn input_byte(&mut self, p: &mut Proc, c: u8, batch: &mut Batch) -> bool {
        if batch.plain.contains(c) && self.output.len() <= OUTPUT + ECHO_ROOM - 16 {
            return self.enqueue(line::Input::plain(c), Mark::Byte, batch);
        }
        let c = self.termios.translate(c);
        let special = !self.termios.external() && !self.input.literal;
        if special {
            match self.termios.flow_key(c) {
                FlowKey::Consume(flow) => {
                    self.suspend(Side::Slave, flow);
                    return true;
                }
                FlowKey::Resume => self.suspend(Side::Slave, Flow::Start),
                FlowKey::None => {}
            }
        }
        if !self.termios.external() && (self.termios.local(ECHO) || self.termios.local(ECHONL)) && self.output.len() > OUTPUT + ECHO_ROOM - 16 {
            return false;
        }
        let input = if special { self.termios.special(c) } else { line::Input::plain(c) };
        if input.reserves_line(&self.termios) {
            let letters = self.input.buf.len().saturating_sub(self.input.committed);
            if self.output.len().saturating_add(letters.saturating_mul(8)) > OUTPUT + ECHO_ROOM - 16 {
                return false;
            }
        }
        match input.action {
            Action::Ignore => {}
            Action::Signal(sig) => self.signal_key(p, (sig, c), batch),
            Action::Edit(key) => self.erase(key, input.byte),
            Action::Literal => self.literal_next(),
            Action::Reprint => {
                self.finish_erasing();
                self.echo(input.byte);
                self.emit(b'\n', Write::Echo);
                self.echo_tail(self.input.committed);
            }
            Action::Data(mark) => return self.enqueue(input, mark, batch),
        }
        true
    }

    #[inline]
    fn enqueue(&mut self, input: line::Input, mark: Mark, batch: &mut Batch) -> bool {
        let c = input.byte;
        let double = self.termios.doubles(c, mark);
        let canon = self.termios.canonical();
        // Reserve one slot for a delimiter, even after PARMRK expansion.
        if self.input.buf.len().saturating_add(usize::from(double)) >= CAP.saturating_sub(usize::from(mark == Mark::Byte)) {
            return canon && self.input.committed == 0;
        }
        self.input.literal = false;
        if self.input.buf.len() == self.input.committed {
            self.input.column = self.column;
        }
        let width = line::tab_width(self.input.column);
        if !self.termios.external() && mark != Mark::Eof {
            let newline = mark == Mark::End && c == b'\n';
            if self.termios.local(ECHO) || (newline && self.termios.local(ECHONL)) {
                self.finish_erasing();
                if newline || input.mapped_cr {
                    self.emit(c, Write::Echo);
                } else {
                    self.echo(c);
                }
            }
        }
        self.input.eofs = self.input.eofs.saturating_add(usize::from(mark == Mark::Eof));
        if double {
            self.input.buf.push_back(Letter { byte: c, mark: Mark::Byte, width });
        }
        self.input.buf.push_back(Letter { byte: c, mark, width });
        batch.enqueued = true;
        if !canon || mark != Mark::Byte {
            self.input.committed = self.input.buf.len();
        }
        true
    }

    // Only release deferred bytes when space opens, under the settings then in force.
    pub(super) fn refill(&mut self, p: &mut Proc) {
        if self.pending.is_empty() {
            return;
        }
        let mut batch = Batch::new(self);
        while let Some(&c) = self.pending.front() {
            if !self.input_byte(p, c, &mut batch) {
                break;
            }
            self.pending.pop_front();
        }
        if batch.queued != self.pending.len() {
            self.received(p, &batch);
            self.wake_writer(Side::Master);
        }
        if self.output.len() > batch.output {
            self.arrive(Side::Master);
        }
    }

    pub(super) fn received(&mut self, p: &Proc, batch: &Batch) {
        // A waiting reader may still have an interbyte timer after TCSETS.
        if batch.enqueued {
            self.input.last = p.h.clock(ARMU_HOST_CLOCK_MONOTONIC);
        }
        self.arrive(Side::Slave);
    }
}
