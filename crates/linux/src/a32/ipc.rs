//! ARM IPC_64 control records. ipc64_perm occupies 36 bytes. Times are
//! low/high word pairs, while sizes and counts occupy a single word.
use crate::Proc;

pub(crate) enum Control {
    Queue,
    Semaphore,
    Segment,
}
impl Control {
    fn size(&self) -> usize {
        match self {
            Self::Queue => 88,
            Self::Semaphore => 64,
            Self::Segment => 84,
        }
    }

    pub(crate) fn input(&self, p: &Proc, addr: u64) -> Option<Vec<u8>> {
        let raw = p.mem.read_vec(addr, self.size() as u64)?;
        // IPC_SET reads only the permissions and the queue byte limit.
        let mut out = vec![0; 120];
        out[..22].copy_from_slice(raw.get(..22)?);
        if matches!(self, Self::Queue) {
            out[88..92].copy_from_slice(raw.get(68..72)?);
        }
        Some(out)
    }

    pub(crate) fn output(&self, p: &mut Proc, addr: u64, native: &[u8]) -> i64 {
        let mut out = vec![0; self.size()];
        let mut field = |dst: usize, src: usize, len: usize| {
            if let (Some(d), Some(s)) = (out.get_mut(dst..dst + len), native.get(src..src + len)) {
                d.copy_from_slice(s);
            }
        };
        field(0, 0, 26);
        match self {
            Self::Queue => {
                field(36, 48, 24);
                field(60, 72, 4);
                field(64, 80, 4);
                field(68, 88, 4);
                field(72, 96, 8);
            }
            Self::Semaphore => field(36, 48, 20),
            Self::Segment => {
                field(36, 48, 4);
                field(40, 56, 36);
            }
        }
        if p.put(addr, &out).is_some() {
            0
        } else {
            crate::syscall::err(crate::host::ARMU_ERRNO_EFAULT)
        }
    }
}

impl Proc {
    pub(crate) fn arm_msg_type(&self, addr: u64) -> Option<i64> {
        self.mem.read_u32(addr).map(|t| i64::from(t as i32))
    }
    pub(crate) fn arm_sem_output(&mut self, cmd: i32, addr: u64, b: &[u8]) -> i64 {
        if cmd == 2 {
            Control::Semaphore.output(self, addr, b)
        } else {
            self.put_or_fault(addr, b)
        }
    }

    pub(crate) fn arm_mq_attr(&self, addr: u64) -> Option<[u8; 64]> {
        let raw = self.mem.read_array::<32>(addr)?;
        let mut out = [0; 64];
        for (slot, value) in out.as_chunks_mut::<8>().0.iter_mut().zip(raw.as_chunks::<4>().0) {
            *slot = i64::from(i32::from_le_bytes(*value)).to_le_bytes();
        }
        Some(out)
    }

    pub(crate) fn arm_sigevent(&self, addr: u64) -> Option<[u8; 64]> {
        let mut raw = self.mem.read_array::<64>(addr)?;
        raw.copy_within(4..60, 8);
        raw[4..8].fill(0);
        Some(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{host::ARMU_ERRNO_EFAULT, syscall::err};

    #[test]
    fn hostile_record_boundaries() {
        let host = crate::host::Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), crate::ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
        p.make_arm().unwrap();
        let end = crate::GUEST_LO + crate::PAGE;
        assert!(p.mem.take(crate::GUEST_LO, crate::PAGE));
        p.mem.protect(crate::GUEST_LO, end, 3);
        for (ctl, size) in [(Control::Queue, 88), (Control::Semaphore, 64), (Control::Segment, 84)] {
            let at = end - size;
            let native = std::array::from_fn::<_, 120, _>(|i| i as u8);
            assert_eq!(ctl.output(&mut p, at, &native), 0);
            let input = ctl.input(&p, at).unwrap();
            assert_eq!(&input[..22], &native[..22]);
            if matches!(ctl, Control::Queue) {
                assert_eq!(&input[88..92], &native[88..92]);
            }
            for bad in [0, at + 1, u64::from(u32::MAX), u64::MAX] {
                assert!(ctl.input(&p, bad).is_none());
                assert_eq!(ctl.output(&mut p, bad, &native), err(ARMU_ERRNO_EFAULT));
            }
        }
        assert!(p.arm_mq_attr(end - 32).is_some());
        assert!(p.arm_mq_attr(end - 31).is_none());
        assert!(p.arm_sigevent(end - 63).is_none());
        assert!(p.read_control(end - 1, 12).is_err());
        assert!(p.read_control(end - 1, u64::from(u32::MAX)).is_err());
    }
}
