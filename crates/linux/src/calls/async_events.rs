#![forbid(unsafe_code)]
// Timers and the sources of events a program waits on: clocks, interval timers, timerfd, POSIX timers, polling, epoll, eventfd, fanotify and io_uring.
// The rows of the call table (table.rs) that belong to this group, one each. The state of the
// timerfd and POSIX timer calls is in timers_state.rs.
use super::timers_state;
use crate::fetch::{
    Named::{By, Bytes},
    PSELECT6, TIMESPEC,
};
use crate::syscall::*;
use armuser_linux_logic::errno::Errno;
use armuser_linux_logic::poll::Poll;

const SIGSET: u64 = 8;
const ITIMERVAL: u64 = 32;
const ITIMERSPEC: u64 = 32;

pub(crate) const ROWS: &[Call] = &[
    // The layer has no io_uring. It answers as a kernel with kernel.io_uring_disabled = 2 does (what the oracle machine is set to), EPERM before it looks at
    // the arguments, so a program that probes for io_uring falls back to the calls it can use.
    typed("io_uring_setup", "", &[], &[], &[], |_, _| Err(Errno::EPERM.into())),
    typed("ppoll", "clock poll", &[], &[], &[By(Proc::name_poll), Bytes(2, TIMESPEC), Bytes(3, SIGSET)], |p, args| p.ppoll(Poll::parse(args))),
    typed("times", "clock", &[], &[], &[Bytes(0, 32)], |p, [buf, ..]| p.times(buf)),
    typed(
        "getitimer",
        "clock",
        &[value("which", 10, &[("ITIMER_REAL", 0), ("ITIMER_VIRTUAL", 1), ("ITIMER_PROF", 2)], &[])],
        &[],
        &[Bytes(1, ITIMERVAL)],
        |p, [which, at, ..]| p.getitimer(which, at),
    ),
    typed(
        "setitimer",
        "clock",
        &[value("which", 10, &[("ITIMER_REAL", 0), ("ITIMER_VIRTUAL", 1), ("ITIMER_PROF", 2)], &[])],
        &[],
        &[Bytes(1, ITIMERVAL), Bytes(2, ITIMERVAL)],
        |p, [which, new, old, ..]| p.setitimer(which, new, old),
    ),
    typed(
        "eventfd2",
        "",
        &[bits("flags", 8, &[("EFD_SEMAPHORE", 1), ("EFD_NONBLOCK", O_NONBLOCK), ("EFD_CLOEXEC", O_CLOEXEC)], &[])],
        &[],
        &[],
        Proc::eventfd2,
    ),
    typed("epoll_create1", "", &[bits("flags", 8, &[("EPOLL_CLOEXEC", O_CLOEXEC)], &[])], &[], &[], Proc::epoll_create1),
    // Level-triggered and edge-triggered watches (events.rs). The events of a file that has none to report (PRI, the band and message ones) are
    // accepted and never come.
    typed(
        "epoll_ctl",
        "",
        &[bits(
            "events",
            16,
            &[
                ("EPOLLIN", 1),
                ("EPOLLPRI", 2),
                ("EPOLLOUT", 4),
                ("EPOLLERR", 8),
                ("EPOLLHUP", 16),
                ("EPOLLRDNORM", 0x40),
                ("EPOLLRDBAND", 0x80),
                ("EPOLLWRNORM", 0x100),
                ("EPOLLWRBAND", 0x200),
                ("EPOLLMSG", 0x400),
                ("EPOLLRDHUP", 0x2000),
                ("EPOLLEXCLUSIVE", 1 << 28),
                ("EPOLLWAKEUP", 1 << 29),
                ("EPOLLONESHOT", 1 << 30),
                ("EPOLLET", 1 << 31),
            ],
            &[],
        )],
        &[],
        &[Bytes(3, 16)],
        Proc::epoll_ctl,
    ),
    typed("epoll_pwait", "clock poll", &[], &[], &[By(Proc::name_events), Bytes(4, SIGSET)], Proc::epoll_pwait),
    typed("epoll_pwait2", "clock poll", &[], &[], &[By(Proc::name_events), Bytes(3, TIMESPEC), Bytes(4, SIGSET)], Proc::epoll_pwait2),
    typed(
        "clock_getres",
        "",
        &[value("clock", 10, READ_CLOCKS, &[("CLOCK_REALTIME_ALARM", 8), ("CLOCK_BOOTTIME_ALARM", 9), ("CLOCK_TAI", 11)])],
        &[],
        &[Bytes(1, TIMESPEC)],
        |p, [id, at, ..]| p.clock_getres(id, at),
    ),
    typed("pselect6", "clock poll", &[], &[], PSELECT6, Proc::pselect6),
    typed("gettimeofday", "clock", &[], &[], &[Bytes(0, 16), Bytes(1, 8)], |p, [tv, tz, ..]| p.gettimeofday(tv, tz)),
    typed(
        "clock_gettime",
        "clock",
        &[value("clock", 10, READ_CLOCKS, &[("CLOCK_REALTIME_ALARM", 8), ("CLOCK_BOOTTIME_ALARM", 9), ("CLOCK_TAI", 11)])],
        &["of the CPU time of another process"],
        &[Bytes(1, TIMESPEC)],
        |p, [id, at, ..]| p.clock_gettime(id, at),
    ),
    // A sleep parks the thread: the host sleeps only when every thread waits (lib.rs).
    typed("nanosleep", "sleep clock", &[], &[], &[Bytes(0, TIMESPEC), Bytes(1, TIMESPEC)], Proc::nanosleep),
    typed(
        "clock_nanosleep",
        "sleep clock",
        &[value("clock", 10, CLOCKS, OTHER_CLOCKS), bits("flags", 16, &[("TIMER_ABSTIME", TIMER_ABSTIME)], &[])],
        &[],
        &[Bytes(2, TIMESPEC), Bytes(3, TIMESPEC)],
        Proc::clock_nanosleep,
    ),
    // Administration and privilege: out of scope, each answers the errno given.
    out_of_scope("clock_settime", ARMU_ERRNO_EPERM),
    out_of_scope("settimeofday", ARMU_ERRNO_EPERM),
    out_of_scope("adjtimex", ARMU_ERRNO_EPERM),
    out_of_scope("fanotify_init", ARMU_ERRNO_EPERM),
    out_of_scope("fanotify_mark", ARMU_ERRNO_EPERM),
    out_of_scope("clock_adjtime", ARMU_ERRNO_EPERM),
    out_of_scope("io_uring_enter", ARMU_ERRNO_ENOSYS),
    out_of_scope("io_uring_register", ARMU_ERRNO_ENOSYS),
    // timerfd and POSIX timers (timers_state.rs). The clocks of real time, monotonic time and boot time; the clocks of CPU time and the alarm clocks stop the run.
    typed(
        "timerfd_create",
        "clock",
        &[
            value(
                "clock",
                10,
                &[("CLOCK_REALTIME", 0), ("CLOCK_MONOTONIC", 1), ("CLOCK_BOOTTIME", 7)],
                &[("CLOCK_REALTIME_ALARM", 8), ("CLOCK_BOOTTIME_ALARM", 9)],
            ),
            bits("flags", 8, &[("TFD_NONBLOCK", O_NONBLOCK), ("TFD_CLOEXEC", O_CLOEXEC)], &[]),
        ],
        &[],
        &[],
        timers_state::calls::timerfd_create,
    ),
    // TFD_TIMER_CANCEL_ON_SET is taken and never cancels: no call the layer runs sets the clock.
    typed(
        "timerfd_settime",
        "clock",
        &[bits("flags", 8, &[("TFD_TIMER_ABSTIME", 1), ("TFD_TIMER_CANCEL_ON_SET", 2)], &[])],
        &[],
        &[Bytes(2, ITIMERSPEC), Bytes(3, ITIMERSPEC)],
        timers_state::calls::timerfd_settime,
    ),
    typed("timerfd_gettime", "clock", &[], &[], &[Bytes(1, ITIMERSPEC)], timers_state::calls::timerfd_gettime),
    typed(
        "timer_create",
        "clock",
        &[value(
            "clock",
            10,
            &[("CLOCK_REALTIME", 0), ("CLOCK_MONOTONIC", 1), ("CLOCK_BOOTTIME", 7), ("CLOCK_TAI", 11)],
            &[("CLOCK_REALTIME_ALARM", 8), ("CLOCK_BOOTTIME_ALARM", 9)],
        )],
        &["with a clock of CPU time", "more timers than the layer keeps for one process"],
        &[Bytes(1, 64), Bytes(2, 4)],
        timers_state::calls::timer_create,
    ),
    // The kernel ignores every flag of timer_settime but TIMER_ABSTIME, and so does the layer.
    typed("timer_settime", "clock", &[], &[], &[Bytes(2, ITIMERSPEC), Bytes(3, ITIMERSPEC)], timers_state::calls::timer_settime),
    typed("timer_gettime", "clock", &[], &[], &[Bytes(1, ITIMERSPEC)], timers_state::calls::timer_gettime),
    typed("timer_getoverrun", "clock", &[], &[], &[], timers_state::calls::timer_getoverrun),
    typed("timer_delete", "clock", &[], &[], &[], timers_state::calls::timer_delete),
];
