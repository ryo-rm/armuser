#![forbid(unsafe_code)]

use crate::answer::Answer;
use crate::Proc;
use armuser_linux_logic::a32::ipc;
use armuser_linux_logic::errno::Errno;

pub(crate) enum Control {
    Queue,
    Semaphore,
    Segment,
}

impl Control {
    pub(crate) fn input(&self, p: &Proc, addr: u64) -> Option<Vec<u8>> {
        let size = match self {
            Self::Queue => 88,
            Self::Semaphore => 64,
            Self::Segment => 84,
        };
        let raw = p.mem.read_vec(addr, size)?;
        let record = match self {
            Self::Queue => ipc::set_queue(raw.first_chunk()?),
            Self::Semaphore => ipc::permissions(raw.first_chunk::<64>()?),
            Self::Segment => ipc::permissions(raw.first_chunk::<84>()?),
        };
        Some(record.to_vec())
    }

    pub(crate) fn output(&self, p: &mut Proc, addr: u64, native: &[u8]) -> Answer {
        match self {
            Self::Queue => p.put(addr, &ipc::queue(native.first_chunk().ok_or(Errno::EFAULT)?)),
            Self::Semaphore => p.put(addr, &ipc::semaphore(native.first_chunk().ok_or(Errno::EFAULT)?)),
            Self::Segment => p.put(addr, &ipc::segment(native.first_chunk().ok_or(Errno::EFAULT)?)),
        }
        .ok_or(Errno::EFAULT)?;
        Ok(0)
    }
}

impl Proc {
    pub(crate) fn arm_msg_type(&self, addr: u64) -> Option<i64> {
        self.mem.read_u32(addr).map(|t| i64::from(t.cast_signed()))
    }

    pub(crate) fn arm_mq_attr(&self, addr: u64) -> Option<[u8; 64]> {
        self.mem.read_array(addr).map(ipc::mq_attr)
    }

    pub(crate) fn arm_sigevent(&self, addr: u64) -> Option<[u8; 64]> {
        self.mem.read_array(addr).map(ipc::sigevent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_record_boundaries() {
        let host = crate::host::Shared::new(Default::default());
        let mut p = Proc::bare(host.host(), crate::ARMU_LINUX_MEMORY_BYTES_MIN, 0, 0, 32).unwrap();
        p.make_arm().unwrap();
        let end = crate::GUEST_LO + crate::PAGE;
        assert!(p.mem.take(crate::GUEST_LO, crate::PAGE));
        p.mem.protect(crate::GUEST_LO, end, 3);
        for (ctl, size) in [(Control::Queue, 88), (Control::Semaphore, 64), (Control::Segment, 84)] {
            let at = end.checked_sub(size).unwrap();
            let native = core::array::from_fn::<_, 120, _>(|i| u8::try_from(i).unwrap());
            assert_eq!(ctl.output(&mut p, at, &native).ok(), Some(0));
            let input = ctl.input(&p, at).unwrap();
            assert_eq!(&input[..22], &native[..22]);
            if matches!(ctl, Control::Queue) {
                assert_eq!(&input[88..92], &native[88..92]);
            }
            for bad in [0, at.checked_add(1).unwrap(), u64::from(u32::MAX), u64::MAX] {
                assert!(ctl.input(&p, bad).is_none());
                assert!(matches!(ctl.output(&mut p, bad, &native), Err(crate::answer::Halt::Errno(Errno::EFAULT))));
            }
        }
        assert!(p.arm_mq_attr(end.checked_sub(32).unwrap()).is_some());
        assert!(p.arm_mq_attr(end.checked_sub(31).unwrap()).is_none());
        assert!(p.arm_sigevent(end.checked_sub(63).unwrap()).is_none());
        assert!(p.read_control(end.checked_sub(1).unwrap(), 12).is_err());
        assert!(p.read_control(end.checked_sub(1).unwrap(), u64::from(u32::MAX)).is_err());
    }
}
