use super::*;
use crate::host::Shared;
use armuser_linux_logic::errno::Errno;

#[test]
fn package_and_core_masks_at_word_boundaries() {
    let host = Shared::new(Default::default());
    let p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    for (count, all, first, last) in [
        (1, "1", "1", "1"),
        (32, "ffffffff", "1", "80000000"),
        (33, "1,ffffffff", "0,00000001", "1,00000000"),
        (64, "ffffffff,ffffffff", "0,00000001", "80000000,00000000"),
        (65, "1,ffffffff,ffffffff", "0,00000000,00000001", "1,00000000,00000000"),
    ] {
        p.h.state().processors.set(count);
        assert_eq!(p.cpu_mask(None), all);
        assert_eq!(p.cpu_mask(Some(0)), first);
        assert_eq!(p.cpu_mask(Some(count.saturating_sub(1))), last);
    }
}

#[test]
fn only_boot_id_reuses_the_saved_bytes() {
    let host = Shared::new(Default::default());
    let p = Proc::bare(host.host(), 16 << 20, 0, 0, 32).unwrap();
    let kept = &p.h.state().boot_id;
    assert_eq!(p.random_id(SystemFile::BootId), Err(Errno::ENOSYS.get().wrapping_neg()));
    assert_eq!(kept.get(), [0; 16]);
    kept.set([0xff; 16]);
    assert_eq!(p.random_id(SystemFile::BootId).unwrap(), b"ffffffff-ffff-4fff-bfff-ffffffffffff\n");
    assert_eq!(p.random_id(SystemFile::Uuid), Err(Errno::ENOSYS.get().wrapping_neg()));
    assert_eq!(kept.get(), [0xff; 16]);
}
