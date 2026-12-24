//! `armu_linux_ioctl_read` and `armu_linux_ioctl_write` called by `armu_host.ioctl`, that is while `armu_linux_step` holds the run and the layer waits for the host
//! inside a system call of a process. The accessors reach that process through a pointer the layer keeps for the call. The `rust-proofs` job of `.github/workflows/ci.yml`
//! runs this test under Miri, which checks that the pointer is not used after the call and does not overlap what the system call holds.
use armuser_linux::host::{ArmuHost, ArmuHostIoctlCall};
use armuser_linux::{
    armu_linux_exec, armu_linux_free, armu_linux_ioctl_read, armu_linux_ioctl_write, armu_linux_new, armu_linux_step, ArmuLinux, ArmuLinuxConfig,
    ArmuLinuxOutcome, ARMU_LINUX_EXIT, ARMU_LINUX_MEMORY_BYTES_MIN,
};
use std::cell::Cell;
use std::ffi::c_void;

const WINSIZE: [u16; 4] = [24, 80, 0, 0];
const EIO: i32 = -5;

// What the host function does and sees: the run it is called from, and what the accessors answered.
struct Embedder {
    run: Cell<*mut ArmuLinux>,
    written: Cell<i32>,
    read_back: Cell<[u16; 4]>,
    read_status: Cell<i32>,
}

unsafe extern "C" fn ioctl(user: *mut c_void, fd: i32, call: *const ArmuHostIoctlCall) -> i32 {
    let embedder = &*(user as *const Embedder);
    let call = &*call;
    if fd != 0 {
        return -25;
    }
    embedder.written.set(armu_linux_ioctl_write(embedder.run.get(), call.arg, WINSIZE.as_ptr() as *const c_void, 8));
    let mut back = [0u16; 4];
    embedder.read_status.set(armu_linux_ioctl_read(embedder.run.get(), call.arg, back.as_mut_ptr() as *mut c_void, 8));
    embedder.read_back.set(back);
    0
}
#[path = "support/host.rs"]
mod host;
use armuser_linux::host::{ArmuHostStat, ArmuHostStatfs};
// A static program of one segment at 0x20000: ioctl(0, TIOCGWINSZ, sp - 16), then exit_group(0).
fn program() -> Vec<u8> {
    let code: [u32; 8] = [
        0xd10043e2, // sub x2, sp, #16
        0xd2800000, // mov x0, #0
        0xd28a8261, // mov x1, #0x5413: TIOCGWINSZ
        0xd28003a8, // mov x8, #29: ioctl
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
fn the_host_reaches_the_memory_of_the_call_from_inside_its_ioctl_and_nowhere_else() {
    let embedder = Embedder { run: Cell::new(std::ptr::null_mut()), written: Cell::new(1), read_back: Cell::new([0; 4]), read_status: Cell::new(1) };
    let table = ArmuHost { user: &embedder as *const Embedder as *mut c_void, ioctl: Some(ioctl), ..host::table() };
    let config = ArmuLinuxConfig { host: &table, memory_bytes: ARMU_LINUX_MEMORY_BYTES_MIN, host_devices: 1, ..ArmuLinuxConfig::default() };
    let file = program();
    let argv = [c"guest".as_ptr(), std::ptr::null()];
    let envp = [std::ptr::null()];
    let mut run = std::ptr::null_mut();
    let mut outcome = ArmuLinuxOutcome::default();
    let (after_read, after_write);
    unsafe {
        assert_eq!(armu_linux_new(&config, &mut run), 0);
        embedder.run.set(run);
        assert_eq!(armu_linux_exec(run, file.as_ptr(), file.len(), argv.as_ptr(), envp.as_ptr()), 0);
        assert_eq!(armu_linux_step(run, 0, &mut outcome), 0);
        assert_eq!(outcome.kind, ARMU_LINUX_EXIT);
        let mut byte = 0u8;
        after_read = armu_linux_ioctl_read(run, 0x20000, &mut byte as *mut u8 as *mut c_void, 1);
        after_write = armu_linux_ioctl_write(run, 0x20000, &byte as *const u8 as *const c_void, 1);
        armu_linux_free(run);
    }
    assert_eq!((outcome.code, embedder.written.get(), embedder.read_status.get()), (0, 0, 0));
    assert_eq!(embedder.read_back.get(), WINSIZE);
    assert_eq!((after_read, after_write), (EIO, EIO));
}
