//! `armu_linux_notify` called by a host function, that is while `armu_linux_step` is in progress and holds the run: the one call of the C API
//! that enters the layer from inside it. The `rust-proofs` job of `.github/workflows/ci.yml` runs this test under Miri, which checks that the call reaches nothing the run holds
//! exclusively; the C++ unit tests check what the call does.
use armuser_linux::host::ArmuHost;
use armuser_linux::{
    armu_linux_exec, armu_linux_free, armu_linux_new, armu_linux_notify, armu_linux_step, ArmuLinux, ArmuLinuxConfig, ArmuLinuxOutcome,
    ARMU_LINUX_EXIT, ARMU_LINUX_MEMORY_BYTES_MIN,
};
use std::cell::Cell;
use std::ffi::c_void;

// What the host functions get as `user`: the run to notify, and how often they did.
struct Embedder {
    run: Cell<*mut ArmuLinux>,
    notified: Cell<u32>,
}

// Standard input has one byte, and the host tells the run so from inside the read, as a host does whose bytes arrive during one of its functions.
unsafe extern "C" fn read(user: *mut c_void, fd: i32, buf: *mut c_void, n: usize) -> i32 {
    let embedder = &*(user as *const Embedder);
    if fd != 0 || n == 0 {
        return 0;
    }
    armu_linux_notify(embedder.run.get());
    embedder.notified.set(embedder.notified.get() + 1);
    *(buf as *mut u8) = b'x';
    1
}
unsafe extern "C" fn clock(_: *mut c_void, _: i32) -> i64 {
    1_000_000_000
}
unsafe extern "C" fn random(_: *mut c_void, buf: *mut c_void, n: usize) -> i32 {
    core::ptr::write_bytes(buf as *mut u8, 7, n);
    0
}
// The functions this guest never reaches: a table must have them (host.h).
unsafe extern "C" fn write(_: *mut c_void, _: i32, _: *const c_void, _: usize) -> i32 {
    -38
}
unsafe extern "C" fn seek(_: *mut c_void, _: i32, _: i64, _: i32) -> i64 {
    -38
}
unsafe extern "C" fn close(_: *mut c_void, _: i32) -> i32 {
    0
}
unsafe extern "C" fn by_path(_: *mut c_void, _: *const u8, _: usize, _: u32, _: u32) -> i32 {
    -38
}
unsafe extern "C" fn stat(_: *mut c_void, _: *const u8, _: usize, _: u32, _: *mut armuser_linux::host::ArmuHostStat) -> i32 {
    -38
}
unsafe extern "C" fn fstat(_: *mut c_void, _: i32, _: *mut armuser_linux::host::ArmuHostStat) -> i32 {
    -38
}
unsafe extern "C" fn readdir(_: *mut c_void, _: i32, _: *mut c_void, _: usize) -> i32 {
    -38
}
unsafe extern "C" fn mkdir(_: *mut c_void, _: *const u8, _: usize, _: u32) -> i32 {
    -38
}
unsafe extern "C" fn two_paths(_: *mut c_void, _: *const u8, _: usize, _: *const u8, _: usize) -> i32 {
    -38
}
unsafe extern "C" fn utimens(_: *mut c_void, _: *const u8, _: usize, _: u32, _: i64, _: i64) -> i32 {
    -38
}
unsafe extern "C" fn readlink(_: *mut c_void, _: *const u8, _: usize, _: *mut c_void, _: usize) -> i32 {
    -38
}
unsafe extern "C" fn fchmod(_: *mut c_void, _: i32, _: u32) -> i32 {
    -38
}
unsafe extern "C" fn chown(_: *mut c_void, _: *const u8, _: usize, _: u32, _: u32, _: u32) -> i32 {
    -38
}
unsafe extern "C" fn fchown(_: *mut c_void, _: i32, _: u32, _: u32) -> i32 {
    -38
}
unsafe extern "C" fn ftruncate(_: *mut c_void, _: i32, _: i64) -> i32 {
    -38
}
unsafe extern "C" fn statfs(_: *mut c_void, _: *const u8, _: usize, _: *mut armuser_linux::host::ArmuHostStatfs) -> i32 {
    -38
}

// A static program of one segment at 0x20000: read(0, sp - 16, 1), then exit_group(0).
fn program() -> Vec<u8> {
    let code: [u32; 8] = [
        0xd10043e1, // sub x1, sp, #16
        0xd2800000, // mov x0, #0
        0xd2800022, // mov x2, #1
        0xd28007e8, // mov x8, #63: read
        0xd4000001, // svc #0
        0xd2800000, // mov x0, #0
        0xd2800bc8, // mov x8, #94: exit_group
        0xd4000001, // svc #0
    ];
    let mut file = vec![0u8; 120];
    file[..7].copy_from_slice(&[0x7f, b'E', b'L', b'F', 2, 1, 1]);
    let mut put = |at: usize, v: u64, n: usize| file[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]);
    put(16, 2, 2); // ET_EXEC
    put(18, 183, 2); // EM_AARCH64
    put(20, 1, 4);
    put(24, 0x20078, 8); // e_entry
    put(32, 64, 8); // e_phoff
    put(52, 64, 2);
    put(54, 56, 2);
    put(56, 1, 2);
    put(64, 1, 4); // PT_LOAD
    put(68, 5, 4); // PF_R | PF_X
    put(80, 0x20000, 8);
    put(88, 0x20000, 8);
    put(96, 120 + 32, 8);
    put(104, 0x1000, 8);
    put(112, 0x1000, 8);
    for word in code {
        file.extend_from_slice(&word.to_le_bytes());
    }
    file
}

#[test]
fn a_host_function_notifies_the_run_it_is_called_from() {
    let embedder = Embedder { run: Cell::new(std::ptr::null_mut()), notified: Cell::new(0) };
    let table = ArmuHost {
        user: &embedder as *const Embedder as *mut c_void,
        read: Some(read),
        write: Some(write),
        seek: Some(seek),
        close: Some(close),
        open: Some(by_path),
        stat: Some(stat),
        fstat: Some(fstat),
        readdir: Some(readdir),
        clock: Some(clock),
        random: Some(random),
        mkdir: Some(mkdir),
        unlink: Some(mkdir),
        rename: Some(two_paths),
        utimens: Some(utimens),
        readlink: Some(readlink),
        chmod: Some(by_path),
        fchmod: Some(fchmod),
        chown: Some(chown),
        fchown: Some(fchown),
        symlink: Some(two_paths),
        ftruncate: Some(ftruncate),
        statfs: Some(statfs),
        ..ArmuHost::EMPTY
    };
    let config = ArmuLinuxConfig { host: &table, memory_bytes: ARMU_LINUX_MEMORY_BYTES_MIN, ..ArmuLinuxConfig::default() };
    let file = program();
    let argv = [c"guest".as_ptr(), std::ptr::null()];
    let envp = [std::ptr::null()];
    let mut run = std::ptr::null_mut();
    let mut outcome = ArmuLinuxOutcome::default();
    unsafe {
        assert_eq!(armu_linux_new(&config, &mut run), 0);
        embedder.run.set(run);
        assert_eq!(armu_linux_exec(run, file.as_ptr(), file.len(), argv.as_ptr(), envp.as_ptr()), 0);
        assert_eq!(armu_linux_step(run, 0, &mut outcome), 0);
        assert_eq!(outcome.kind, ARMU_LINUX_EXIT);
        armu_linux_free(run);
    }
    assert_eq!((outcome.code, embedder.notified.get()), (0, 1));
}
