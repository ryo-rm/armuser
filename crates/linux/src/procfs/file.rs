#![forbid(unsafe_code)]

mod directory;
mod open;
#[cfg(test)]
mod tests;

use super::{Field, Link, Node, What};
use crate::answer::{signed_answer, Answer, Halt};
use crate::host::ArmuHostStat;
use crate::syscall::calls::hooks::Kind;
use crate::syscall::IO_MAX;
use crate::{File, Proc, Special};
use alloc::rc::Rc;
use armuser_linux_logic::descriptors::handles::Transfer;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::{byte_count, Buffer};
use core::cell::Cell;

type Entry = (Vec<u8>, u64, u8);

pub(crate) struct ProcFile {
    pub node: Node,
    // A read at zero refreshes the text. A seek to zero discards the directory snapshot.
    text: Cell<Option<Vec<u8>>>,
    list: Cell<Option<Vec<Entry>>>,
}

pub(crate) enum Opened {
    Done(u64),
    Host(Vec<u8>),
}

enum TextError {
    File(Errno),
    Random(i32),
}

impl TextError {
    fn answer(self) -> Answer {
        match self {
            Self::File(e) => Err(e.into()),
            Self::Random(r) => signed_answer(i64::from(r)),
        }
    }
}

struct ReadAt {
    dst: Buffer,
    pos: i64,
}

impl ProcFile {
    fn new(node: Node) -> Self {
        Self { node, text: Cell::new(None), list: Cell::new(None) }
    }

    pub(crate) fn stale(&self, f: &File) -> bool {
        self.node.pid != 0
            && self.node.what != What::Text(Field::Unix)
            && f.name.as_ref().is_some_and(|place| place.state() != crate::place::State::Named)
    }

    fn make(&self, p: &Proc, charged: u64) -> Result<Vec<u8>, TextError> {
        if let What::Text(field) = self.node.what {
            return p.process_text(self.node, field, charged).map_err(TextError::File);
        }
        if let What::System(field) = self.node.what {
            return p.system_text(self.node, field).map_err(TextError::Random);
        }
        Err(TextError::File(Errno::EINVAL))
    }

    fn read_from(&self, p: &mut Proc, f: &File, ReadAt { dst, pos }: ReadAt) -> Answer {
        if dst.len == 0 {
            return Ok(0);
        }
        pos.checked_add_unsigned(dst.len).ok_or(Errno::EINVAL)?;
        let kept = if pos == 0 { None } else { self.text.take() };
        let text = match kept {
            Some(text) => text,
            None => {
                if self.stale(f) {
                    return Err(Errno::ESRCH.into());
                }
                let text = match self.make(p, f.charged.get()) {
                    Ok(text) => text,
                    Err(e) => return e.answer(),
                };
                let bytes = byte_count(text.len());
                if !p.charge(bytes.saturating_sub(f.charged.get())) {
                    return Err(Errno::ENOMEM.into());
                }
                f.charged.set(f.charged.get().max(bytes));
                text
            }
        };
        // The snapshot and its charge survive even a fault on the first byte.
        let rest = usize::try_from(pos).ok().and_then(|i| text.get(i..)).unwrap_or_default();
        let answer = copy_text(p, dst, rest);
        self.text.set(Some(text));
        answer
    }

    fn write_to(&self, p: &mut Proc, f: &File, src: Buffer) -> Answer {
        if self.node.what == What::Text(Field::Status) {
            return Err(Errno::EINVAL.into());
        }
        if self.node.what != What::Text(Field::Comm) {
            return Err(Errno::EIO.into());
        }
        if self.stale(f) {
            return Err(Errno::ESRCH.into());
        }
        if self.node.pid != p.pid {
            return Err(Errno::EINVAL.into());
        }
        let bytes = p.mem.read_vec(src.addr, src.len.min(15)).ok_or(Errno::EFAULT)?;
        let tid = if self.node.tid != 0 { self.node.tid } else { p.pid };
        let t = p.each_thread_mut().find(|t| t.tid == tid).ok_or(Errno::ESRCH)?;
        t.comm = [0; 16];
        for (d, s) in t.comm.iter_mut().zip(bytes) {
            *d = s;
        }
        Ok(src.len.min(IO_MAX))
    }

    // Directory offsets count records. Only sysfs files have an end to seek from.
    fn seek_base(&self, p: &Proc, f: &File, whence: u64) -> Option<i64> {
        match whence {
            0 => Some(0),
            1 if f.dir => i64::try_from(f.cookie.get()).ok(),
            1 => Some(f.pos.get()),
            2 if f.dir => Some(0),
            2 if self.node.sysfs() => i64::try_from(p.node_stat(self.node).size).ok(),
            _ => None,
        }
    }

    fn set_position(&self, p: &Proc, f: &File, to: i64) {
        if f.dir {
            f.dots.set(u32::try_from(to.min(2)).unwrap_or(2));
            f.entries.set(to.cast_unsigned().saturating_sub(2));
            f.cookie.set(to.cast_unsigned());
            if to == 0 {
                self.list.set(None);
                p.h.state().release(f.charged.replace(0));
            }
        } else {
            f.pos.set(to);
        }
    }
}

fn copy_text(p: &mut Proc, dst: Buffer, rest: &[u8]) -> Answer {
    if rest.is_empty() {
        return Ok(0);
    }
    let n = p.mem.reach_to_write(dst.addr, dst.len.min(IO_MAX).min(byte_count(rest.len())));
    if n == 0 {
        return Err(Errno::EFAULT.into());
    }
    let end = usize::try_from(n).map_err(|_| Errno::EFAULT)?;
    p.put(dst.addr, rest.get(..end).ok_or(Errno::EFAULT)?).ok_or(Errno::EFAULT)?;
    Ok(n)
}

fn advance(f: &File, answer: Answer) -> Answer {
    let n = answer?;
    if n.cast_signed() > 0 {
        f.pos.set(f.pos.get().saturating_add_unsigned(n));
    }
    Ok(n)
}

impl Kind for ProcFile {
    fn read(&self, p: &mut Proc, f: &File, buf: Buffer) -> Answer {
        let q = ReadAt { dst: buf, pos: f.pos.get() };
        let answer = self.read_from(p, f, q);
        advance(f, answer)
    }

    fn write(&self, p: &mut Proc, f: &File, buf: Buffer) -> Answer {
        let answer = self.write_to(p, f, buf);
        advance(f, answer)
    }

    fn at(&self, p: &mut Proc, f: &File, is_write: bool, Transfer { buf, pos: offset }: Transfer) -> Answer {
        if is_write {
            self.write_to(p, f, buf)
        } else {
            self.read_from(p, f, ReadAt { dst: buf, pos: offset })
        }
    }

    fn stat(&self, p: &Proc, _f: &File) -> Option<ArmuHostStat> {
        Some(p.node_stat(self.node))
    }

    fn fs_magic(&self) -> u64 {
        self.node.magic()
    }

    fn seek(&self, p: &mut Proc, f: &File, offset: i64, whence: u64) -> Answer {
        let base = self.seek_base(p, f, whence);
        let Some(to) = base.and_then(|b| b.checked_add(offset)).filter(|&to| to >= 0) else {
            return Err(Errno::EINVAL.into());
        };
        self.set_position(p, f, to);
        Ok(to.cast_unsigned())
    }

    fn mmap(&self, _p: &mut Proc, _f: &File, _q: armuser_linux_logic::mm::map::Map) -> Answer {
        if self.node.pid == 0 && !self.node.sysfs() {
            Err(Errno::EIO.into())
        } else {
            Err(Errno::ENODEV.into())
        }
    }
}
