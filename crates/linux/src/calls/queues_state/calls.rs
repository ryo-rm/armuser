#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::queues::{check_name, Attributes, Capacity, Open, Transfer};

fn attributes(p: &Proc, at: u64) -> Result<Attributes, Errno> {
    let raw = crate::abi!(p, p.arm_mq_attr(at), p.mem.read_array::<64>(at)).ok_or(Errno::EFAULT)?;
    Ok(Attributes::read(raw))
}

fn capable(p: &Proc, call: &str) -> Result<(), Halt> {
    if identity_state::capable(p, identity_state::CAP_DAC_OVERRIDE) {
        Ok(())
    } else {
        Err(p.limit_halt(call, "as a user other than root", ""))
    }
}

pub(crate) fn mq_open(p: &mut Proc, args: Args) -> Answer {
    let request = Open::parse(args);
    Proc::check_arg("mq_open", "oflag", u64::from(request.flags))?;
    capable(p, "mq_open")?;
    let name = p.string(request.name).map_err(Halt::from_error)?;
    // Read the structure before checking the name, but validate its limits only on creation.
    let attr = request.attr.map(|at| attributes(p, at)).transpose()?;
    check_name(&name)?;
    let existing = p.h.state().queues.borrow().names.get(&name).cloned();
    let q = match existing {
        Some(_) if request.exclusive() => return Err(Errno::EEXIST.into()),
        Some(_) if request.invalid_mode() => return Err(Errno::EINVAL.into()),
        Some(q) => q,
        None if !request.creating() => return Err(Errno::ENOENT.into()),
        None if request.invalid_mode() => return Err(p.limit_halt("mq_open", "of access mode 3 that creates a queue", "")),
        None => create(p, name, Capacity::parse(attr)?)?,
    };
    {
        let mut queue = q.borrow_mut();
        queue.opens = queue.opens.saturating_add(1);
    }
    let mut f = File::new(p.h, -1, request.status());
    f.special = Some(Special::Queue(MqFd { q }));
    // A failed installation closes the new file. A newly linked queue retains its name.
    p.install(Rc::new(f), true, 0)
}

fn create(p: &Proc, name: Vec<u8>, cap: Capacity) -> Result<Shared, Halt> {
    let quota = cap.quota();
    let used = p.h.state().queues.try_borrow().map_or(0, |g| g.quota.get());
    if used.saturating_add(quota) > identity_state::limit(p, identity_state::RLIMIT_MSGQUEUE).0 {
        return Err(p.limit_halt("mq_open", "of a queue past RLIMIT_MSGQUEUE", ""));
    }
    let cost = byte_count(name.len()).saturating_add(OVERHEAD);
    if !p.charge(cost) {
        return Err(Errno::ENOMEM.into());
    }
    let q = Rc::new(RefCell::new(Queue { maxmsg: cap.messages, msgsize: cap.size, charged: cost, quota, linked: true, ..Default::default() }));
    let mut g = p.h.state().queues.borrow_mut();
    g.quota.set(g.quota.get().saturating_add(quota));
    g.live.retain(|w| w.strong_count() > 0);
    g.live.push(Rc::downgrade(&q));
    g.names.insert(name, q.clone());
    Ok(q)
}

pub(crate) fn mq_unlink(p: &mut Proc, [at, ..]: Args) -> Answer {
    capable(p, "mq_unlink")?;
    let name = p.string(at).map_err(Halt::from_error)?;
    check_name(&name)?;
    let shared = p.h.state().queues.borrow_mut().names.remove(&name).ok_or(Errno::ENOENT)?;
    let mut q = shared.borrow_mut();
    q.linked = false;
    if q.opens == 0 {
        q.free(p.h.state());
    }
    Ok(0)
}

pub(crate) fn mq_getsetattr(p: &mut Proc, [fd, new, old, ..]: Args) -> Answer {
    let new = (new != 0).then(|| attributes(p, new)).transpose()?;
    let (f, q) = queue_of(p, int(fd))?;
    let before = f.status.get();
    let report = {
        let q = q.borrow();
        Attributes { flags: u64::from(before & NONBLOCK), messages: q.maxmsg, size: q.msgsize, count: byte_count(q.msgs.len()) }.bytes()
    };
    if let Some(attr) = new {
        f.status.set(attr.apply(before)?);
    }
    // Changing the open file succeeds even when copying the previous attributes fails.
    if old != 0 {
        crate::abi!(p, p.put_arm_longs::<32>(old, &report), p.put(old, &report)).ok_or(Errno::EFAULT)?;
    }
    Ok(0)
}

pub(crate) fn mq_notify(p: &mut Proc, [fd, sev, ..]: Args) -> Answer {
    let notification = if sev != 0 {
        let raw = crate::abi!(p, p.arm_sigevent(sev), p.mem.read_array::<64>(sev)).ok_or(Errno::EFAULT)?;
        let event = Notification::parse(raw)?;
        if let Notification::Thread { cookie } = event {
            p.mem.read_array::<32>(cookie).ok_or(Errno::EFAULT)?;
            return Err(p.limit_halt("mq_notify", "with SIGEV_THREAD", ""));
        }
        Some(event)
    } else {
        None
    };
    let (f, q) = queue_of(p, int(fd))?;
    let mut q = q.borrow_mut();
    match notification {
        None => {
            if q.notify.as_ref().is_some_and(|n| n.pid == p.pid) {
                q.notify = None;
            }
        }
        Some(_) if q.notify.is_some() => return Err(Errno::EBUSY.into()),
        Some(event) => q.notify = Some(Notify { pid: p.pid, file: Rc::as_ptr(&f).addr(), event }),
    }
    Ok(0)
}

fn timeout(p: &Proc, addr: u64) -> Result<Option<[u8; 16]>, Errno> {
    if addr == 0 {
        return Ok(None);
    }
    crate::abi!(p, p.arm_time_bytes(addr), p.mem.read_array::<16>(addr)).map(Some).ok_or(Errno::EFAULT)
}

fn deadline(p: &Proc, wall: i64) -> Until {
    let mono = p.deadline(wall.saturating_sub(p.h.clock(ARMU_HOST_CLOCK_REALTIME)));
    Until { mono, wall: Some(wall) }
}

pub(crate) fn mq_timedsend(p: &mut Proc, args: Args) -> Answer {
    let request = Transfer::send(args);
    // The read can fault before an invalid priority. The priority precedes validation of the time.
    let raw = timeout(p, request.timeout)?;
    let priority = request.priority?;
    let timeout = raw.map(armuser_linux_logic::queues::timeout).transpose()?;
    let (f, q) = queue_of(p, request.fd)?;
    if f.status.get() & MODE == 0 {
        return Err(Errno::EBADF.into());
    }
    if request.len > q.borrow().msgsize {
        return Err(Errno::EMSGSIZE.into());
    }
    let until = timeout.map(|wall| deadline(p, wall));
    let full = {
        let q = q.borrow();
        byte_count(q.msgs.len()) >= q.maxmsg
    };
    if full {
        if f.status.get() & NONBLOCK != 0 {
            return Err(Errno::EAGAIN.into());
        }
        return p.queue_wait(until);
    }
    let cost = request.len.saturating_add(OVERHEAD);
    if !p.charge(cost) {
        return Err(Errno::ENOMEM.into());
    }
    let Some(data) = p.mem.read_vec(request.data, request.len) else {
        p.h.state().release(cost);
        return Err(Errno::EFAULT.into());
    };
    if let Some(n) = q.borrow_mut().push(priority, data, cost) {
        n.deliver(p)?;
    }
    Ok(0)
}

impl Notify {
    fn deliver(self, p: &mut Proc) -> Result<(), Halt> {
        let Notification::Signal { signal: Some(sig), value } = self.event else { return Ok(()) };
        // The message is queued and the one-shot registration consumed even on a named stop.
        if self.pid != p.pid {
            return Err(p.limit_halt("mq_timedsend", "of a message that notifies another process", ""));
        }
        let mut tail = [0u8; 16];
        let (ids, payload) = tail.split_at_mut(8);
        let (pid, uid) = ids.split_at_mut(4);
        pid.copy_from_slice(&uint(p.pid.cast_unsigned()).to_le_bytes());
        uid.copy_from_slice(&p.uid.to_le_bytes());
        payload.copy_from_slice(&value.to_le_bytes());
        p.post_tail(sig.number(), SI_MESGQ, tail);
        Ok(())
    }
}

impl Queue {
    // Only the first message, with no receiver waiting, consumes a registration.
    fn push(&mut self, priority: u32, data: Vec<u8>, cost: u64) -> Option<Notify> {
        let first = self.msgs.is_empty();
        let at = self.msgs.iter().position(|m| m.0 < priority).unwrap_or(self.msgs.len());
        let len = byte_count(data.len());
        self.msgs.insert(at, (priority, data));
        self.wakes.0 = self.wakes.0.wrapping_add(1);
        self.qsize = self.qsize.saturating_add(len);
        self.charged = self.charged.saturating_add(cost);
        if first && self.receivers.is_empty() {
            self.notify.take()
        } else {
            None
        }
    }

    fn pop(&mut self, p: &Proc) -> Option<(u32, Vec<u8>)> {
        let message = self.msgs.pop_front()?;
        self.wakes.1 = self.wakes.1.wrapping_add(1);
        let len = byte_count(message.1.len());
        self.qsize = self.qsize.saturating_sub(len);
        let cost = len.saturating_add(OVERHEAD);
        self.charged = self.charged.saturating_sub(cost);
        p.h.state().release(cost);
        Some(message)
    }
}

pub(crate) fn mq_timedreceive(p: &mut Proc, args: Args) -> Answer {
    let r = Transfer::receive(args);
    let timeout = timeout(p, r.timeout)?.map(armuser_linux_logic::queues::timeout).transpose()?;
    let (f, q) = queue_of(p, r.fd)?;
    if f.status.get() & MODE == 1 {
        return Err(Errno::EBADF.into());
    }
    if r.len < q.borrow().msgsize {
        return Err(Errno::EMSGSIZE.into());
    }
    let me = (p.pid, p.th.tid);
    let taken = q.borrow_mut().pop(p);
    let Some((priority, data)) = taken else {
        if f.status.get() & NONBLOCK != 0 {
            return Err(Errno::EAGAIN.into());
        }
        let until = timeout.map(|wall| deadline(p, wall));
        let mut q = q.borrow_mut();
        if !q.receivers.contains(&me) {
            q.receivers.push(me);
        }
        let answer = p.queue_wait(until);
        if matches!(answer, Err(Halt::Errno(Errno::ETIMEDOUT))) {
            q.receivers.retain(|r| *r != me);
        }
        return answer;
    };
    q.borrow_mut().receivers.retain(|r| *r != me);
    // Both copies follow removal and accounting. Failure of the second keeps the first write.
    p.put(r.data, &data).ok_or(Errno::EFAULT)?;
    if r.priority != 0 {
        p.put(r.priority, &priority.to_le_bytes()).ok_or(Errno::EFAULT)?;
    }
    Ok(byte_count(data.len()))
}
