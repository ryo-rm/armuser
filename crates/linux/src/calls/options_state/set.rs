#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::sockets::options::Setting::*;
use armuser_linux_logic::sockets::options::Word::*;

struct Input {
    addr: u64,
    len: i32,
}

impl Input {
    fn require(&self, n: i32) -> Result<(), Errno> {
        (self.len >= n).then_some(()).ok_or(Errno::EINVAL)
    }

    fn word(&self, p: &Proc) -> Result<i32, Errno> {
        self.require(4)?;
        p.mem.read_u32(self.addr).map(u32::cast_signed).ok_or(Errno::EFAULT)
    }

    fn linger(&self, p: &Proc) -> Result<[i32; 2], Errno> {
        let on = self.word(p)?;
        self.require(8)?;
        let seconds = p.mem.read_u32(self.addr.checked_add(4).ok_or(Errno::EFAULT)?).ok_or(Errno::EFAULT)?;
        Ok([i32::from(on != 0), seconds.cast_signed()])
    }

    fn name(&self, p: &Proc) -> Result<Vec<u8>, Errno> {
        let n = u64::from(self.len.cast_unsigned().min(16));
        let mut raw = p.mem.read_vec(self.addr, n).ok_or(Errno::EFAULT)?;
        if let Some(end) = raw.iter().position(|&c| c == 0) {
            raw.truncate(end)
        }
        Ok(raw)
    }
}

impl Proc {
    pub(crate) fn setsockopt(&mut self, args: Args) -> Answer {
        let q = Request::parse(args)?;
        let s = self.option_socket(&q)?;
        let option = q.resolve(Operation::Set, s.protocol())?;
        let input = Input { addr: q.value, len: int(q.length) };
        self.set_option(&s, option, input)?;
        Ok(0)
    }

    fn set_option(&self, s: &Sock, option: Setting, input: Input) -> Result<(), Errno> {
        match option {
            Scalar(rule) => self.set_scalar(s, rule, input)?,
            Timeout(direction, layout) => s.set_span(direction, self.read_span(layout, input)?),
            Device => match input.name(self)?.as_slice() {
                b"" => s.with(|st| st.device.clear()),
                b"lo" => s.with(|st| st.device = b"lo\0".to_vec()),
                _ => return Err(Errno::ENODEV),
            },
            Congestion => {
                let name = input.name(self)?;
                if name != b"cubic" && name != b"reno" {
                    return Err(Errno::ENOENT);
                }
                s.with(|st| st.congestion = name);
            }
            Force(direction) => {
                if !self.net_capable(Capability::Admin) {
                    return Err(Errno::EPERM);
                }
                let size = input.word(self)?.saturating_mul(2);
                s.set_buffer(direction, size.max(if direction == Direction::Send { 4608 } else { 9216 }));
            }
            Integer(PassCred | PassSec) if !s.local() => return Err(Errno::EOPNOTSUPP),
            Detach => return Err(Errno::ENOENT),
            JoinV4 | JoinV6 => return self.refuse_membership(s, option, input),
            Info => {
                input.require(4)?;
                return Err(Errno::ENOPROTOOPT);
            }
            PeerName | Type | Error | Domain | ProtocolNumber | Accepting | PeerCred => return Err(Errno::ENOPROTOOPT),
            Linger => {
                let linger = input.linger(self)?;
                s.with(|st| st.linger = linger);
            }
            Integer(word) => s.set_word(word, input.word(self)?)?,
        }
        Ok(())
    }

    fn refuse_membership(&self, s: &Sock, option: Setting, input: Input) -> Result<(), Errno> {
        if matches!(option, JoinV4) {
            input.require(8)?;
            let group = self.mem.read_vec(input.addr, if input.len >= 12 { 12 } else { 8 }).ok_or(Errno::EFAULT)?;
            if !matches!(group.first(), Some(224..=239)) {
                return Err(Errno::EINVAL);
            }
        } else {
            input.require(20)?;
            if s.datagram.is_none() {
                return Err(Errno::EPROTO);
            }
        }
        Err(Errno::ENOPROTOOPT)
    }

    fn net_capable(&self, cap: Capability) -> bool {
        identity_state::capable(self, identity_state::CAP_NET_ADMIN)
            || matches!(cap, Capability::AdminOrRaw) && identity_state::capable(self, identity_state::CAP_NET_RAW)
    }

    fn set_scalar(&self, s: &Sock, rule: &Rule, input: Input) -> Result<(), Errno> {
        let transport = s.protocol().transport();
        let raw = match rule.width(input.len, transport)? {
            Width::Word => self.mem.read_u32(input.addr).ok_or(Errno::EFAULT)?.cast_signed(),
            Width::Byte => i32::from(self.mem.read_u8(input.addr).ok_or(Errno::EFAULT)?),
            Width::Zero => 0,
        };
        if rule.key == (IPPROTO_TCP, 10) && raw == 0 && !s.closed_state() {
            return Err(Errno::EINVAL);
        }
        if let Some(v) = rule.set(raw, transport, |cap| self.net_capable(cap))? {
            s.keep_value(rule.key, v);
        }
        Ok(())
    }

    fn read_span(&self, layout: Layout, input: Input) -> Result<Option<i64>, Errno> {
        let (seconds, micro) = if self.timeval_word(layout) == 4 {
            input.require(8)?;
            let [a, b, c, d, e, f, g, h] = self.mem.read_array(input.addr).ok_or(Errno::EFAULT)?;
            (i64::from(i32::from_le_bytes([a, b, c, d])), i64::from(i32::from_le_bytes([e, f, g, h])))
        } else {
            input.require(16)?;
            let bytes = self.mem.read_array::<16>(input.addr).ok_or(Errno::EFAULT)?;
            let (a, b) = bytes.split_at(8);
            (i64::from_le_bytes(a.try_into().map_err(|_| Errno::EINVAL)?), i64::from_le_bytes(b.try_into().map_err(|_| Errno::EINVAL)?))
        };
        timeout(seconds, micro)
    }
}

impl Sock {
    fn set_span(&self, direction: Direction, span: Option<i64>) {
        self.with(|st| match direction {
            Direction::Receive => st.timeouts[0] = span,
            Direction::Send => st.timeouts[1] = span,
        });
    }

    fn set_buffer(&self, direction: Direction, size: i32) {
        self.with(|st| match direction {
            Direction::Send => st.bufs[0] = size,
            Direction::Receive => {
                st.rcvbuf_locked = true;
                st.bufs[1] = size
            }
        });
    }

    fn set_word(&self, option: Word, v: i32) -> Result<(), Errno> {
        match option {
            PassCred => self.with(|st| st.passcred = v != 0),
            PassSec => self.with(|st| st.passsec = v != 0),
            LowWater => {
                let tcp = !self.local() && self.datagram.is_none();
                let limit = tcp.then(|| self.view(|st| if st.rcvbuf_locked { st.bufs[1] } else { 3_740_160 }));
                self.keep_value((SOL_SOCKET, 18), low_water(v, limit)?);
                if tcp {
                    self.wake_readers()
                }
            }
            PeekOffset => self.keep_value((SOL_SOCKET, 42), v),
            Reuse => self.with(|st| st.reuseaddr = v != 0),
            Alive => self.with(|st| st.keepalive = v != 0),
            Buffer(dir) => self.set_buffer(dir, buffer_size(v, dir)),
            NoDelay => self.with(|st| st.nodelay = v != 0),
            Cork => self.with(|st| st.cork = v != 0),
            FastOpen => self.with(|st| st.fastopen = v != 0),
            Keep(field) => {
                let max = if matches!(field, KeepAlive::Count) { 127 } else { 32767 };
                if !(1..=max).contains(&v) {
                    return Err(Errno::EINVAL);
                }
                self.with(|st| match field {
                    KeepAlive::Idle => st.keep[0] = v,
                    KeepAlive::Interval => st.keep[1] = v,
                    KeepAlive::Count => st.keep[2] = v,
                });
            }
            V6Only => {
                if self.view(|st| st.local != Addr::None) {
                    return Err(Errno::EINVAL);
                }
                self.with(|st| st.v6only = v != 0)
            }
        }
        Ok(())
    }
}
