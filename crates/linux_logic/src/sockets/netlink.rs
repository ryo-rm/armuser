use crate::errno::Errno;
use crate::io::byte_count;
use alloc::collections::VecDeque;
use alloc::vec::Vec;

mod dump;
pub mod interface;
use dump::{address_message, done_message, error_message, link_message};

const NLM_F_REQUEST: u16 = 1;
const NLM_F_MULTI: u16 = 2;
const NLM_F_DUMP: u16 = 0x300;
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;
const NLMSG_MIN_TYPE: u16 = 16;
const RTM_NEWLINK: u16 = 16;
const RTM_GETLINK: u16 = 18;
const RTM_NEWADDR: u16 = 20;
const RTM_GETADDR: u16 = 22;
const AF_INET: u8 = 2;
const AF_INET6: u8 = 10;

pub struct Waiting {
    pub bytes: Vec<u8>,
    pub then: Option<Vec<u8>>,
}

impl Waiting {
    // Keep each diagnostic record whole within a conventional netlink receive buffer.
    pub fn enqueue(mut self, queue: &mut VecDeque<Self>) {
        if self.then.is_some() && self.bytes.len() > 8192 {
            let mut rest = self.bytes.as_slice();
            let mut chunk = Vec::new();
            while let Some(len) = rest.first_chunk::<4>() {
                let Ok(size) = usize::try_from(u32::from_le_bytes(*len)) else { break };
                if size < 16 || size > rest.len() {
                    break;
                }
                let Some((record, tail)) = rest.split_at_checked(size) else { break };
                if chunk.len().saturating_add(size) > 8192 {
                    queue.push_back(Self { bytes: core::mem::take(&mut chunk), then: None });
                }
                chunk.extend_from_slice(record);
                rest = tail;
            }
            chunk.extend_from_slice(rest);
            self.bytes = chunk;
        }
        queue.push_back(self);
    }

    pub fn cost(&self) -> u64 {
        byte_count(self.bytes.len()).saturating_add(self.then.as_ref().map_or(0, |b| byte_count(b.len())))
    }
}

pub struct Requests<'a>(pub &'a [u8]);

pub struct Request<'a> {
    raw: &'a [u8],
    kind: u16,
    flags: u16,
    seq: u32,
    family: u8,
}

impl<'a> Iterator for Requests<'a> {
    type Item = Request<'a>;
    // A malformed length ends the walk. Replies to earlier messages remain queued.
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let len = u32::from_le_bytes(*self.0.first_chunk::<4>()?);
            let len = usize::try_from(len).ok()?;
            if len < 16 {
                return None;
            }
            let raw = self.0.get(..len)?;
            self.0 = self.0.get(len.checked_next_multiple_of(4)?..).unwrap_or_default();
            let Some(&family) = raw.get(16) else { continue };
            let kind = u16::from_le_bytes(*raw.get(4..)?.first_chunk()?);
            let flags = u16::from_le_bytes(*raw.get(6..)?.first_chunk()?);
            if flags & NLM_F_REQUEST == 0 || kind < NLMSG_MIN_TYPE {
                continue;
            }
            let seq = u32::from_le_bytes(*raw.get(8..)?.first_chunk()?);
            return Some(Request { raw, kind, flags, seq, family });
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Dump {
    Ready,
    Busy,
}

const SOCK_DIAG_BY_FAMILY: u16 = 20;
const AF_UNIX: u8 = 1;

pub struct UnixDiag<'a> {
    pub kind: u8,
    pub state: u8,
    pub inode: u32,
    pub name: &'a [u8],
}

#[derive(Clone, Copy)]
pub struct UnixDump {
    seq: u32,
    port: u32,
    states: u32,
    names: bool,
}

impl Request<'_> {
    pub fn diagnostic(self, state: Dump, port: u32, rows: impl FnOnce(UnixDump) -> Result<Vec<u8>, Errno>) -> Waiting {
        let seq = self.seq;
        let result = self.unix_dump(state, port).and_then(rows);
        match result {
            Ok(bytes) if bytes.is_empty() => Waiting { bytes: done_message(seq, port), then: None },
            Ok(bytes) => Waiting { bytes, then: Some(done_message(seq, port)) },
            Err(e) => Waiting { bytes: error_message(e, self.raw, seq, port), then: None },
        }
    }

    fn unix_dump(&self, state: Dump, port: u32) -> Result<UnixDump, Errno> {
        if self.kind != SOCK_DIAG_BY_FAMILY {
            return Err(Errno::EINVAL);
        }
        if self.family != AF_UNIX {
            return Err(Errno::ENOENT);
        }
        let Some([_, _, _, _, _, states, _, show, _, _]) = self.raw.first_chunk::<40>().map(|b| b.as_chunks::<4>().0) else {
            return Err(Errno::EINVAL);
        };
        if self.flags & NLM_F_DUMP != NLM_F_DUMP {
            return Err(Errno::EOPNOTSUPP);
        }
        if state == Dump::Busy {
            return Err(Errno::EBUSY);
        }
        Ok(UnixDump { seq: self.seq, port, states: u32::from_le_bytes(*states), names: u32::from_le_bytes(*show) & 1 != 0 })
    }

    fn refusal(&self, state: Dump) -> Option<Errno> {
        if self.kind % 4 != 2 {
            return Some(Errno::EPERM);
        }
        if !matches!(self.kind, RTM_GETLINK | RTM_GETADDR) || self.flags & NLM_F_DUMP != NLM_F_DUMP {
            return Some(Errno::EOPNOTSUPP);
        }
        (state == Dump::Busy).then_some(Errno::EBUSY)
    }

    pub fn reply(self, state: Dump, port: u32) -> Waiting {
        let seq = self.seq;
        if let Some(e) = self.refusal(state) {
            return Waiting { bytes: error_message(e, self.raw, seq, port), then: None };
        }
        if self.kind == RTM_GETLINK {
            return Waiting { bytes: link_message(seq, port), then: Some(done_message(seq, port)) };
        }
        // Only the IPv6-only dump puts the terminator in the same datagram.
        if self.family == AF_INET6 {
            let mut bytes = address_message(AF_INET6, seq, port);
            bytes.extend_from_slice(&done_message(seq, port));
            return Waiting { bytes, then: None };
        }
        let mut bytes = address_message(AF_INET, seq, port);
        if self.family != AF_INET {
            bytes.extend_from_slice(&address_message(AF_INET6, seq, port))
        }
        Waiting { bytes, then: Some(done_message(seq, port)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(kind: u16, family: u8) -> [u8; 20] {
        let mut bytes = [0u8; 20];
        bytes[..4].copy_from_slice(&17u32.to_le_bytes());
        bytes[4..6].copy_from_slice(&kind.to_le_bytes());
        bytes[6..8].copy_from_slice(&0x301u16.to_le_bytes());
        bytes[16] = family;
        bytes
    }

    #[test]
    fn requests_are_aligned_and_stop_after_a_bad_length() {
        let raw = request(RTM_GETLINK, 0);
        let data = [raw, raw, [0xff; 20], raw].concat();
        assert_eq!(Requests(&data).count(), 2);
        assert_eq!(Requests(&raw[..17]).count(), 1);
        assert_eq!(Requests(&raw[..16]).count(), 0);
    }

    #[test]
    fn unsupported_requests_take_precedence_over_busy() {
        for (kind, e) in [(16, Errno::EPERM), (26, Errno::EOPNOTSUPP), (18, Errno::EBUSY)] {
            let raw = request(kind, 0);
            let reply = Requests(&raw).next().unwrap().reply(Dump::Busy, 21);
            assert_eq!(&reply.bytes[16..20], &e.get().saturating_neg().to_le_bytes());
            assert_eq!(&reply.bytes[20..], &raw[..17]);
            assert!(reply.then.is_none());
        }
    }

    #[test]
    fn only_the_v6_dump_finishes_in_one_datagram() {
        for family in [0, 2, 10] {
            let raw = request(RTM_GETADDR, family);
            let reply = Requests(&raw).next().unwrap().reply(Dump::Ready, 44);
            assert_eq!(reply.then.is_none(), family == AF_INET6);
            assert_eq!(&reply.bytes[12..16], &44u32.to_le_bytes());
        }
    }
}
