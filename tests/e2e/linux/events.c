// Waiting for events, the way an event loop of a language runtime does: ppoll with a timeout.
#include "sys.h"

struct pollfd {
  int fd;
  short events, revents;
};
enum { POLLIN = 1, POLLOUT = 4, POLLERR = 8, POLLHUP = 16, POLLNVAL = 32 };

static long now_ns(void) {
  struct timespec t;
  sys(NR_clock_gettime, 1, &t);
  return t.sec * 1000000000 + t.nsec;
}
static long wait_for(struct pollfd *p, long n, long ms, u64 mask_address) {
  struct timespec t = { ms / 1000, ms % 1000 * 1000000 };
  return sys(NR_ppoll, p, n, ms < 0 ? 0 : (long)&t, mask_address, 8);
}

static void ppoll_timeouts(void) {
  int fds[2];
  sys(NR_pipe2, fds, 0);
  struct pollfd p = { fds[0], POLLIN, 0 };
  long before = now_ns();
  show("ppoll of an empty pipe for 30 ms", wait_for(&p, 1, 30, 0));
  yes("it waited at least 30 ms", now_ns() - before >= 30000000);
  yes("it did not wait long past that", now_ns() - before < 2000000000);
  show_hex("revents", (u16)p.revents);
  show("ppoll of an empty pipe for 0 ms", wait_for(&p, 1, 0, 0));
  // A child writes after 20 ms: the wait ends then, well before its 5 seconds.
  // The time is read before the child starts, so that its 20 ms cannot begin before it.
  before = now_ns();
  long pid = fork();
  if (pid == 0) {
    sleep_ms(20);
    sys(NR_write, fds[1], "x", 1);
    quit(0);
  }
  show("ppoll for 5 s while a child writes after 20 ms", wait_for(&p, 1, 5000, 0));
  yes("it returned long before the 5 seconds", now_ns() - before < 3000000000);
  yes("it waited for the write", now_ns() - before >= 20000000);
  show_hex("revents", (u16)p.revents);
  int status;
  sys(NR_wait4, pid, &status, 0, 0);
  show("ppoll of a pipe that holds data", wait_for(&p, 1, 5000, 0));
  struct timespec left = { 5, 0 };
  show("ppoll with a timeout that is not used up", sys(NR_ppoll, &p, 1, &left, 0, 8));
  yes("the timeout was changed", left.sec != 5 || left.nsec != 0);
  char c;
  sys(NR_read, fds[0], &c, 1);
  // The write end closes: the read end reports a hang-up at once.
  sys(NR_close, fds[1]);
  show("ppoll of a pipe whose writer is gone", wait_for(&p, 1, 5000, 0));
  show_hex("revents", (u16)p.revents);
  // Two descriptors, one ready; a closed one; a negative one that is skipped.
  int q[2];
  sys(NR_pipe2, q, 0);
  struct pollfd two[3] = { { q[0], POLLIN, 0 }, { q[1], POLLOUT, 0 }, { -1, POLLIN, 0 } };
  show("ppoll of a pipe to read and one to write", wait_for(two, 3, 100, 0));
  show_hex("the read end", (u16)two[0].revents);
  show_hex("the write end", (u16)two[1].revents);
  struct pollfd bad = { 99, POLLIN, 0 };
  show("ppoll of a descriptor that is closed", wait_for(&bad, 1, 100, 0));
  show_hex("revents", (u16)bad.revents);
  int file = (int)sys(NR_openat, AT_FDCWD, "/file.txt", 0, 0);
  struct pollfd f = { file, POLLIN | POLLOUT, 0 };
  show("ppoll of a file", wait_for(&f, 1, 100, 0));
  show_hex("revents", (u16)f.revents);
  // Nothing to wait for but time: no descriptors.
  before = now_ns();
  show("ppoll of no descriptors for 30 ms", wait_for(0, 0, 30, 0));
  yes("it waited at least 30 ms", now_ns() - before >= 30000000);
  struct timespec bad_time = { 0, 1000000000 };
  show("ppoll with a bad number of nanoseconds", sys(NR_ppoll, &p, 1, &bad_time, 0, 8));
  bad_time.sec = -1;
  bad_time.nsec = 0;
  show("ppoll with negative seconds", sys(NR_ppoll, &p, 1, &bad_time, 0, 8));
  show("ppoll with a timeout at a bad address", sys(NR_ppoll, &p, 1, 8, 0, 8));
  // The mask a call brings: the same as the process has.
  u64 mask = 0;
  sys(NR_rt_sigprocmask, 0, 0, &mask, 8);
  show("ppoll with the signal mask the process has", wait_for(two, 3, 100, (u64)&mask));
  show("ppoll with a mask of a size that is not the kernel's", sys(NR_ppoll, two, 3, 0, &mask, 4));
  show("ppoll with a bad mask address", wait_for(two, 3, 100, 8));
}

// A signal that interrupts a wait for events: the call fails with EINTR, or it goes on when the handler asked for a restart.
static volatile long signals;
static void on_alarm(int sig) { (void)sig; signals++; }
static void interrupted(void) {
  int fds[2];
  sys(NR_pipe2, fds, 0);
  struct pollfd p = { fds[0], POLLIN, 0 };
  sigaction(SIGUSR1, on_alarm, 0, 0);
  long pid = send_signals(SIGUSR1);
  show("ppoll interrupted by a signal", wait_for(&p, 1, 5000, 0));
  stop_signals(pid);
  yes("the handler ran", signals > 0);
}

// The real-time interval timer (alarm and setitimer): it sends SIGALRM when its time is up, once or at every interval, and a sleeping or a computing
// process is interrupted by it.
struct itimerval { long interval_sec, interval_usec, value_sec, value_usec; };
enum { ITIMER_REAL = 0, ITIMER_VIRTUAL = 1, SIGALRM = 14 };
static long timer_set(long interval_us, long value_us, struct itimerval *old) {
  struct itimerval v = { interval_us / 1000000, interval_us % 1000000, value_us / 1000000, value_us % 1000000 };
  return sys(NR_setitimer, ITIMER_REAL, &v, old);
}
static void timers(void) {
  struct itimerval now = { 7, 7, 7, 7 };
  show("getitimer", sys(NR_getitimer, ITIMER_REAL, &now));
  show("no interval", now.interval_sec * 1000000 + now.interval_usec);
  show("no time left", now.value_sec * 1000000 + now.value_usec);
  signals = 0;
  sigaction(SIGALRM, on_alarm, 0, 0);
  long before = now_ns();
  show("setitimer for 40 ms", timer_set(0, 40000, 0));
  struct timespec nap = { 5, 0 };
  show("a sleep of 5 s is interrupted by the timer", sys(NR_nanosleep, &nap, 0));
  show("the handler ran", signals);
  yes("after at least 40 ms", now_ns() - before >= 40000000);
  yes("and well before the 5 seconds", now_ns() - before < 2000000000);
  show("getitimer after it ran", sys(NR_getitimer, ITIMER_REAL, &now));
  show("nothing is left", now.value_sec * 1000000 + now.value_usec);
  // The old value: what was left, and the interval.
  timer_set(25000, 5000000, 0);
  show("setitimer with the old value", timer_set(0, 0, &now));
  yes("the old interval", now.interval_sec * 1000000 + now.interval_usec == 25000);
  yes("what was left is below 5 s and above 4 s", now.value_sec * 1000000 + now.value_usec < 5000000 && now.value_sec * 1000000 + now.value_usec > 4000000);
  show("getitimer after the timer was cleared", sys(NR_getitimer, ITIMER_REAL, &now));
  show("nothing is left", now.value_sec * 1000000 + now.value_usec);
  // An interval: the signal comes again and again.
  signals = 0;
  timer_set(20000, 20000, 0);
  while (signals < 3) {
    nap.sec = 0;
    nap.nsec = 500000000;
    sys(NR_nanosleep, &nap, 0);
  }
  timer_set(0, 0, 0);
  yes("three signals came from the interval", signals >= 3);
  // A computing process is interrupted, and so is a wait for events.
  signals = 0;
  timer_set(0, 20000, 0);
  while (!signals) {}
  yes("a busy loop saw the signal", signals == 1);
  int fds[2];
  sys(NR_pipe2, fds, 0);
  struct pollfd p = { fds[0], POLLIN, 0 };
  timer_set(0, 20000, 0);
  show("ppoll is interrupted by the timer", wait_for(&p, 1, 5000, 0));
  // A new process has no timer.
  timer_set(0, 9000000, 0);
  long pid = fork();
  if (pid == 0) {
    sys(NR_getitimer, ITIMER_REAL, &now);
    show("the child has no time left", now.value_sec * 1000000 + now.value_usec);
    quit(0);
  }
  int status;
  sys(NR_wait4, pid, &status, 0, 0);
  timer_set(0, 0, 0);
  struct itimerval bad = { 0, 1000000, 0, 0 };
  show("setitimer with a bad microsecond count", sys(NR_setitimer, ITIMER_REAL, &bad, 0));
  bad.interval_usec = 0;
  bad.value_usec = -1;
  show("setitimer with a negative microsecond count", sys(NR_setitimer, ITIMER_REAL, &bad, 0));
  bad.value_usec = 0;
  bad.value_sec = -1;
  show("setitimer with negative seconds", sys(NR_setitimer, ITIMER_REAL, &bad, 0));
  show("setitimer of a timer that does not exist", sys(NR_setitimer, 3, &bad, 0));
  show("getitimer of a timer that does not exist", sys(NR_getitimer, 3, &bad));
  show("setitimer from a bad address", sys(NR_setitimer, ITIMER_REAL, 8, 0));
  show("setitimer to a bad address", sys(NR_setitimer, ITIMER_REAL, &now, 8));
  show("getitimer to a bad address", sys(NR_getitimer, ITIMER_REAL, 8));
  show("setitimer without a new value", sys(NR_setitimer, ITIMER_REAL, 0, &now));
  yes("it leaves the timer as it was", now.value_sec == 0);
}

// eventfd: a counter that is read as a whole, or by one with EFD_SEMAPHORE, and that a poll sees when it is not zero.
enum { EFD_SEMAPHORE = 1, EFD_NONBLOCK = 04000, EFD_CLOEXEC = 02000000 };
static long put_count(int fd, u64 v) { return sys(NR_write, fd, &v, 8); }
static void eventfds(void) {
  u64 v = 0;
  int fd = (int)sys(NR_eventfd2, 0, EFD_NONBLOCK);
  yes("eventfd2", fd >= 0);
  show_oct("F_GETFL", (u64)sys(NR_fcntl, fd, F_GETFL));
  show("read of a counter that is zero", sys(NR_read, fd, &v, 8));
  struct pollfd p = { fd, POLLIN | POLLOUT, 0 };
  show("ppoll of a counter that is zero", wait_for(&p, 1, 0, 0));
  show_hex("revents", (u16)p.revents);
  show("write 3", put_count(fd, 3));
  show("write 4", put_count(fd, 4));
  show("ppoll of a counter that is not zero", wait_for(&p, 1, 0, 0));
  show_hex("revents", (u16)p.revents);
  show("read", sys(NR_read, fd, &v, 8));
  show("the counter was 7", v);
  show("read again", sys(NR_read, fd, &v, 8));
  show("read into a buffer of 4", sys(NR_read, fd, &v, 4));
  put_count(fd, 1);
  show("read into a buffer of 4 with a count", sys(NR_read, fd, &v, 4));
  put_count(fd, 2);
  v = 0;
  show("read into a buffer of 16", sys(NR_read, fd, &v, 16));
  show("the counter", v);
  show("write of 4 bytes", sys(NR_write, fd, &v, 4));
  show("write of 16 bytes", sys(NR_write, fd, &v, 16));
  show("write of the largest value", put_count(fd, ~0ul));
  sys(NR_read, fd, &v, 8);
  show("write of the largest value a counter holds", put_count(fd, ~0ul - 1));
  show("write of 1 to a full counter", put_count(fd, 1));
  p.revents = 0;
  show("ppoll of a full counter", wait_for(&p, 1, 0, 0));
  show_hex("revents", (u16)p.revents);
  show("read of a full counter", sys(NR_read, fd, &v, 8));
  show("the counter was the largest", v == ~0ul - 1);
  show("write to a bad address", sys(NR_write, fd, 8, 8));
  show("read into a bad address", (put_count(fd, 1), sys(NR_read, fd, 8, 8)));
  show("lseek", sys(NR_lseek, fd, 0, 0));
  sys(NR_close, fd);
  fd = (int)sys(NR_eventfd2, 5, EFD_NONBLOCK | EFD_SEMAPHORE);
  for (int i = 0; i < 6; i++) {
    v = 0;
    long r = sys(NR_read, fd, &v, 8);
    label("a semaphore read");
    result(r);
    say(" of ");
    num((long)v);
    end();
  }
  sys(NR_close, fd);
  show("eventfd2 with a flag that does not exist", sys(NR_eventfd2, 0, 0x40000000));
  fd = (int)sys(NR_eventfd2, 0, EFD_CLOEXEC);
  show("F_GETFD of EFD_CLOEXEC", sys(NR_fcntl, fd, F_GETFD));
  show_oct("F_GETFL of a blocking counter", (u64)sys(NR_fcntl, fd, F_GETFL));
  long before = now_ns();
  long pid = fork();
  if (pid == 0) {
    sleep_ms(20);
    put_count(fd, 9);
    quit(0);
  }
  show("a blocking read waits for a write", sys(NR_read, fd, &v, 8));
  yes("it waited", now_ns() - before >= 20000000);
  show("the counter", v);
  int status;
  sys(NR_wait4, pid, &status, 0, 0);
  sys(NR_close, fd);
}

// epoll: a set of descriptors to wait for, level-triggered. It watches open files, not numbers.
struct epoll_event { u32 events, pad; u64 data; };
enum { EPOLL_CTL_ADD = 1, EPOLL_CTL_DEL = 2, EPOLL_CTL_MOD = 3, EPOLLONESHOT_ = 1u << 30 };
static long epoll_wait_for(int ep, struct epoll_event *e, long max, long ms) { return sys(NR_epoll_pwait, ep, e, max, ms, 0, 8); }
static long epoll_add(int ep, int fd, u32 events, u64 data) {
  struct epoll_event e = { events, 0, data };
  return sys(NR_epoll_ctl, ep, EPOLL_CTL_ADD, fd, &e);
}
static void show_event(const char *what, struct epoll_event *e) {
  label(what);
  hex(e->events);
  say(" data ");
  hex(e->data);
  end();
}
static void epolls(void) {
  int ep = (int)sys(NR_epoll_create1, 0);
  yes("epoll_create1", ep >= 0);
  show("epoll_create1 with a flag that does not exist", sys(NR_epoll_create1, 0x40000000));
  int cloexec = (int)sys(NR_epoll_create1, EFD_CLOEXEC);
  show("F_GETFD of EPOLL_CLOEXEC", sys(NR_fcntl, cloexec, F_GETFD));
  sys(NR_close, cloexec);
  int fds[2];
  sys(NR_pipe2, fds, 0);
  struct epoll_event out[4] = { { 0, 0, 0 } };
  show("add the read end of a pipe", epoll_add(ep, fds[0], POLLIN, 0x1111));
  show("add it again", epoll_add(ep, fds[0], POLLIN, 0x1111));
  show("epoll_pwait with nothing ready", epoll_wait_for(ep, out, 4, 0));
  sys(NR_write, fds[1], "ab", 2);
  show("epoll_pwait with data in the pipe", epoll_wait_for(ep, out, 4, 0));
  show_event("the event", &out[0]);
  show("epoll_pwait again: the level stays", epoll_wait_for(ep, out, 4, 100));
  char c[8];
  sys(NR_read, fds[0], c, 8);
  show("epoll_pwait after the read", epoll_wait_for(ep, out, 4, 0));
  // Events: a change with MOD, the write end, a hang-up.
  int q[2];
  sys(NR_pipe2, q, 0);
  show("add the write end of a pipe for writing", epoll_add(ep, q[1], POLLOUT, 0x2222));
  show("epoll_pwait: the write end is ready", epoll_wait_for(ep, out, 4, 0));
  show_event("the event", &out[0]);
  struct epoll_event e = { POLLIN, 0, 0x3333 };
  show("MOD to read events", sys(NR_epoll_ctl, ep, EPOLL_CTL_MOD, q[1], &e));
  show("epoll_pwait: nothing to read from the write end", epoll_wait_for(ep, out, 4, 0));
  show("DEL", sys(NR_epoll_ctl, ep, EPOLL_CTL_DEL, q[1], 0));
  show("DEL again", sys(NR_epoll_ctl, ep, EPOLL_CTL_DEL, q[1], 0));
  show("MOD of a descriptor that is not in the set", sys(NR_epoll_ctl, ep, EPOLL_CTL_MOD, q[1], &e));
  sys(NR_close, fds[1]);
  show("epoll_pwait after the writer closed", epoll_wait_for(ep, out, 4, 0));
  show_event("the event", &out[0]);
  // The errors.
  int file = (int)sys(NR_openat, AT_FDCWD, "/file.txt", 0, 0);
  show("add a file", epoll_add(ep, file, POLLIN, 1));
  show("add a closed descriptor", epoll_add(ep, 99, POLLIN, 1));
  show("add to a closed epoll descriptor", epoll_add(99, q[0], POLLIN, 1));
  show("add the epoll descriptor to itself", epoll_add(ep, ep, POLLIN, 1));
  show("add to a descriptor that is no epoll", epoll_add(q[0], q[1], POLLIN, 1));
  show("an event at a bad address", sys(NR_epoll_ctl, ep, EPOLL_CTL_ADD, q[0], 8));
  show("an operation that does not exist", sys(NR_epoll_ctl, ep, 9, q[0], &e));
  show("epoll_pwait for 0 events", epoll_wait_for(ep, out, 0, 0));
  show("epoll_pwait for -1 events", epoll_wait_for(ep, out, -1, 0));
  show("epoll_pwait of a descriptor that is no epoll", epoll_wait_for(q[0], out, 4, 0));
  show("epoll_pwait of a closed descriptor", epoll_wait_for(99, out, 4, 0));
  // One event at a time, and EPOLLONESHOT.
  int r[2];
  sys(NR_pipe2, r, 0);
  int ep2 = (int)sys(NR_epoll_create1, 0);
  epoll_add(ep2, r[0], POLLIN | EPOLLONESHOT_, 0x4444);
  sys(NR_write, r[1], "x", 1);
  show("a one-shot event", epoll_wait_for(ep2, out, 4, 0));
  show_event("the event", &out[0]);
  show("a one-shot event is not reported again", epoll_wait_for(ep2, out, 4, 0));
  e.events = POLLIN | EPOLLONESHOT_;
  e.data = 0x5555;
  sys(NR_epoll_ctl, ep2, EPOLL_CTL_MOD, r[0], &e);
  show("MOD arms it again", epoll_wait_for(ep2, out, 4, 0));
  show_event("the event", &out[0]);
  // A descriptor that is closed leaves the set.
  sys(NR_close, r[0]);
  sys(NR_close, r[1]);
  show("epoll_pwait after the watched descriptors were closed", epoll_wait_for(ep2, out, 4, 0));
  // Many events at once, and a maximum.
  int a[2], b[2];
  sys(NR_pipe2, a, 0);
  sys(NR_pipe2, b, 0);
  int ep3 = (int)sys(NR_epoll_create1, 0);
  epoll_add(ep3, a[0], POLLIN, 0xa);
  epoll_add(ep3, b[0], POLLIN, 0xb);
  sys(NR_write, a[1], "x", 1);
  sys(NR_write, b[1], "x", 1);
  show("two events", epoll_wait_for(ep3, out, 4, 0));
  yes("both of them", (out[0].data == 0xa && out[1].data == 0xb) || (out[0].data == 0xb && out[1].data == 0xa));
  show("one event of two", epoll_wait_for(ep3, out, 1, 0));
  // Waiting: for the time, and for a write.
  int w[2];
  sys(NR_pipe2, w, 0);
  int ep4 = (int)sys(NR_epoll_create1, 0);
  epoll_add(ep4, w[0], POLLIN, 0x7);
  long before = now_ns();
  show("epoll_pwait for 30 ms", epoll_wait_for(ep4, out, 4, 30));
  yes("it waited at least 30 ms", now_ns() - before >= 30000000);
  long pid = fork();
  if (pid == 0) {
    sleep_ms(20);
    sys(NR_write, w[1], "x", 1);
    quit(0);
  }
  before = now_ns();
  show("epoll_pwait for 5 s while a child writes", epoll_wait_for(ep4, out, 4, 5000));
  yes("it returned long before the 5 seconds", now_ns() - before < 3000000000);
  int status;
  sys(NR_wait4, pid, &status, 0, 0);
  // An eventfd and an epoll descriptor in an epoll set.
  int ev = (int)sys(NR_eventfd2, 0, EFD_NONBLOCK);
  int ep5 = (int)sys(NR_epoll_create1, 0);
  epoll_add(ep5, ev, POLLIN, 0x8);
  show("epoll_pwait of an eventfd that is zero", epoll_wait_for(ep5, out, 4, 0));
  put_count(ev, 1);
  show("epoll_pwait of an eventfd that is not", epoll_wait_for(ep5, out, 4, 0));
  int outer = (int)sys(NR_epoll_create1, 0);
  show("add an epoll descriptor to another", epoll_add(outer, ep5, POLLIN, 0x9));
  show("epoll_pwait of the outer set", epoll_wait_for(outer, out, 4, 0));
  show_event("the event", &out[0]);
  // The signal mask a call brings.
  u64 mask = 0;
  sys(NR_rt_sigprocmask, 0, 0, &mask, 8);
  show("epoll_pwait with the signal mask the process has", sys(NR_epoll_pwait, ep5, out, 4, 0, &mask, 8));
  show("epoll_pwait with a mask of the wrong size", sys(NR_epoll_pwait, ep5, out, 4, 0, &mask, 4));
  show("epoll_pwait into a bad address", sys(NR_epoll_pwait, ep5, 8, 4, 0, 0, 8));
}

// pselect6: the same wait as ppoll, over sets of descriptors as bit maps.
static long select_for(int n, u64 *r, u64 *w, u64 *x, long ms, u64 *mask_pair) {
  struct timespec t = { ms / 1000, ms % 1000 * 1000000 };
  return sys(NR_pselect6, n, r, w, x, ms < 0 ? 0 : (long)&t, mask_pair);
}
static void selects(void) {
  int fds[2];
  sys(NR_pipe2, fds, 0);
  u64 r = 1ul << fds[0], w = 1ul << fds[1], x = 0;
  show("pselect6 of an empty pipe and a write end", select_for(fds[1] + 1, &r, &w, &x, 0, 0));
  show_hex("the read set", r);
  show_hex("the write set", w);
  sys(NR_write, fds[1], "x", 1);
  r = 1ul << fds[0];
  w = 0;
  show("pselect6 of a pipe with data", select_for(fds[1] + 1, &r, &w, 0, 0, 0));
  show_hex("the read set", r);
  r = 1ul << fds[0];
  char c;
  sys(NR_read, fds[0], &c, 1);
  long before = now_ns();
  show("pselect6 of an empty pipe for 30 ms", select_for(fds[1] + 1, &r, 0, 0, 30, 0));
  yes("it waited at least 30 ms", now_ns() - before >= 30000000);
  show_hex("the read set is cleared", r);
  long pid = fork();
  if (pid == 0) {
    sleep_ms(20);
    sys(NR_write, fds[1], "x", 1);
    quit(0);
  }
  r = 1ul << fds[0];
  before = now_ns();
  show("pselect6 for 5 s while a child writes", select_for(fds[1] + 1, &r, 0, 0, 5000, 0));
  yes("it returned long before the 5 seconds", now_ns() - before < 3000000000);
  int status;
  sys(NR_wait4, pid, &status, 0, 0);
  struct timespec t = { 5, 0 };
  r = 1ul << fds[0];
  show("pselect6 with a timeout that is not used up", sys(NR_pselect6, fds[1] + 1, &r, 0, 0, &t, 0));
  yes("the timeout was changed", t.sec != 5 || t.nsec != 0);
  sys(NR_read, fds[0], &c, 1);
  sys(NR_close, fds[1]);
  r = 1ul << fds[0];
  show("pselect6 of a pipe whose writer is gone", select_for(fds[0] + 1, &r, 0, 0, 100, 0));
  show_hex("the read set", r);
  r = 1ul << 50;
  show("pselect6 of a descriptor that is closed", select_for(51, &r, 0, 0, 0, 0));
  show("pselect6 of no descriptors for 30 ms", select_for(0, 0, 0, 0, 30, 0));
  show("pselect6 of a negative number of descriptors", sys(NR_pselect6, -1, 0, 0, 0, 0, 0));
  r = 1;
  show("pselect6 with a bad address for the read set", sys(NR_pselect6, 1, 8, 0, 0, 0, 0));
  t.sec = 0;
  t.nsec = 1000000000;
  show("pselect6 with a bad timeout", sys(NR_pselect6, 1, &r, 0, 0, &t, 0));
  u64 pair[2] = { 0, 8 };
  u64 mask = 0;
  sys(NR_rt_sigprocmask, 0, 0, &mask, 8);
  pair[0] = (u64)&mask;
  r = 1ul << fds[0];
  show("pselect6 with the signal mask the process has", select_for(fds[0] + 1, &r, 0, 0, 0, pair));
  pair[1] = 4;
  show("pselect6 with a mask of the wrong size", select_for(fds[0] + 1, &r, 0, 0, 0, pair));
}

// A pair of connected local stream sockets: two pipes, one each way, that can be shut down one way at a time.
enum { AF_UNIX_ = 1, SOCK_STREAM_ = 1, SOCK_NONBLOCK_ = 04000, SOCK_CLOEXEC_ = 02000000, SHUT_RD_ = 0, SHUT_WR_ = 1, SHUT_RDWR_ = 2 };
static void socket_pairs(void) {
  int sv[2] = { -1, -1 };
  show("socketpair", sys(NR_socketpair, AF_UNIX_, SOCK_STREAM_, 0, sv));
  yes("two new descriptors", sv[0] >= 0 && sv[1] == sv[0] + 1);
  show_oct("F_GETFL", (u64)sys(NR_fcntl, sv[0], F_GETFL));
  show("F_GETFD", sys(NR_fcntl, sv[0], F_GETFD));
  struct stat st;
  sys(NR_fstat, sv[0], &st);
  show_oct("the mode", st.mode);
  show("lseek", sys(NR_lseek, sv[0], 0, 0));
  show("pread", sys(NR_pread64, sv[0], &st, 1, 0));
  sigaction(SIGPIPE, (void *)1, 0, 0);
  char buf[16];
  struct pollfd p = { sv[0], POLLIN | POLLOUT, 0 };
  show("ppoll of a new socket", wait_for(&p, 1, 0, 0));
  show_hex("revents", (u16)p.revents);
  show("write 5 to the first", sys(NR_write, sv[0], "hello", 5));
  show("ppoll of the first: nothing to read", wait_for(&p, 1, 0, 0));
  show_hex("revents", (u16)p.revents);
  struct pollfd q = { sv[1], POLLIN, 0 };
  show("ppoll of the second: data", wait_for(&q, 1, 0, 0));
  show_hex("revents", (u16)q.revents);
  int n = 0;
  show("FIONREAD of the second", sys(NR_ioctl, sv[1], 0x541b, &n));
  show("the count", n);
  show_text("read 3 of the second", buf, sys(NR_read, sv[1], buf, 3));
  show_text("read the rest", buf, sys(NR_read, sv[1], buf, 16));
  show("write 4 to the second", sys(NR_write, sv[1], "back", 4));
  show_text("read of the first", buf, sys(NR_read, sv[0], buf, 16));
  struct { const void *base; u64 len; } v[2] = { { "ab", 2 }, { "cd", 2 } };
  show("writev to the first", sys(NR_writev, sv[0], v, 2));
  char x[3], y[8];
  struct { void *base; u64 len; } r[2] = { { x, 3 }, { y, 8 } };
  show("readv of the second", sys(NR_readv, sv[1], r, 2));
  show_text("part 1", x, 3);
  // Shutdown: one way at a time.
  show("shutdown of the writing of the first", sys(NR_shutdown, sv[0], SHUT_WR_));
  show("read of the second after it: the end", sys(NR_read, sv[1], buf, 16));
  show("write of the first after it", sys(NR_write, sv[0], "x", 1));
  show("write of the second still goes", sys(NR_write, sv[1], "yz", 2));
  show_text("read of the first", buf, sys(NR_read, sv[0], buf, 16));
  show("shutdown of the reading of the second", sys(NR_shutdown, sv[1], SHUT_RD_));
  show("read of the second after it", sys(NR_read, sv[1], buf, 16));
  show("write of the first to the second after that", sys(NR_write, sv[0], "x", 1));
  show("shutdown with a bad way", sys(NR_shutdown, sv[0], 3));
  show("shutdown of a pipe", (sys(NR_pipe2, &sv[0], 0), sys(NR_shutdown, 1, SHUT_WR_)));
  sys(NR_close, sv[0]);
  sys(NR_close, sv[1]);
  // A pair that closes: the end, then a broken pipe.
  show("socketpair with the flags", sys(NR_socketpair, AF_UNIX_, SOCK_STREAM_ | SOCK_NONBLOCK_ | SOCK_CLOEXEC_, 0, sv));
  show_oct("F_GETFL", (u64)sys(NR_fcntl, sv[0], F_GETFL));
  show("F_GETFD", sys(NR_fcntl, sv[0], F_GETFD));
  show("read of a socket with nothing to read", sys(NR_read, sv[0], buf, 16));
  p.fd = sv[0];
  sys(NR_write, sv[1], "last", 4);
  sys(NR_close, sv[1]);
  show("ppoll after the peer closed with data in it", wait_for(&p, 1, 0, 0));
  show_hex("revents", (u16)p.revents);
  show_text("read the data", buf, sys(NR_read, sv[0], buf, 16));
  show("read: the end", sys(NR_read, sv[0], buf, 16));
  show("ppoll after the peer closed", wait_for(&p, 1, 0, 0));
  show_hex("revents", (u16)p.revents);
  show("write to a closed peer", sys(NR_write, sv[0], "x", 1));
  sys(NR_close, sv[0]);
  // A blocking read waits for the other process.
  sys(NR_socketpair, AF_UNIX_, SOCK_STREAM_, 0, sv);
  long before = now_ns();
  long pid = fork();
  if (pid == 0) {
    sys(NR_close, sv[0]);
    sleep_ms(20);
    sys(NR_write, sv[1], "late", 4);
    quit(0);
  }
  sys(NR_close, sv[1]);
  show_text("a blocking read waits for the child", buf, sys(NR_read, sv[0], buf, 16));
  yes("it waited", now_ns() - before >= 20000000);
  show("then the child closes: the end", sys(NR_read, sv[0], buf, 16));
  int status;
  sys(NR_wait4, pid, &status, 0, 0);
  // Epoll and the socket.
  int ep = (int)sys(NR_epoll_create1, 0);
  sys(NR_socketpair, AF_UNIX_, SOCK_STREAM_, 0, sv);
  struct epoll_event e = { POLLIN, 0, 0x77 }, out[2];
  sys(NR_epoll_ctl, ep, EPOLL_CTL_ADD, sv[0], &e);
  show("epoll of a socket with nothing to read", epoll_wait_for(ep, out, 2, 0));
  sys(NR_write, sv[1], "x", 1);
  show("epoll of a socket with data", epoll_wait_for(ep, out, 2, 0));
  show("a socket of another domain", sys(NR_socketpair, 2, SOCK_STREAM_, 0, sv));
  show("a socket of another type", sys(NR_socketpair, AF_UNIX_, 99, 0, sv));
  show("a socketpair into a bad address", sys(NR_socketpair, AF_UNIX_, SOCK_STREAM_, 0, 8));
  show("a socketpair with a protocol it does not have", sys(NR_socketpair, AF_UNIX_, SOCK_STREAM_, 5, sv));
}

// No raw socket of a protocol: it needs a privilege, which the layer does not give.
static void socket_kinds(void) {
  static const struct { const char *name; int family, type, protocol; } kinds[] = {
    { "family 0", 0, 1, 0 },
    { "a family past the last one", 46, 1, 0 },
    { "local, type 0", 1, 0, 0 },
    { "local, type 4", 1, 4, 0 },
    { "local, type 0, protocol 5", 1, 0, 5 },
    { "local, type 10, protocol 5", 1, 10, 5 },
    { "local, type 11", 1, 11, 0 },
    { "local, raw", 1, 3, 0 },
    { "local, stream, protocol 1", 1, 1, 1 },
    { "internet, type 0", 2, 0, 0 },
    { "internet, type 11", 2, 11, 0 },
    { "internet, type 75", 2, 75, 0 },
    { "internet, seqpacket", 2, 5, 0 },
    { "internet, type 0, protocol -1", 2, 0, -1 },
    { "internet, type 0, protocol 263", 2, 0, 263 },
    { "internet, stream, protocol -1", 2, 1, -1 },
    { "internet, datagram, protocol 263", 2, 2, 263 },
    { "internet, raw, protocol 263", 2, 3, 263 },
    { "internet 6, seqpacket, protocol 1000", 10, 5, 1000 },
    { "internet 6, type 10", 10, 10, 0 },
    { "internet, raw, no protocol", 2, 3, 0 },
    { "internet, datagram", 2, 2, 0 },
    { "internet, datagram, UDP", 2, 2, 17 },
    { "internet, datagram, TCP", 2, 2, 6 },
    { "internet, stream", 2, 1, 0 },
    { "internet, stream, TCP", 2, 1, 6 },
    { "internet, stream, ICMP", 2, 1, 1 },
    { "internet 6, stream, UDP", 10, 1, 17 },
    { "internet 6, datagram, UDP", 10, 2, 17 },
    { "netlink, raw", 16, 3, 0 },
    { "netlink, stream", 16, 1, 0 },
  };
  for (u64 i = 0; i < sizeof kinds / sizeof *kinds; i++) {
    int sv[2] = { -1, -1 };
    say(kinds[i].name);
    long s = sys(NR_socket, kinds[i].family, kinds[i].type, kinds[i].protocol);
    show(": socket", s < 0 ? s : 0);
    if (s >= 0) sys(NR_close, s);
    say(kinds[i].name);
    if (show(": socketpair", sys(NR_socketpair, kinds[i].family, kinds[i].type, kinds[i].protocol, sv)) == 0) {
      sys(NR_close, sv[0]);
      sys(NR_close, sv[1]);
    }
  }
  show("a socketpair of the internet family into a bad address", sys(NR_socketpair, 2, 1, 0, 8));
  show("a socketpair of family 0 into a bad address", sys(NR_socketpair, 0, 1, 0, 8));
}

// The options of a socket, which a runtime sets on the sockets of its child processes.
enum { SOL_SOCKET_ = 1, SO_TYPE_ = 3, SO_ERROR_ = 4, SO_SNDBUF_ = 7, SO_RCVBUF_ = 8, SO_DOMAIN_ = 39, SO_PROTOCOL_ = 38 };
static long get_option(int fd, int level, int option, int *value) {
  int length = 4;
  *value = -1;
  long r = sys(NR_getsockopt, fd, level, option, value, &length);
  return r;
}
static void socket_options(void) {
  int sv[2], v = 0, length = 4;
  sys(NR_socketpair, AF_UNIX_, SOCK_STREAM_, 0, sv);
  show("SO_TYPE", get_option(sv[0], SOL_SOCKET_, SO_TYPE_, &v));
  show("the type", v);
  show("SO_ERROR", get_option(sv[0], SOL_SOCKET_, SO_ERROR_, &v));
  show("the error", v);
  show("SO_DOMAIN", get_option(sv[0], SOL_SOCKET_, SO_DOMAIN_, &v));
  show("the domain", v);
  show("SO_PROTOCOL", get_option(sv[0], SOL_SOCKET_, SO_PROTOCOL_, &v));
  show("the protocol", v);
  show("SO_SNDBUF", get_option(sv[0], SOL_SOCKET_, SO_SNDBUF_, &v));
  show("the size of the send buffer", v);
  show("SO_RCVBUF", get_option(sv[0], SOL_SOCKET_, SO_RCVBUF_, &v));
  show("the size of the receive buffer", v);
  v = 65536;
  show("set SO_RCVBUF 65536", sys(NR_setsockopt, sv[0], SOL_SOCKET_, SO_RCVBUF_, &v, 4));
  get_option(sv[0], SOL_SOCKET_, SO_RCVBUF_, &v);
  show("the size of the receive buffer is twice that", v);
  v = 65536;
  show("set SO_SNDBUF 65536", sys(NR_setsockopt, sv[0], SOL_SOCKET_, SO_SNDBUF_, &v, 4));
  get_option(sv[0], SOL_SOCKET_, SO_SNDBUF_, &v);
  show("the size of the send buffer is twice that", v);
  get_option(sv[1], SOL_SOCKET_, SO_SNDBUF_, &v);
  show("the other end is as it was", v);
  v = 1;
  sys(NR_setsockopt, sv[0], SOL_SOCKET_, SO_SNDBUF_, &v, 4);
  get_option(sv[0], SOL_SOCKET_, SO_SNDBUF_, &v);
  show("the smallest send buffer", v);
  sys(NR_setsockopt, sv[0], SOL_SOCKET_, SO_RCVBUF_, &v, 4);
  get_option(sv[0], SOL_SOCKET_, SO_RCVBUF_, &v);
  show("the smallest receive buffer", v);
  v = 1 << 28;
  sys(NR_setsockopt, sv[0], SOL_SOCKET_, SO_SNDBUF_, &v, 4);
  get_option(sv[0], SOL_SOCKET_, SO_SNDBUF_, &v);
  show("the largest send buffer", v);
  show("set with a length of 2", sys(NR_setsockopt, sv[0], SOL_SOCKET_, SO_SNDBUF_, &v, 2));
  show("set from a bad address", sys(NR_setsockopt, sv[0], SOL_SOCKET_, SO_SNDBUF_, 8, 4));
  show("an option that does not exist", get_option(sv[0], SOL_SOCKET_, 999, &v));
  show("an option of another level", get_option(sv[0], 6, 1, &v));
  show("set an option of another level", sys(NR_setsockopt, sv[0], 6, 1, &v, 4));
  show("set an option that does not exist", sys(NR_setsockopt, sv[0], SOL_SOCKET_, 999, &v, 4));
  show("the option of a descriptor that is no socket", get_option(0, SOL_SOCKET_, SO_TYPE_, &v));
  show("the option of a closed descriptor", get_option(99, SOL_SOCKET_, SO_TYPE_, &v));
  length = 2;
  show("get with a length of 2", sys(NR_getsockopt, sv[0], SOL_SOCKET_, SO_TYPE_, &v, &length));
  show("the length is 2", length);
  length = 4;
  show("get into a bad address", sys(NR_getsockopt, sv[0], SOL_SOCKET_, SO_TYPE_, 8, &length));
  show("get with a bad length address", sys(NR_getsockopt, sv[0], SOL_SOCKET_, SO_TYPE_, &v, 8));
  length = -1;
  show("get with a negative length", sys(NR_getsockopt, sv[0], SOL_SOCKET_, SO_TYPE_, &v, &length));
  int plain = (int)sys(NR_socket, AF_UNIX_, SOCK_STREAM_, 0);
  get_option(plain, SOL_SOCKET_, SO_TYPE_, &v);
  show("the type of a socket that is not connected", v);
}

// The names of a socket, and send and receive with their own flags: a socket of the local family without a path has a family and nothing else.
enum { MSG_DONTWAIT_ = 0x40, MSG_NOSIGNAL_ = 0x4000 };
struct msghdr { void *name; u32 namelen, pad; void *iov; u64 iovlen; void *control; u64 controllen; u32 flags, pad2; };
static void socket_transfers(void) {
  int sv[2];
  sys(NR_socketpair, AF_UNIX_, SOCK_STREAM_, 0, sv);
  u8 name[32] = { 7 };
  u32 length = sizeof name;
  show("getsockname", sys(NR_getsockname, sv[0], name, &length));
  show("the length", length);
  show("the family", name[0] | name[1] << 8);
  length = sizeof name;
  show("getpeername", sys(NR_getpeername, sv[0], name, &length));
  show("the length", length);
  length = 1;
  name[1] = 7;
  show("getsockname into a buffer of 1", sys(NR_getsockname, sv[0], name, &length));
  show("the length is the whole name", length);
  show("the byte that fits", name[0]);
  show("the byte that does not", name[1]);
  show("getsockname of a closed descriptor", sys(NR_getsockname, 99, name, &length));
  show("getsockname of a file", sys(NR_getsockname, 0, name, &length));
  show("getsockname into a bad address", sys(NR_getsockname, sv[0], 8, &length));
  show("getsockname with a bad length address", sys(NR_getsockname, sv[0], name, 8));
  int plain = (int)sys(NR_socket, AF_UNIX_, SOCK_STREAM_, 0);
  length = sizeof name;
  show("getsockname of a socket that is not connected", sys(NR_getsockname, plain, name, &length));
  show("getpeername of a socket that is not connected", sys(NR_getpeername, plain, name, &length));
  sigaction(SIGPIPE, on_alarm, 0, 0);
  char buf[16];
  show("sendto", sys(NR_sendto, sv[0], "hello", 5, 0, 0, 0));
  show_text("recvfrom", buf, sys(NR_recvfrom, sv[1], buf, 16, 0, 0, 0));
  show("recvfrom with MSG_DONTWAIT and nothing to read", sys(NR_recvfrom, sv[1], buf, 16, MSG_DONTWAIT_, 0, 0));
  length = 7;
  sys(NR_sendto, sv[0], "abc", 3, 0, 0, 0);
  show_text("recvfrom with an address", buf, sys(NR_recvfrom, sv[1], buf, 16, 0, name, &length));
  show("the address of a stream is empty", length);
  show("send to a name on a stream socket", sys(NR_sendto, sv[0], "x", 1, 0, name, 2));
  struct { const void *base; u64 len; } out[2] = { { "ab", 2 }, { "cde", 3 } };
  struct msghdr m = { 0, 0, 0, (void *)out, 2, 0, 0, 7, 0 };
  show("sendmsg", sys(NR_sendmsg, sv[0], &m, 0));
  char a[2], b[8];
  struct { void *base; u64 len; } in[2] = { { a, 2 }, { b, 8 } };
  struct msghdr r = { 0, 0, 0, (void *)in, 2, 0, 0, 7, 0 };
  show("recvmsg", sys(NR_recvmsg, sv[1], &r, 0));
  show_text("part 1", a, 2);
  show("the flags of the message", r.flags);
  show("recvmsg with nothing to read", sys(NR_recvmsg, sv[1], &r, MSG_DONTWAIT_));
  show("sendmsg with a bad message", sys(NR_sendmsg, sv[0], 8, 0));
  show("sendmsg of a descriptor that is no socket", sys(NR_sendmsg, 0, &m, 0));
  show("sendto of a descriptor that is no socket", sys(NR_sendto, 0, "x", 1, 0, 0, 0));
  show("sendto of a socket that is not connected", sys(NR_sendto, plain, "x", 1, 0, 0, 0));
  show("recvfrom of a socket that is not connected", sys(NR_recvfrom, plain, buf, 16, 0, 0, 0));
  show("read of a socket that is not connected", sys(NR_read, plain, buf, 16));
  show("sendmsg of a socket that is not connected", sys(NR_sendmsg, plain, &m, 0));
  show("recvmsg of a socket that is not connected", sys(NR_recvmsg, plain, &r, 0));
  show("sendto of nothing to a socket", sys(NR_sendto, sv[0], "", 0, 0, 0, 0));
  sys(NR_sendto, sv[0], "x", 1, 0, 0, 0);
  show("recvfrom into a bad address", sys(NR_recvfrom, sv[1], 8, 4, 0, 0, 0));
  show("what is left after it", sys(NR_recvfrom, sv[1], buf, 16, MSG_DONTWAIT_, 0, 0));
  signals = 0;
  sys(NR_close, sv[1]);
  show("sendto to a closed peer", sys(NR_sendto, sv[0], "x", 1, 0, 0, 0));
  show("it raised SIGPIPE", signals);
  show("sendto to a closed peer with MSG_NOSIGNAL", sys(NR_sendto, sv[0], "x", 1, MSG_NOSIGNAL_, 0, 0));
  show("it raised no more", signals);
  show("recvfrom of a closed peer", sys(NR_recvfrom, sv[0], buf, 16, 0, 0, 0));
}

// Sets of epoll descriptors that watch each other. The kernel refuses a cycle and a nesting that is too deep, so that a poll of a set ends.
static void epoll_nesting(void) {
  int a = (int)sys(NR_epoll_create1, 0), b = (int)sys(NR_epoll_create1, 0);
  show("add the second set to the first", epoll_add(a, b, POLLIN, 1));
  show("add the first set to the second: a cycle", epoll_add(b, a, POLLIN, 2));
  struct pollfd p = { a, POLLIN, 0 };
  show("ppoll of the first set", wait_for(&p, 1, 0, 0));
  // A chain, built from the top: each set is added to the one above it.
  int top[10];
  for (int i = 0; i < 10; i++) top[i] = (int)sys(NR_epoll_create1, 0);
  for (int i = 0; i < 9; i++) {
    char what[] = "a chain from the top, the link from set N to the next";
    what[40] = '0' + i;
    show(what, epoll_add(top[i], top[i + 1], POLLIN, 3));
  }
  // A chain, built from the bottom.
  int low[10];
  for (int i = 0; i < 10; i++) low[i] = (int)sys(NR_epoll_create1, 0);
  for (int i = 8; i >= 0; i--) {
    char what[] = "a chain from the bottom, the link from set N to the next";
    what[43] = '0' + i;
    show(what, epoll_add(low[i], low[i + 1], POLLIN, 4));
  }
  struct pollfd q = { low[0], POLLIN, 0 };
  show("ppoll of the top of the chain", wait_for(&q, 1, 0, 0));
  sys(NR_close, a);
  sys(NR_close, b);
  for (int i = 0; i < 10; i++) {
    sys(NR_close, top[i]);
    sys(NR_close, low[i]);
  }
}

// A set watched by two sets, which a third watches: the sets may share what they watch, as long as none leads back to itself.
static void epoll_shared(void) {
  int top = (int)sys(NR_epoll_create1, 0), left = (int)sys(NR_epoll_create1, 0), right = (int)sys(NR_epoll_create1, 0), low = (int)sys(NR_epoll_create1, 0);
  show("the top watches the left set", epoll_add(top, left, POLLIN, 1));
  show("the top watches the right set", epoll_add(top, right, POLLIN, 2));
  show("the left set watches the low set", epoll_add(left, low, POLLIN, 3));
  show("the right set watches the low set too", epoll_add(right, low, POLLIN, 4));
  show("the low set watches the top: a cycle", epoll_add(low, top, POLLIN, 5));
  int efd = (int)sys(NR_eventfd2, 0, EFD_NONBLOCK);
  epoll_add(low, efd, POLLIN, 6);
  struct pollfd p = { top, POLLIN, 0 };
  show("ppoll of the top with nothing ready below", wait_for(&p, 1, 0, 0));
  put_count(efd, 1);
  show("ppoll of the top with the counter ready below", wait_for(&p, 1, 0, 0));
  struct epoll_event out[4];
  show("epoll_pwait of the top: both sets in the middle", epoll_wait_for(top, out, 4, 0));
  // Which of the two comes first is the order a kernel wakes them in, which the program does not rely on.
  yes("each of them once, readable", out[0].events == POLLIN && out[1].events == POLLIN && out[0].data + out[1].data == 3 && out[0].data != out[1].data);
  sys(NR_close, top);
  sys(NR_close, left);
  sys(NR_close, right);
  sys(NR_close, low);
  sys(NR_close, efd);
}

// More watches ready than the buffer holds: the calls go round them.
static void epoll_round(void) {
  int ep = (int)sys(NR_epoll_create1, 0), a[2], b[2];
  sys(NR_pipe2, a, 0);
  sys(NR_pipe2, b, 0);
  sys(NR_write, a[1], "x", 1);
  sys(NR_write, b[1], "x", 1);
  epoll_add(ep, a[0], POLLIN, 0xa);
  epoll_add(ep, b[0], POLLIN, 0xb);
  struct epoll_event out[4];
  for (int i = 0; i < 3; i++) {
    show("epoll_pwait for one event of two ready watches", epoll_wait_for(ep, out, 1, 0));
    show_event("the event", &out[0]);
  }
  show("epoll_pwait for both", epoll_wait_for(ep, out, 4, 0));
  show_event("the first", &out[0]);
  show_event("the second", &out[1]);
  for (int i = 0; i < 2; i++) {
    sys(NR_close, a[i]);
    sys(NR_close, b[i]);
  }
  sys(NR_close, ep);
}

// Edge-triggered watches: an event is reported once when it arrives, and again when more arrives, not for as long as the file stays ready.
enum { NR_timerfd_create_ = 85, NR_timerfd_settime_ = 86, NR_signalfd4_ = 74, NR_rt_sigtimedwait_ = 137 };
#define EPOLLET_ 0x80000000u
#define EPOLLEXCLUSIVE_ 0x10000000u
static long epoll_mod(int ep, int fd, u32 events, u64 data) {
  struct epoll_event e = { events, 0, data };
  return sys(NR_epoll_ctl, ep, EPOLL_CTL_MOD, fd, &e);
}
// The number of events an epoll_pwait that does not wait reports, and the first of them.
static void edge(const char *what, int ep) {
  struct epoll_event out[4] = { { 0, 0, 0 } };
  long n = epoll_wait_for(ep, out, 4, 0);
  label(what);
  result(n);
  if (n > 0) {
    say(" events ");
    hex(out[0].events);
    say(" data ");
    hex(out[0].data);
  }
  end();
}
static void epoll_edges(void) {
  u64 v;
  // An eventfd that is read for.
  int ep = (int)sys(NR_epoll_create1, 0), efd = (int)sys(NR_eventfd2, 0, EFD_NONBLOCK);
  show("add an eventfd edge-triggered", epoll_add(ep, efd, POLLIN | EPOLLET_, 0xe));
  edge("a counter of zero", ep);
  put_count(efd, 1);
  edge("after a write", ep);
  edge("again, with the counter still not zero", ep);
  put_count(efd, 1);
  edge("after a second write that nobody read between", ep);
  edge("again", ep);
  show("MOD to the same events", epoll_mod(ep, efd, POLLIN | EPOLLET_, 0xe));
  edge("after the MOD", ep);
  edge("again", ep);
  sys(NR_read, efd, &v, 8);
  edge("after the read", ep);
  sys(NR_close, ep);
  // The same eventfd for reading and writing, as an event loop registers a descriptor once for both.
  ep = (int)sys(NR_epoll_create1, 0);
  epoll_add(ep, efd, POLLIN | POLLOUT | EPOLLET_, 0xf);
  edge("a new watch for both of a counter of zero", ep);
  edge("again", ep);
  put_count(efd, 1);
  edge("after a write", ep);
  edge("again", ep);
  sys(NR_read, efd, &v, 8);
  edge("after the read", ep);
  edge("again", ep);
  sys(NR_close, ep);
  sys(NR_close, efd);
  // A pipe: the read end, then the write end.
  int fds[2];
  char buf[4096];
  sys(NR_pipe2, fds, O_NONBLOCK);
  ep = (int)sys(NR_epoll_create1, 0);
  epoll_add(ep, fds[0], POLLIN | EPOLLET_, 0x10);
  edge("an empty pipe", ep);
  sys(NR_write, fds[1], "ab", 2);
  edge("after a write", ep);
  edge("again", ep);
  sys(NR_write, fds[1], "c", 1);
  edge("after more bytes that follow unread ones", ep);
  sys(NR_read, fds[0], buf, 16);
  edge("after the read", ep);
  int ep2 = (int)sys(NR_epoll_create1, 0);
  epoll_add(ep2, fds[1], POLLOUT | EPOLLET_, 0x11);
  edge("the write end of an empty pipe", ep2);
  edge("again", ep2);
  for (u64 i = 0; i < sizeof buf; i++) buf[i] = 'x';
  long filled = 0;
  for (long n; (n = sys(NR_write, fds[1], buf, sizeof buf)) > 0;) filled += n;
  show("the pipe is full after", filled);
  edge("the read end of the full pipe", ep);
  long drained = 0;
  for (long n; (n = sys(NR_read, fds[0], buf, sizeof buf)) > 0;) drained += n;
  show("and empty again after", drained);
  edge("the write end after the pipe was full and was emptied", ep2);
  edge("again", ep2);
  sys(NR_close, fds[1]);
  edge("the read end after the write end closed", ep);
  edge("again", ep);
  sys(NR_close, fds[0]);
  sys(NR_close, ep);
  sys(NR_close, ep2);
  // A pair of sockets, one end watched for both.
  int sv[2];
  sys(NR_socketpair, AF_UNIX_, SOCK_STREAM_ | SOCK_NONBLOCK_, 0, sv);
  ep = (int)sys(NR_epoll_create1, 0);
  epoll_add(ep, sv[0], POLLIN | POLLOUT | EPOLLET_, 0x20);
  edge("a new socket", ep);
  edge("again", ep);
  sys(NR_write, sv[1], "x", 1);
  edge("after the peer wrote", ep);
  edge("again", ep);
  sys(NR_write, sv[1], "y", 1);
  edge("after the peer wrote more", ep);
  sys(NR_read, sv[0], buf, 16);
  edge("after the read", ep);
  sys(NR_shutdown, sv[1], SHUT_WR_);
  edge("after the peer shut its writing down", ep);
  edge("again", ep);
  sys(NR_close, sv[1]);
  edge("after the peer closed", ep);
  edge("again", ep);
  sys(NR_close, sv[0]);
  sys(NR_close, ep);
  // A timerfd that expires once, twice.
  struct { struct timespec interval, value; } once = { { 0, 0 }, { 0, 10000000 } };
  int tfd = (int)sys(NR_timerfd_create_, 1, O_NONBLOCK);
  ep = (int)sys(NR_epoll_create1, 0);
  epoll_add(ep, tfd, POLLIN | EPOLLET_, 0x30);
  edge("a timerfd that is not set", ep);
  sys(NR_timerfd_settime_, tfd, 0, &once, 0);
  sleep_ms(40);
  edge("after it expired", ep);
  edge("again", ep);
  sys(NR_timerfd_settime_, tfd, 0, &once, 0);
  sleep_ms(40);
  edge("after it was set again and expired", ep);
  sys(NR_read, tfd, &v, 8);
  edge("after the read", ep);
  sys(NR_close, tfd);
  sys(NR_close, ep);
  // A signalfd: every signal that arrives is an edge, also one outside its set, while a signal of the set waits.
  u64 blocked = bit(SIGUSR1) | bit(SIGUSR2), old, usr1 = bit(SIGUSR1);
  sys(NR_rt_sigprocmask, 0, &blocked, &old, 8);
  int sfd = (int)sys(NR_signalfd4_, -1, &usr1, 8, O_NONBLOCK);
  ep = (int)sys(NR_epoll_create1, 0);
  epoll_add(ep, sfd, POLLIN | EPOLLET_, 0x40);
  long self = sys(NR_getpid);
  edge("a signalfd with no signal", ep);
  sys(NR_kill, self, SIGUSR1);
  edge("after its signal arrived", ep);
  edge("again", ep);
  sys(NR_kill, self, SIGUSR1);
  edge("after the same signal was sent while it waits", ep);
  sys(NR_kill, self, SIGUSR2);
  edge("after a signal outside its set arrived", ep);
  edge("again", ep);
  struct timespec none = { 0, 0 };
  sys(NR_rt_sigtimedwait_, &blocked, 0, &none, 8);
  sys(NR_rt_sigtimedwait_, &blocked, 0, &none, 8);
  edge("after the signals were taken", ep);
  sys(NR_rt_sigprocmask, 2, &old, 0, 8);
  sys(NR_close, sfd);
  sys(NR_close, ep);
  // EPOLLONESHOT with an edge-triggered watch, and what EPOLLEXCLUSIVE goes with.
  efd = (int)sys(NR_eventfd2, 0, EFD_NONBLOCK);
  ep = (int)sys(NR_epoll_create1, 0);
  epoll_add(ep, efd, POLLIN | EPOLLET_ | EPOLLONESHOT_, 0x50);
  put_count(efd, 1);
  edge("a one-shot watch after a write", ep);
  put_count(efd, 1);
  edge("after another write", ep);
  epoll_mod(ep, efd, POLLIN | EPOLLET_ | EPOLLONESHOT_, 0x51);
  edge("after a MOD", ep);
  ep2 = (int)sys(NR_epoll_create1, 0);
  show("MOD to EPOLLEXCLUSIVE", epoll_mod(ep, efd, POLLIN | EPOLLEXCLUSIVE_, 0));
  show("add an epoll set with EPOLLEXCLUSIVE", epoll_add(ep2, ep, POLLIN | EPOLLEXCLUSIVE_, 0));
  show("add with EPOLLEXCLUSIVE and EPOLLONESHOT", epoll_add(ep2, efd, POLLIN | EPOLLEXCLUSIVE_ | EPOLLONESHOT_, 0));
  show("add with EPOLLEXCLUSIVE", epoll_add(ep2, efd, POLLIN | EPOLLEXCLUSIVE_, 0x52));
  show("MOD of a watch added with EPOLLEXCLUSIVE", epoll_mod(ep2, efd, POLLIN, 0));
  int ep3 = (int)sys(NR_epoll_create1, 0);
  show("add to a second set with EPOLLEXCLUSIVE", epoll_add(ep3, efd, POLLIN | EPOLLEXCLUSIVE_, 0x53));
  edge("the first set, the counter readable", ep2);
  edge("the second set", ep3);
  sys(NR_close, efd);
  sys(NR_close, ep);
  sys(NR_close, ep2);
  sys(NR_close, ep3);
}

// The calls that wait for events are not restarted after a handler, whatever SA_RESTART says: they fail with EINTR.
static void not_restarted(void) {
  int fds[2];
  sys(NR_pipe2, fds, 0);
  struct pollfd p = { fds[0], POLLIN, 0 };
  int ep = (int)sys(NR_epoll_create1, 0);
  epoll_add(ep, fds[0], POLLIN, 1);
  struct epoll_event out[1];
  u64 r = 1ul << fds[0];
  sigaction(SIGUSR1, on_alarm, SA_RESTART, 0);
  for (int which = 0; which < 4; which++) {
    signals = 0;
    long pid = send_signals(SIGUSR1);
    long before = now_ns();
    long n = which == 0 ? wait_for(&p, 1, 5000, 0) : which == 1 ? wait_for(&p, 1, -1, 0) : which == 2 ? epoll_wait_for(ep, out, 1, 5000) : select_for(fds[0] + 1, &r, 0, 0, 5000, 0);
    stop_signals(pid);
    show(which == 0 ? "ppoll with a timeout and a SA_RESTART handler" : which == 1 ? "ppoll without a timeout and a SA_RESTART handler" : which == 2 ? "epoll_pwait with a SA_RESTART handler" : "pselect6 with a SA_RESTART handler", n);
    yes("the handler ran", signals > 0);
    yes("it did not wait for its timeout", now_ns() - before < 3000000000);
    r = 1ul << fds[0];
  }
}

// The calls that reach a file of the host answer for these descriptors without it: they have no host file behind them.
enum { NR_ftruncate_ = 46, NR_fchmod_ = 52, NR_fchown_ = 55 };
static void anonymous_files(void) {
  int sv[2];
  sys(NR_socketpair, AF_UNIX_, SOCK_STREAM_, 0, sv);
  int fds[3] = { (int)sys(NR_eventfd2, 0, 0), (int)sys(NR_epoll_create1, 0), sv[0] };
  const char *names[3] = { "an eventfd", "an epoll descriptor", "a socket" };
  struct {
    long type, bsize, blocks, bfree, bavail, files, ffree;
    int fsid[2];
    long namelen, frsize, flags, spare[4];
  } f;
  for (int i = 0; i < 3; i++) {
    char what[64];
    const char *verbs[4] = { "fchmod of ", "fchown of ", "ftruncate of ", "fstatfs of " };
    for (int v = 0; v < 4; v++) {
      int n = 0;
      for (const char *c = verbs[v]; *c; c++) what[n++] = *c;
      for (const char *c = names[i]; *c; c++) what[n++] = *c;
      what[n] = 0;
      long r = v == 0 ? sys(NR_fchmod_, fds[i], 0600) : v == 1 ? sys(NR_fchown_, fds[i], 0, 0) : v == 2 ? sys(NR_ftruncate_, fds[i], 0) : sys(NR_fstatfs, fds[i], &f);
      show(what, r);
      if (v == 3 && r == 0) show_hex("   the type", f.type);
    }
  }
  for (int i = 0; i < 3; i++) sys(NR_close, fds[i]);
  sys(NR_close, sv[1]);
}

// The write end of a pipe that small records filled until EAGAIN: it is not writable while a record of PIPE_BUF bytes or less would not fit, and
// a reader that drains the pipe wakes a writer that watches it edge-triggered.
static void pipe_writer_edges(void) {
  int fds[2];
  static char record[100];
  sys(NR_pipe2, fds, O_NONBLOCK);
  int ep = (int)sys(NR_epoll_create1, 0);
  show("add the write end of a pipe edge-triggered", epoll_add(ep, fds[1], POLLOUT | EPOLLET_, 0x1));
  edge("a new watch", ep);
  long r;
  while ((r = sys(NR_write, fds[1], record, sizeof record)) > 0) {}
  show("a record that does not fit", r);
  struct pollfd p = { fds[1], POLLOUT, 0 };
  show("ppoll of the full write end", wait_for(&p, 1, 0, 0));
  edge("after the writes", ep);
  static char all[65536];
  yes("the reader drains it", sys(NR_read, fds[0], all, sizeof all) > 0);
  edge("after the drain", ep);
  sys(NR_close, ep);
  sys(NR_close, fds[0]);
  sys(NR_close, fds[1]);
}

// A buffer of epoll_pwait that runs out of memory: the events that fit before the end, EFAULT when the first does not, and the others stay ready.
static void epoll_past_memory(void) {
  int ep = (int)sys(NR_epoll_create1, 0);
  int a = (int)sys(NR_eventfd2, 1, 0), b = (int)sys(NR_eventfd2, 1, 0);
  epoll_add(ep, a, POLLIN, 1);
  epoll_add(ep, b, POLLIN, 2);
  char *page = (char *)sys(NR_mmap, 0, 8192, 3, 0x22, -1, 0);
  sys(NR_munmap, page + 4096, 4096);
  show("epoll_pwait into a buffer whose first event runs out of memory", epoll_wait_for(ep, (struct epoll_event *)(page + 4096 - 8), 4, 0));
  show("epoll_pwait into a buffer with room for one event", epoll_wait_for(ep, (struct epoll_event *)(page + 4096 - 16), 4, 0));
  struct epoll_event out[4];
  show("epoll_pwait then", epoll_wait_for(ep, out, 4, 0));
  sys(NR_munmap, page, 4096);
  sys(NR_close, a);
  sys(NR_close, b);
  sys(NR_close, ep);
}

int main(int argc, char **argv, char **envp) {
  ppoll_timeouts();
  interrupted();
  timers();
  eventfds();
  epolls();
  epoll_nesting();
  epoll_shared();
  epoll_round();
  selects();
  not_restarted();
  socket_pairs();
  socket_kinds();
  socket_options();
  socket_transfers();
  anonymous_files();
  epoll_edges();
  pipe_writer_edges();
  epoll_past_memory();
  return 0;
}
