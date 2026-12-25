//! Shared memory (`include/armuser/linux.h`, "Shared memory" and "Shared files"): pages that lie outside the images of the processes, on the page maps of two
//! engines at once and freed with the last mapping. The `rust-proofs` job of `.github/workflows/ci.yml` runs this test under Miri, which checks
//! that the pointers to those pages stay valid while a page map names them; the C++ unit tests check what the guest sees.
use armuser_linux::{
    armu_linux_exec, armu_linux_free, armu_linux_new, armu_linux_step, ArmuLinuxConfig, ArmuLinuxOutcome, ARMU_LINUX_EXIT,
    ARMU_LINUX_MEMORY_BYTES_MIN,
};

#[path = "support/host.rs"]
mod host;
use armuser_linux::host::{ArmuHost, ArmuHostStat, ArmuHostStatfs};
use std::ffi::c_void;

// A static program of one segment at 0x20000. It maps two shared pages, stores 1 and forks. The child adds 1, stores the sum in both pages and
// writes a byte of them to standard output. The parent waits, reads both pages, unmaps them and exits with first + 16 * second.
fn program() -> Vec<u8> {
    let code = [
        0xd2800000u32, // mov x0, #0
        0xd2840001u32, // mov x1, #8192
        0xd2800062u32, // mov x2, #3: PROT_READ | PROT_WRITE
        0xd2800423u32, // mov x3, #0x21: MAP_SHARED | MAP_ANONYMOUS
        0x92800004u32, // mov x4, #-1
        0xd2800005u32, // mov x5, #0
        0xd2801bc8u32, // mov x8, #222: mmap
        0xd4000001u32, // svc #0
        0xaa0003f3u32, // mov x19, x0
        0x91400674u32, // add x20, x19, #4096
        0x52800021u32, // mov w1, #1
        0x39000261u32, // strb w1, [x19]
        0xd2800220u32, // mov x0, #17: SIGCHLD
        0xd2800001u32, // mov x1, #0
        0xd2800002u32, // mov x2, #0
        0xd2800003u32, // mov x3, #0
        0xd2800004u32, // mov x4, #0
        0xd2801b88u32, // mov x8, #220: clone
        0xd4000001u32, // svc #0
        0xb50001a0u32, // cbnz x0, the parent
        0x39400261u32, // ldrb w1, [x19]
        0x11000421u32, // add w1, w1, #1
        0x39000261u32, // strb w1, [x19]
        0x39000281u32, // strb w1, [x20]: a page the parent has not touched
        0xd2800020u32, // mov x0, #1
        0xaa1303e1u32, // mov x1, x19
        0xd2800022u32, // mov x2, #1
        0xd2800808u32, // mov x8, #64: write
        0xd4000001u32, // svc #0
        0xd2800000u32, // mov x0, #0
        0xd2800bc8u32, // mov x8, #94: exit_group
        0xd4000001u32, // svc #0
        0x92800000u32, // the parent: mov x0, #-1
        0xd2800001u32, // mov x1, #0
        0xd2800002u32, // mov x2, #0
        0xd2800003u32, // mov x3, #0
        0xd2802088u32, // mov x8, #260: wait4
        0xd4000001u32, // svc #0
        0x39400260u32, // ldrb w0, [x19]
        0x39400281u32, // ldrb w1, [x20]
        0x0b011015u32, // add w21, w0, w1, lsl #4
        0xaa1303e0u32, // mov x0, x19
        0xd2840001u32, // mov x1, #8192
        0xd2801ae8u32, // mov x8, #215: munmap
        0xd4000001u32, // svc #0
        0xaa1503e0u32, // mov x0, x21
        0xd2800bc8u32, // mov x8, #94: exit_group
        0xd4000001u32, // svc #0
    ];
    elf(&code, &[])
}

// A static program of one segment at 0x20000 whose bytes are code and then data.
fn elf(code: &[u32], data: &[u8]) -> Vec<u8> {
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
    put(96, (120 + 4 * code.len() + data.len()) as u64, 8);
    put(104, 0x1000, 8);
    put(112, 0x1000, 8);
    for word in code {
        file.extend_from_slice(&word.to_le_bytes());
    }
    file.extend_from_slice(data);
    file
}

// The one file of a run, "f": its bytes and the position of its one descriptor.
struct File {
    bytes: Vec<u8>,
    at: usize,
}
unsafe extern "C" fn open(_: *mut c_void, _: *const u8, _: usize, _: u32, _: u32) -> i32 {
    3
}
unsafe extern "C" fn fstat(_: *mut c_void, fd: i32, out: *mut ArmuHostStat) -> i32 {
    *out = ArmuHostStat { ino: fd as u64, size: 4, mode: 0o100644, nlink: 1, file_identity: u64::MAX, ..ArmuHostStat::default() };
    0
}
unsafe extern "C" fn seek(user: *mut c_void, _: i32, offset: i64, whence: i32) -> i64 {
    let file = &mut *(user as *mut File);
    let from = [0, file.at as i64, file.bytes.len() as i64][whence as usize];
    file.at = (from + offset) as usize;
    file.at as i64
}
unsafe extern "C" fn read(user: *mut c_void, fd: i32, out: *mut c_void, n: usize) -> i32 {
    if fd != 3 {
        return 0;
    }
    let file = &mut *(user as *mut File);
    let n = n.min(file.bytes.len().saturating_sub(file.at));
    core::ptr::copy_nonoverlapping(file.bytes.as_ptr().add(file.at), out as *mut u8, n);
    file.at += n;
    n as i32
}
unsafe extern "C" fn write(user: *mut c_void, _: i32, data: *const c_void, n: usize) -> i32 {
    let file = &mut *(user as *mut File);
    let end = file.at + n;
    file.bytes.resize(file.bytes.len().max(end), 0);
    core::ptr::copy_nonoverlapping(data as *const u8, file.bytes.as_mut_ptr().add(file.at), n);
    file.at = end;
    n as i32
}

// The program opens "f" and maps it shared, stores A and forks. The child stores B after it; the parent waits and exits, which writes both.
#[test]
fn a_child_and_its_parent_store_to_the_same_page_of_a_file() {
    let code = [
        0x92800c60u32, // mov x0, #-100: AT_FDCWD
        0x10000441u32, // adr x1, the name
        0xd2800042u32, // mov x2, #2: O_RDWR
        0xd2800003u32, // mov x3, #0
        0xd2800708u32, // mov x8, #56: openat
        0xd4000001u32, // svc #0
        0xaa0003e4u32, // mov x4, x0
        0xd2800000u32, // mov x0, #0
        0xd2820001u32, // mov x1, #4096
        0xd2800062u32, // mov x2, #3: PROT_READ | PROT_WRITE
        0xd2800023u32, // mov x3, #1: MAP_SHARED
        0xd2800005u32, // mov x5, #0
        0xd2801bc8u32, // mov x8, #222: mmap
        0xd4000001u32, // svc #0
        0xaa0003f3u32, // mov x19, x0
        0x52800821u32, // mov w1, #'A'
        0x39000261u32, // strb w1, [x19]
        0xd2800220u32, // mov x0, #17: SIGCHLD
        0xd2800001u32, // mov x1, #0
        0xd2801b88u32, // mov x8, #220: clone
        0xd4000001u32, // svc #0
        0xb50000a0u32, // cbnz x0, the parent
        0x52800841u32, // mov w1, #'B'
        0x39000661u32, // strb w1, [x19, #1]
        0xd2800bc8u32, // mov x8, #94: exit_group
        0xd4000001u32, // svc #0
        0x92800000u32, // the parent: mov x0, #-1
        0xd2800001u32, // mov x1, #0
        0xd2800002u32, // mov x2, #0
        0xd2800003u32, // mov x3, #0
        0xd2802088u32, // mov x8, #260: wait4
        0xd4000001u32, // svc #0
        0xd2800000u32, // mov x0, #0
        0xd2800bc8u32, // mov x8, #94: exit_group
        0xd4000001u32, // svc #0
    ];
    let mut file = File { bytes: b"....".to_vec(), at: 0 };
    let table = ArmuHost {
        user: std::ptr::addr_of_mut!(file).cast(),
        open: Some(open),
        fstat: Some(fstat),
        seek: Some(seek),
        read: Some(read),
        write: Some(write),
        ..host::table()
    };
    let outcome = run(&table, &elf(&code, b"f\0"));
    assert_eq!((outcome.kind, outcome.code), (ARMU_LINUX_EXIT, 0));
    assert_eq!(file.bytes, b"AB..");
}

fn run(table: &ArmuHost, file: &[u8]) -> ArmuLinuxOutcome {
    let config = ArmuLinuxConfig { host: table, memory_bytes: ARMU_LINUX_MEMORY_BYTES_MIN, ..ArmuLinuxConfig::default() };
    let argv = [c"guest".as_ptr(), std::ptr::null()];
    let envp = [std::ptr::null()];
    let mut run = std::ptr::null_mut();
    let mut outcome = ArmuLinuxOutcome::default();
    unsafe {
        assert_eq!(armu_linux_new(&config, &mut run), 0);
        assert_eq!(armu_linux_exec(run, file.as_ptr(), file.len(), argv.as_ptr(), envp.as_ptr()), 0);
        assert_eq!(armu_linux_step(run, 0, &mut outcome), 0);
        armu_linux_free(run);
    }
    outcome
}

#[test]
fn a_child_and_its_parent_reach_the_same_shared_pages() {
    let outcome = run(&host::table(), &program());
    assert_eq!((outcome.kind, outcome.code), (ARMU_LINUX_EXIT, 2 + 16 * 2));
}

#[derive(Clone, Copy)]
enum Arg {
    N(u32),
    Reg(u32),
}
fn syscall(code: &mut Vec<u32>, nr: u32, args: &[Arg], keep: u32) {
    for (at, arg) in args.iter().enumerate() {
        code.push(match *arg {
            Arg::N(n) => 0xd2800000 | n << 5 | at as u32, // movz x(at), #n
            Arg::Reg(r) => 0xaa0003e0 | r << 16 | at as u32,
        });
    }
    code.push(0xd2800008 | nr << 5); // movz x8, #nr
    code.push(0xd4000001); // svc #0
    code.push(0xaa0003e0 | keep); // mov x(keep), x0
}

#[test]
fn views_of_a_memory_file_and_of_a_segment_share_their_pages() {
    use Arg::{Reg, N};
    const FTRUNCATE: u32 = 46;
    const PWRITE64: u32 = 68;
    const EXIT_GROUP: u32 = 94;
    const SHMGET: u32 = 194;
    const SHMCTL: u32 = 195;
    const SHMAT: u32 = 196;
    const MMAP: u32 = 222;
    const MEMFD_CREATE: u32 = 279;
    const IPC_PRIVATE: u32 = 0;
    const IPC_RMID: u32 = 0;
    let mut code = Vec::new();
    let c = &mut code;
    let name = 30;
    c.push(0xd2a00040 | name); // movz x(name), #2, lsl #16: the header of the image, a string
    syscall(c, MEMFD_CREATE, &[Reg(name), N(0)], 19);
    syscall(c, FTRUNCATE, &[Reg(19), N(8192)], 9);
    syscall(c, MMAP, &[N(0), N(8192), N(3), N(1), Reg(19), N(0)], 20);
    syscall(c, MMAP, &[N(0), N(8192), N(3), N(1), Reg(19), N(0)], 21);
    c.extend([0x52800821, 0x39000000 | 20 << 5 | 1, 0x39000000 | 1 << 10 | 20 << 5 | 1]); // w1 = 'A'; strb to bytes 0 and 1
    syscall(c, PWRITE64, &[Reg(19), Reg(21), N(1), N(4096)], 9);
    syscall(c, FTRUNCATE, &[Reg(19), N(100)], 9);
    syscall(c, FTRUNCATE, &[Reg(19), N(8192)], 9);
    c.push(0x39400000 | 1 << 10 | 21 << 5 | 25); // ldrb w25, [x21, #1]
    syscall(c, SHMGET, &[N(IPC_PRIVATE), N(4096), N(0o1600)], 22);
    syscall(c, SHMAT, &[Reg(22), N(0), N(0)], 23);
    syscall(c, SHMAT, &[Reg(22), N(0), N(0)], 24);
    syscall(c, SHMCTL, &[Reg(22), N(IPC_RMID), N(0)], 9);
    c.extend([0x52800841, 0x39000000 | 23 << 5 | 1]); // w1 = 'B'; strb
    c.push(0x39400000 | 24 << 5 | 26); // ldrb w26, [x24]
    c.push(0x0b1a0339); // add w25, w25, w26
    syscall(c, EXIT_GROUP, &[Reg(25)], 9);
    let outcome = run(&host::table(), &elf(&code, &[]));
    assert_eq!((outcome.kind, outcome.code), (ARMU_LINUX_EXIT, i32::from(b'A') + i32::from(b'B')));
}
