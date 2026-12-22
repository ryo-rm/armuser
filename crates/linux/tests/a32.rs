#![cfg(feature = "aarch32")]
#[path = "support/host.rs"]
mod host;
use armuser_linux::host::ArmuHost;
use armuser_linux::host::{ArmuHostStat, ArmuHostStatfs};
use armuser_linux::*;

#[path = "support/image.rs"]
mod elf;
use elf::image;
fn guest(file: Vec<u8>) -> (u32, i32, String) {
    let t = host::table();
    let cfg = ArmuLinuxConfig { host: &t, memory_bytes: ARMU_LINUX_MEMORY_BYTES_MIN, ..Default::default() };
    let mut p = std::ptr::null_mut();
    let mut out = ArmuLinuxOutcome::default();
    let args = [c"guest".as_ptr(), std::ptr::null()];
    // The host and arguments outlive the run and no callback retains a handle.
    unsafe {
        assert_eq!(armu_linux_new(&cfg, &mut p), 0);
        assert_eq!(armu_linux_exec(p, file.as_ptr(), file.len(), args.as_ptr(), std::ptr::null()), 0);
        for _ in 0..8 {
            assert_eq!(armu_linux_step(p, 100, &mut out), 0);
            if out.kind != ARMU_LINUX_YIELD {
                break;
            }
        }
        let msg = std::ffi::CStr::from_ptr(armu_linux_message(p)).to_string_lossy().into_owned();
        armu_linux_free(p);
        (out.kind, out.code + out.signal, msg)
    }
}

#[test]
fn execute_rights() {
    // Load the branch target from the literal following BX.
    let branch = [0xe59f0000, 0xe12fff10, 0x11000];
    let (k, n, _) = guest(image(0x11000, 5, &branch));
    assert_eq!((k, n), (ARMU_LINUX_EXIT, 42));
    let (k, n, _) = guest(image(0x11000, 6, &branch));
    assert_eq!((k, n), (ARMU_LINUX_SIGNAL, 11));
}

#[test]
fn revoke_execute() {
    // mprotect(0x11000,4096,0), then branch through r3.
    let (k, n, _) = guest(image(0x11000, 5, &[0xe59f3014, 0xe1a00003, 0xe3a01a01, 0xe3a02000, 0xe3a0707d, 0xef000000, 0xe12fff13, 0x11000]));
    assert_eq!((k, n), (ARMU_LINUX_SIGNAL, 11));
}

#[test]
fn image_hole() {
    // Return the negated errno of mprotect on the page between the two loads.
    let (k, n, _) =
        guest(image(0x12000, 6, &[0xe59f0018, 0xe3a01a01, 0xe3a02003, 0xe3a0707d, 0xef000000, 0xe2600000, 0xe3a07001, 0xef000000, 0x11000]));
    assert_eq!((k, n), (ARMU_LINUX_EXIT, 12));
}

#[test]
fn helper_operand() {
    for (pc, old, new, dest, signal, text) in [
        (0xffff0f60, 0, 0, 0x11000, 11, "data read at 0x0"),
        (0xffff0f60, 0x11000, 0x12000, 0x11000, 11, "data read at 0x12000"),
        (0xffff0f60, 0x11000, 0x11000, 0x10000, 11, "data write at 0x10000"),
        (0xffff0fc0, 0, 0, 0x10000, 11, "data write at 0x10000"),
        (0xffff0f60, 0x11000, 0x11000, 0x11004, 7, "unaligned data write at 0x11004"),
        (0xffff0fc0, 0, 0, 0x11002, 7, "unaligned data write at 0x11002"),
    ] {
        let (k, n, msg) = guest(image(0x11000, 6, &[0xe59f0008, 0xe59f1008, 0xe59f2008, 0xe59ff008, old, new, dest, pc]));
        assert_eq!((k, n), (ARMU_LINUX_SIGNAL, signal));
        assert!(msg.contains(&format!("{text}, pc 0x{pc:x}")), "{msg}");
    }
}
