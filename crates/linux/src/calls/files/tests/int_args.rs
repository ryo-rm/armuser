use crate::syscall::calls::{files, ipc, memory, signals};
use crate::table::{self, Class};
use armuser_linux_logic::args::Args;

// Register indices from the Linux syscall signatures, including 32-bit typedefs.
// The recorded AArch64 calls distinguish the raw ABI from the library prototypes:
// readlinkat takes an int, mprotect and mremap check the whole flags register,
// and vector counts reach the kernel's vector import as unsigned ints.
type Words = (&'static str, &'static [usize]);

const MEMORY: &[Words] = &[
    ("madvise", &[2]),
    ("mincore", &[]),
    ("brk", &[]),
    ("munmap", &[]),
    ("mremap", &[]),
    ("mmap", &[4]),
    ("mprotect", &[]),
    ("msync", &[2]),
    ("mlock", &[]),
    ("munlock", &[]),
    ("mlock2", &[2]),
    ("mlockall", &[0]),
    ("munlockall", &[]),
    ("process_vm_readv", &[0, 2]),
    ("process_vm_writev", &[0, 2]),
    ("pkey_mprotect", &[3]),
];

const SIGNALS: &[Words] = &[
    ("rt_sigreturn", &[]),
    ("kill", &[0, 1]),
    ("tkill", &[0, 1]),
    ("tgkill", &[0, 1, 2]),
    ("sigaltstack", &[]),
    ("rt_sigaction", &[0]),
    ("rt_sigprocmask", &[0]),
    ("rt_sigpending", &[]),
    ("signalfd4", &[0, 3]),
    ("rt_sigsuspend", &[]),
    ("rt_sigtimedwait", &[]),
    ("rt_sigqueueinfo", &[0, 1]),
    ("rt_tgsigqueueinfo", &[0, 1, 2]),
];

const IPC: &[Words] = &[
    ("mq_open", &[1, 2]),
    ("mq_unlink", &[]),
    ("mq_timedsend", &[0, 3]),
    ("mq_timedreceive", &[0]),
    ("mq_notify", &[0]),
    ("mq_getsetattr", &[0]),
    ("setxattr", &[4]),
    ("lsetxattr", &[4]),
    ("fsetxattr", &[0, 4]),
    ("removexattr", &[]),
    ("lremovexattr", &[]),
    ("fremovexattr", &[0]),
    ("msgget", &[0, 1]),
    ("msgctl", &[0, 1]),
    ("msgrcv", &[0, 4]),
    ("msgsnd", &[0, 3]),
    ("semget", &[0, 1, 2]),
    ("semctl", &[0, 1, 2]),
    ("semtimedop", &[0, 2]),
    ("semop", &[0, 2]),
    ("shmget", &[0, 2]),
    ("shmctl", &[0, 1]),
    ("shmat", &[0, 2]),
    ("shmdt", &[]),
];

const FILES: &[Words] = &[
    ("getcwd", &[]),
    ("dup", &[0]),
    ("dup3", &[0, 1, 2]),
    ("fcntl", &[0, 1]),
    ("ioctl", &[0, 1]),
    ("chdir", &[]),
    ("fchdir", &[0]),
    ("openat", &[0, 2, 3]),
    ("close", &[0]),
    ("getdents64", &[0, 2]),
    ("lseek", &[0, 2]),
    ("read", &[0]),
    ("write", &[0]),
    ("pread64", &[0]),
    ("pwrite64", &[0]),
    ("preadv", &[0, 2]),
    ("pwritev", &[0, 2]),
    ("preadv2", &[0, 2, 5]),
    ("pwritev2", &[0, 2, 5]),
    ("readv", &[0, 2]),
    ("writev", &[0, 2]),
    ("copy_file_range", &[0, 2, 5]),
    ("sendfile", &[0, 1]),
    ("newfstatat", &[0, 3]),
    ("fstat", &[0]),
    ("statx", &[0, 2, 3]),
    ("pipe2", &[1]),
    ("sync", &[]),
    ("syncfs", &[0]),
    ("close_range", &[0, 1, 2]),
    ("fadvise64", &[0, 3]),
    ("fsync", &[0]),
    ("fdatasync", &[0]),
    ("statfs", &[]),
    ("fstatfs", &[0]),
    ("listxattr", &[]),
    ("llistxattr", &[]),
    ("flistxattr", &[0]),
    ("getxattr", &[]),
    ("lgetxattr", &[]),
    ("fgetxattr", &[0]),
    ("mkdirat", &[0, 2]),
    ("unlinkat", &[0, 2]),
    ("renameat", &[0, 2]),
    ("renameat2", &[0, 2, 4]),
    ("utimensat", &[0, 3]),
    ("readlinkat", &[0, 3]),
    ("fchmod", &[0, 1]),
    ("fchmodat", &[0, 2]),
    ("fchown", &[0, 1, 2]),
    ("fchownat", &[0, 2, 3, 4]),
    ("symlinkat", &[1]),
    ("linkat", &[0, 2, 4]),
    ("truncate", &[]),
    ("ftruncate", &[0]),
    ("faccessat", &[0, 2]),
    ("faccessat2", &[0, 2, 3]),
    ("umask", &[0]),
    ("fallocate", &[0, 1]),
    ("sync_file_range", &[0, 3]),
    ("readahead", &[0]),
    ("openat2", &[0]),
    ("mknodat", &[0, 2, 3]),
    ("splice", &[0, 2, 5]),
    ("tee", &[0, 1, 3]),
    ("vmsplice", &[0, 2, 3]),
];

const HANDLES: &[Words] =
    &[("pidfd_open", &[0, 1]), ("pidfd_getfd", &[0, 1, 2]), ("pidfd_send_signal", &[0, 1, 3]), ("memfd_create", &[1]), ("flock", &[0, 1])];

fn run(name: &str, args: Args) -> (i64, bool) {
    super::process(|p| {
        assert_eq!(p.test_call(279, [crate::GUEST_LO, 0, 0, 0, 0, 0]), 0);
        let call = table::call(name).unwrap();
        (call.run.invoke(p, args), p.stopped.is_some())
    })
}

#[test]
fn upper_word_of_each_integer_argument_is_ignored() {
    for (rows, signatures) in [(files::ROWS, FILES), (memory::ROWS, MEMORY), (signals::ROWS, SIGNALS), (ipc::ROWS, IPC)] {
        let done = rows.iter().filter(|r| r.class == Class::Done);
        assert_eq!(done.clone().count(), signatures.len());
        for row in done {
            assert!(signatures.iter().any(|&(name, _)| name == row.name), "{}", row.name);
        }
    }
    for &(name, words) in FILES.iter().chain(HANDLES).chain(MEMORY).chain(SIGNALS).chain(IPC) {
        if words.is_empty() {
            continue;
        }
        let args = match name {
            "rt_sigaction" => [10, 0, 0, 8, 0, 0],
            "rt_sigprocmask" => [2, crate::GUEST_LO, 0, 8, 0, 0],
            "signalfd4" => [u64::MAX, crate::GUEST_LO, 8, 0, 0, 0],
            "dup3" => [0, 1, 0, 0, 0, 0],
            "fallocate" => [0, 0, 0, 1, 0, 0],
            "semop" | "semtimedop" => [0, 0, 1, 0, 0, 0],
            "mmap" => [0, 4096, 1, 2, 0, 0],
            _ => [0; 6],
        };
        let expected = run(name, args);
        for &word in words {
            let mut high = args;
            high[word] ^= 0xa5a5_a5a5_0000_0000;
            assert_eq!(run(name, high), expected, "{name} x{word}");
        }
    }
}

#[cfg(feature = "aarch32")]
#[test]
fn eabi_words_and_paired_offsets_survive_request_parsing() {
    use crate::a32::calls::decode;
    use armuser_linux_logic::descriptors::control::Seek;
    use armuser_linux_logic::descriptors::paths::ReadLink;
    use armuser_linux_logic::errno::Errno;

    let mut regs = [0; 16];
    regs[0] = (-100i32).cast_unsigned();
    regs[3] = i32::MAX.cast_unsigned();
    let q = ReadLink::parse(decode(332, &regs).args).unwrap();
    assert_eq!((q.at.dir, q.dst.len), (-100, 0x7fff_ffff));
    regs[3] = 0x8000_0000;
    assert!(matches!(ReadLink::parse(decode(332, &regs).args), Err(Errno::EINVAL)));

    regs[..5].copy_from_slice(&[3, 1, 7, 0, 2]);
    let q = Seek::parse(decode(140, &regs).args).unwrap();
    assert_eq!((q.fd.get(), q.offset, q.whence), (3, 0x1_0000_0007, 2));
}
