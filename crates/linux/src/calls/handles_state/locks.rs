use crate::answer::{Answer, Halt};
use crate::{File, Proc};
use alloc::rc::Rc;
use armuser_linux_logic::args::Args;
use armuser_linux_logic::descriptors::handles::{Flock, Lock};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::io::Mode;

#[derive(PartialEq)]
enum Key {
    Host(u64, Vec<u8>),
    Pipe(usize),
    Own(usize),
}

pub(super) struct Held {
    owner: usize,
    key: Key,
    op: Lock,
}

fn key_of(f: &File) -> Key {
    if let Some(m) = f.memfd() {
        Key::Own(m.identity())
    } else if f.special.is_some() {
        Key::Own(core::ptr::from_ref(f).addr())
    } else if let Some(pipe) = &f.pipe {
        Key::Pipe(Rc::as_ptr(pipe).addr())
    } else if f.reopen {
        Key::Host(f.ino, if f.ino == 0 { f.path() } else { Vec::new() })
    } else {
        Key::Own(core::ptr::from_ref(f).addr())
    }
}

pub(crate) fn flock(p: &mut Proc, args: Args) -> Answer {
    let Some(q) = Flock::parse(args)? else { return Ok(0) };
    let f = p.data_file(u64::from(q.fd.get())).ok_or(Errno::EBADF)?;
    if q.op != Lock::Unlock && !f.can_read() && !f.can_write() {
        return Err(Errno::EBADF.into());
    }
    let owner = Rc::as_ptr(&f).addr();
    let key = key_of(&f);
    let mut g = p.h.state().handles.try_borrow_mut().map_err(|_| Halt::internal("lock table is in use"))?;
    let locks = &mut g.locks;
    if locks.iter().any(|l| l.owner == owner && l.op == q.op) {
        return Ok(0);
    }
    // A refused conversion drops the old lock even if the new one must wait.
    locks.retain(|l| l.owner != owner);
    if q.op == Lock::Unlock {
        return Ok(0);
    }
    if locks.iter().any(|l| l.key == key && (q.op == Lock::Exclusive || l.op == Lock::Exclusive)) {
        return Err(match q.mode {
            Mode::Nonblocking => Errno::EAGAIN.into(),
            Mode::Blocking => Halt::RETRY,
        });
    }
    locks.push(Held { owner, key, op: q.op });
    Ok(0)
}

pub(crate) fn file_closed(f: &File) {
    if let Ok(mut g) = f.host.state().handles.try_borrow_mut() {
        let owner = core::ptr::from_ref(f).addr();
        g.locks.retain(|l| l.owner != owner);
    }
}
