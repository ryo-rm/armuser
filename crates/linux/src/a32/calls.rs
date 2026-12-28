//! From the ARM EABI register convention to a shared Linux operation.
use crate::{
    entry::Decoded,
    host::*,
    syscall::{err, AT_FDCWD},
    Proc,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Layout {
    Common,
    Dup2,
    Poll,
    Time32,
    Time64,
    Iovec,
    Mremap,
    Stat64,
    Statfs64,
    SignalAction,
    Rlimit,
    Llseek,
    Seek,
    Flock,
    Cacheflush,
    SetTls,
    Id16,
    Unknown,
}

#[derive(Clone, Copy)]
enum Args {
    Words,
    EpollCreate,
    Fork,
    Vfork,
    Munmap,
    Open,
    Unlink,
    Access,
    Llseek,
    AlignedOffset,
    VectorOffset,
    Length,
    ReadAhead,
    Advice,
    Allocate,
    Mmap2,
    Stat,
    Lstat,
    Statfs,
    Fcntl64,
    Cwd,
    Link,
    Rename,
    Symlink,
    Rmdir,
    ChownPath,
    LchownPath,
    ChownPath16,
    LchownPath16,
    Id0,
    Id01,
    Id12,
    Id012,
    Utimes,
}
struct Row {
    nr: u32,
    operation: &'static str,
    // One character per register: signed int, unsigned word (including size_t), or pointer.
    widths: &'static [u8],
    args: Args,
    layout: Layout,
}
macro_rules! row {
    ($nr:literal, $op:literal, $widths:literal, $args:ident, $layout:ident) => {
        Row { nr: $nr, operation: $op, widths: $widths, args: Args::$args, layout: Layout::$layout }
    };
}
const CALLS: &[Row] = &[
    row!(1, "exit", b"i", Words, Common),
    row!(2, "clone", b"", Fork, Common),
    row!(3, "read", b"upu", Words, Common),
    row!(4, "write", b"upu", Words, Common),
    row!(5, "openat", b"piu", Open, Common),
    row!(6, "close", b"u", Words, Common),
    row!(9, "linkat", b"pp", Link, Common),
    row!(10, "unlinkat", b"p", Unlink, Common),
    row!(11, "execve", b"ppp", Words, Common),
    row!(12, "chdir", b"p", Words, Common),
    row!(14, "mknodat", b"pu", Cwd, Common),
    row!(15, "fchmodat", b"pu", Cwd, Common),
    row!(16, "fchownat", b"puu", LchownPath16, Common),
    row!(19, "lseek", b"uiu", Words, Seek),
    row!(20, "getpid", b"", Words, Common),
    row!(23, "setuid", b"u", Id0, Common),
    row!(24, "getuid", b"", Words, Id16),
    row!(33, "faccessat", b"pi", Access, Common),
    row!(36, "sync", b"", Words, Common),
    row!(37, "kill", b"ii", Words, Common),
    row!(38, "renameat", b"pp", Rename, Common),
    row!(39, "mkdirat", b"pu", Cwd, Common),
    row!(40, "unlinkat", b"p", Rmdir, Common),
    row!(41, "dup", b"u", Words, Common),
    row!(42, "pipe2", b"p", Words, Common),
    row!(43, "times", b"p", Words, Common),
    row!(45, "brk", b"p", Words, Common),
    row!(46, "setgid", b"u", Id0, Common),
    row!(47, "getgid", b"", Words, Id16),
    row!(49, "geteuid", b"", Words, Id16),
    row!(50, "getegid", b"", Words, Id16),
    row!(54, "ioctl", b"uup", Words, Common),
    row!(55, "fcntl", b"uuu", Words, Flock),
    row!(57, "setpgid", b"ii", Words, Common),
    row!(60, "umask", b"u", Words, Common),
    row!(63, "dup3", b"uu", Words, Dup2),
    row!(64, "getppid", b"", Words, Common),
    row!(65, "getpgid", b"", Words, Common),
    row!(66, "setsid", b"", Words, Common),
    row!(70, "setreuid", b"uu", Id01, Common),
    row!(71, "setregid", b"uu", Id01, Common),
    row!(75, "setrlimit", b"up", Words, Rlimit),
    row!(77, "getrusage", b"ip", Words, Common),
    row!(78, "gettimeofday", b"pp", Words, Time32),
    row!(83, "symlinkat", b"pp", Symlink, Common),
    row!(85, "readlinkat", b"ppi", Cwd, Common),
    row!(91, "munmap", b"pu", Munmap, Common),
    row!(92, "truncate", b"pi", Words, Common),
    row!(93, "ftruncate", b"ui", Words, Common),
    row!(94, "fchmod", b"uu", Words, Common),
    row!(95, "fchown", b"uuu", Id12, Common),
    row!(96, "getpriority", b"ii", Words, Common),
    row!(97, "setpriority", b"iii", Words, Common),
    row!(99, "statfs", b"pp", Words, Statfs64),
    row!(100, "fstatfs", b"up", Words, Statfs64),
    row!(104, "setitimer", b"ipp", Words, Time32),
    row!(105, "getitimer", b"ip", Words, Time32),
    row!(114, "wait4", b"ipip", Words, Common),
    row!(116, "sysinfo", b"p", Words, Common),
    row!(118, "fsync", b"u", Words, Common),
    row!(119, "rt_sigreturn", b"", Words, Common),
    row!(120, "clone", b"upppp", Words, Common),
    row!(122, "uname", b"p", Words, Common),
    row!(125, "mprotect", b"puu", Words, Common),
    row!(132, "getpgid", b"i", Words, Common),
    row!(133, "fchdir", b"u", Words, Common),
    row!(136, "personality", b"u", Words, Common),
    row!(138, "setfsuid", b"u", Id0, Common),
    row!(139, "setfsgid", b"u", Id0, Common),
    row!(140, "lseek", b"uuupu", Llseek, Llseek),
    row!(141, "getdents64", b"upu", Words, Common),
    row!(142, "pselect6", b"ipppp", Words, Time32),
    row!(143, "flock", b"ui", Words, Common),
    row!(144, "msync", b"puu", Words, Common),
    row!(145, "readv", b"upu", Words, Iovec),
    row!(146, "writev", b"upu", Words, Iovec),
    row!(147, "getsid", b"i", Words, Common),
    row!(148, "fdatasync", b"u", Words, Common),
    row!(150, "mlock", b"pu", Words, Common),
    row!(151, "munlock", b"pu", Words, Common),
    row!(152, "mlockall", b"i", Words, Common),
    row!(153, "munlockall", b"", Words, Common),
    row!(154, "sched_setparam", b"ip", Words, Common),
    row!(155, "sched_getparam", b"ip", Words, Common),
    row!(156, "sched_setscheduler", b"iip", Words, Common),
    row!(157, "sched_getscheduler", b"i", Words, Common),
    row!(158, "sched_yield", b"", Words, Common),
    row!(159, "sched_get_priority_max", b"i", Words, Common),
    row!(160, "sched_get_priority_min", b"i", Words, Common),
    row!(161, "sched_rr_get_interval", b"ip", Words, Time32),
    row!(162, "nanosleep", b"pp", Words, Time32),
    row!(163, "mremap", b"puuup", Words, Mremap),
    row!(164, "setresuid", b"uuu", Id012, Common),
    row!(168, "ppoll", b"pui", Words, Poll),
    row!(170, "setresgid", b"uuu", Id012, Common),
    row!(172, "prctl", b"iuuuu", Words, Common),
    row!(173, "rt_sigreturn", b"", Words, Common),
    row!(174, "rt_sigaction", b"ippu", Words, SignalAction),
    row!(175, "rt_sigprocmask", b"ippu", Words, Common),
    row!(176, "rt_sigpending", b"pu", Words, Common),
    row!(177, "rt_sigtimedwait", b"pppu", Words, Time32),
    row!(178, "rt_sigqueueinfo", b"iip", Words, Common),
    row!(179, "rt_sigsuspend", b"pu", Words, Common),
    row!(180, "pread64", b"upuuuu", AlignedOffset, Common),
    row!(181, "pwrite64", b"upuuuu", AlignedOffset, Common),
    row!(182, "fchownat", b"puu", ChownPath16, Common),
    row!(183, "getcwd", b"pu", Words, Common),
    row!(184, "capget", b"pp", Words, Common),
    row!(185, "capset", b"pp", Words, Common),
    row!(186, "sigaltstack", b"pp", Words, Common),
    row!(190, "clone", b"", Vfork, Common),
    row!(191, "getrlimit", b"up", Words, Rlimit),
    row!(192, "mmap", b"puuuiu", Mmap2, Common),
    row!(193, "truncate", b"puuu", Length, Common),
    row!(194, "ftruncate", b"uuuu", Length, Common),
    row!(195, "newfstatat", b"pp", Stat, Stat64),
    row!(196, "newfstatat", b"pp", Lstat, Stat64),
    row!(197, "fstat", b"up", Words, Stat64),
    row!(198, "fchownat", b"puu", LchownPath, Common),
    row!(199, "getuid", b"", Words, Common),
    row!(200, "getgid", b"", Words, Common),
    row!(201, "geteuid", b"", Words, Common),
    row!(202, "getegid", b"", Words, Common),
    row!(203, "setreuid", b"uu", Words, Common),
    row!(204, "setregid", b"uu", Words, Common),
    row!(205, "getgroups", b"ip", Words, Common),
    row!(206, "setgroups", b"ip", Words, Common),
    row!(207, "fchown", b"uuu", Words, Common),
    row!(208, "setresuid", b"uuu", Words, Common),
    row!(209, "getresuid", b"ppp", Words, Common),
    row!(210, "setresgid", b"uuu", Words, Common),
    row!(211, "getresgid", b"ppp", Words, Common),
    row!(212, "fchownat", b"puu", ChownPath, Common),
    row!(213, "setuid", b"u", Words, Common),
    row!(214, "setgid", b"u", Words, Common),
    row!(215, "setfsuid", b"u", Words, Common),
    row!(216, "setfsgid", b"u", Words, Common),
    row!(217, "getdents64", b"upu", Words, Common),
    row!(219, "mincore", b"puu", Words, Common),
    row!(220, "madvise", b"pui", Words, Common),
    row!(221, "fcntl", b"uuu", Fcntl64, Common),
    row!(224, "gettid", b"", Words, Common),
    row!(225, "readahead", b"uuuuu", ReadAhead, Common),
    row!(226, "setxattr", b"pppuu", Words, Common),
    row!(227, "lsetxattr", b"pppuu", Words, Common),
    row!(228, "fsetxattr", b"uppuu", Words, Common),
    row!(229, "getxattr", b"pppu", Words, Common),
    row!(230, "lgetxattr", b"pppu", Words, Common),
    row!(231, "fgetxattr", b"uppu", Words, Common),
    row!(232, "listxattr", b"ppu", Words, Common),
    row!(233, "llistxattr", b"ppu", Words, Common),
    row!(234, "flistxattr", b"upu", Words, Common),
    row!(235, "removexattr", b"pp", Words, Common),
    row!(236, "lremovexattr", b"pp", Words, Common),
    row!(237, "fremovexattr", b"up", Words, Common),
    row!(238, "tkill", b"ii", Words, Common),
    row!(239, "sendfile", b"uupu", Words, Common),
    row!(240, "futex", b"piuppu", Words, Time32),
    row!(241, "sched_setaffinity", b"iup", Words, Common),
    row!(242, "sched_getaffinity", b"iup", Words, Common),
    row!(248, "exit_group", b"i", Words, Common),
    row!(250, "epoll_create1", b"i", EpollCreate, Common),
    row!(251, "epoll_ctl", b"uiup", Words, Common),
    row!(252, "epoll_pwait", b"upii", Words, Common),
    row!(256, "set_tid_address", b"p", Words, Common),
    row!(257, "timer_create", b"ipp", Words, Common),
    row!(258, "timer_settime", b"iipp", Words, Time32),
    row!(259, "timer_gettime", b"ip", Words, Time32),
    row!(260, "timer_getoverrun", b"i", Words, Common),
    row!(261, "timer_delete", b"i", Words, Common),
    row!(263, "clock_gettime", b"ip", Words, Time32),
    row!(264, "clock_getres", b"ip", Words, Time32),
    row!(265, "clock_nanosleep", b"iipp", Words, Time32),
    row!(266, "statfs", b"pup", Statfs, Statfs64),
    row!(267, "fstatfs", b"uup", Statfs, Statfs64),
    row!(268, "tgkill", b"iii", Words, Common),
    row!(269, "utimensat", b"pp", Utimes, Time32),
    row!(270, "fadvise64", b"uuuuuu", Advice, Common),
    row!(274, "mq_open", b"piup", Words, Common),
    row!(275, "mq_unlink", b"p", Words, Common),
    row!(276, "mq_timedsend", b"ipuup", Words, Time32),
    row!(277, "mq_timedreceive", b"ipupp", Words, Time32),
    row!(278, "mq_notify", b"ip", Words, Common),
    row!(279, "mq_getsetattr", b"ipp", Words, Common),
    row!(280, "waitid", b"iupip", Words, Common),
    row!(281, "socket", b"iii", Words, Common),
    row!(282, "bind", b"upi", Words, Common),
    row!(283, "connect", b"upi", Words, Common),
    row!(284, "listen", b"ui", Words, Common),
    row!(285, "accept", b"upp", Words, Common),
    row!(286, "getsockname", b"upp", Words, Common),
    row!(287, "getpeername", b"upp", Words, Common),
    row!(288, "socketpair", b"iiip", Words, Common),
    row!(289, "sendto", b"upuu", Words, Common),
    row!(290, "sendto", b"upuupu", Words, Common),
    row!(291, "recvfrom", b"upuu", Words, Common),
    row!(292, "recvfrom", b"upuupp", Words, Common),
    row!(293, "shutdown", b"ui", Words, Common),
    row!(294, "setsockopt", b"uiipu", Words, Common),
    row!(295, "getsockopt", b"uiipp", Words, Common),
    row!(296, "sendmsg", b"upu", Words, Common),
    row!(297, "recvmsg", b"upu", Words, Common),
    row!(298, "semop", b"ipu", Words, Common),
    row!(299, "semget", b"iii", Words, Common),
    row!(300, "semctl", b"iiiu", Words, Common),
    row!(301, "msgsnd", b"ipui", Words, Common),
    row!(302, "msgrcv", b"ipuii", Words, Common),
    row!(303, "msgget", b"ii", Words, Common),
    row!(304, "msgctl", b"iip", Words, Common),
    row!(305, "shmat", b"ipi", Words, Common),
    row!(306, "shmdt", b"p", Words, Common),
    row!(307, "shmget", b"iui", Words, Common),
    row!(308, "shmctl", b"iip", Words, Common),
    row!(312, "semtimedop", b"ipup", Words, Time32),
    row!(314, "ioprio_set", b"iii", Words, Common),
    row!(315, "ioprio_get", b"ii", Words, Common),
    row!(322, "openat", b"ipiu", Words, Common),
    row!(323, "mkdirat", b"ipu", Words, Common),
    row!(324, "mknodat", b"ipu", Words, Common),
    row!(325, "fchownat", b"ipuui", Words, Common),
    row!(327, "newfstatat", b"ippi", Words, Stat64),
    row!(328, "unlinkat", b"ipi", Words, Common),
    row!(329, "renameat", b"ipip", Words, Common),
    row!(330, "linkat", b"ipipi", Words, Common),
    row!(331, "symlinkat", b"pip", Words, Common),
    row!(332, "readlinkat", b"ippi", Words, Common),
    row!(333, "fchmodat", b"ipu", Words, Common),
    row!(334, "faccessat", b"ipi", Words, Common),
    row!(335, "pselect6", b"ippppp", Words, Time32),
    row!(336, "ppoll", b"puppu", Words, Time32),
    row!(338, "set_robust_list", b"pu", Words, Common),
    row!(339, "get_robust_list", b"ipp", Words, Common),
    row!(340, "splice", b"upupuu", Words, Common),
    row!(341, "sync_file_range", b"uuuuuu", Advice, Common),
    row!(342, "tee", b"uuuu", Words, Common),
    row!(343, "vmsplice", b"upuu", Words, Iovec),
    row!(345, "getcpu", b"ppp", Words, Common),
    row!(346, "epoll_pwait", b"upiipu", Words, Common),
    row!(348, "utimensat", b"ippi", Words, Time32),
    row!(349, "signalfd4", b"ipu", Words, Common),
    row!(350, "timerfd_create", b"iu", Words, Common),
    row!(351, "eventfd2", b"u", Words, Common),
    row!(352, "fallocate", b"uuuuuu", Allocate, Common),
    row!(353, "timerfd_settime", b"uupp", Words, Time32),
    row!(354, "timerfd_gettime", b"up", Words, Time32),
    row!(355, "signalfd4", b"ipuu", Words, Common),
    row!(356, "eventfd2", b"uu", Words, Common),
    row!(357, "epoll_create1", b"u", Words, Common),
    row!(358, "dup3", b"uuu", Words, Common),
    row!(359, "pipe2", b"pu", Words, Common),
    row!(361, "preadv", b"upuuu", VectorOffset, Iovec),
    row!(362, "pwritev", b"upuuu", VectorOffset, Iovec),
    row!(363, "rt_tgsigqueueinfo", b"iiip", Words, Common),
    row!(365, "recvmmsg", b"upuup", Words, Time32),
    row!(366, "accept4", b"uppi", Words, Common),
    row!(369, "prlimit64", b"iupp", Words, Common),
    row!(373, "syncfs", b"u", Words, Common),
    row!(374, "sendmmsg", b"upuu", Words, Common),
    row!(380, "sched_setattr", b"ipu", Words, Common),
    row!(381, "sched_getattr", b"ipuu", Words, Common),
    row!(382, "renameat2", b"ipipu", Words, Common),
    row!(384, "getrandom", b"puu", Words, Common),
    row!(385, "memfd_create", b"pu", Words, Common),
    row!(387, "execveat", b"ipppi", Words, Common),
    row!(389, "membarrier", b"iui", Words, Common),
    row!(390, "mlock2", b"puu", Words, Common),
    row!(391, "copy_file_range", b"upupuu", Words, Common),
    row!(392, "preadv2", b"upuuuu", VectorOffset, Iovec),
    row!(393, "pwritev2", b"upuuuu", VectorOffset, Iovec),
    row!(397, "statx", b"ipiup", Words, Common),
    row!(398, "rseq", b"puuu", Words, Common),
    row!(403, "clock_gettime", b"ip", Words, Time64),
    row!(406, "clock_getres", b"ip", Words, Time64),
    row!(407, "clock_nanosleep", b"iipp", Words, Time64),
    row!(408, "timer_gettime", b"ip", Words, Time64),
    row!(409, "timer_settime", b"iipp", Words, Time64),
    row!(410, "timerfd_gettime", b"ip", Words, Time64),
    row!(411, "timerfd_settime", b"iipp", Words, Time64),
    row!(412, "utimensat", b"ippi", Words, Time64),
    row!(413, "pselect6", b"ippppp", Words, Time64),
    row!(414, "ppoll", b"puppu", Words, Time64),
    row!(417, "recvmmsg", b"upuup", Words, Time64),
    row!(418, "mq_timedsend", b"ipuup", Words, Time64),
    row!(419, "mq_timedreceive", b"ipupp", Words, Time64),
    row!(420, "semtimedop", b"ipup", Words, Time64),
    row!(421, "rt_sigtimedwait", b"pppu", Words, Time64),
    row!(422, "futex", b"piuppu", Words, Time64),
    row!(423, "sched_rr_get_interval", b"ip", Words, Time64),
    row!(424, "pidfd_send_signal", b"uipu", Words, Common),
    row!(425, "io_uring_setup", b"up", Words, Common),
    row!(434, "pidfd_open", b"iu", Words, Common),
    row!(436, "close_range", b"uuu", Words, Common),
    row!(437, "openat2", b"ippu", Words, Common),
    row!(438, "pidfd_getfd", b"uuu", Words, Common),
    row!(439, "faccessat2", b"ipii", Words, Common),
    row!(441, "epoll_pwait", b"upippu", Words, Time64),
    row!(0xf0002, "cacheflush", b"ppu", Words, Cacheflush),
    row!(0xf0005, "set_tls", b"p", Words, SetTls),
];

// A 16-bit identifier of 0xffff stands for -1, which leaves the field as it is.
fn id16(id: u64) -> u64 {
    match id & 0xffff {
        0xffff => u64::from(u32::MAX),
        id => id,
    }
}

// A getter's identifier that does not fit 16 bits reads as the overflow identifier.
fn id16_result(r: i64) -> i64 {
    if r > 0xffff {
        65534
    } else {
        r
    }
}

/// The source row describes the register codec. A command can select a narrower wire layout.
#[derive(Clone, Copy)]
pub(crate) struct Eabi {
    source: Option<&'static Row>,
    layout: Layout,
}
impl Eabi {
    pub(crate) fn name(self) -> Option<&'static str> {
        self.source.map(|r| r.operation)
    }
}

pub(crate) fn decode(nr: u32, regs: &[u32; 16]) -> Decoded {
    let row = CALLS.binary_search_by_key(&nr, |r| r.nr).ok().map(|i| &CALLS[i]);
    let mut call = Decoded {
        pc: 0,
        len: 4,
        thumb: false,
        it: 0,
        post_it: 0,
        original: u64::from(nr),
        row: None,
        args: [0; 6],
        arm: Some(Eabi { source: row, layout: Layout::Unknown }),
        error: None,
    };
    let Some(row) = row else { return call };
    let mut layout = row.layout;
    call.row = crate::table::call(row.operation);
    let a = &mut call.args;
    for (i, width) in row.widths.iter().enumerate() {
        a[i] = if *width == b'i' { regs[i] as i32 as i64 as u64 } else { u64::from(regs[i]) };
    }
    let cwd = AT_FDCWD as i64 as u64;
    match row.args {
        Args::Words => {}
        Args::EpollCreate => {
            if a[0] as i32 <= 0 {
                call.error = Some(err(ARMU_ERRNO_EINVAL));
            }
            a[0] = 0;
        }
        Args::Munmap => {
            if a[0] + crate::page_up(a[1]) > super::USER_TOP {
                call.error = Some(err(ARMU_ERRNO_EINVAL));
            }
        }
        Args::Fork => a[0] = 17,
        Args::Vfork => a[0] = 0x4111,
        Args::Open => *a = [cwd, a[0], a[1], a[2], 0, 0],
        Args::Unlink => *a = [cwd, a[0], 0, 0, 0, 0],
        Args::Access => *a = [cwd, a[0], a[1], 0, 0, 0],
        Args::Utimes => *a = [cwd, a[0], a[1], 0, 0, 0],
        Args::Llseek => *a = [a[0], a[2] | a[1] << 32, a[4], a[3], 0, 0],
        Args::AlignedOffset => *a = [a[0], a[1], a[2], a[4] | a[5] << 32, 0, 0],
        // The offset of preadv and pwritev is two words, the low one first, in any registers.
        Args::VectorOffset => *a = [a[0], a[1], a[2], a[3] | a[4] << 32, 0, a[5]],
        // EABI pairs begin on an even register. Length and readahead skip r1.
        Args::Length => *a = [a[0], a[2] | a[3] << 32, 0, 0, 0, 0],
        Args::ReadAhead => *a = [a[0], a[2] | a[3] << 32, a[4], 0, 0, 0],
        Args::Advice => *a = [a[0], a[2] | a[3] << 32, a[4] | a[5] << 32, a[1], 0, 0],
        Args::Allocate => *a = [a[0], a[1], a[2] | a[3] << 32, a[4] | a[5] << 32, 0, 0],
        Args::Mmap2 => {
            if a[3] & 0x20 == 0 && a[5] + a[1].div_ceil(4096) > u64::from(u32::MAX) {
                call.error = Some(err(ARMU_ERRNO_EOVERFLOW));
            } else if a[3] & (0x10 | 0x100000) != 0 && a[0] + crate::page_up(a[1]) > super::USER_TOP {
                call.error = Some(err(ARMU_ERRNO_ENOMEM));
            }
            a[5] <<= 12;
        }
        Args::Stat | Args::Lstat => *a = [cwd, a[0], a[1], if matches!(row.args, Args::Lstat) { 0x100 } else { 0 }, 0, 0],
        Args::Statfs => {
            if !matches!(a[1], 84 | 88) {
                call.error = Some(err(ARMU_ERRNO_EINVAL));
            }
            *a = [a[0], a[2], 0, 0, 0, 0];
        }
        Args::Cwd => *a = [cwd, a[0], a[1], a[2], a[3], a[4]],
        Args::Link | Args::Rename => *a = [cwd, a[0], cwd, a[1], 0, 0],
        Args::Symlink => *a = [a[0], cwd, a[1], 0, 0, 0],
        Args::Rmdir => *a = [cwd, a[0], 0x200, 0, 0, 0],
        Args::ChownPath => *a = [cwd, a[0], a[1], a[2], 0, 0],
        Args::LchownPath => *a = [cwd, a[0], a[1], a[2], 0x100, 0],
        Args::ChownPath16 => *a = [cwd, a[0], id16(a[1]), id16(a[2]), 0, 0],
        Args::LchownPath16 => *a = [cwd, a[0], id16(a[1]), id16(a[2]), 0x100, 0],
        Args::Id0 => a[0] = id16(a[0]),
        Args::Id01 => (a[0], a[1]) = (id16(a[0]), id16(a[1])),
        Args::Id12 => (a[1], a[2]) = (id16(a[1]), id16(a[2])),
        Args::Id012 => (a[0], a[1], a[2]) = (id16(a[0]), id16(a[1]), id16(a[2])),
        Args::Fcntl64 => {
            if (12..=14).contains(&a[1]) {
                a[1] -= 7;
            } else if !(36..=38).contains(&a[1]) {
                layout = Layout::Flock;
            }
        }
    }
    // ARM direct IPC calls include IPC_64 in the command.
    match nr {
        // The F_OFD_ commands are for fcntl64 alone.
        55 if (36..=38).contains(&a[1]) => call.error = Some(err(ARMU_ERRNO_EINVAL)),
        300 => a[2] &= !0x100,
        304 | 308 => a[1] &= !0x100,
        _ => {}
    }
    call.arm = Some(Eabi { source: Some(row), layout });
    call
}

pub(crate) fn large_regular(stat: &ArmuHostStat) -> bool {
    stat.mode & 0o170000 == 0o100000 && stat.size > i32::MAX as u64
}

impl Proc {
    pub(crate) fn arm_special(&mut self, call: Decoded) -> Option<i64> {
        match call.arm?.layout {
            Layout::Dup2 if call.args[0] == call.args[1] => Some(self.file(call.args[0]).map_or(err(ARMU_ERRNO_EBADF), |_| call.args[0] as i64)),
            Layout::Unknown => {
                self.abi_diagnostic.set(Some(super::Diagnostic::UnsupportedCall(call.original as u32)));
                Some(err(ARMU_ERRNO_ENOSYS))
            }
            Layout::Cacheflush => Some(if call.args[2] != 0 || call.args[0] > call.args[1] {
                err(ARMU_ERRNO_EINVAL)
            } else {
                if call.args[1] > call.args[0] {
                    self.core.invalidate(call.args[0], call.args[1] - call.args[0]);
                    // A byte of shared memory may be executed at another address than the one named.
                    for (at, n) in self.mem.shared_code() {
                        self.core.invalidate(at, n);
                    }
                }
                0
            }),
            Layout::SetTls => {
                self.core.update_arm(|s| s.tpidruro = call.args[0] as u32);
                Some(0)
            }
            _ => call.error,
        }
    }
    pub(crate) fn arm_finish(&mut self, call: Decoded, r: i64) -> i64 {
        match call.arm.map(|abi| abi.layout) {
            Some(Layout::Mremap) if r >= 0 && call.args[2] > call.args[1] => {
                // The shared remap path moved the backing and VM ranges. Mirror
                // all destination protections, including the new tail, for ARM.
                let lo = r as u64;
                for (start, end, seg) in self.vm.slice(lo, lo + crate::page_up(call.args[2])) {
                    self.mem.protect(start, end, seg.prot);
                }
                r
            }
            Some(Layout::Llseek) if r >= 0 => self.put(call.args[3], &r.to_le_bytes()).map_or(err(ARMU_ERRNO_EFAULT), |()| 0),
            Some(Layout::Seek) if r > i64::from(i32::MAX) => err(ARMU_ERRNO_EOVERFLOW),
            Some(Layout::Rlimit) if r == 0 && call.args[1] == 0 => err(ARMU_ERRNO_EFAULT),
            Some(Layout::Id16) => id16_result(r),
            _ => r,
        }
    }
    pub(crate) fn arm_number(&self) -> Option<u64> {
        self.th.call.map(|c| c.original)
    }
    pub(crate) fn layout(&self) -> Option<Layout> {
        self.th.call.and_then(|c| c.arm).map(|abi| abi.layout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aligned_pairs_ignore_padding() {
        for pad in [0, 1, u32::MAX] {
            for low in [0, 1, 0x80000000, u32::MAX] {
                for high in [0, 1, 0x80000000, u32::MAX] {
                    let mut r = [0; 16];
                    r[..6].copy_from_slice(&[7, pad, low, high, high, low]);
                    let x = u64::from(low) | u64::from(high) << 32;
                    for nr in [193, 194, 225, 270, 341] {
                        assert_eq!(decode(nr, &r).args[1], x);
                    }
                    assert_eq!(decode(352, &r).args[2..4], [x, x.rotate_left(32)]);
                    assert_eq!(decode(181, &r).args[3], x.rotate_left(32));
                    assert_eq!(decode(266, &r).error, Some(err(ARMU_ERRNO_EINVAL)));
                }
            }
        }
    }

    #[test]
    fn sixteen_bit_identifiers() {
        // (call, argument index, register word, expected argument)
        let rows: [(u32, usize, u32, u64); 30] = [
            (16, 2, 0, 0),
            (16, 2, 0xfffe, 0xfffe),
            (16, 2, 0xffff, 0xffff_ffff),
            (16, 2, 0x1_ffff, 0xffff_ffff),
            (16, 2, 0x1_0000, 0),
            (182, 2, 0xffff, 0xffff_ffff),
            (182, 3, 0xffff, 0xffff_ffff),
            (95, 1, 0xffff, 0xffff_ffff),
            (95, 2, 0xfffe, 0xfffe),
            (23, 0, 0xffff, 0xffff_ffff),
            (23, 0, 0x1_0001, 1),
            (70, 0, 0xffff, 0xffff_ffff),
            (70, 1, 0x1_0002, 2),
            (164, 0, 0xffff, 0xffff_ffff),
            (164, 2, 0xffff, 0xffff_ffff),
            (46, 0, 0xffff, 0xffff_ffff),
            (71, 1, 0xffff, 0xffff_ffff),
            (198, 2, 0xffff, 0xffff),
            (198, 2, 0xffff_ffff, 0xffff_ffff),
            (212, 2, 0x1_0000, 0x1_0000),
            (207, 1, 0xffff, 0xffff),
            (207, 2, 0xffff_ffff, 0xffff_ffff),
            (213, 0, 0xffff, 0xffff),
            (203, 0, 0xffff_ffff, 0xffff_ffff),
            (208, 0, 0x1_0000, 0x1_0000),
            (208, 1, 0xffff, 0xffff),
            (24, 0, 0, 0),
            (47, 0, 0, 0),
            (49, 0, 0, 0),
            (50, 0, 0, 0),
        ];
        for (nr, at, word, expected) in rows {
            let mut r = [0; 16];
            r[..3].fill(word);
            assert_eq!(decode(nr, &r).args[at], expected, "{nr} {at} {word:#x}");
        }
        for nr in [24, 47, 49, 50] {
            assert_eq!(decode(nr, &[0; 16]).arm.unwrap().layout, Layout::Id16, "{nr}");
        }
    }

    #[test]
    fn sixteen_bit_getter_results() {
        for (r, expected) in [(0, 0), (1000, 1000), (0xffff, 0xffff), (0x1_0000, 65534), (0x7fff_ffff, 65534), (-1, -1), (-22, -22)] {
            assert_eq!(id16_result(r), expected, "{r:#x}");
        }
    }

    #[test]
    fn hostile_register_words() {
        for value in [0, 1, 0x7fff_ffff, 0x8000_0000, u32::MAX] {
            let mut regs = [value; 16];
            regs[3] = !value;
            for nr in [180, 181] {
                let a = decode(nr, &regs).args;
                assert_eq!(a[3], u64::from(value) * 0x100000001);
            }
            for nr in [300, 304, 308] {
                let slot = if nr == 300 { 2 } else { 1 };
                let expected = (value & !0x100) as i32 as i64 as u64;
                assert_eq!(decode(nr, &regs).args[slot], expected);
            }
            assert_eq!(decode(302, &regs).args[3], (!value) as i32 as i64 as u64);
            assert_eq!(decode(441, &regs).args[3], u64::from(!value));
        }
    }

    #[test]
    fn arm64_compat_omits_old_getrlimit_old_select_and_get_tls() {
        for nr in [76, 82, 0xf0006] {
            let call = decode(nr, &[u32::MAX; 16]);
            assert_eq!(call.arm.unwrap().layout, Layout::Unknown);
            assert!(call.row.is_none());
        }
    }

    #[test]
    fn eabi_table() {
        let facts = include_str!("../../../../tests/unit/linux/arm-eabi-numbers.txt").lines().filter(|s| !s.starts_with('#'));
        let regs = std::array::from_fn(|i| 0x8000_0001 + i as u32);
        assert_eq!(facts.clone().count(), CALLS.len());
        for fact in facts {
            let [n, name, order]: [&str; 3] = fact.split_whitespace().collect::<Vec<_>>().try_into().unwrap();
            let nr = n.parse().unwrap();
            let c = decode(nr, &regs);
            let expected = match name {
                "truncate64" => "truncate",
                "ftruncate64" => "ftruncate",
                "arm_fadvise64_64" => "fadvise64",
                "sync_file_range2" => "sync_file_range",
                "pipe" => "pipe2",
                "dup2" => "dup3",
                "_newselect" => "pselect6",
                "poll" => "ppoll",
                "epoll_create" => "epoll_create1",
                "epoll_wait" | "epoll_pwait2" => "epoll_pwait",
                "signalfd" => "signalfd4",
                "eventfd" => "eventfd2",
                "pselect6_time64" => "pselect6",
                "send" => "sendto",
                "recv" => "recvfrom",
                "recvmmsg_time64" => "recvmmsg",
                "getdents" => "getdents64",
                "utimes" => "utimensat",
                "getpgrp" => "getpgid",
                "fork" => "clone",
                "vfork" => "clone",
                "open" => "openat",
                "access" => "faccessat",
                "unlink" => "unlinkat",
                "sigreturn" => "rt_sigreturn",
                "mmap2" => "mmap",
                "_llseek" => "lseek",
                "ugetrlimit" => "getrlimit",
                "fcntl64" => "fcntl",
                "stat64" | "lstat64" | "fstatat64" => "newfstatat",
                "fstat64" => "fstat",
                "fstatfs64" => "fstatfs",
                "statfs64" => "statfs",
                "getuid32" => "getuid",
                "getgid32" => "getgid",
                "geteuid32" => "geteuid",
                "getegid32" => "getegid",
                "clock_gettime64" => "clock_gettime",
                "link" => "linkat",
                "mknod" => "mknodat",
                "chmod" => "fchmodat",
                "chown" | "lchown" | "chown32" | "lchown32" => "fchownat",
                "rename" => "renameat",
                "mkdir" => "mkdirat",
                "rmdir" => "unlinkat",
                "symlink" => "symlinkat",
                "readlink" => "readlinkat",
                "sendfile64" => "sendfile",
                "setreuid32" | "setregid32" | "getgroups32" | "setgroups32" | "fchown32" | "setresuid32" | "getresuid32" | "setresgid32"
                | "getresgid32" | "setuid32" | "setgid32" | "setfsuid32" | "setfsgid32" => name.trim_end_matches("32"),
                other => other
                    .strip_suffix("_time64")
                    .or_else(|| {
                        other
                            .strip_suffix("64")
                            .filter(|_| matches!(other, "timer_gettime64" | "timer_settime64" | "timerfd_gettime64" | "timerfd_settime64"))
                    })
                    .unwrap_or(other),
            };
            match name {
                "cacheflush" | "set_tls" => {
                    let layout = if name == "cacheflush" { Layout::Cacheflush } else { Layout::SetTls };
                    assert_eq!(c.arm.unwrap().layout, layout);
                    assert_eq!(c.name(), expected);
                }
                _ => assert_eq!(c.row.unwrap().name, expected, "{name}"),
            }
            let mut expected_args = [0; 6];
            for (slot, arg) in expected_args.iter_mut().zip(order.bytes()) {
                *slot = match arg {
                    b'a'..=b'f' => u64::from(regs[usize::from(arg - b'a')]),
                    b'A'..=b'F' => regs[usize::from(arg - b'A')] as i32 as i64 as u64,
                    b'K' => 17,
                    b'V' => 0x4111,
                    b'H' => 0x80000002_80000003,
                    b'J' => 0x80000004_80000003,
                    b'M' => 0x80000005_80000004,
                    b'Q' => 0x80000006_80000005,
                    b'P' => 0x0800_0000_6000,
                    b'!' => (-100i64) as u64,
                    b'L' => 0x100,
                    b'R' => 0x200,
                    b'0'..=b'5' => u64::from(regs[usize::from(arg - b'0')]) & 0xffff,
                    b'-' => 0,
                    _ => panic!("unknown argument in {fact}"),
                };
            }
            assert_eq!(c.args, expected_args, "{name}");
        }
    }
}
