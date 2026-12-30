#![forbid(unsafe_code)]
use super::*;
use events::{Control, Interest, Operation};

struct Change {
    ep: Rc<File>,
    target: Rc<File>,
    fd: u64,
    interest: Interest,
}

impl Proc {
    pub(crate) fn epoll_ctl(&mut self, args: Args) -> Answer {
        let request = Control::parse(args);
        let interest = match request.event {
            Some(at) => Interest::read(self.mem.read_array::<16>(at).ok_or(Errno::EFAULT)?),
            None => Interest::default(),
        };
        let ep = self.file(descriptor(request.epfd)).cloned().ok_or(Errno::EBADF)?;
        let fd = descriptor(request.fd);
        let target = self.file(fd).cloned().ok_or(Errno::EBADF)?;
        if target.reopen && !target.is_host_device() && !(target.chr && target.rdev == RDEV_RANDOM) {
            return Err(Errno::EPERM.into());
        }
        let change = Change { ep, target, fd, interest };
        change.apply(self, request.operation)
    }
}

impl Change {
    fn apply(&self, p: &Proc, operation: Result<Operation, Errno>) -> Answer {
        let Some(Special::Epoll(set)) = &self.ep.special else { return Err(Errno::EINVAL.into()) };
        if Rc::ptr_eq(&self.ep, &self.target) {
            return Err(Errno::EINVAL.into());
        }
        let op = operation?;
        self.interest.validate(op)?;
        let Interest { events, data } = self.interest;
        if events & EXCLUSIVE != 0 && matches!(self.target.special, Some(Special::Epoll(_))) {
            return Err(Errno::EINVAL.into());
        }
        if op != Operation::Delete {
            Proc::check_arg("epoll_ctl", "events", u64::from(events))?;
        }
        let mut watches = set.watches.borrow_mut();
        // A watch belongs to the open file and the number it was registered under.
        watches.retain(|w| w.file.strong_count() > 0);
        let at = watches.iter().position(|w| w.fd == self.fd && w.file.upgrade().is_some_and(|f| Rc::ptr_eq(&f, &self.target)));
        match (op, at) {
            (Operation::Add, Some(_)) => return Err(Errno::EEXIST.into()),
            (Operation::Add, None) => watches.push(self.add(p)?),
            (Operation::Modify | Operation::Delete, None) => return Err(Errno::ENOENT.into()),
            (Operation::Delete, Some(i)) => {
                watches.remove(i);
                self.unlink();
            }
            (Operation::Modify, Some(i)) => {
                let w = watches.get_mut(i).ok_or(Errno::ENOENT)?;
                if w.events & EXCLUSIVE != 0 {
                    return Err(Errno::EINVAL.into());
                }
                (w.events, w.data, w.armed, w.fresh, w.queued) = (events, data, true, true, None);
            }
        }
        Ok(0)
    }

    fn add(&self, p: &Proc) -> Result<Watch, Errno> {
        if !p.charge(WATCH_COST) {
            return Err(Errno::ENOSPC);
        }
        let Interest { events, data } = self.interest;
        // Charge before checking for cycles. Dropping the watch releases the charge on failure.
        let watch = Watch {
            fd: self.fd,
            file: Rc::downgrade(&self.target),
            events,
            data,
            armed: true,
            fresh: true,
            queued: None,
            last: 0,
            seen: (0, 0),
            claimed: events & EXCLUSIVE != 0 && readiness_in(&self.target, wanted(events), p.asker(), &mut Looked::default()) != 0,
            blocked: (0, 0),
            host: p.h,
        };
        if let Some(Special::Epoll(inner)) = &self.target.special {
            let below = nest_below(&self.target, &mut BTreeMap::new(), 0);
            let above = nest_above(&self.ep, &mut BTreeMap::new(), 0);
            if nests(&self.target, &self.ep, &mut BTreeMap::new(), 0) || below.saturating_add(above) > MAX_NEST {
                return Err(Errno::ELOOP);
            }
            if let Ok(mut parents) = inner.parents.try_borrow_mut() {
                parents.retain(|p| p.strong_count() > 0);
                parents.push(Rc::downgrade(&self.ep));
            }
        }
        Ok(watch)
    }

    fn unlink(&self) {
        if let Some(Special::Epoll(inner)) = &self.target.special {
            if let Ok(mut parents) = inner.parents.try_borrow_mut() {
                if let Some(at) = parents.iter().position(|p| core::ptr::eq(p.as_ptr(), Rc::as_ptr(&self.ep))) {
                    parents.remove(at);
                }
            }
        }
    }
}
