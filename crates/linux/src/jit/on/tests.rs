#[cfg(feature = "jit")]
use super::stats::armu_linux_jit_stats;
use super::*;
use crate::host::{ArmuHost, ArmuHostStat, ArmuHostStatfs};
use crate::{armu_linux_exec, armu_linux_free, armu_linux_new, ArmuLinuxConfig, ARMU_LINUX_MEMORY_BYTES_MIN};
#[cfg(feature = "jit")]
use armuser_core::ffi::RawJitStats;
mod host {
    include!("../../../tests/support/host.rs");
}
#[cfg(test)]
#[path = "../../../tests/support/image.rs"]
mod fixture;
use fixture::image;

#[cfg(feature = "jit")]
#[test]
fn arm_sigreturn_inside_it() {
    use armuser_core::ffi::RawJitConfig;
    let table = host::table();
    let cfg = ArmuLinuxConfig { host: &table, memory_bytes: ARMU_LINUX_MEMORY_BYTES_MIN, ..Default::default() };
    let jit = RawJitConfig { size: 16, threshold: 0, ..Default::default() };
    let mut p = core::ptr::null_mut();
    let args = [c"guest".as_ptr(), core::ptr::null()];
    let install_sigsegv = [0xe3a0000b, 0xe28f1028, 0xe3a02000, 0xe3a03008, 0xe3a070ae, 0xef000000];
    let enter_thumb = [0xe3a01000, 0xe59f4024, 0xe12fff14];
    let twice_ittte_eq_add_load_add_mov_exit = [0x21002502, 0xbf032000, 0x680b3001, 0x206318c0, 0xd1f63d01, 0xdf002701];
    let repair_saved_r1 = [0xe28f1004, 0xe5821024, 0xe12fff1e, 41];
    let action = [0x10124, 4, 0, 0, 0, 0x11001];
    let code = [&install_sigsegv[..], &enter_thumb, &repair_saved_r1, &action].concat();
    let mut file = image(0x11000, 5, &code);
    file[4096..4120].copy_from_slice(twice_ittte_eq_add_load_add_mov_exit.map(u32::to_le_bytes).as_flattened());
    let mut out = crate::ArmuLinuxOutcome::default();
    let mut stats = RawJitStats { size: u32::try_from(core::mem::size_of::<RawJitStats>()).unwrap(), ..Default::default() };
    unsafe {
        assert_eq!(armu_linux_new(&cfg, &mut p), ARMU_OK);
        assert_eq!(armu_linux_jit_enable(p, &jit), ARMU_OK);
        assert_eq!(armu_linux_exec(p, file.as_ptr(), file.len(), args.as_ptr(), core::ptr::null()), ARMU_OK);
        assert_eq!(crate::armu_linux_step(p, 16384, &mut out), ARMU_OK);
        assert_eq!(armu_linux_jit_stats(p, &mut stats), ARMU_OK);
        armu_linux_free(p);
    }
    assert_eq!((out.kind, out.code), (crate::ARMU_LINUX_EXIT, 42));
    assert!(stats.insns >= 12, "{} compiled, {} pages", stats.insns, stats.pages_compiled);
}

#[test]
fn arm_session_recording_and_aot() {
    let table = host::table();
    let cfg = ArmuLinuxConfig { host: &table, memory_bytes: ARMU_LINUX_MEMORY_BYTES_MIN, ..Default::default() };
    let mut p = core::ptr::null_mut();
    let file = image(0x11000, 6, &[0xef000000]);
    let args = [c"guest".as_ptr(), core::ptr::null()];
    // All calls use a stopped run, owned here until free.
    unsafe {
        assert_eq!(armu_linux_new(&cfg, &mut p), ARMU_OK);
        assert_eq!(armu_linux_aot_install(p, &AotEntry::default(), 1), ARMU_OK);
        #[cfg(feature = "jit")]
        {
            assert_eq!(armu_linux_jit_record(p, 1), ARMU_OK);
        }
        assert_eq!(armu_linux_exec(p, file.as_ptr(), file.len(), args.as_ptr(), core::ptr::null()), ARMU_OK);
        let unchanged = || {
            let q = (*p).procs.first().unwrap();
            assert!(!q.h.state().jit.incompatible_with_arm());
            assert_eq!(q.core.pc(), 0x10100);
            assert_eq!(q.core.code_cache_bytes(), 0);
        };
        unchanged();
        let shared: &crate::host::Shared = &(*p).state;
        let state = &shared.jit;
        assert_eq!(state.installed_version.get(), 0x4133_3200_0000_000b);
        #[cfg(feature = "jit")]
        assert_eq!(state.record.get(), Some(0x4133_3200_0000_000b));
        #[cfg(feature = "jit")]
        {
            check_recording(p, unchanged);
        }
        assert_eq!(armu_linux_aot_install(p, &AotEntry::default(), 1), ARMU_OK);
        assert_eq!(armu_linux_aot_clear(p), ARMU_OK);
        unchanged();
        let mut header = armuser_core::AotHeader::default();
        assert_eq!(armu_linux_aot_header(p, &mut header), ARMU_OK);
        assert_eq!(header.version, 0x4133_3200_0000_000b);
        unchanged();
        armu_linux_free(p);
    }
}

#[cfg(feature = "jit")]
unsafe fn check_recording(p: *mut ArmuLinux, unchanged: impl Fn()) {
    use armuser_core::ffi::{RawJitConfig, RawJitGroupConfig};
    let grouped = RawJitGroupConfig { base: RawJitConfig { size: 24, ..Default::default() }, flags: 1 };
    assert_eq!(armu_linux_jit_enable(p, core::ptr::addr_of!(grouped).cast()), armuser_core::ffi::ARMU_ERR_UNIMPL);
    unchanged();
    assert_eq!(armu_linux_jit_enable(p, core::ptr::null()), ARMU_ERR_ARG);
    unchanged();
    assert_eq!(armu_linux_jit_record(p, 1), ARMU_OK);
    unchanged();
    assert_eq!(armu_linux_jit_record(p, 2), ARMU_ERR_ARG);
    assert_eq!(armu_linux_jit_record(p, 0), ARMU_OK);
}
