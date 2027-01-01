#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::sockets::address::{Address, Inet, Local, NetlinkAddr};

impl Proc {
    pub(in crate::syscall::calls) fn socket_bytes(&self, addr: u64, len: u64) -> Result<Vec<u8>, Errno> {
        if len > 128 {
            return Err(Errno::EINVAL);
        }
        self.mem.read_vec(addr, len).ok_or(Errno::EFAULT)
    }

    pub(super) fn bind(&mut self, args: Args) -> Answer {
        let q = Address::parse(args)?;
        let (_, s) = self.socket_at(q.fd)?;
        let raw = self.socket_bytes(q.addr, q.len)?;
        if s.netlink().is_some() {
            self.netlink_bind(&s, NetlinkAddr::parse(&raw)?)?;
        } else if s.local() {
            self.bind_local(&s, Local::bind(&raw)?)?;
        } else {
            self.bind_internet(&s, Inet::parse(s.family, &raw)?)?;
        }
        Ok(0)
    }

    fn bind_internet(&self, s: &Rc<Sock>, at: Inet) -> Result<(), Halt> {
        if Addr::from(at).outside() {
            return Err(self.limit_halt("bind", OUTSIDE, ""));
        }
        if s.view(|st| st.local != Addr::None) {
            return Err(Errno::EINVAL.into());
        }
        if (1..1024).contains(&at.port) && !identity_state::capable(self, identity_state::CAP_NET_BIND_SERVICE) {
            return Err(Errno::EACCES.into());
        }
        if s.datagram.is_some() {
            self.bind_datagram(s, at)?;
        } else {
            let mut global = self.h.state().sockets.try_borrow_mut().map_err(|_| Errno::EIO)?;
            global.bind_inet(s, at)?;
            s.with(|st| st.bound = Addr::from(at));
        }
        Ok(())
    }

    fn bind_local(&mut self, s: &Rc<Sock>, name: Option<Local<'_>>) -> Result<(), Halt> {
        if s.view(|st| st.local != Addr::None) {
            return match name {
                None => Ok(()),
                Some(Local::Path(given)) if self.file_at(given) => Err(Errno::EADDRINUSE.into()),
                Some(Local::Abstract(_) | Local::Path(_)) => Err(Errno::EINVAL.into()),
            };
        }
        let mut global = self.h.state().sockets.try_borrow_mut().map_err(|_| Errno::EIO)?;
        match name {
            None => global.autobind(s),
            Some(Local::Abstract(name)) => {
                if global.at_name(name, s.kind).is_some() {
                    return Err(Errno::EADDRINUSE.into());
                }
                global.add_name(name.to_vec(), s);
                s.with(|st| st.local = Addr::Abstract(name.to_vec()));
            }
            Some(Local::Path(given)) => {
                let (ino, path) = self.bind_path(s, given)?;
                global.add_path((ino, path), s, self.h.state());
                s.with(|st| st.local = Addr::Path(given.to_vec()));
            }
        }
        drop(global);
        renamed(s);
        Ok(())
    }

    fn file_at(&self, given: &[u8]) -> bool {
        let mut found = ArmuHostStat::default();
        self.resolve_name(i64::from(AT_FDCWD), given).is_ok_and(|path| self.h.stat(&path, 0, &mut found) >= 0)
    }

    fn bind_path(&self, s: &Sock, given: &[u8]) -> Result<(u64, Vec<u8>), Halt> {
        let path = self.resolve_name(i64::from(AT_FDCWD), given).map_err(Halt::from_error)?;
        let path = self.real_name(i64::from(AT_FDCWD), given, path);
        self.may_create(&path, false).map_err(|e| if e == Errno::EEXIST.negated() { Errno::EADDRINUSE.into() } else { Halt::from_error(e) })?;
        let cost = Global::name_cost(&path);
        if !self.charge(cost) {
            return Err(Errno::ENOBUFS.into());
        }
        match self.create_socket_file(s, &path) {
            Ok(ino) => Ok((ino, path)),
            Err(halt) => {
                self.h.state().release(cost);
                Err(halt)
            }
        }
    }

    fn create_socket_file(&self, s: &Sock, path: &[u8]) -> Result<u64, Halt> {
        let born = self.birth(path);
        let fd = self.h.open(path, ARMU_HOST_O_WRONLY | ARMU_HOST_O_CREAT | ARMU_HOST_O_EXCL, s.view(|st| st.mode) & !self.umask);
        let mut made = ArmuHostStat::default();
        let result = if fd < 0 {
            fd
        } else if !born.plain() && !self.chown_new_fd(fd, &born) {
            Errno::EIO.get().saturating_neg()
        } else {
            self.h.fstat(fd, &mut made)
        };
        if fd >= 0 {
            self.h.close(fd);
            // A file that could not be finished must not keep the name from the next bind.
            if result < 0 {
                self.h.unlink(path, 0);
            }
        }
        if result == Errno::EEXIST.get().saturating_neg() {
            return Err(Errno::EADDRINUSE.into());
        }
        if result < 0 {
            return Err(host_failure(result));
        }
        Ok(made.ino)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Shared;
    use crate::{GUEST_LO, PAGE};

    #[test]
    fn a_bad_address_does_not_bind() {
        let host = Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        assert!(p.mem.take(GUEST_LO, PAGE));
        let fd = u64::try_from(p.test_call(198, [1, 1, 0, 0, 0, 0])).unwrap();
        assert_eq!(p.test_call(200, [fd, 0, 129, 0, 0, 0]), Errno::EINVAL.negated());
        assert_eq!(p.test_call(200, [fd, 0, 111, 0, 0, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(200, [fd, GUEST_LO, 3, 0, 0, 0]), Errno::EINVAL.negated());
        p.put(GUEST_LO, &[1, 0, 0]).unwrap();
        assert_eq!(p.test_call(200, [fd, GUEST_LO, 3, 0, 0, 0]), 0);
        assert_eq!(p.test_call(200, [fd, GUEST_LO, 3, 0, 0, 0]), Errno::EINVAL.negated());
    }
}
