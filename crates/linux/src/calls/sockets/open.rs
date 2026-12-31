#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::sockets::create::{Create, Flags, Kind};

impl Proc {
    pub(super) fn socket(&mut self, args: Args) -> Answer {
        let q = Create::parse(args, |_| Ok(()))?;
        if !self.charge(SOCKET_COST) {
            return Err(Errno::ENOBUFS.into());
        }
        let s = match q.kind {
            Kind::Netlink(kind, protocol) => self.netlink_new(kind, protocol),
            Kind::Local(kind) => Sock::new_local(kind, self.cred()),
            Kind::Stream(family) => Sock::new(family, self.cred()),
            Kind::Datagram(family) => Sock::new_datagram(family, self.cred()),
        };
        self.open_socket(s, q.flags)
    }

    pub(super) fn open_socket(&mut self, s: Rc<Sock>, flags: Flags) -> Answer {
        let file = self.socket_file(s, flags);
        self.install(file, flags.cloexec(), 0)
    }

    fn socket_file(&self, s: Rc<Sock>, flags: Flags) -> Rc<File> {
        let mut file = File::new(self.h, -1, flags.status());
        file.special = Some(Special::Socket(Socket(s)));
        Rc::new(file)
    }

    pub(super) fn socketpair(&mut self, args: Args) -> Answer {
        let q = Create::parse(args, |addr| self.mem.contains(addr, 8).then_some(()).ok_or(Errno::EFAULT))?;
        let Kind::Local(kind) = q.kind else { return Err(Errno::EOPNOTSUPP.into()) };
        if !self.charge(2 * SOCKET_COST) {
            return Err(Errno::ENOBUFS.into());
        }
        // Both files own their charges before either descriptor can fail.
        let (a, b) = Sock::pair(kind, self.cred());
        let (a, b) = (self.socket_file(a, q.flags), self.socket_file(b, q.flags));
        let first = self.install(a, q.flags.cloexec(), 0)?;
        let second = self.install(b, q.flags.cloexec(), 0).inspect_err(|_| self.undo_socket(first))?;
        self.put_pair(q.addr, first, second).inspect_err(|_| {
            self.undo_socket(second);
            self.undo_socket(first);
        })
    }

    fn undo_socket(&mut self, fd: u64) {
        if let Some(slot) = usize::try_from(fd).ok().and_then(|i| self.fds.get_mut(i)) {
            *slot = Default::default();
        }
    }

    fn put_pair(&mut self, addr: u64, first: u64, second: u64) -> Answer {
        let mut bytes = [0; 8];
        let (lo, hi) = bytes.split_at_mut(4);
        lo.copy_from_slice(&i32::try_from(first).map_err(|_| Errno::EMFILE)?.to_le_bytes());
        hi.copy_from_slice(&i32::try_from(second).map_err(|_| Errno::EMFILE)?.to_le_bytes());
        self.put(addr, &bytes).ok_or(Errno::EFAULT)?;
        Ok(0)
    }
}
