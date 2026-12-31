#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::sockets::options::Setting::*;
use armuser_linux_logic::sockets::options::Word::*;

enum Value {
    Integer(i32),
    Bytes(Vec<u8>),
}

impl Proc {
    pub(crate) fn getsockopt(&mut self, args: Args) -> Answer {
        let q = Request::parse(args)?;
        let s = self.option_socket(&q)?;
        let option = q.resolve(Operation::Get, s.protocol())?;
        // TCP_MAXSEG probes the stream even when optlen is bad. SO_ERROR and TCP_INFO
        // must wait for a valid length before checking the host.
        let local_mss = matches!(option, Scalar(rule) if rule.key == (IPPROTO_TCP, 2)) && s.connected() && !s.leaves_the_run(self.h.state());
        let len = self.mem.read_u32(q.length).ok_or(Errno::EFAULT)?.cast_signed();
        let mut n = usize::try_from(len).map_err(|_| Errno::EINVAL)?;
        if matches!(option, Scalar(rule) if rule.key.0 == IPPROTO_IP) && (1..4).contains(&n) {
            n = 1
        }
        let word;
        let answer = if local_mss {
            // The negotiated MSS on loopback excludes twelve bytes of timestamps.
            let limit = s.kept_value(IPPROTO_TCP, 2, 0);
            Value::Integer(if limit == 0 { 536 } else { limit.saturating_sub(12) })
        } else {
            self.get_option(&s, option)?
        };
        let bytes = match &answer {
            Value::Bytes(data) => data.as_slice(),
            Value::Integer(v) => {
                word = v.to_le_bytes();
                &word
            }
        };
        let out = bytes.get(..n).unwrap_or(bytes);
        self.put(q.value, out).ok_or(Errno::EFAULT)?;
        let copied = u32::try_from(out.len()).map_err(|_| Errno::EINVAL)?;
        self.put(q.length, &copied.to_le_bytes()).ok_or(Errno::EFAULT)?;
        Ok(0)
    }

    fn get_option(&self, s: &Sock, option: Setting) -> Result<Value, Errno> {
        match option {
            Scalar(rule) => self.get_scalar(s, rule),
            Timeout(dir, layout) => {
                let span = s.timeout(dir).unwrap_or(0);
                let word = self.timeval_word(layout);
                let data =
                    [span / 1_000_000_000, span % 1_000_000_000 / 1000].into_iter().flat_map(|v| v.to_le_bytes().into_iter().take(word)).collect();
                Ok(Value::Bytes(data))
            }
            Device => Ok(Value::Bytes(s.view(|st| st.device.clone()))),
            PeerName if !s.has_peer() => Err(Errno::ENOTCONN),
            PeerName => Ok(Value::Bytes(s.view(|st| st.remote.encode(s.family)))),
            Force(_) | Detach | JoinV4 | JoinV6 => Err(Errno::ENOPROTOOPT),
            Integer(PassCred | PassSec) if !s.local() => Err(Errno::EOPNOTSUPP),

            Congestion => {
                let mut name = s.view(|st| if st.congestion.is_empty() { b"cubic".to_vec() } else { st.congestion.clone() });
                name.resize(16, 0);
                Ok(Value::Bytes(name))
            }
            Info => {
                s.check(&self.h);
                Ok(Value::Bytes(s.view(|st| st.tcp_info())))
            }
            Error => {
                s.check(&self.h);
                Ok(Value::Integer(s.with(|st| core::mem::take(&mut st.err))))
            }
            PeerCred => Ok(Value::Bytes(s.peer_credentials())),
            Linger => Ok(Value::Bytes(s.view(|st| st.linger.into_iter().flat_map(i32::to_le_bytes).collect()))),
            Type => Ok(Value::Integer(s.netlink_type().unwrap_or(if s.datagram.is_some() { 2 } else { i32::from(s.kind) }))),
            Domain => Ok(Value::Integer(i32::from(s.family))),
            ProtocolNumber => Ok(Value::Integer(match s.protocol() {
                Protocol::Local => 0,
                Protocol::Netlink => s.netlink().map_or(0, |n| n.protocol),
                Protocol::Internet { transport: Transport::Datagram, .. } => i32::from(IPPROTO_UDP),
                Protocol::Internet { transport: Transport::Stream, .. } => i32::from(IPPROTO_TCP),
            })),
            Accepting => Ok(Value::Integer(i32::from(s.view(|st| matches!(st.phase, Phase::Listening { .. }))))),
            Integer(word) => Ok(Value::Integer(s.option_word(word))),
        }
    }

    fn get_scalar(&self, s: &Sock, rule: &Rule) -> Result<Value, Errno> {
        match rule.key {
            (IPPROTO_TCP, 31) => Ok(Value::Bytes(Vec::new())),
            (level, number) => rule.get(|default| s.kept_value(level, number, default)).map(Value::Integer),
        }
    }
}

impl Sock {
    fn peer_credentials(&self) -> Vec<u8> {
        self.view(|st| {
            let cred = st.peer_cred.or_else(|| matches!(st.phase, Phase::Listening { .. }).then_some(st.cred)).filter(|_| self.local());
            let words = cred.map_or([0, u32::MAX, u32::MAX], |c| [c.pid, c.uid, c.gid]);
            words.into_iter().flat_map(u32::to_le_bytes).collect()
        })
    }

    fn option_word(&self, option: Word) -> i32 {
        match option {
            PeekOffset => self.kept_value(SOL_SOCKET, 42, -1),
            LowWater => self.kept_value(SOL_SOCKET, 18, 1),
            PassCred => i32::from(self.view(|st| st.passcred)),
            PassSec => i32::from(self.view(|st| st.passsec)),
            Reuse => i32::from(self.view(|st| st.reuseaddr)),
            Alive => i32::from(self.view(|st| st.keepalive)),
            Buffer(Direction::Send) => self.view(|st| st.bufs[0]),
            Buffer(Direction::Receive) => self.view(|st| st.bufs[1]),
            NoDelay => i32::from(self.view(|st| st.nodelay)),
            Cork => i32::from(self.view(|st| st.cork)),
            FastOpen => i32::from(self.view(|st| st.fastopen)),
            Keep(field) => self.view(|st| match field {
                KeepAlive::Idle => st.keep[0],
                KeepAlive::Interval => st.keep[1],
                KeepAlive::Count => st.keep[2],
            }),
            V6Only => i32::from(self.view(|st| st.v6only)),
        }
    }
}
