//! Little-endian ARM EABI wire layouts. The source buffers use the shared handlers' AArch64 layouts.

// msghdr and iovec consist of consecutive 32-bit pointers, lengths and flags.
// Expand a header or its name prefix for the shared socket and fetch readers.
pub(crate) fn widen_words<const N: usize>(raw: &[u8]) -> [u8; N] {
    let mut out = [0; N];
    for (slot, word) in out.as_chunks_mut::<8>().0.iter_mut().zip(raw.as_chunks::<4>().0) {
        slot[..4].copy_from_slice(word);
    }
    out
}

fn longs<const N: usize>(values: &[i64]) -> [u8; N] {
    let mut out = [0; N];
    for (slot, value) in out.as_chunks_mut::<8>().0.iter_mut().zip(values) {
        *slot = value.to_le_bytes();
    }
    out
}

pub(crate) fn wait_info(mut info: [u8; 128]) -> [u8; 128] {
    info.copy_within(16..32, 12);
    info
}

// The siginfo a guest queues, with the union that follows three words (si_pid, si_uid and si_value) moved to where the shared code reads it.
// Bytes past the value stay past it, so that the shared refusal of a siginfo that carries more sees them.
pub(crate) fn widen_info(arm: &[u8]) -> Vec<u8> {
    let mut native = vec![0; arm.len() + 8];
    native[..12].copy_from_slice(&arm[..12]);
    native[16..28].copy_from_slice(&arm[12..24]);
    native[32..].copy_from_slice(&arm[24..]);
    native
}

// struct compat_sysinfo. Memory sizes that do not fit 32 bits are counted in pages.
pub(crate) fn sysinfo(k: &[u8; 112]) -> [u8; 64] {
    let word = |at: usize| u64::from_le_bytes(k[at..at + 8].try_into().unwrap_or_default());
    let unit = u64::from(u32::from_le_bytes(k[104..108].try_into().unwrap_or_default())).max(1);
    let wide = word(32) >> 32 != 0 || word(64) >> 32 != 0;
    let shift = if wide { (4096 / unit).max(1).ilog2() } else { 0 };
    let mut out = [0; 64];
    out[..4].copy_from_slice(&(word(0) as u32).to_le_bytes());
    for (to, from) in [(4, 8), (8, 16), (12, 24)] {
        out[to..to + 4].copy_from_slice(&(word(from) as u32).to_le_bytes());
    }
    for (to, from) in [(16, 32), (20, 40), (24, 48), (28, 56), (32, 64), (36, 72)] {
        out[to..to + 4].copy_from_slice(&((word(from) >> shift) as u32).to_le_bytes());
    }
    out[40..42].copy_from_slice(&k[80..82]);
    for (to, from) in [(44, 88), (48, 96)] {
        out[to..to + 4].copy_from_slice(&((word(from) >> shift) as u32).to_le_bytes());
    }
    out[52..56].copy_from_slice(&((unit << shift) as u32).to_le_bytes());
    out
}

pub(crate) fn stack(native: &[u8; 24]) -> [u8; 12] {
    std::array::from_fn(|i| native[i / 4 * 8 + i % 4])
}

pub(crate) fn widen_stack(arm: [u8; 12]) -> [u8; 24] {
    let mut native = [0; 24];
    for (dst, src) in native.as_chunks_mut::<8>().0.iter_mut().zip(arm.as_chunks::<4>().0) {
        dst[..4].copy_from_slice(src);
    }
    native
}

pub(crate) fn stat64(k: &[u8; 128]) -> Result<[u8; 104], i64> {
    for at in [72, 88, 104] {
        narrow(k[at..at + 8].try_into().unwrap_or_default())?;
    }
    let mut out = [0; 104];
    for (dst, src, len) in [
        (0, 0, 8),
        (12, 8, 4),
        (16, 16, 16),
        (32, 32, 8),
        (48, 48, 8),
        (56, 56, 4),
        (64, 64, 8),
        (72, 72, 4),
        (76, 80, 4),
        (80, 88, 4),
        (84, 96, 4),
        (88, 104, 4),
        (92, 112, 4),
        (96, 8, 8),
    ] {
        out[dst..dst + len].copy_from_slice(&k[src..src + len]);
    }
    Ok(out)
}

fn statfs32(k: &[u8; 120]) -> Result<[u8; 64], i64> {
    let mut out = [0; 64];
    for (i, src) in [0, 8, 16, 24, 32, 40, 48, 56, 60, 64, 72, 80].into_iter().enumerate() {
        if (8..=48).contains(&src) {
            let value = u64::from_le_bytes(k[src..src + 8].try_into().unwrap_or_default());
            if value > u64::from(u32::MAX) && !(src >= 40 && value == u64::MAX) {
                return Err(err(ARMU_ERRNO_EOVERFLOW));
            }
        }
        out[i * 4..i * 4 + 4].copy_from_slice(&k[src..src + 4]);
    }
    Ok(out)
}

pub(crate) fn statfs64(k: &[u8; 120]) -> Result<[u8; 84], i64> {
    let bsize = u64::from_le_bytes(k[8..16].try_into().unwrap_or_default());
    u32::try_from(bsize).map_err(|_| err(ARMU_ERRNO_EOVERFLOW))?;
    let mut out = [0; 84];
    for (dst, src, len) in [(0, 0, 4), (4, 8, 4), (8, 16, 48), (56, 64, 4), (60, 72, 4), (64, 80, 4)] {
        out[dst..dst + len].copy_from_slice(&k[src..src + len]);
    }
    Ok(out)
}

fn narrow(word: [u8; 8]) -> Result<i32, i64> {
    i32::try_from(i64::from_le_bytes(word)).map_err(|_| -i64::from(crate::host::ARMU_ERRNO_EOVERFLOW))
}
pub(crate) fn time32(k: &[u8; 16]) -> Result<[u8; 8], i64> {
    narrow(k[..8].try_into().unwrap_or_default())?;
    let mut out = [0; 8];
    out[..4].copy_from_slice(&k[..4]);
    out[4..].copy_from_slice(&k[8..12]);
    Ok(out)
}

pub(crate) fn rlimit(soft: u64, hard: u64) -> [u8; 8] {
    let mut out = [0; 8];
    for (dst, v) in out.as_chunks_mut::<4>().0.iter_mut().zip([soft, hard]) {
        dst.copy_from_slice(&v.min(u64::from(u32::MAX)).to_le_bytes()[..4]);
    }
    out
}

pub(crate) fn sigaction(k: &[u8; 32]) -> [u8; 20] {
    let mut out = [0; 20];
    for i in 0..3 {
        out[4 * i..4 * i + 4].copy_from_slice(&k[8 * i..8 * i + 4]);
    }
    out[12..].copy_from_slice(&k[24..]);
    out
}
pub(crate) fn widen_action(k: [u8; 20]) -> [u8; 32] {
    let mut out = [0; 32];
    for i in 0..3 {
        out[8 * i..8 * i + 4].copy_from_slice(&k[4 * i..4 * i + 4]);
    }
    out[24..].copy_from_slice(&k[12..]);
    out
}

pub(super) fn iovec(k: [u8; 8]) -> Result<(u64, u64), i64> {
    let [a, b, c, d, e, f, g, h] = k;
    let [base, len] = [[a, b, c, d], [e, f, g, h]].map(|w| u64::from(u32::from_le_bytes(w)));
    if len > i32::MAX as u64 {
        return Err(-i64::from(crate::host::ARMU_ERRNO_EINVAL));
    }
    if base + len > 1 << 32 {
        return Err(-i64::from(crate::host::ARMU_ERRNO_EFAULT));
    }
    Ok((base, len))
}

use super::{calls::Layout, Proc};
use crate::{host::*, syscall::err};

impl Proc {
    pub(crate) fn read_flock(&self, addr: u64) -> Option<[u8; 32]> {
        if self.layout() != Some(Layout::Flock) {
            return self.mem.read_array(addr);
        }
        let short = self.mem.read_array::<16>(addr)?;
        let mut full = [0; 32];
        full[..4].copy_from_slice(&short[..4]);
        for (i, j) in [(4, 8), (8, 16)] {
            full[j..j + 8].copy_from_slice(&i64::from(i32::from_le_bytes(short[i..i + 4].try_into().ok()?)).to_le_bytes());
        }
        full[24..28].copy_from_slice(&short[12..16]);
        Some(full)
    }
    pub(crate) fn put_flock(&mut self, addr: u64, full: &[u8; 32]) -> i64 {
        if self.layout() != Some(Layout::Flock) {
            return self.put(addr, full).map_or(err(ARMU_ERRNO_EFAULT), |()| 0);
        }
        let mut short = [0; 16];
        short[..4].copy_from_slice(&full[..4]);
        for (i, j) in [(4, 8), (8, 16)] {
            let Ok(v) = narrow(full[j..j + 8].try_into().unwrap_or_default()) else { return err(ARMU_ERRNO_EOVERFLOW) };
            short[i..i + 4].copy_from_slice(&v.to_le_bytes());
        }
        short[12..16].copy_from_slice(&full[24..28]);
        self.put(addr, &short).map_or(err(ARMU_ERRNO_EFAULT), |()| 0)
    }
    pub(crate) fn put_arm_statfs(&mut self, addr: u64, native: &[u8; 120]) -> i64 {
        if matches!(self.arm_number(), Some(99 | 100)) {
            return statfs32(native).map_or_else(|e| e, |stat| self.put(addr, &stat).map_or(err(ARMU_ERRNO_EFAULT), |()| 0));
        }
        match statfs64(native) {
            Ok(stat) => self.put(addr, &stat).map_or(err(ARMU_ERRNO_EFAULT), |()| 0),
            Err(e) => e,
        }
    }
    pub(crate) fn put_arm_stat(&mut self, addr: u64, native: &[u8; 128]) -> i64 {
        match stat64(native) {
            Ok(stat) => self.put(addr, &stat).map_or(err(ARMU_ERRNO_EFAULT), |()| 0),
            Err(e) => e,
        }
    }
    pub(crate) fn put_arm_time(&mut self, addr: u64, native: &[u8; 16]) -> i64 {
        let result = if self.layout() == Some(Layout::Time32) {
            match time32(native) {
                Ok(ts) => self.put(addr, &ts),
                Err(e) => return e,
            }
        } else {
            self.put(addr, native)
        };
        result.map_or(err(ARMU_ERRNO_EFAULT), |()| 0)
    }
    // A compat cmsghdr has three words and four-byte alignment. Check the
    // whole chain before the shared refusal of ancillary sends.
    pub(crate) fn arm_control(&self, addr: u64, len: u64) -> Result<(), i64> {
        if !self.mem.is_arm() {
            return Ok(());
        }
        const ENOBUFS: i32 = 105;
        if len > 131072 {
            return Err(err(ENOBUFS));
        }
        let raw = self.mem.read_vec(addr, len).ok_or(err(ARMU_ERRNO_EFAULT))?;
        control_chain(&raw)
    }
    pub(crate) fn arm_message(&self, addr: u64) -> Option<[u8; 56]> {
        Some(widen_words(&self.mem.read_array::<28>(addr)?))
    }
    pub(crate) fn arm_message_name(&self, addr: u64) -> Option<[u8; 16]> {
        Some(widen_words(&self.mem.read_array::<8>(addr)?))
    }
    pub(crate) fn arm_epoll_span(&self, timeout: u64) -> Result<Option<i64>, i64> {
        if self.mem.is_arm() && self.arm_number() == Some(441) {
            return (timeout != 0).then(|| self.timespec(timeout)).transpose();
        }
        let ms = timeout as i32;
        Ok((ms >= 0).then(|| i64::from(ms) * 1_000_000))
    }
    pub(crate) fn arm_itimer(&self, addr: u64) -> Option<[u8; 32]> {
        Some(longs(&self.arm_timer_pair(addr).ok()?))
    }
    pub(crate) fn arm_time_bytes(&self, addr: u64) -> Option<[u8; 16]> {
        Some(longs(&self.arm_timespec(addr)?))
    }
    pub(crate) fn arm_timer_pair(&self, addr: u64) -> Result<[i64; 4], i64> {
        let stride = if self.layout() == Some(Layout::Time32) { 8 } else { 16 };
        let [a, b] = self.arm_timespec(addr).ok_or(err(ARMU_ERRNO_EFAULT))?;
        let [c, d] = addr.checked_add(stride).and_then(|at| self.arm_timespec(at)).ok_or(err(ARMU_ERRNO_EFAULT))?;
        Ok([a, b, c, d])
    }
    pub(crate) fn put_arm_timer_pair(&mut self, addr: u64, native: &[u8; 32]) -> Option<()> {
        self.put_arm_longs::<16>(addr, native)
    }
    pub(crate) fn put_arm_longs<const N: usize>(&mut self, addr: u64, native: &[u8]) -> Option<()> {
        let mut raw = [0; N];
        for (slot, value) in raw.as_chunks_mut::<4>().0.iter_mut().zip(native.as_chunks::<8>().0) {
            slot.copy_from_slice(&value[..4]);
        }
        self.put(addr, &raw)
    }
    pub(crate) fn arm_wait_time(&mut self, addr: u64, ts: &mut [u8; 16]) -> Option<()> {
        if self.layout() == Some(Layout::Poll) {
            return None;
        }
        if self.arm_number() == Some(142) {
            let us = u64::from_le_bytes(ts[8..].try_into().unwrap_or_default()) / 1000;
            ts[8..].copy_from_slice(&us.to_le_bytes());
        }
        (self.put_arm_time(addr, ts) == 0).then_some(())
    }
    pub(crate) fn arm_timespec(&self, addr: u64) -> Option<[i64; 2]> {
        if self.layout() == Some(Layout::Time32) {
            let raw = self.mem.read_array::<8>(addr)?;
            let [sec, sub] = [0, 4].map(|i| i64::from(i32::from_le_bytes(raw[i..i + 4].try_into().unwrap_or_default())));
            if self.arm_number() == Some(142) && sec >= 0 && sub >= 0 {
                Some([sec + sub / 1_000_000, sub % 1_000_000 * 1000])
            } else if self.arm_number() == Some(269) {
                // utimes takes microseconds, where the shared call has nanoseconds.
                Some([sec, sub * 1000])
            } else {
                Some([sec, sub])
            }
        } else {
            let raw = self.mem.read_array::<16>(addr)?;
            Some([i64::from_le_bytes(raw[..8].try_into().ok()?), i64::from(i32::from_le_bytes(raw[8..12].try_into().ok()?))])
        }
    }
}

fn control_chain(mut bytes: &[u8]) -> Result<(), i64> {
    while !bytes.is_empty() {
        let Some(header) = bytes.first_chunk::<12>() else { return Err(err(ARMU_ERRNO_EINVAL)) };
        let len = u32::from_le_bytes(header.first_chunk::<4>().copied().unwrap_or_default()) as usize;
        if len < 12 || len > bytes.len() {
            return Err(err(ARMU_ERRNO_EINVAL));
        }
        bytes = bytes.get(len.saturating_add(3) & !3..).unwrap_or_default();
        if bytes.len() < 12 {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_control_lengths() {
        for len in [0u32, 1, 11, 12, 13, 16, 17, i32::MAX as u32, u32::MAX] {
            let mut raw = [0; 16];
            raw[..4].copy_from_slice(&len.to_le_bytes());
            for available in 1..=16 {
                assert_eq!(control_chain(&raw[..available]).is_ok(), (12..=available as u32).contains(&len));
            }
        }
        let mut chain = [0; 28];
        chain[0] = 13;
        assert_eq!(control_chain(&chain), Err(err(ARMU_ERRNO_EINVAL)));
        chain[16] = 12;
        assert_eq!(control_chain(&chain), Ok(()));
    }

    #[test]
    fn compat_sysinfo_counts_large_memory_in_pages() {
        let mut k = [0; 112];
        let put = |k: &mut [u8; 112], at: usize, v: u64| k[at..at + 8].copy_from_slice(&v.to_le_bytes());
        put(&mut k, 0, 7);
        put(&mut k, 32, 1 << 33);
        put(&mut k, 40, 1 << 32);
        put(&mut k, 80, 3);
        k[104] = 1;
        let wide = sysinfo(&k);
        assert_eq!(wide[..4], 7u32.to_le_bytes());
        assert_eq!(wide[16..20], (1u32 << 21).to_le_bytes());
        assert_eq!(wide[20..24], (1u32 << 20).to_le_bytes());
        assert_eq!(wide[40..42], [3, 0]);
        assert_eq!(wide[52..56], 4096u32.to_le_bytes());
        put(&mut k, 32, 1 << 20);
        put(&mut k, 40, 1 << 10);
        let narrow = sysinfo(&k);
        assert_eq!(narrow[16..20], (1u32 << 20).to_le_bytes());
        assert_eq!(narrow[20..24], (1u32 << 10).to_le_bytes());
        assert_eq!(narrow[52..56], 1u32.to_le_bytes());
    }

    #[test]
    fn queued_siginfo_moves_its_union() {
        let arm: Vec<u8> = (0..128).collect();
        let native = widen_info(&arm);
        assert_eq!(native.len(), 136);
        assert_eq!(native[..12], arm[..12]);
        assert_eq!(native[16..28], arm[12..24]);
        assert_eq!(native[28..32], [0; 4]);
        assert_eq!(native[32..], arm[24..]);
    }

    #[test]
    fn legacy_statfs_counter_boundaries() {
        for at in [8, 16, 24, 32, 40, 48] {
            for value in [0, u64::from(u32::MAX), 1 << 32, u64::MAX] {
                let mut k = [0; 120];
                k[at..at + 8].copy_from_slice(&value.to_le_bytes());
                let result = statfs32(&k);
                if value <= u64::from(u32::MAX) || (at >= 40 && value == u64::MAX) {
                    assert_eq!(result.unwrap()[at / 2..at / 2 + 4], value.to_le_bytes()[..4]);
                } else {
                    assert_eq!(result, Err(err(ARMU_ERRNO_EOVERFLOW)));
                }
            }
        }
    }

    #[test]
    fn eabi_stat64_fields_and_alignment() {
        let mut native = std::array::from_fn(|i| i as u8);
        for at in [76, 92, 108] {
            native[at..at + 4].fill(0);
        }
        let s = stat64(&native).unwrap();
        assert_eq!(&s[0..8], &native[0..8]);
        assert_eq!(&s[8..12], &[0; 4]);
        assert_eq!(&s[12..16], &native[8..12]); // legacy inode slot
        assert_eq!(&s[16..40], &native[16..40]); // mode through rdev
        assert_eq!(&s[40..48], &[0; 8]);
        assert_eq!(&s[48..60], &native[48..60]);
        assert_eq!(&s[60..64], &[0; 4]);
        assert_eq!(&s[64..72], &native[64..72]);
        for (i, word) in s[72..96].as_chunks::<4>().0.iter().enumerate() {
            assert_eq!(word, &native[72 + 8 * i..76 + 8 * i]);
        }
        assert_eq!(&s[96..104], &native[8..16]);
    }

    #[test]
    fn eabi_statfs64_fields_and_padding() {
        let mut native = std::array::from_fn(|i| i as u8);
        assert_eq!(statfs64(&native), Err(-75));
        native[12..16].fill(0);
        let s = statfs64(&native).unwrap();
        assert_eq!(&s[..4], &native[..4]);
        assert_eq!(&s[4..8], &native[8..12]);
        assert_eq!(&s[8..56], &native[16..64]); // five fsblkcnt/filcnt values followed by fsid
        assert_eq!(&s[56..60], &native[64..68]);
        assert_eq!(&s[60..64], &native[72..76]);
        assert_eq!(&s[64..68], &native[80..84]);
        assert_eq!(&s[68..], &[0; 16]);
    }

    #[test]
    fn legacy_timespec_and_timeval() {
        for fraction in [999_999u32, 999_999_999] {
            let mut native = [255; 16];
            native[8..].copy_from_slice(&u64::from(fraction).to_le_bytes());
            let out = time32(&native).unwrap();
            assert_eq!(&out[..4], &(-1i32).to_le_bytes());
            assert_eq!(&out[4..], &fraction.to_le_bytes());
        }
    }

    #[test]
    fn legacy_copyout_overflow() {
        for v in [i64::from(i32::MAX) + 1, i64::from(i32::MIN) - 1] {
            let mut time = [0; 16];
            time[..8].copy_from_slice(&v.to_le_bytes());
            assert_eq!(time32(&time), Err(-75));
            for at in [72, 88, 104] {
                let mut stat = [0; 128];
                stat[at..at + 8].copy_from_slice(&v.to_le_bytes());
                assert_eq!(stat64(&stat), Err(-75));
            }
        }
    }
    #[test]
    fn rlimit_infinity() {
        assert_eq!(rlimit(1, u64::MAX), [1, 0, 0, 0, 255, 255, 255, 255]);
        assert_eq!(rlimit(1 << 32, 1 << 40), [255; 8]);
    }

    #[test]
    fn sigaction_including_upper_signal_mask() {
        let wire: [u8; 20] = std::array::from_fn(|i| 255 - i as u8);
        let action = widen_action(wire);
        assert_eq!(&action[24..], &wire[12..]);
        for i in 0..3 {
            assert_eq!(&action[8 * i..8 * i + 4], &wire[4 * i..4 * i + 4]);
            assert_eq!(&action[8 * i + 4..8 * i + 8], &[0; 4]);
        }
        assert_eq!(sigaction(&action), wire);
    }

    #[test]
    fn iovec_signed_length_and_address_end() {
        assert_eq!(iovec([255, 255, 255, 255, 1, 0, 0, 0]), Ok((0xffff_ffff, 1)));
        assert_eq!(iovec([255, 255, 255, 255, 2, 0, 0, 0]), Err(-14));
        assert_eq!(iovec([0, 0, 0, 0, 0, 0, 0, 128]), Err(-22));
    }
}
