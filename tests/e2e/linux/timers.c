// The calls of the group timers (timerfd and POSIX timers), as the kernel answers them. This program holds the cases of crates/linux/src/calls/async_events.rs
// and timers_state.rs. Times are shown as relations, never as values, so that two runs print the same.
#include "sys.h"

enum {
  NR_timerfd_create = 85, NR_timerfd_settime = 86, NR_timerfd_gettime = 87, NR_timer_create = 107, NR_timer_gettime = 108, NR_timer_getoverrun = 109, NR_timer_settime = 110,
  NR_timer_delete = 111,
};
enum { CLOCK_REALTIME = 0, CLOCK_MONOTONIC = 1, CLOCK_BOOTTIME = 7, TFD_TIMER_ABSTIME = 1, TFD_TIMER_CANCEL_ON_SET = 2, TFD_NONBLOCK = O_NONBLOCK, TFD_CLOEXEC = O_CLOEXEC, POLLIN = 1,
       SIGEV_SIGNAL = 0, SIGEV_NONE = 1, SIGEV_THREAD = 2, SIGEV_THREAD_ID = 4, SIGALRM = 14 };
struct itimerspec {
  struct timespec interval, value;
};
struct sigevent {
  long value;
  int signo, notify;
  int tid;
  char pad[64];
};
struct pollfd {
  int fd;
  short events, revents;
};
struct epoll_event {
  u32 events;
  u32 pad;
  u64 data;
} __attribute__((packed));
// Arguments that need a compound literal are built here, since a comma inside braces splits a macro argument.
static struct timespec *ts(long sec, long nsec) {
  static struct timespec slot[4];
  static int next;
  struct timespec *t = &slot[next++ & 3];
  t->sec = sec;
  t->nsec = nsec;
  return t;
}
static struct sigevent *thread_ev(int tid) {
  static struct sigevent e;
  e.signo = SIGUSR1;
  e.notify = 4;
  e.tid = tid;
  return &e;
}
static long now_ns(void) {
  struct timespec t;
  sys(NR_clock_gettime, CLOCK_MONOTONIC, &t);
  return t.sec * 1000000000 + t.nsec;
}
static struct itimerspec ms(long interval_ms, long value_ms) {
  struct itimerspec s = { { interval_ms / 1000, interval_ms % 1000 * 1000000 }, { value_ms / 1000, value_ms % 1000 * 1000000 } };
  return s;
}

static void timerfd(void) {
  show("timerfd_create with a clock that does not exist", sys(NR_timerfd_create, 99, 0));
  show("timerfd_create with a flag that does not exist", sys(NR_timerfd_create, CLOCK_MONOTONIC, 1));
  show("timerfd_create with CLOCK_PROCESS_CPUTIME_ID", sys(NR_timerfd_create, 2, 0));
  show("timerfd_create with CLOCK_THREAD_CPUTIME_ID", sys(NR_timerfd_create, 3, 0));
  show("timerfd_create with CLOCK_MONOTONIC_RAW", sys(NR_timerfd_create, 4, 0));
  show("timerfd_create with CLOCK_REALTIME_COARSE", sys(NR_timerfd_create, 5, 0));
  show("timerfd_create with CLOCK_MONOTONIC_COARSE", sys(NR_timerfd_create, 6, 0));
  show("timerfd_create with CLOCK_TAI", sys(NR_timerfd_create, 11, 0));
  show("timerfd_create with a negative clock", sys(NR_timerfd_create, -1, 0));
  show("timerfd_create with O_NONBLOCK and O_CLOEXEC and another bit", sys(NR_timerfd_create, CLOCK_MONOTONIC, TFD_NONBLOCK | TFD_CLOEXEC | 1));
  long fd = sys(NR_timerfd_create, CLOCK_MONOTONIC, TFD_NONBLOCK);
  yes("timerfd_create with CLOCK_MONOTONIC and TFD_NONBLOCK gives a descriptor", fd >= 0);
  u64 count = 77;
  show("read of a timer that is not armed", sys(NR_read, fd, &count, 8));
  show("read into a buffer of 4 bytes", sys(NR_read, fd, &count, 4));
  show("write to a timerfd", sys(NR_write, fd, &count, 8));
  struct itimerspec cur = ms(5, 5);
  show("timerfd_gettime of a timer that is not armed", sys(NR_timerfd_gettime, fd, &cur));
  yes("it is all zero", cur.value.sec == 0 && cur.value.nsec == 0 && cur.interval.sec == 0 && cur.interval.nsec == 0);
  struct pollfd p = { (int)fd, POLLIN, 0 };
  show("ppoll of a timer that is not armed", sys(NR_ppoll, &p, 1, ts(0, 0), 0, 8));

  struct itimerspec one = ms(0, 20), old = ms(9, 9);
  show("timerfd_settime relative, 20 ms, with the old value", sys(NR_timerfd_settime, fd, 0, &one, &old));
  yes("the old value of an unarmed timer is zero", old.value.sec == 0 && old.value.nsec == 0 && old.interval.sec == 0 && old.interval.nsec == 0);
  show("timerfd_gettime", sys(NR_timerfd_gettime, fd, &cur));
  yes("the time left is above zero and at most 20 ms", (cur.value.sec == 0 && cur.value.nsec > 0 && cur.value.nsec <= 20000000));
  yes("the interval is zero", cur.interval.sec == 0 && cur.interval.nsec == 0);
  show("read before it expires, non-blocking", sys(NR_read, fd, &count, 8));
  show("ppoll before it expires", sys(NR_ppoll, &p, 1, ts(0, 0), 0, 8));
  long before = now_ns();
  show("ppoll for 2 s", sys(NR_ppoll, &p, 1, ts(2, 0), 0, 8));
  yes("it waited for the timer", now_ns() - before >= 15000000);
  yes("it did not wait for the 2 s", now_ns() - before < 1000000000);
  show_hex("revents", (u16)p.revents);
  count = 0;
  show("read after it expired", sys(NR_read, fd, &count, 8));
  show("the number of expirations", (long)count);
  show("read again", sys(NR_read, fd, &count, 8));
  show("timerfd_gettime of a timer that has expired", sys(NR_timerfd_gettime, fd, &cur));
  yes("it is all zero", cur.value.sec == 0 && cur.value.nsec == 0 && cur.interval.sec == 0 && cur.interval.nsec == 0);

  // A periodic timer counts the periods that passed before a read.
  struct itimerspec per = ms(10, 10);
  show("timerfd_settime of a timer of 10 ms, every 10 ms", sys(NR_timerfd_settime, fd, 0, &per, 0));
  sleep_ms(75);
  show("read after about 75 ms", sys(NR_read, fd, &count, 8));
  yes("the count is more than 3 and not more than 8", count > 3 && count <= 8);
  show("timerfd_gettime of a periodic timer", sys(NR_timerfd_gettime, fd, &cur));
  yes("the interval is 10 ms", cur.interval.sec == 0 && cur.interval.nsec == 10000000);
  yes("the time left is above zero and at most 10 ms", cur.value.sec == 0 && cur.value.nsec > 0 && cur.value.nsec <= 10000000);
  struct itimerspec none = ms(0, 0);
  show("timerfd_settime with zero disarms and returns the old value", sys(NR_timerfd_settime, fd, 0, &none, &old));
  yes("the old interval is 10 ms", old.interval.nsec == 10000000);
  sleep_ms(30);
  show("read of a disarmed timer", sys(NR_read, fd, &count, 8));

  // An absolute time that has passed expires at once.
  struct timespec now;
  sys(NR_clock_gettime, CLOCK_MONOTONIC, &now);
  struct itimerspec abs_past = { { 0, 0 }, { now.sec - 1 > 0 ? now.sec - 1 : 0, 1 } };
  show("timerfd_settime absolute, in the past", sys(NR_timerfd_settime, fd, TFD_TIMER_ABSTIME, &abs_past, 0));
  // The kernel fires the timer from its own interrupt, so a read at once may still find nothing.
  sleep_ms(10);
  count = 0;
  show("read of it", sys(NR_read, fd, &count, 8));
  show("the number of expirations", (long)count);
  struct itimerspec abs_soon = { { 0, 0 }, { now.sec + 1, now.nsec } };
  show("timerfd_settime absolute, one second ahead", sys(NR_timerfd_settime, fd, TFD_TIMER_ABSTIME, &abs_soon, 0));
  show("timerfd_gettime", sys(NR_timerfd_gettime, fd, &cur));
  yes("the time left is relative: above 0.5 s and at most 1 s", cur.value.sec == 0 && cur.value.nsec > 500000000);

  struct itimerspec soon_far = ms(0, 0);
  soon_far.value.sec = 3600;
  struct itimerspec bad = ms(0, 0);
  bad.value.nsec = 1000000000;
  show("timerfd_settime with 10^9 ns", sys(NR_timerfd_settime, fd, 0, &bad, 0));
  bad.value.nsec = -1;
  show("timerfd_settime with negative ns", sys(NR_timerfd_settime, fd, 0, &bad, 0));
  bad.value.nsec = 0;
  bad.value.sec = -1;
  show("timerfd_settime with negative seconds", sys(NR_timerfd_settime, fd, 0, &bad, 0));
  bad.value.sec = 0;
  bad.interval.nsec = 1000000000;
  show("timerfd_settime with an interval of 10^9 ns", sys(NR_timerfd_settime, fd, 0, &bad, 0));
  show("timerfd_settime with a flag that does not exist", sys(NR_timerfd_settime, fd, 4, &one, 0));
  show("timerfd_settime with TFD_CLOEXEC as a flag", sys(NR_timerfd_settime, fd, TFD_CLOEXEC, &one, 0));
  show("timerfd_settime with TFD_TIMER_CANCEL_ON_SET alone", sys(NR_timerfd_settime, fd, TFD_TIMER_CANCEL_ON_SET, &none, 0));
  show("timerfd_settime absolute with TFD_TIMER_CANCEL_ON_SET on the monotonic clock", sys(NR_timerfd_settime, fd, TFD_TIMER_ABSTIME | TFD_TIMER_CANCEL_ON_SET, &none, 0));
  show("timerfd_settime with no new value", sys(NR_timerfd_settime, fd, 0, 0, 0));
  show("timerfd_settime with an old value at a bad address", sys(NR_timerfd_settime, fd, 0, &none, 8));
  show("timerfd_gettime at a bad address", sys(NR_timerfd_gettime, fd, 8));
  show("timerfd_settime of a descriptor that is closed", sys(NR_timerfd_settime, 99, 0, &one, 0));
  show("timerfd_gettime of a descriptor that is closed", sys(NR_timerfd_gettime, 99, &cur));
  // Which fault the kernel reports first when a call has several.
  show("timerfd_settime of a closed descriptor with no new value", sys(NR_timerfd_settime, 99, 0, 0, 0));
  show("timerfd_settime of a closed descriptor with a flag that does not exist", sys(NR_timerfd_settime, 99, 4, &one, 0));
  show("timerfd_settime with a flag that does not exist and no new value", sys(NR_timerfd_settime, fd, 4, 0, 0));
  bad = ms(0, 0);
  bad.value.nsec = -1;
  show("timerfd_settime of a closed descriptor with a time that is not valid", sys(NR_timerfd_settime, 99, 0, &bad, 0));
  show("timerfd_settime with a time that is not valid and an old value at a bad address", sys(NR_timerfd_settime, fd, 0, &bad, 8));
  show("timerfd_gettime of a closed descriptor at a bad address", sys(NR_timerfd_gettime, 99, 8));
  // The time is set even when the old value cannot be written.
  show("timerfd_settime with an old value at a bad address", sys(NR_timerfd_settime, fd, 0, &soon_far, 8));
  show("timerfd_gettime", sys(NR_timerfd_gettime, fd, &cur));
  yes("the new time was set", cur.value.sec > 0 || cur.value.nsec > 0);
  show("timerfd_settime disarms", sys(NR_timerfd_settime, fd, 0, &none, 0));
  // Setting the timer again drops the expirations that were not read.
  struct itimerspec brief = ms(0, 5);
  sys(NR_timerfd_settime, fd, 0, &brief, 0);
  sleep_ms(25);
  sys(NR_timerfd_settime, fd, 0, &none, &old);
  yes("the old value of the expired timer is zero", old.value.sec == 0 && old.value.nsec == 0);
  show("read after the timer was set again", sys(NR_read, fd, &count, 8));
  int pipefd[2];
  sys(NR_pipe2, pipefd, 0);
  show("timerfd_settime of a pipe", sys(NR_timerfd_settime, pipefd[0], 0, &one, 0));
  show("timerfd_gettime of a pipe", sys(NR_timerfd_gettime, pipefd[0], &cur));
  show("fsync of a timerfd", sys(NR_fsync, fd));
  show("lseek of a timerfd", sys(NR_lseek, fd, 0, 0));
  show("F_GETFL of a timerfd", sys(NR_fcntl, fd, F_GETFL) & (O_NONBLOCK | 3));
  show("F_GETFD of a timerfd", sys(NR_fcntl, fd, F_GETFD));
  long fc = sys(NR_timerfd_create, CLOCK_REALTIME, TFD_CLOEXEC);
  show("F_GETFD of a timerfd made with TFD_CLOEXEC", sys(NR_fcntl, fc, F_GETFD));
  long fb = sys(NR_timerfd_create, CLOCK_BOOTTIME, 0);
  yes("CLOCK_BOOTTIME is accepted", fb >= 0);
  // A blocking read waits for the expiry.
  struct itimerspec blk = ms(0, 30);
  sys(NR_timerfd_settime, fb, 0, &blk, 0);
  before = now_ns();
  show("blocking read of a timer of 30 ms", sys(NR_read, fb, &count, 8));
  yes("it waited", now_ns() - before >= 25000000);
  show("the number of expirations", (long)count);
  struct stat st;
  show("fstat of a timerfd", sys(NR_fstat, fd, &st));
  show_oct("its mode", st.mode);

  // The open file is shared by dup and by fork, so is its timer: the one who reads takes the count.
  struct itimerspec soon = ms(0, 15);
  long twin = sys(NR_dup, fd);
  show("timerfd_settime through the descriptor", sys(NR_timerfd_settime, fd, 0, &soon, 0));
  show("timerfd_gettime through the dup", sys(NR_timerfd_gettime, twin, &cur));
  yes("it is armed", cur.value.nsec > 0 && cur.value.nsec <= 15000000);
  long child = fork();
  if (child == 0) {
    struct pollfd w = { (int)fd, POLLIN, 0 };
    sys(NR_ppoll, &w, 1, ts(2, 0), 0, 8);
    long r = sys(NR_read, fd, &count, 8);
    quit(r == 8 && count == 1 ? 7 : 3);
  }
  int status = 0;
  sys(NR_wait4, child, &status, 0, 0);
  show("the child read the expiry of the shared timer", (status >> 8) & 255);
  show("the parent finds it taken", sys(NR_read, twin, &count, 8));

  // epoll waits for the expiry, level triggered.
  long ep = sys(NR_epoll_create1, 0);
  struct epoll_event ee = { POLLIN, 0, 0x1234 }, out = { 0, 0, 0 };
  show("epoll_ctl add of a timerfd", sys(NR_epoll_ctl, ep, 1, fd, &ee));
  struct itimerspec pace = ms(0, 25);
  sys(NR_timerfd_settime, fd, 0, &pace, 0);
  before = now_ns();
  show("epoll_pwait for 2 s", sys(NR_epoll_pwait, ep, &out, 1, 2000, 0, 8));
  yes("it waited for the timer", now_ns() - before >= 20000000 && now_ns() - before < 1000000000);
  show_hex("its events", out.events);
  show_hex("its data", out.data);
  show("epoll_pwait again: the count is not taken yet", sys(NR_epoll_pwait, ep, &out, 1, 0, 0, 8));
  sys(NR_read, fd, &count, 8);
  show("epoll_pwait after the read", sys(NR_epoll_pwait, ep, &out, 1, 0, 0, 8));
  sys(NR_close, ep);

  // A time that does not fit is kept as far as the clock goes: the timer is armed and far away.
  struct itimerspec far = { { 0, 0 }, { 0x7fffffffffffffffL, 0 } };
  show("timerfd_settime with the largest number of seconds", sys(NR_timerfd_settime, fd, 0, &far, 0));
  show("timerfd_gettime", sys(NR_timerfd_gettime, fd, &cur));
  yes("the time left is more than a year", cur.value.sec > 365 * 86400);
  show("read of it, non-blocking", sys(NR_read, fd, &count, 8));
  sys(NR_close, twin);
  sys(NR_close, fd);
  sys(NR_close, fc);
  sys(NR_close, fb);
}

static volatile int hits;
static void handler(int sig) { (void)sig; hits++; }
// What a handler with SA_SIGINFO sees of a timer: si_signo, si_code, si_timerid, si_overrun and si_value.
struct siginfo {
  int signo, errno_, code, pad;
  int timerid, overrun;
  long value;
};
static volatile int seen_signo, seen_code, seen_timerid, seen_overrun;
static volatile long seen_value;
static void on_info(int sig, struct siginfo *i, void *uc) {
  (void)sig;
  (void)uc;
  seen_signo = i->signo;
  seen_code = i->code;
  seen_timerid = i->timerid;
  seen_overrun = i->overrun;
  seen_value = i->value;
  hits++;
}
static void timers(void) {
  struct sigevent ev = { 0 };
  int id = -1;
  ev.signo = SIGUSR1;
  ev.notify = SIGEV_SIGNAL;
  show("timer_create with a clock that does not exist", sys(NR_timer_create, 99, &ev, &id));
  show("timer_create with CLOCK_MONOTONIC_RAW", sys(NR_timer_create, 4, &ev, &id));
  show("timer_create with CLOCK_REALTIME_COARSE", sys(NR_timer_create, 5, &ev, &id));
  show("timer_create with CLOCK_MONOTONIC_COARSE", sys(NR_timer_create, 6, &ev, &id));
  show("timer_create with a negative clock", sys(NR_timer_create, -1, &ev, &id));
  show("timer_create with clock 10", sys(NR_timer_create, 10, &ev, &id));
  show("timer_create with clock 12", sys(NR_timer_create, 12, &ev, &id));
  show("timer_create with clock 16", sys(NR_timer_create, 16, &ev, &id));
  long tai = sys(NR_timer_create, 11, &ev, &id);
  show("timer_create with CLOCK_TAI", tai);
  if (tai == 0) sys(NR_timer_delete, id);
  ev.notify = 7;
  show("timer_create with a notification that does not exist", sys(NR_timer_create, CLOCK_MONOTONIC, &ev, &id));
  ev.notify = SIGEV_SIGNAL;
  ev.signo = 65;
  show("timer_create with a signal that does not exist", sys(NR_timer_create, CLOCK_MONOTONIC, &ev, &id));
  ev.signo = SIGUSR1;
  show("timer_create with the timer id at a bad address", sys(NR_timer_create, CLOCK_MONOTONIC, &ev, 8));
  show("timer_create with the sigevent at a bad address", sys(NR_timer_create, CLOCK_MONOTONIC, 8, &id));
  show("timer_create with no clock that exists and the timer id at a bad address", sys(NR_timer_create, 99, &ev, 8));
  ev.notify = 7;
  show("timer_create with a notification that does not exist and the timer id at a bad address", sys(NR_timer_create, CLOCK_MONOTONIC, &ev, 8));
  ev.notify = SIGEV_SIGNAL;
  show("timer_create with the sigevent and the timer id at a bad address", sys(NR_timer_create, CLOCK_MONOTONIC, 8, 8));
  ev.signo = 0;
  show("timer_create with the signal 0", sys(NR_timer_create, CLOCK_MONOTONIC, &ev, &id));
  ev.notify = SIGEV_NONE;
  show("timer_create with SIGEV_NONE and the signal 0", sys(NR_timer_create, CLOCK_MONOTONIC, &ev, &id));
  sys(NR_timer_delete, id);
  ev.notify = SIGEV_SIGNAL;
  ev.signo = SIGUSR1;
  show("timer_create with SIGEV_THREAD_ID of a thread that does not exist", sys(NR_timer_create, CLOCK_MONOTONIC, thread_ev(99999), &id));

  show("sigaction SIGUSR1", sigaction(SIGUSR1, handler, 0, 0));
  show("timer_create with SIGEV_SIGNAL", sys(NR_timer_create, CLOCK_MONOTONIC, &ev, &id));
  yes("the timer id is not negative", id >= 0);
  struct itimerspec cur = ms(5, 5);
  show("timer_gettime of a timer that is not armed", sys(NR_timer_gettime, id, &cur));
  yes("it is all zero", cur.value.sec == 0 && cur.value.nsec == 0 && cur.interval.sec == 0 && cur.interval.nsec == 0);
  show("timer_getoverrun of a timer that has not fired", sys(NR_timer_getoverrun, id));
  struct itimerspec one = ms(0, 20), old = ms(9, 9);
  show("timer_settime relative, 20 ms", sys(NR_timer_settime, id, 0, &one, &old));
  yes("the old value is zero", old.value.sec == 0 && old.value.nsec == 0 && old.interval.sec == 0);
  show("timer_gettime", sys(NR_timer_gettime, id, &cur));
  yes("the time left is above zero and at most 20 ms", cur.value.sec == 0 && cur.value.nsec > 0 && cur.value.nsec <= 20000000);
  sleep_ms(80);
  show("the handler ran after about 80 ms", hits);
  show("timer_getoverrun after one expiry", sys(NR_timer_getoverrun, id));
  show("timer_gettime after the expiry", sys(NR_timer_gettime, id, &cur));
  yes("it is all zero", cur.value.sec == 0 && cur.value.nsec == 0);

  // A periodic timer whose signal is blocked while it expires several times: the overrun counts the signals that were not delivered.
  u64 block = bit(SIGUSR1), was = 0;
  hits = 0;
  struct itimerspec per = ms(10, 10);
  sys(NR_rt_sigprocmask, 0, &block, &was, 8);
  show("timer_settime every 10 ms with the signal blocked", sys(NR_timer_settime, id, 0, &per, 0));
  sleep_ms(75);
  sys(NR_rt_sigprocmask, 1, &block, 0, 8);
  show("the handler ran when the signal was unblocked", hits);
  long over = sys(NR_timer_getoverrun, id);
  yes("the overrun is more than 3 and not more than 8", over > 3 && over <= 8);
  show("timer_settime with zero disarms", sys(NR_timer_settime, id, 0, &(struct itimerspec){ 0 }, &old));
  yes("the old interval is 10 ms", old.interval.nsec == 10000000);

  // An absolute time in the past fires at once.
  struct timespec now;
  sys(NR_clock_gettime, CLOCK_MONOTONIC, &now);
  struct itimerspec past = { { 0, 0 }, { now.sec > 0 ? now.sec - 1 : 0, 1 } };
  hits = 0;
  show("timer_settime absolute, in the past", sys(NR_timer_settime, id, TFD_TIMER_ABSTIME, &past, 0));
  sleep_ms(20);
  show("the handler ran", hits);
  struct itimerspec none_value = ms(0, 0);
  struct itimerspec bad = ms(0, 0);
  bad.value.nsec = 1000000000;
  show("timer_settime with 10^9 ns", sys(NR_timer_settime, id, 0, &bad, 0));
  bad.value.nsec = 0;
  bad.interval.sec = -1;
  show("timer_settime with negative interval seconds", sys(NR_timer_settime, id, 0, &bad, 0));
  show("timer_settime with a flag that does not exist", sys(NR_timer_settime, id, 2, &none_value, 0));
  show("timer_settime with no new value", sys(NR_timer_settime, id, 0, 0, 0));
  show("timer_settime with the flags 0x100", sys(NR_timer_settime, id, 0x100, &none_value, 0));
  show("timer_settime of a timer that does not exist with no new value", sys(NR_timer_settime, 77, 0, 0, 0));
  show("timer_settime of a timer that does not exist with a time that is not valid", sys(NR_timer_settime, 77, 0, &bad, 0));
  show("timer_gettime of a timer that does not exist at a bad address", sys(NR_timer_gettime, 77, 8));
  // The time is set even when the old value cannot be written.
  struct itimerspec hour = ms(0, 0);
  hour.value.sec = 3600;
  show("timer_settime with an old value at a bad address, arming", sys(NR_timer_settime, id, 0, &hour, 8));
  show("timer_gettime", sys(NR_timer_gettime, id, &cur));
  yes("the new time was set", cur.value.sec > 0);
  sys(NR_timer_settime, id, 0, &none_value, 0);
  show("timer_settime with an old value at a bad address", sys(NR_timer_settime, id, 0, &none_value, 8));
  show("timer_gettime at a bad address", sys(NR_timer_gettime, id, 8));
  show("timer_gettime of a timer that does not exist", sys(NR_timer_gettime, 77, &cur));
  show("timer_settime of a timer that does not exist", sys(NR_timer_settime, 77, 0, &none_value, 0));
  show("timer_getoverrun of a timer that does not exist", sys(NR_timer_getoverrun, 77));
  show("timer_delete of a timer that does not exist", sys(NR_timer_delete, 77));

  // What the handler is told: the timer, the value it was created with, the code of a timer.
  struct sigevent valued = { .value = 0x5a5a, .signo = SIGUSR1, .notify = SIGEV_SIGNAL };
  int idv = -1;
  sigaction(SIGUSR1, on_info, SA_SIGINFO, 0);
  show("timer_create with a value", sys(NR_timer_create, CLOCK_MONOTONIC, &valued, &idv));
  hits = 0;
  struct itimerspec tick = ms(0, 10);
  sys(NR_timer_settime, idv, 0, &tick, 0);
  sleep_ms(40);
  show("the handler ran", hits);
  show("si_signo", seen_signo);
  yes("si_code is SI_TIMER, -2", seen_code == -2);
  yes("si_timerid is the timer", seen_timerid == idv);
  show("si_overrun", seen_overrun);
  show_hex("si_value", (u64)seen_value);
  // The signal of a timer that is blocked and expires again before it is taken counts the expiries: the handler is told the overrun, and so is timer_getoverrun.
  u64 usr1 = bit(SIGUSR1);
  struct itimerspec per2 = ms(10, 10);
  hits = 0;
  sys(NR_rt_sigprocmask, 0, &usr1, 0, 8);
  sys(NR_timer_settime, idv, 0, &per2, 0);
  sleep_ms(75);
  sys(NR_rt_sigprocmask, 1, &usr1, 0, 8);
  show("the handler ran once", hits);
  yes("the overrun it was told is more than 3 and not more than 8", seen_overrun > 3 && seen_overrun <= 8);
  yes("timer_getoverrun says the same", sys(NR_timer_getoverrun, idv) == seen_overrun);
  sys(NR_timer_settime, idv, 0, &none_value, 0);
  show("timer_getoverrun after the timer was set again", sys(NR_timer_getoverrun, idv));
  // A signal that waits to be taken is dropped when the timer is armed again, disarmed or deleted.
  sys(NR_rt_sigprocmask, 0, &usr1, 0, 8);
  sys(NR_timer_settime, idv, 0, &tick, 0);
  sleep_ms(40);
  hits = 0;
  show("timer_settime again with the signal waiting", sys(NR_timer_settime, idv, 0, &none_value, 0));
  sys(NR_rt_sigprocmask, 1, &usr1, 0, 8);
  show("the handler did not run", hits);
  sys(NR_rt_sigprocmask, 0, &usr1, 0, 8);
  sys(NR_timer_settime, idv, 0, &tick, 0);
  sleep_ms(40);
  show("timer_delete with the signal waiting", sys(NR_timer_delete, idv));
  sys(NR_rt_sigprocmask, 1, &usr1, 0, 8);
  show("the handler did not run", hits);
  sigaction(SIGUSR1, handler, 0, 0);

  // Without a sigevent the timer sends SIGALRM with its id as the value.
  int ida = -1;
  sigaction(SIGALRM, on_info, SA_SIGINFO, 0);
  show("timer_create with no sigevent, to be armed", sys(NR_timer_create, CLOCK_REALTIME, 0, &ida));
  hits = 0;
  sys(NR_timer_settime, ida, 0, &tick, 0);
  sleep_ms(40);
  show("SIGALRM came", hits);
  show("its signal", seen_signo);
  yes("its value is the timer id", seen_value == ida);
  sys(NR_timer_delete, ida);

  // SIGEV_THREAD is taken as SIGEV_SIGNAL by the kernel, and SIGEV_THREAD_ID names a thread of the process.
  struct sigevent thr = { .signo = SIGUSR1, .notify = SIGEV_THREAD };
  int idt = -1;
  show("timer_create with SIGEV_THREAD", sys(NR_timer_create, CLOCK_MONOTONIC, &thr, &idt));
  hits = 0;
  sys(NR_timer_settime, idt, 0, &tick, 0);
  sleep_ms(40);
  show("the signal came", hits);
  sys(NR_timer_delete, idt);
  long me = sys(NR_gettid);
  show("timer_create with SIGEV_THREAD_ID of this thread", sys(NR_timer_create, CLOCK_MONOTONIC, thread_ev((int)me), &idt));
  hits = 0;
  sys(NR_timer_settime, idt, 0, &tick, 0);
  sleep_ms(40);
  show("the signal came", hits);
  sys(NR_timer_delete, idt);

  // A child has no timers of its parent, and the timers of one process are numbered from zero.
  int idc = -1;
  sys(NR_timer_create, CLOCK_MONOTONIC, &ev, &idc);
  long child = fork();
  if (child == 0) {
    int mine = -1;
    long r = sys(NR_timer_gettime, idc, &cur);
    long c = sys(NR_timer_create, CLOCK_MONOTONIC, &ev, &mine);
    quit(r == -22 && c == 0 && mine == 0 ? 7 : 3);
  }
  int status = 0;
  sys(NR_wait4, child, &status, 0, 0);
  show("the child had no timer of its parent, and its first id is 0", (status >> 8) & 255);
  sys(NR_timer_delete, idc);

  // SIGEV_NONE counts and tells nothing. 
  struct sigevent none = { .notify = SIGEV_NONE };
  int idn = -1;
  show("timer_create with SIGEV_NONE", sys(NR_timer_create, CLOCK_REALTIME, &none, &idn));
  yes("it is another timer", idn >= 0 && idn != id);
  hits = 0;
  struct itimerspec soon = ms(0, 10);
  sys(NR_timer_settime, idn, 0, &soon, 0);
  sleep_ms(40);
  show("no signal came", hits);
  show("timer_gettime of the expired SIGEV_NONE timer", sys(NR_timer_gettime, idn, &cur));
  yes("it is all zero", cur.value.sec == 0 && cur.value.nsec == 0);
  show("timer_delete", sys(NR_timer_delete, idn));
  show("timer_delete again", sys(NR_timer_delete, idn));
  show("timer_gettime of a deleted timer", sys(NR_timer_gettime, idn, &cur));
  int idm = -1;
  show("timer_create with no sigevent", sys(NR_timer_create, CLOCK_MONOTONIC, 0, &idm));
  yes("ids are not reused at once: the new id is above the deleted ones", idm > idn);
  sys(NR_timer_delete, idm);
  sys(NR_timer_delete, id);
}

// A timer that is set again or deleted takes back its own signal and no other: a signal of the same number that another sender left stays, and
// one that waited behind the timer's is the next to be taken.
enum { NR_rt_sigtimedwait = 137, NR_rt_sigqueueinfo = 138, SIGRT = 40 };
// The struct siginfo of the kernel, 128 bytes: si_code at 8 and si_value at 24.
struct wide_info {
  int signo, errno_, code, pad;
  int pid, uid;
  long value;
  char rest[96];
};
static long take(u64 set, struct wide_info *in) {
  struct timespec none = { 0, 0 };
  in->code = 99;
  return sys(NR_rt_sigtimedwait, &set, in, &none, 8);
}
static void code_of(const char *what, const struct wide_info *in) {
  label(what);
  num(in->code);
  end();
}
static u64 waiting(void) {
  u64 m = 0;
  sys(NR_rt_sigpending, &m, 8);
  return m;
}
static void taken_back(void) {
  long me = sys(NR_getpid);
  u64 set = bit(SIGALRM) | bit(SIGRT), old = 0;
  struct wide_info in;
  struct sigevent ev = { 0 };
  struct itimerspec soon = ms(0, 10), off = ms(0, 0);
  int id = -1;
  sys(NR_rt_sigprocmask, 0, &set, &old, 8);
  ev.signo = SIGALRM;
  ev.notify = SIGEV_SIGNAL;
  sys(NR_timer_create, CLOCK_MONOTONIC, &ev, &id);
  sys(NR_timer_settime, id, 0, &soon, 0);
  sleep_ms(40);
  show("the signal of a timer that expired once is taken", take(bit(SIGALRM), &in));
  code_of("its code", &in);
  sys(NR_kill, me, SIGALRM);
  show("timer_settime to no time after a kill of the same signal", sys(NR_timer_settime, id, 0, &off, 0));
  yes("the signal of kill still waits", (waiting() & bit(SIGALRM)) != 0);
  show("timer_delete", sys(NR_timer_delete, id));
  show("the signal of kill is taken", take(bit(SIGALRM), &in));
  code_of("its code", &in);
  // The signal of a timer waits, another instance of its number waits behind it, and the timer is deleted.
  ev.signo = SIGRT;
  sys(NR_timer_create, CLOCK_MONOTONIC, &ev, &id);
  sys(NR_timer_settime, id, 0, &soon, 0);
  sleep_ms(40);
  struct wide_info q = { 0, 0, -1, 0, 0, 0, 5, { 0 } };
  show("sigqueue behind the signal of a timer", sys(NR_rt_sigqueueinfo, me, SIGRT, &q));
  sys(NR_timer_delete, id);
  show("after the timer is deleted, a signal is taken", take(bit(SIGRT), &in));
  code_of("its code", &in);
  show("its value", in.value);
  show("then none", take(bit(SIGRT), &in));
  // The signal of a timer waits and the timer is set to no time.
  sys(NR_timer_create, CLOCK_MONOTONIC, &ev, &id);
  sys(NR_timer_settime, id, 0, &soon, 0);
  sleep_ms(40);
  sys(NR_timer_settime, id, 0, &off, 0);
  show("the signal of a timer that was set to no time while it waited", take(bit(SIGRT), &in));
  // Two timers of one signal expire while it is blocked: each has its own signal.
  int second = -1;
  ev.value = 1;
  sys(NR_timer_settime, id, 0, &soon, 0);
  ev.value = 2;
  sys(NR_timer_create, CLOCK_MONOTONIC, &ev, &second);
  sys(NR_timer_settime, second, 0, &soon, 0);
  sleep_ms(40);
  show("two timers of one signal: the first signal", take(bit(SIGRT), &in));
  show("the second", take(bit(SIGRT), &in));
  show("then none", take(bit(SIGRT), &in));
  sys(NR_timer_delete, id);
  sys(NR_timer_delete, second);
  sys(NR_rt_sigprocmask, 2, &old, 0, 8);
}

// execve ends the POSIX timers of the process: the signal of a timer that waits is gone with it, and a signal of the same number that another sender
// left stays, as the mask that blocks it does.
static void after_exec(void) {
  struct wide_info in;
  show("after execve, a signal is taken", take(bit(SIGRT), &in));
  code_of("its code", &in);
  show("its value", in.value);
  show("then none", take(bit(SIGRT), &in));
}
static void ended_by_exec(void) {
  long pid = fork();
  if (pid == 0) {
    long me = sys(NR_getpid);
    u64 set = bit(SIGRT);
    struct sigevent ev = { 0 };
    struct itimerspec soon = ms(0, 10);
    int id = -1;
    sys(NR_rt_sigprocmask, 0, &set, 0, 8);
    ev.signo = SIGRT;
    ev.notify = SIGEV_SIGNAL;
    sys(NR_timer_create, CLOCK_MONOTONIC, &ev, &id);
    sys(NR_timer_settime, id, 0, &soon, 0);
    sleep_ms(40);
    struct wide_info q = { 0, 0, -1, 0, 0, 0, 7, { 0 } };
    sys(NR_rt_sigqueueinfo, me, SIGRT, &q);
    char *args[] = { "/bin/timers", "exec", 0 };
    char *none[] = { 0 };
    sys(NR_execve, "/bin/timers", args, none);
    quit(99);
  }
  int status = -1;
  sys(NR_wait4, pid, &status, 0, 0);
  show_hex("the process that ran execve ended with", (u64)status);
}

int main(int argc, char **argv, char **envp) {
  (void)envp;
  if (argc > 1 && same(argv[1], "exec")) {
    after_exec();
    return 0;
  }
  timerfd();
  timers();
  taken_back();
  ended_by_exec();
  return 0;
}
