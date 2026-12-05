// Timers and the sources of events a program waits on: clocks, interval timers, timerfd, POSIX timers, polling, epoll, eventfd, fanotify and io_uring.
// The rows of the call table (table.rs) that belong to this group, one each. The state of the
// timerfd and POSIX timer calls is in timers_state.rs.
use super::timers_state;
use crate::syscall::*;

pub(crate) const ROWS: &[Call] = &[
    // The layer has no io_uring. It answers as a kernel with kernel.io_uring_disabled = 2 does (what the oracle machine is set to), EPERM before it looks at
    // the arguments, so a program that probes for io_uring falls back to the calls it can use.
    call("io_uring_setup", "", &[], &[], |_, _| err(ARMU_ERRNO_EPERM)),
    call("ppoll", "clock poll", &[], &["with a signal mask that differs from the process's"], |p, a| p.ppoll(a[0], a[1], a[2], a[3], a[4])),
    call("times", "clock", &[], &[], |p, a| p.times(a[0])),
    call("getitimer", "clock", &[value("which", 10, &[("ITIMER_REAL", 0), ("ITIMER_VIRTUAL", 1), ("ITIMER_PROF", 2)], &[])], &[], |p, a| {
        p.getitimer(a[0], a[1])
    }),
    call("setitimer", "clock", &[value("which", 10, &[("ITIMER_REAL", 0), ("ITIMER_VIRTUAL", 1), ("ITIMER_PROF", 2)], &[])], &[], |p, a| {
        p.setitimer(a[0], a[1], a[2])
    }),
    call("eventfd2", "", &[bits("flags", 8, &[("EFD_SEMAPHORE", 1), ("EFD_NONBLOCK", O_NONBLOCK), ("EFD_CLOEXEC", O_CLOEXEC)], &[])], &[], |p, a| {
        p.eventfd2(a[0], a[1])
    }),
    call("epoll_create1", "", &[bits("flags", 8, &[("EPOLL_CLOEXEC", O_CLOEXEC)], &[])], &[], |p, a| p.epoll_create1(a[0])),
    // Level-triggered and edge-triggered watches (events.rs). The events of a file that has none to report (PRI, the band and message ones) are
    // accepted and never come. EPOLLEXCLUSIVE is taken and every set that watches the file is told, which epoll_ctl(2) allows.
    call(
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
        |p, a| p.epoll_ctl(a[0], a[1], a[2], a[3]),
    ),
    call("epoll_pwait", "clock poll", &[], &["with a signal mask that differs from the process's"], |p, a| {
        p.epoll_pwait(a[0], a[1], a[2], a[3], a[4], a[5])
    }),
    call(
        "clock_getres",
        "",
        &[value("clock", 10, READ_CLOCKS, &[("CLOCK_REALTIME_ALARM", 8), ("CLOCK_BOOTTIME_ALARM", 9), ("CLOCK_TAI", 11)])],
        &[],
        |p, a| p.clock_getres(a[0], a[1]),
    ),
    call("pselect6", "clock poll", &[], &["with a signal mask that differs from the process's"], |p, a| {
        p.pselect6(a[0], [a[1], a[2], a[3]], a[4], a[5])
    }),
    call("gettimeofday", "clock", &[], &[], |p, a| p.gettimeofday(a[0], a[1])),
    call(
        "clock_gettime",
        "clock",
        &[value("clock", 10, READ_CLOCKS, &[("CLOCK_REALTIME_ALARM", 8), ("CLOCK_BOOTTIME_ALARM", 9), ("CLOCK_TAI", 11)])],
        &["of the CPU time of another process"],
        |p, a| p.clock_gettime(a[0], a[1]),
    ),
    // A sleep parks the thread: the host sleeps only when every thread waits (lib.rs).
    call("nanosleep", "sleep clock", &[], &[], |p, a| p.sleep_until(1, 0, a[0], a[1])),
    call(
        "clock_nanosleep",
        "sleep clock",
        &[value("clock", 10, CLOCKS, OTHER_CLOCKS), bits("flags", 16, &[("TIMER_ABSTIME", TIMER_ABSTIME)], &[])],
        &[],
        |p, a| p.sleep_until(a[0], a[1], a[2], a[3]),
    ),
    // Calls added to Linux after the baseline (BASELINE in table.rs). A kernel of the baseline answers ENOSYS, and so does the layer.
    absent("epoll_pwait2", 5, 11),
    // Administration and privilege: out of scope, the run stops and names the call.
    out_of_scope("clock_settime"),
    out_of_scope("settimeofday"),
    out_of_scope("adjtimex"),
    out_of_scope("fanotify_init"),
    out_of_scope("fanotify_mark"),
    out_of_scope("clock_adjtime"),
    out_of_scope("io_uring_enter"),
    out_of_scope("io_uring_register"),
    // timerfd and POSIX timers (timers_state.rs). The clocks of real time, monotonic time and boot time; the clocks of CPU time and the alarm clocks stop the run.
    call(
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
        |p, a| timers_state::timerfd_create(p, a[0], a[1]),
    ),
    // TFD_TIMER_CANCEL_ON_SET is taken and never cancels: no call the layer runs sets the clock.
    call("timerfd_settime", "clock", &[bits("flags", 8, &[("TFD_TIMER_ABSTIME", 1), ("TFD_TIMER_CANCEL_ON_SET", 2)], &[])], &[], |p, a| {
        timers_state::timerfd_settime(p, a[0], a[1], a[2], a[3])
    }),
    call("timerfd_gettime", "clock", &[], &[], |p, a| timers_state::timerfd_gettime(p, a[0], a[1])),
    call(
        "timer_create",
        "clock",
        &[value(
            "clock",
            10,
            &[("CLOCK_REALTIME", 0), ("CLOCK_MONOTONIC", 1), ("CLOCK_BOOTTIME", 7), ("CLOCK_TAI", 11)],
            &[("CLOCK_REALTIME_ALARM", 8), ("CLOCK_BOOTTIME_ALARM", 9)],
        )],
        &["with a clock of CPU time", "more timers than the layer keeps for one process"],
        |p, a| timers_state::timer_create(p, a[0], a[1], a[2]),
    ),
    // The kernel ignores every flag of timer_settime but TIMER_ABSTIME, and so does the layer.
    call("timer_settime", "clock", &[], &[], |p, a| timers_state::timer_settime(p, a[0], a[1], a[2], a[3])),
    call("timer_gettime", "clock", &[], &[], |p, a| timers_state::timer_gettime(p, a[0], a[1])),
    call("timer_getoverrun", "clock", &[], &[], |p, a| timers_state::timer_getoverrun(p, a[0])),
    call("timer_delete", "clock", &[], &[], |p, a| timers_state::timer_delete(p, a[0])),
];
