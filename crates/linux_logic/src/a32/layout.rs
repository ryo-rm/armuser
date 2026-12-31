//! Fixed-size ARM records translated to and from the shared handlers' layouts.
use super::wire::Field;
use crate::errno::Errno;

pub fn narrow(word: [u8; 8]) -> Result<i32, Errno> {
    i32::try_from(i64::from_le_bytes(word)).map_err(|_| Errno::EOVERFLOW)
}

pub fn stat64(k: &[u8; 128]) -> Result<[u8; 104], Errno> {
    // The inode is present twice, truncated at byte 12 and full-width at byte 96.
    Ok(fields!(
        k,
        104,
        (0, 0, 8),
        (12, 8, 4),
        (16, 16, 24),
        (48, 48, 12),
        (64, 64, 8),
        (72, 72, 4),
        (76, 80, 4),
        (80, 88, 4),
        (84, 96, 4),
        (88, 104, 4),
        (92, 112, 4),
        (96, 8, 8),
    ))
}

pub fn statfs32(k: &[u8; 120]) -> Result<[u8; 64], Errno> {
    for (i, word) in k.as_chunks::<8>().0.iter().enumerate().skip(1).take(6) {
        let value = u64::from_le_bytes(*word);
        // Unknown file counts are all ones at either width.
        if value > u64::from(u32::MAX) && !(i >= 5 && value == u64::MAX) {
            return Err(Errno::EOVERFLOW);
        }
    }
    Ok(fields!(
        k,
        64,
        (0, 0, 4),
        (4, 8, 4),
        (8, 16, 4),
        (12, 24, 4),
        (16, 32, 4),
        (20, 40, 4),
        (24, 48, 4),
        (28, 56, 8),
        (36, 64, 4),
        (40, 72, 4),
        (44, 80, 4),
    ))
}

pub fn statfs64(k: &[u8; 120]) -> Result<[u8; 84], Errno> {
    let bsize = u64::from_le_bytes(Field::<8, 8>::read(k));
    u32::try_from(bsize).map_err(|_| Errno::EOVERFLOW)?;
    Ok(fields!(k, 84, (0, 0, 4), (4, 8, 4), (8, 16, 48), (56, 64, 4), (60, 72, 4), (64, 80, 4)))
}

pub fn flock(full: &[u8; 32]) -> Result<[u8; 16], Errno> {
    narrow(Field::<8, 8>::read(full))?;
    let len = i64::from_le_bytes(Field::<16, 8>::read(full)).min(i64::from(i32::MAX));
    let mut out = fields!(full, 16, (0, 0, 4), (4, 8, 4), (12, 24, 4));
    Field::<8, 4>::write(&mut out, i32::try_from(len).map_err(|_| Errno::EOVERFLOW)?.to_le_bytes());
    Ok(out)
}

pub fn widen_flock(short: [u8; 16]) -> [u8; 32] {
    let mut full = fields!(&short, 32, (0, 0, 4), (24, 12, 4));
    let start = i32::from_le_bytes(Field::<4, 4>::read(&short));
    let len = i32::from_le_bytes(Field::<8, 4>::read(&short));
    Field::<8, 8>::write(&mut full, i64::from(start).to_le_bytes());
    Field::<16, 8>::write(&mut full, i64::from(len).to_le_bytes());
    full
}

// Report memory in pages if bytes would overflow, or larger units if pages also overflow.
pub fn sysinfo(k: &[u8; 112]) -> [u8; 64] {
    use core::num::NonZeroU64;
    let unit = u64::from(u32::from_le_bytes(Field::<104, 4>::read(k))).max(1);
    let ram = u64::from_le_bytes(Field::<32, 8>::read(k));
    let swap = u64::from_le_bytes(Field::<64, 8>::read(k));
    let high = ram.max(swap) >> 32;
    let scale = if high == 0 {
        1
    } else {
        let pages = crate::addr::PAGE.checked_div(unit).unwrap_or(1);
        let wanted = pages.max(high.saturating_add(1)).checked_next_power_of_two().unwrap_or(u64::MAX);
        wanted.min(u64::from(u32::MAX).checked_div(unit).unwrap_or(1))
    };
    let scale = NonZeroU64::new(scale).unwrap_or(NonZeroU64::MIN);
    let count = |word: [u8; 8]| u32::try_from(u64::from_le_bytes(word) / scale).unwrap_or(u32::MAX).to_le_bytes();
    let mut out = fields!(k, 64, (0, 0, 4), (4, 8, 4), (8, 16, 4), (12, 24, 4), (40, 80, 2));
    Field::<16, 4>::write(&mut out, count(ram.to_le_bytes()));
    Field::<20, 4>::write(&mut out, count(Field::<40, 8>::read(k)));
    Field::<24, 4>::write(&mut out, count(Field::<48, 8>::read(k)));
    Field::<28, 4>::write(&mut out, count(Field::<56, 8>::read(k)));
    Field::<32, 4>::write(&mut out, count(swap.to_le_bytes()));
    Field::<36, 4>::write(&mut out, count(Field::<72, 8>::read(k)));
    Field::<44, 4>::write(&mut out, count(Field::<88, 8>::read(k)));
    Field::<48, 4>::write(&mut out, count(Field::<96, 8>::read(k)));
    let unit = u32::try_from(unit.saturating_mul(scale.get())).unwrap_or(u32::MAX);
    Field::<52, 4>::write(&mut out, unit.to_le_bytes());
    out
}

pub fn rlimit(soft: u64, hard: u64) -> [u8; 8] {
    let mut out = [0; 8];
    for (dst, v) in out.as_chunks_mut::<4>().0.iter_mut().zip([soft, hard]) {
        *dst = u32::try_from(v).unwrap_or(u32::MAX).to_le_bytes();
    }
    out
}

// A limit of all ones is infinity in either width.
pub fn wide_rlimit(raw: [u8; 8]) -> [u8; 16] {
    let mut out = [0; 16];
    for (dst, src) in out.as_chunks_mut::<8>().0.iter_mut().zip(raw.as_chunks::<4>().0) {
        let v = u32::from_le_bytes(*src);
        *dst = if v == u32::MAX { u64::MAX } else { u64::from(v) }.to_le_bytes();
    }
    out
}

pub fn stack(native: &[u8; 24]) -> [u8; 12] {
    fields!(native, 12, (0, 0, 4), (4, 8, 4), (8, 16, 4))
}

pub fn widen_stack(arm: [u8; 12]) -> [u8; 24] {
    fields!(&arm, 24, (0, 0, 4), (8, 4, 4), (16, 8, 4))
}

pub fn sigaction(native: &[u8; 32]) -> [u8; 20] {
    fields!(native, 20, (0, 0, 4), (4, 8, 4), (8, 16, 4), (12, 24, 8))
}

pub fn widen_action(arm: [u8; 20]) -> [u8; 32] {
    fields!(&arm, 32, (0, 0, 4), (8, 4, 4), (16, 8, 4), (24, 12, 8))
}

pub enum Signal {
    Fault(u32),
    Queued { status: u32, tail: [u8; 16] },
    Sender { pid: u32, uid: u32, status: u32 },
}

impl Signal {
    pub fn info(self, sig: u32, code: i32) -> [u8; 128] {
        let mut si = [0; 128];
        Field::<0, 4>::write(&mut si, sig.to_le_bytes());
        Field::<8, 4>::write(&mut si, code.to_le_bytes());
        match self {
            Self::Fault(at) => Field::<12, 4>::write(&mut si, at.to_le_bytes()),
            Self::Queued { status, tail } => {
                Field::<4, 4>::write(&mut si, status.to_le_bytes());
                Field::<12, 12>::write(&mut si, Field::<0, 12>::read(&tail));
            }
            Self::Sender { pid, uid, status } => {
                Field::<12, 4>::write(&mut si, pid.to_le_bytes());
                Field::<16, 4>::write(&mut si, uid.to_le_bytes());
                Field::<20, 4>::write(&mut si, status.to_le_bytes());
            }
        }
        si
    }
}

pub fn wait_info(mut info: [u8; 128]) -> [u8; 128] {
    info.copy_within(16..32, 12);
    info
}

// Preserve bytes beyond si_value so the shared parser can reject a nonempty tail.
pub fn widen_info(arm: &[u8; 128]) -> [u8; 136] {
    fields!(arm, 136, (0, 0, 12), (16, 12, 12), (32, 24, 104))
}

pub fn iovec(k: [u8; 8]) -> Result<(u64, u64), Errno> {
    let base = u64::from(u32::from_le_bytes(Field::<0, 4>::read(&k)));
    let len = u64::from(u32::from_le_bytes(Field::<4, 4>::read(&k)));
    if len > u64::from(i32::MAX.cast_unsigned()) {
        return Err(Errno::EINVAL);
    }
    if !super::user_buffer(base, len) {
        return Err(Errno::EFAULT);
    }
    Ok((base, len))
}

pub fn message(arm: [u8; 28]) -> [u8; 56] {
    fields!(&arm, 56, (0, 0, 4), (8, 4, 4), (16, 8, 4), (24, 12, 4), (32, 16, 4), (40, 20, 4), (48, 24, 4))
}

pub fn message_name(arm: [u8; 8]) -> [u8; 16] {
    fields!(&arm, 16, (0, 0, 4), (8, 4, 4))
}
