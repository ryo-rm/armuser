use super::Signo;
use crate::args::{int, uint, Args};
use crate::errno::Errno;

const SI_USER: i32 = 0;
const SI_QUEUE: i32 = -1;
const SI_TIMER: i32 = -2;
const SI_SIGIO: i32 = -5;
pub const SI_TKILL: i32 = -6;
const SIGCHLD: u64 = 17;

// Guests may supply SI_TIMER. Only a timer can set the private pid word behind a tail.
const TIMER_MARK: u32 = 0x7469_6d72;

/// Code, pid and status. With a tail, status holds si_errno and the tail is the sender's bytes 16..32.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Instance {
    pub info: [u32; 3],
    pub tail: Option<[u8; 16]>,
}

impl Instance {
    #[inline]
    pub fn tail(code: i32, tail: [u8; 16]) -> Self {
        Self { info: [code.cast_unsigned(), 0, 0], tail: Some(tail) }
    }

    #[inline]
    pub fn user(code: i32, pid: u32, uid: u32) -> Self {
        let mut tail = [0; 16];
        tail[..4].copy_from_slice(&pid.to_le_bytes());
        tail[4..8].copy_from_slice(&uid.to_le_bytes());
        Self::tail(code, tail)
    }

    pub fn timer(tail: [u8; 16]) -> Self {
        Self { info: [SI_TIMER.cast_unsigned(), TIMER_MARK, 0], tail: Some(tail) }
    }

    #[inline]
    pub fn is_timer(&self) -> bool {
        self.info == [SI_TIMER.cast_unsigned(), TIMER_MARK, 0] && self.tail.is_some()
    }

    pub fn sender(&self, uid: u32) -> (i32, u32) {
        let [code, pid, _] = self.info;
        if !matches!(code.cast_signed(), SI_USER | SI_TKILL | SI_QUEUE) {
            return (0, 0);
        }
        match self.tail {
            Some([a, b, c, d, e, f, g, h, ..]) => (i32::from_le_bytes([a, b, c, d]), u32::from_le_bytes([e, f, g, h])),
            None if pid == 0 => (0, 0),
            None => (pid.cast_signed(), uid),
        }
    }

    pub fn of_timer(&self, id: i32) -> bool {
        self.is_timer() && self.tail.is_some_and(|t| t.starts_with(&id.to_le_bytes()))
    }

    #[inline]
    pub fn wait_info(self, sig: Signo, uid: u32) -> [u8; 128] {
        let [code, pid, status] = self.info;
        let mut raw = [0; 128];
        raw[..4].copy_from_slice(&sig.raw().to_le_bytes());
        raw[8..12].copy_from_slice(&code.to_le_bytes());
        if let Some(bytes) = self.tail {
            raw[4..8].copy_from_slice(&status.to_le_bytes());
            raw[16..32].copy_from_slice(&bytes);
        } else {
            raw[16..20].copy_from_slice(&pid.to_le_bytes());
            raw[20..24].copy_from_slice(&uid.to_le_bytes());
            raw[24..28].copy_from_slice(&status.to_le_bytes());
        }
        raw
    }

    // signalfd_siginfo uses a different layout from the siginfo on a signal frame.
    #[inline]
    pub fn fd_info(self, sig: Signo, uid: u32) -> [u8; 128] {
        let [code, pid, status] = self.info;
        let mut b = [0; 128];
        b[..4].copy_from_slice(&sig.raw().to_le_bytes());
        b[8..12].copy_from_slice(&code.to_le_bytes());
        if self.tail.is_some() {
            b[4..8].copy_from_slice(&status.to_le_bytes());
        }
        match (self.tail, code.cast_signed()) {
            (Some(t), SI_TIMER) => {
                b[24..28].copy_from_slice(&t[..4]);
                b[32..36].copy_from_slice(&t[4..8]);
                put_value(&mut b, t);
            }
            (Some(t), SI_SIGIO) => {
                b[28..32].copy_from_slice(&t[..4]);
                b[20..24].copy_from_slice(&t[8..12]);
            }
            (Some(t), kind) => {
                b[12..20].copy_from_slice(&t[..8]);
                if kind < 0 {
                    put_value(&mut b, t);
                } else if sig.number() == SIGCHLD && kind > 0 {
                    b[40..44].copy_from_slice(&t[8..12]);
                }
            }
            (None, kind) => {
                b[12..16].copy_from_slice(&pid.to_le_bytes());
                b[16..20].copy_from_slice(&uid.to_le_bytes());
                if sig.number() == SIGCHLD && kind > 0 {
                    b[40..44].copy_from_slice(&status.to_le_bytes());
                }
            }
        }
        b
    }
}

fn put_value(b: &mut [u8; 128], tail: [u8; 16]) {
    b[44..48].copy_from_slice(&tail[8..12]);
    b[48..56].copy_from_slice(&tail[8..16]);
}

pub const EXTRA_BYTES: &str = "with bytes of the siginfo past its value";
pub const OWN_LAYOUT: &str = "with a positive si_code on a fault, child or I/O signal";

/// A zero signal checks permission without delivering an instance.
pub fn probe(number: u64) -> Result<Option<Signo>, Errno> {
    if number == 0 {
        Ok(None)
    } else {
        Signo::new(number).map(Some).ok_or(Errno::EINVAL)
    }
}

pub struct Send {
    pub pid: i64,
    pub tid: Option<i64>,
    pub addr: u64,
    pub signal: Result<Option<Signo>, Errno>,
}

impl Send {
    pub fn process([pid, sig, addr, ..]: Args) -> Self {
        Self::parse(pid, None, sig, addr)
    }

    pub fn thread([pid, tid, sig, addr, ..]: Args) -> Self {
        Self::parse(pid, Some(i64::from(int(tid))), sig, addr)
    }

    fn parse(pid: u64, tid: Option<i64>, sig: u64, addr: u64) -> Self {
        Self { pid: i64::from(int(pid)), tid, addr, signal: probe(u64::from(uint(sig))) }
    }

    // The siginfo must be readable before checking ids or permission. The signal number is checked after lookup.
    pub fn read(&self, raw: &[u8], caller: i64) -> Result<QueuedInfo, Errno> {
        let code = i32::from_le_bytes(raw.get(8..12).and_then(|w| w.try_into().ok()).ok_or(Errno::EFAULT)?);
        if self.tid.is_some_and(|tid| tid <= 0 || self.pid <= 0) {
            return Err(Errno::EINVAL);
        }
        if (code >= 0 || code == SI_TKILL) && self.tid.unwrap_or(self.pid) != caller {
            return Err(Errno::EPERM);
        }
        let errno = u32::from_le_bytes(raw.get(4..8).and_then(|w| w.try_into().ok()).ok_or(Errno::EFAULT)?);
        let tail = raw.get(16..32).and_then(|w| w.try_into().ok()).ok_or(Errno::EFAULT)?;
        let extra = raw.get(32..).ok_or(Errno::EFAULT)?.iter().any(|&v| v != 0);
        Ok(QueuedInfo { code, errno, tail, extra })
    }
}

pub struct QueuedInfo {
    code: i32,
    errno: u32,
    tail: [u8; 16],
    extra: bool,
}

impl QueuedInfo {
    pub fn instance(self, sig: Signo) -> Result<Instance, &'static str> {
        if self.extra {
            return Err(EXTRA_BYTES);
        }
        if (1..0x80).contains(&self.code) && matches!(sig.number(), 4 | 5 | 7 | 8 | 11 | SIGCHLD | 29 | 31) {
            return Err(OWN_LAYOUT);
        }
        Ok(Instance { info: [self.code.cast_unsigned(), 0, self.errno], tail: Some(self.tail) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supplied_timer_code_does_not_make_a_timer() {
        let mut raw = [0; 128];
        raw[8..12].copy_from_slice(&SI_TIMER.to_le_bytes());
        raw[16] = 7;
        raw[20] = 8;
        raw[24] = 9;
        let send = Send::process([1, 10, 0, 0, 0, 0]);
        let sig = send.signal.unwrap().unwrap();
        let instance = send.read(&raw, 2).unwrap().instance(sig).unwrap();
        assert!(!instance.is_timer());
        let fd = instance.fd_info(sig, 42);
        assert_eq!([fd[24], fd[32], fd[44], fd[48]], [7, 8, 9, 9]);
        raw[0] = 10;
        assert_eq!(instance.wait_info(sig, 42), raw);
    }

    #[test]
    fn restricted_code_precedes_bad_number_and_layout_follows_it() {
        let mut raw = [0; 128];
        raw[8] = 1;
        raw[127] = 1;
        let send = Send::thread([1, 2, 65, 0, 0, 0]);
        assert_eq!(send.signal, Err(Errno::EINVAL));
        assert!(matches!(send.read(&raw, 1), Err(Errno::EPERM)));
        let child = Signo::new(17).unwrap();
        assert_eq!(send.read(&raw, 2).unwrap().instance(child), Err(EXTRA_BYTES));
        raw[127] = 0;
        assert_eq!(send.read(&raw, 2).unwrap().instance(child), Err(OWN_LAYOUT));
    }
}
