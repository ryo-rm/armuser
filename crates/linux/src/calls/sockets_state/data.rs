#![forbid(unsafe_code)]

use super::*;
use crate::answer::Halt;
use armuser_linux_logic::sockets::transfer::Parts;

pub(in crate::syscall::calls) struct Destination {
    pub name: Option<(u64, u64)>,
    pub call: &'static str,
}

impl Destination {
    pub(super) const CONNECTED: Self = Self { name: None, call: "sendto" };
}

impl Sock {
    pub(in crate::syscall::calls) fn take_error(&self) -> Result<(), Halt> {
        match self.with(|st| core::mem::take(&mut st.err)) {
            0 => Ok(()),
            e => Err(Halt::from_error(i64::from(e).wrapping_neg())),
        }
    }
}

impl Proc {
    // The sender has already checked the transport's maximum message length.
    pub(in crate::syscall::calls) fn gather_message(&self, parts: Parts<'_>, len: u64) -> Result<Vec<u8>, Errno> {
        let mut bytes = vec![0u8; usize::try_from(len).map_err(|_| Errno::EMSGSIZE)?];
        let mut rest = bytes.as_mut_slice();
        for &(base, len) in parts.iter().filter(|p| p.1 != 0) {
            let n = usize::try_from(len).map_err(|_| Errno::EMSGSIZE)?;
            let (part, tail) = rest.split_at_mut_checked(n).ok_or(Errno::EMSGSIZE)?;
            self.mem.read(base, part).ok_or(Errno::EFAULT)?;
            rest = tail;
        }
        Ok(bytes)
    }

    pub(in crate::syscall::calls) fn scatter_message(&mut self, parts: Parts<'_>, bytes: &[u8]) -> Result<usize, Errno> {
        let mut rest = bytes;
        for &(base, len) in parts {
            if rest.is_empty() {
                break;
            }
            let n = usize::try_from(len).unwrap_or(usize::MAX).min(rest.len());
            if n != 0 {
                let (part, tail) = rest.split_at_checked(n).ok_or(Errno::EFAULT)?;
                self.put(base, part).ok_or(Errno::EFAULT)?;
                rest = tail;
            }
        }
        Ok(bytes.len().saturating_sub(rest.len()))
    }
}
