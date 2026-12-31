#![forbid(unsafe_code)]

use super::sockets_state::{Addr, Phase, Sock, AF_INET6};
use crate::answer::{Answer, Halt};
use crate::syscall::calls::identity_state;
use crate::Proc;
use alloc::rc::Rc;
use armuser_linux_logic::args::{int, Args};
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::sockets::options::*;
use armuser_linux_logic::sockets::scalar::{Capability, Rule};
use armuser_linux_logic::sockets::{Access, Direction};

mod get;
mod set;

impl Sock {
    fn protocol(&self) -> Protocol {
        if self.local() {
            Protocol::Local
        } else if self.netlink().is_some() {
            Protocol::Netlink
        } else {
            Protocol::Internet {
                ipv6: self.family == AF_INET6,
                transport: if self.datagram.is_some() { Transport::Datagram } else { Transport::Stream },
            }
        }
    }

    pub(super) fn kept_value(&self, level: u16, option: u16, default: i32) -> i32 {
        self.view(|st| st.kept.iter().find(|k| (k.0, k.1) == (level, option)).map_or(default, |k| k.2))
    }

    fn keep_value(&self, key: Key, v: i32) {
        self.with(|st| match st.kept.iter_mut().find(|k| (k.0, k.1) == key) {
            Some(k) => k.2 = v,
            None => st.kept.push((key.0, key.1, v)),
        });
    }

    pub(super) fn peek_skip(&self, access: Access) -> usize {
        if access == Access::Consume {
            return 0;
        }
        access.skip(self.kept_value(SOL_SOCKET, 42, -1))
    }

    pub(super) fn move_peek(&self, access: Access, bytes: usize) {
        if let Some(next) = access.advance(self.kept_value(SOL_SOCKET, 42, -1), bytes) {
            self.keep_value((SOL_SOCKET, 42), next);
        }
    }

    fn timeout(&self, direction: Direction) -> Option<i64> {
        self.view(|st| match direction {
            Direction::Receive => st.timeouts[0],
            Direction::Send => st.timeouts[1],
        })
    }
}

impl Proc {
    fn option_socket(&self, request: &Request) -> Result<Rc<Sock>, Errno> {
        let file = self.data_file(u64::from(request.fd.get())).ok_or(Errno::EBADF)?;
        file.socket().cloned().ok_or(Errno::ENOTSOCK)
    }

    fn timeval_word(&self, layout: Layout) -> usize {
        match layout {
            Layout::Wide => 8,
            Layout::Native => crate::abi!(self, 4, 8),
        }
    }

    // Accept uses the receive timeout and connect uses the send timeout.
    pub(super) fn socket_pause(&mut self, s: &Sock, direction: Direction) -> Halt {
        let until = if self.th.resumed() { self.th.deadline } else { s.timeout(direction).map(|span| self.deadline(span)) };
        let Some(mono) = until else { return Halt::RETRY };
        if self.th.done.take().is_some() || self.h.clock(crate::host::ARMU_HOST_CLOCK_MONOTONIC) >= mono {
            return Errno::EAGAIN.into();
        }
        Halt::Park { wait: crate::thread::Wait::Poll, until: Some(crate::thread::Until { mono, wall: None }) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Shared;
    use crate::{GUEST_LO, PAGE};

    fn pair(test: impl FnOnce(&mut Proc, u64)) {
        let host = Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
        assert!(p.mem.take(GUEST_LO, PAGE));
        assert_eq!(p.test_call(199, [1, 1, 0, GUEST_LO, 0, 0]), 0);
        let fd = u64::from(p.mem.read_u32(GUEST_LO).unwrap());
        test(&mut p, fd);
    }

    #[test]
    fn descriptor_then_level_then_value() {
        pair(|p, fd| {
            assert_eq!(p.test_call(208, [u64::MAX, 6, 1, 0, 0, 0]), Errno::EBADF.negated());
            assert_eq!(p.test_call(208, [fd, 6, 1, 0, 0, 0]), Errno::EOPNOTSUPP.negated());
            assert_eq!(p.test_call(208, [fd, 1, 13, 0, 3, 0]), Errno::EINVAL.negated());
            assert_eq!(p.test_call(208, [fd, 1, 13, 0, 4, 0]), Errno::EFAULT.negated());
        })
    }

    #[test]
    fn a_short_linger_does_not_install_the_first_word() {
        pair(|p, fd| {
            let high = 1 << 32;
            p.put(GUEST_LO, &1i32.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(208, [high | fd, high | 1, high | 13, GUEST_LO, high | 4, 0]), Errno::EINVAL.negated());
            p.put(GUEST_LO + 8, &8i32.to_le_bytes()).unwrap();
            assert_eq!(p.test_call(209, [fd, 1, 13, GUEST_LO, GUEST_LO + 8, 0]), 0);
            assert_eq!(p.mem.read_u64(GUEST_LO), Some(0));
        })
    }

    #[test]
    fn a_known_refusal_still_reads_the_output_length() {
        pair(|p, fd| {
            assert_eq!(p.test_call(209, [fd, 1, 22, 0, 0, 0]), Errno::EFAULT.negated());
            assert_eq!(p.test_call(209, [fd, 1, 22, 0, GUEST_LO, 0]), Errno::ENOPROTOOPT.negated());
            assert_eq!(p.test_call(209, [fd, 1, 71, 0, 0, 0]), Errno::ENOPROTOOPT.negated());
        })
    }
}
