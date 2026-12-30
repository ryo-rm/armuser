#![forbid(unsafe_code)]

use super::*;
use armuser_linux_logic::processes::schedule::{attr_size, check_attr, get_attr, set_attr, IoPriority, Parameters, Target, ATTR_SIZE};

pub(crate) fn scheduling(p: &mut Proc, name: &str, args: Args) -> Answer {
    let [pid, arg, third, ..] = args;
    match name {
        "sched_getparam" => p.sched_getparam(int(pid), arg),
        "sched_getscheduler" => p.sched_getscheduler(int(pid)),
        "sched_getaffinity" => p.sched_getaffinity(i64::from(int(pid)), Buffer { addr: third, len: u64::from(uint(arg)) }),
        "sched_setparam" | "sched_setscheduler" => {
            let request = Parameters::parse(name, args)?;
            request.check(p.mem.read_u32(request.address).ok_or(Errno::EFAULT)?)?;
            Ok(0)
        }
        "sched_setaffinity" => set_affinity(p, int(pid), uint(arg), third),
        "sched_rr_get_interval" => interval(p, int(pid), arg),
        "sched_getattr" => read_attributes(p, args),
        "sched_setattr" => write_attributes(p, set_attr(args)?),
        _ => io_priority(p, IoPriority::parse(name, args)?),
    }
}

fn count(n: u64) -> Result<usize, Errno> {
    usize::try_from(n).map_err(|_| Errno::EFAULT)
}

// A short mask is padded with zeroes. The copy precedes the negative pid check.
fn set_affinity(p: &mut Proc, pid: i32, size: u32, mask: u64) -> Answer {
    let mut bytes = [0u8; 8];
    if size != 0 {
        p.mem.read(mask, bytes.get_mut(..count(u64::from(size.min(8)))?).ok_or(Errno::EFAULT)?).ok_or(Errno::EFAULT)?;
    }
    if pid < 0 {
        return Err(Errno::ESRCH.into());
    }
    if bytes[0] & 1 == 0 {
        return Err(Errno::EINVAL.into());
    }
    Ok(0)
}

fn interval(p: &mut Proc, pid: i32, ts: u64) -> Answer {
    if pid < 0 {
        return Err(Errno::EINVAL.into());
    }
    let none = [0; 16];
    crate::abi!(p, p.put_arm_time(ts, &none), {
        p.put(ts, &none).ok_or(Errno::EFAULT)?;
        Ok(0)
    })
}

// SCHED_OTHER on the pinned kernel has a base slice of 700000 ns.
fn read_attributes(p: &mut Proc, args: Args) -> Answer {
    let (addr, n) = get_attr(args)?;
    let mut out = [0; 56];
    out.first_chunk_mut::<4>().ok_or(Errno::EFAULT)?.copy_from_slice(&n.to_le_bytes());
    out.get_mut(24..32).ok_or(Errno::EFAULT)?.copy_from_slice(&700_000u64.to_le_bytes());
    p.put(addr, out.get(..count(u64::from(n))?).ok_or(Errno::EFAULT)?).ok_or(Errno::EFAULT)?;
    Ok(0)
}

fn write_attributes(p: &mut Proc, addr: u64) -> Answer {
    let size = p.mem.read_u32(addr).ok_or(Errno::EFAULT)?;
    let result = attr_size(size).and_then(|size| attributes(p, addr, size));
    if result == Err(Errno::E2BIG) {
        // A failed size writeback does not supersede E2BIG.
        let _ = p.put(addr, &ATTR_SIZE.to_le_bytes());
    }
    result?;
    Ok(0)
}

fn attributes(p: &Proc, addr: u64, size: u32) -> Result<(), Errno> {
    let mut kept = [0; 56];
    let n = count(u64::from(size.min(ATTR_SIZE)))?;
    p.mem.read(addr, kept.get_mut(..n).ok_or(Errno::EFAULT)?).ok_or(Errno::EFAULT)?;
    let mut at = ATTR_SIZE;
    while at < size {
        let mut chunk = [0; 256];
        let len = size.saturating_sub(at).min(256);
        let buf = chunk.get_mut(..count(u64::from(len))?).ok_or(Errno::EFAULT)?;
        p.mem.read(addr.wrapping_add(u64::from(at)), buf).ok_or(Errno::EFAULT)?;
        if buf.iter().any(|&b| b != 0) {
            return Err(Errno::E2BIG);
        }
        at = at.saturating_add(len);
    }
    check_attr(&kept)
}

fn io_priority(p: &Proc, request: IoPriority) -> Answer {
    let ours = |target| match target {
        Target::Process(id) => id == 0 || id == p.pid || id == p.th.tid,
        Target::Group(id) => id == 0 || id == p.pgid,
        Target::User(id) => id == 0 || id == p.uid,
    };
    match request {
        IoPriority::Get(target) if !ours(target) => Err(Errno::ESRCH.into()),
        IoPriority::Get(Target::Process(_)) => Ok(0),
        // Default group and user priority in the kernel recording.
        IoPriority::Get(Target::Group(_) | Target::User(_)) => Ok(0x2004),
        IoPriority::Set(target, 0) if ours(target) => Ok(0),
        IoPriority::Set(..) => Err(Errno::EPERM.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_rejection_reports_the_supported_size() -> Result<(), i32> {
        let state = Shared::new(Default::default());
        let mut p = Proc::new(state.host(), 16 << 20, 0, 0, 32)?;
        let addr = crate::GUEST_LO;
        assert!(p.mem.take(addr, crate::PAGE));
        assert!(p.put(addr, &57u32.to_le_bytes()).is_some());
        assert!(p.put(addr + 56, &[1]).is_some());
        assert!(matches!(scheduling(&mut p, "sched_setattr", [0, addr, 0, 0, 0, 0]), Err(Halt::Errno(Errno::E2BIG))));
        assert_eq!(p.mem.read_u32(addr), Some(56));
        assert!(matches!(scheduling(&mut p, "sched_setaffinity", [0, 1 << 32, 1, 0, 0, 0]), Err(Halt::Errno(Errno::EINVAL))));
        assert!(matches!(scheduling(&mut p, "sched_getaffinity", [0, 1 << 32, addr, 0, 0, 0]), Err(Halt::Errno(Errno::EINVAL))));
        assert!(matches!(scheduling(&mut p, "sched_setaffinity", [u64::MAX, 1, 1, 0, 0, 0]), Err(Halt::Errno(Errno::EFAULT))));
        assert!(matches!(scheduling(&mut p, "sched_setscheduler", [0, 4, 1, 0, 0, 0]), Err(Halt::Errno(Errno::EFAULT))));
        Ok(())
    }
}
