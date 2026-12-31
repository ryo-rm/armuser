use super::*;
use crate::syscall::calls::passing_state::Scan;
use armuser_linux_logic::a32::layout::{iovec, rlimit, stat64, statfs32, statfs64, wide_rlimit};
use armuser_linux_logic::a32::time::time32;

#[test]
fn hostile_control_lengths() {
    let walk = |raw: &[u8]| Scan::new(raw, 4, true).try_for_each(|item| item.map(|_| ()));
    for len in [0u32, 1, 11, 12, 13, 16, 17, i32::MAX.cast_unsigned(), u32::MAX] {
        let mut raw = [0; 16];
        raw[..4].copy_from_slice(&len.to_le_bytes());
        for available in 1..=16 {
            assert_eq!(walk(&raw[..available]).is_ok(), (12..=u32::try_from(available).unwrap()).contains(&len));
        }
    }
    let mut chain = [0; 28];
    chain[0] = 13;
    assert_eq!(walk(&chain), Err(Errno::EINVAL.get()));
    chain[16] = 12;
    assert_eq!(walk(&chain), Ok(()));
}

#[test]
fn compat_sysinfo_counts_large_memory_in_pages() {
    let mut k = [0; 112];
    let put = |k: &mut [u8; 112], at: usize, v: u64| k[at..][..8].copy_from_slice(&v.to_le_bytes());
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
    put(&mut k, 32, 1 << 44);
    put(&mut k, 40, (1 << 44) - 8192);
    let large = sysinfo(&k);
    assert_eq!(large[16..20], (1u32 << 31).to_le_bytes());
    assert_eq!(large[20..24], ((1u32 << 31) - 1).to_le_bytes());
    assert_eq!(large[52..56], 8192u32.to_le_bytes());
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
            k[at..][..8].copy_from_slice(&value.to_le_bytes());
            let result = statfs32(&k);
            if value <= u64::from(u32::MAX) || (at >= 40 && value == u64::MAX) {
                assert_eq!(result.unwrap()[at / 2..][..4], value.to_le_bytes()[..4]);
            } else {
                assert_eq!(result, Err(Errno::EOVERFLOW));
            }
        }
    }
}

#[test]
fn eabi_stat64_fields_and_alignment() {
    let mut native = core::array::from_fn(|i| u8::try_from(i).unwrap());
    for at in [76, 92, 108] {
        native[at..][..4].fill(0);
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
    for (word, full) in s[72..96].as_chunks::<4>().0.iter().zip(native[72..120].as_chunks::<8>().0) {
        assert_eq!(word, &full[..4]);
    }
    assert_eq!(&s[96..104], &native[8..16]);
}

#[test]
fn eabi_statfs64_fields_and_padding() {
    let mut native = core::array::from_fn(|i| u8::try_from(i).unwrap());
    assert_eq!(statfs64(&native), Err(Errno::EOVERFLOW));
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
fn legacy_time_keeps_the_low_seconds_word() {
    for v in [0x8000_0000_i64, -0x8000_0001_i64] {
        let mut time = [0; 16];
        time[..8].copy_from_slice(&v.to_le_bytes());
        assert_eq!(time32(&time).unwrap()[..4], v.to_le_bytes()[..4]);
    }
}

#[test]
fn stat64_keeps_the_low_seconds_word() {
    for v in [0x8000_0000_i64, -0x8000_0001_i64] {
        for (at, out) in [(72, 72), (88, 80), (104, 88)] {
            let mut stat = [0; 128];
            stat[at..][..8].copy_from_slice(&v.to_le_bytes());
            assert_eq!(stat64(&stat).unwrap()[out..][..4], v.to_le_bytes()[..4]);
        }
    }
}
#[test]
fn rlimit_infinity() {
    assert_eq!(rlimit(1, u64::MAX), [1, 0, 0, 0, 255, 255, 255, 255]);
    assert_eq!(rlimit(1 << 32, 1 << 40), [255; 8]);
}

#[test]
fn rlimit_read_back_as_written() {
    for (soft, hard) in [(1, u64::MAX), (0, 4096)] {
        assert_eq!(wide_rlimit(rlimit(soft, hard))[..8], soft.to_le_bytes());
        assert_eq!(wide_rlimit(rlimit(soft, hard))[8..], hard.to_le_bytes());
    }
}

#[test]
fn sigaction_including_upper_signal_mask() {
    let wire: [u8; 20] = core::array::from_fn(|i| !u8::try_from(i).unwrap());
    let action = widen_action(wire);
    assert_eq!(&action[24..], &wire[12..]);
    for (wide, short) in action[..24].as_chunks::<8>().0.iter().zip(wire[..12].as_chunks::<4>().0) {
        assert_eq!(&wide[..4], short);
        assert_eq!(wide[4..], [0; 4]);
    }
    assert_eq!(sigaction(&action), wire);
}

#[test]
fn iovec_signed_length_and_address_end() {
    assert_eq!(iovec([255, 255, 255, 255, 1, 0, 0, 0]), Ok((0xffff_ffff, 1)));
    assert_eq!(iovec([255, 255, 255, 255, 2, 0, 0, 0]), Err(Errno::EFAULT));
    assert_eq!(iovec([0, 0, 0, 0, 0, 0, 0, 128]), Err(Errno::EINVAL));
}

#[test]
fn stat_with_large_seconds_still_requires_a_writable_address() {
    let host = crate::host::Shared::new(Default::default());
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    let mut native = [0; 128];
    assert!(matches!(p.put_arm_stat(0, &native), Err(crate::answer::Halt::Errno(Errno::EFAULT))));
    native[76] = 1;
    assert!(matches!(p.put_arm_stat(0, &native), Err(crate::answer::Halt::Errno(Errno::EFAULT))));
    assert!(p.stopped.is_none());
}

#[test]
fn short_flock_caps_the_length_but_refuses_an_unrepresentable_start() {
    let mut short = [0; 16];
    short[4..8].copy_from_slice(&i32::MIN.to_le_bytes());
    short[8..12].copy_from_slice(&(-1_i32).to_le_bytes());
    let mut wide = layout::widen_flock(short);
    assert_eq!(wide[8..16], i64::from(i32::MIN).to_le_bytes());
    assert_eq!(layout::flock(&wide), Ok(short));
    wide[16..24].copy_from_slice(&0x8000_0000_i64.to_le_bytes());
    assert_eq!(layout::flock(&wide).unwrap()[8..12], i32::MAX.to_le_bytes());
    wide[8..16].copy_from_slice(&0x8000_0000_i64.to_le_bytes());
    assert_eq!(layout::flock(&wide), Err(Errno::EOVERFLOW));
}

#[test]
fn message_name_needs_only_the_first_two_words() {
    let host = crate::host::Shared::new(Default::default());
    let mut p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    p.make_arm().unwrap();
    const END: u64 = crate::GUEST_LO + crate::PAGE;
    assert!(p.mem.take(crate::GUEST_LO, crate::PAGE));
    p.mem.protect(crate::GUEST_LO, END, 3);
    p.put(END - 8, &[255; 8]).unwrap();
    assert!(p.arm_message(END - 8).is_none());
    let name = p.arm_message_name(END - 8).unwrap();
    assert_eq!(name, [255, 255, 255, 255, 0, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 0]);
    assert_eq!(p.arm_iovec(END - 8, u64::MAX), Ok(None));
}
