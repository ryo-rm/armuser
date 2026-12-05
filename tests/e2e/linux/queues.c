// The calls of the group queues (POSIX message queues, the calls that remove extended attributes), as the kernel answers them. This program holds the
// cases of the rows of those calls in crates/linux/src/calls/ipc.rs.
#include "sys.h"

enum {
  NR_mq_open = 180, NR_mq_unlink = 181, NR_mq_timedsend = 182, NR_mq_timedreceive = 183, NR_mq_notify = 184, NR_mq_getsetattr = 185,
  NR_rt_sigtimedwait = 137, NR_removexattr = 14, NR_lremovexattr = 15, NR_fremovexattr = 16,
  SIGEV_SIGNAL = 0, SIGEV_NONE = 1, SIGEV_THREAD = 2, SIGEV_THREAD_ID = 4,
  POLLIN = 1, POLLOUT = 4, O_RDONLY = 0,
};

struct mqattr { long flags, maxmsg, msgsize, curmsgs, reserved[4]; };
struct sigevent { u64 value; int signo, notify; char pad[48]; };
struct info { int signo, errno_, code, pad, pid, uid; u64 value; char rest[96]; };
struct pollfd { int fd; short events, revents; };

static char buf[65536];

static void put_attr(const char *what, long fd) {
  struct mqattr a = { -1, -1, -1, -1, { 0 } };
  long r = sys(NR_mq_getsetattr, fd, 0, &a);
  label(what);
  if (r < 0) {
    result(r);
  } else {
    say("flags ");
    oct(a.flags);
    say(" maxmsg ");
    num(a.maxmsg);
    say(" msgsize ");
    num(a.msgsize);
    say(" curmsgs ");
    num(a.curmsgs);
  }
  end();
}
static long open_q(const char *name, long oflag, long mode, long maxmsg, long msgsize) {
  struct mqattr a = { 0, maxmsg, msgsize, 0, { 0 } };
  return sys(NR_mq_open, name, oflag, mode, maxmsg ? &a : 0);
}
static long send_q(long fd, const char *s, u64 n, long prio) { return sys(NR_mq_timedsend, fd, s, n, prio, 0); }
static void recv_q(const char *what, long fd, u64 size, struct timespec *t) {
  unsigned prio = 99;
  long r = sys(NR_mq_timedreceive, fd, buf, size, &prio, t);
  label(what);
  result(r);
  if (r >= 0) {
    say(" prio ");
    num(prio);
    say(" text ");
    text(buf, (u64)r);
  }
  end();
}
static struct timespec after_ms(long ms) {
  struct timespec t;
  sys(NR_clock_gettime, 0, &t);
  t.nsec += ms * 1000000;
  t.sec += t.nsec / 1000000000;
  t.nsec %= 1000000000;
  return t;
}
static long now_ms(void) {
  struct timespec t;
  sys(NR_clock_gettime, 1, &t);
  return t.sec * 1000 + t.nsec / 1000000;
}
static long notify_with(long q, u64 value, int signo, int kind) {
  struct sigevent ev = { value, signo, kind, { 0 } };
  return sys(NR_mq_notify, q, &ev);
}
#define PAST (&past)
static struct timespec past = { 1, 0 };
static void block(u64 set) { sys(NR_rt_sigprocmask, 0, &set, 0, 8); }
static void notified(const char *what, int sig) {
  struct info in = { 0 };
  struct timespec none = { 0, 0 };
  u64 set = bit(sig);
  long r = sys(NR_rt_sigtimedwait, &set, &in, &none, 8);
  label(what);
  result(r);
  if (r >= 0) {
    say(" code ");
    num(in.code);
    say(" value ");
    num((long)in.value);
    say(" from this process ");
    say(in.pid == sys(NR_getpid) && in.uid == (int)sys(NR_getuid) ? "yes" : "no");
  }
  end();
}
static void on_signal(int sig) { (void)sig; }
static void reap(void) { sys(NR_wait4, -1, 0, 0, 0); }

static void opening(void) {
  show("a queue that is not there", open_q("q.a", 0, 0, 0, 0));
  long a = show("create", open_q("q.a", O_CREAT | O_RDWR, 0600, 0, 0));
  put_attr("defaults", a);
  show("create again with O_EXCL", open_q("q.a", O_CREAT | O_EXCL | O_RDWR, 0600, 0, 0));
  long b = show("open the same one", open_q("q.a", O_RDWR, 0, 0, 0));
  yes("a second descriptor", b != a);
  show("F_GETFD is close-on-exec", sys(NR_fcntl, a, F_GETFD));
  show("F_GETFL of a read-write queue", sys(NR_fcntl, a, F_GETFL));
  show("the name with a slash first", open_q("/q.a", O_RDWR, 0, 0, 0));
  show("a name with a slash inside", open_q("q/a", O_CREAT | O_RDWR, 0600, 0, 0));
  show("the empty name", open_q("", O_RDWR, 0, 0, 0));
  show("the name .", open_q(".", O_CREAT | O_RDWR, 0600, 0, 0));
  show("the name ..", open_q("..", O_CREAT | O_RDWR, 0600, 0, 0));
  char name[300];
  for (int i = 0; i < 299; i++) name[i] = 'n';
  name[299] = 0;
  show("a name of 299 bytes", open_q(name, O_CREAT | O_RDWR, 0600, 0, 0));
  name[255] = 0;
  show("a name of 255 bytes", sys(NR_mq_unlink, name));
  show("access mode 3", open_q("q.a", 3, 0, 0, 0));
  show("a bad name address", sys(NR_mq_open, 0x10, O_RDWR, 0, 0));
  // A new name with access mode 3 makes the queue and opens it (the kernel does not refuse); the layer stops there by name (tests/unit).

  long c = show("maxmsg 3 msgsize 20", open_q("q.c", O_CREAT | O_RDWR | O_NONBLOCK, 0600, 3, 20));
  put_attr("attributes of it", c);
  show("F_GETFL has O_NONBLOCK", sys(NR_fcntl, c, F_GETFL));
  show("maxmsg 0 with msgsize 20", ({ struct mqattr x = { 0, 0, 20, 0, { 0 } }; sys(NR_mq_open, "q.d", O_CREAT | O_RDWR, 0600, &x); }));
  show("msgsize 0", open_q("q.d", O_CREAT | O_RDWR, 0600, 3, -1));
  show("maxmsg -1", ({ struct mqattr x = { 0, -1, 20, 0, { 0 } }; sys(NR_mq_open, "q.d", O_CREAT | O_RDWR, 0600, &x); }));
  show("msgsize -1", ({ struct mqattr x = { 0, 3, -1, 0, { 0 } }; sys(NR_mq_open, "q.d", O_CREAT | O_RDWR, 0600, &x); }));
  show("maxmsg 65537", open_q("q.d", O_CREAT | O_RDWR, 0600, 65537, 20));
  show("msgsize 16777217", open_q("q.d", O_CREAT | O_RDWR, 0600, 3, 16777217));
  long e = show("msgsize 8193 (root passes msgsize_max)", open_q("q.e", O_CREAT | O_RDWR, 0600, 3, 8193));
  put_attr("attributes of it", e);
  long f = show("a flag in the attributes is ignored", ({ struct mqattr x = { O_NONBLOCK, 3, 20, 5, { 0 } }; sys(NR_mq_open, "q.f", O_CREAT | O_RDWR, 0600, &x); }));
  put_attr("attributes of it", f);
  show("a bad attribute address", sys(NR_mq_open, "q.g", O_CREAT | O_RDWR, 0600, 0x10));
  show("a plain file descriptor in getsetattr", sys(NR_mq_getsetattr, 1, 0, 0));
  show("a bad descriptor in getsetattr", sys(NR_mq_getsetattr, 99, 0, 0));
  show("getsetattr with no pointers", sys(NR_mq_getsetattr, a, 0, 0));
  struct mqattr set = { O_NONBLOCK, 7, 7, 7, { 0 } }, old = { -1, -1, -1, -1, { 0 } };
  show("getsetattr with O_NONBLOCK", sys(NR_mq_getsetattr, a, &set, &old));
  show("the old flags", old.flags);
  show("F_GETFL after", sys(NR_fcntl, a, F_GETFL));
  put_attr("attributes after", a);
  set.flags = 0;
  show("getsetattr with no flags", sys(NR_mq_getsetattr, a, &set, &old));
  show("the old flags", old.flags);
  show("F_GETFL after", sys(NR_fcntl, a, F_GETFL));
  show("a bad new attribute address", sys(NR_mq_getsetattr, a, 0x10, 0));
  show("a bad old attribute address", sys(NR_mq_getsetattr, a, 0, 0x10));

  show("unlink what is not there", sys(NR_mq_unlink, "q.nothing"));
  show("unlink the empty name", sys(NR_mq_unlink, ""));
  show("unlink with a slash first", sys(NR_mq_unlink, "/q.a"));
  show("unlink", sys(NR_mq_unlink, "q.a"));
  show("open after unlink", open_q("q.a", O_RDWR, 0, 0, 0));
  put_attr("the open descriptor still works", a);
  long a2 = show("create the name again", open_q("q.a", O_CREAT | O_EXCL | O_RDWR, 0600, 0, 0));
  yes("a new descriptor", a2 > 0);
  sys(NR_mq_unlink, "q.a");
  sys(NR_mq_unlink, "q.c");
  sys(NR_mq_unlink, "q.e");
  sys(NR_mq_unlink, "q.f");
  show("a bad name address in unlink", sys(NR_mq_unlink, 0x10));
}

static void limits(void) {
  char name[8] = "q.000";
  long made = 0, last = 0;
  for (int i = 0; i < 300; i++) {
    name[2] = (char)('0' + i / 100), name[3] = (char)('0' + i / 10 % 10), name[4] = (char)('0' + i % 10);
    last = open_q(name, O_CREAT | O_RDWR, 0600, 1, 8);
    if (last < 0) break;
    made++;
    sys(NR_close, last);
  }
  yes("the count of queues is bounded", made < 300);
  show("queues made before it failed", made);
  show("the error", last);
  for (int i = 0; i < 300; i++) {
    name[2] = (char)('0' + i / 100), name[3] = (char)('0' + i / 10 % 10), name[4] = (char)('0' + i % 10);
    sys(NR_mq_unlink, name);
  }
  show("a queue can be made again", ({ long r = open_q("q.again", O_CREAT | O_RDWR, 0600, 1, 8); sys(NR_mq_unlink, "q.again"); r > 0; }));
}

static void messages(void) {
  long q = open_q("q.m", O_CREAT | O_RDWR, 0600, 4, 16);
  sys(NR_mq_unlink, "q.m");
  show("send hello at 1", send_q(q, "hello", 5, 1));
  show("send world at 5", send_q(q, "world", 5, 5));
  show("send again at 5", send_q(q, "again", 5, 5));
  show("send low at 0", send_q(q, "low", 3, 0));
  put_attr("four messages", q);
  show("a fifth does not fit, blocking, timeout in the past", ({ struct timespec t = { 1, 0 }; sys(NR_mq_timedsend, q, "x", 1, 0, &t); }));
  show("a bad timespec when full", ({ struct timespec t = { 1, 1000000000 }; sys(NR_mq_timedsend, q, "x", 1, 0, &t); }));
  show("a negative seconds when full", ({ struct timespec t = { -1, 0 }; sys(NR_mq_timedsend, q, "x", 1, 0, &t); }));
  show("a bad timespec address when full", sys(NR_mq_timedsend, q, "x", 1, 0, 0x10));
  recv_q("a buffer of 15 bytes", q, 15, PAST);
  recv_q("first", q, 16, PAST);
  recv_q("second", q, 100, PAST);
  recv_q("third", q, 16, PAST);
  recv_q("fourth", q, 16, PAST);
  show("a bad timespec when not empty", ({ struct timespec t = { 1, 1000000000 }; sys(NR_mq_timedsend, q, "k", 1, 0, &t); }));
  recv_q("that message", q, 16, PAST);
  show("an empty queue, timeout in the past", ({ struct timespec t = { 1, 0 }; sys(NR_mq_timedreceive, q, buf, 16, 0, &t); }));
  show("an empty queue, bad timespec", ({ struct timespec t = { 0, -1 }; sys(NR_mq_timedreceive, q, buf, 16, 0, &t); }));
  show("a message of 17 bytes", send_q(q, "12345678901234567", 17, 0));
  show("a message of 16 bytes", send_q(q, "1234567890123456", 16, 0));
  show("priority 32768", send_q(q, "p", 1, 32768));
  show("priority 32767", send_q(q, "p", 1, 32767));
  show("priority -1", send_q(q, "p", 1, -1));
  recv_q("priority 32767 first", q, 16, PAST);
  recv_q("then the long one", q, 16, PAST);
  show("an empty message", send_q(q, "", 0, 3));
  recv_q("it comes back empty", q, 16, PAST);
  show("a bad message address", send_q(q, (const char *)0x10, 5, 0));
  put_attr("nothing was queued", q);
  show("one message", send_q(q, "lost", 4, 0));
  show("a bad buffer address on receive", sys(NR_mq_timedreceive, q, 0x10, 16, 0, 0));
  put_attr("the message is", q);
  show("a bad priority address", sys(NR_mq_timedreceive, q, buf, 16, 0x10, PAST));
  show("a plain descriptor in send", send_q(1, "x", 1, 0));
  show("a bad descriptor in send", send_q(99, "x", 1, 0));
  show("a plain descriptor in receive", sys(NR_mq_timedreceive, 0, buf, 16, 0, 0));
  show("a bad descriptor in receive", sys(NR_mq_timedreceive, 99, buf, 16, 0, 0));

  long ro = open_q("q.r", O_CREAT | O_RDONLY | O_NONBLOCK, 0600, 2, 8);
  long wo = open_q("q.r", O_WRONLY | O_NONBLOCK, 0, 0, 0);
  sys(NR_mq_unlink, "q.r");
  show("send on a read-only descriptor", send_q(ro, "x", 1, 0));
  show("receive on a write-only descriptor", sys(NR_mq_timedreceive, wo, buf, 8, 0, 0));
  show("send on a write-only descriptor", send_q(wo, "x", 1, 0));
  show("receive on a read-only descriptor, empty", sys(NR_mq_timedreceive, ro, buf, 8, 0, 0));
  show("send again", send_q(wo, "y", 1, 0));
  show("send once more", send_q(wo, "z", 1, 0));
  put_attr("two messages", wo);
  show("the queue is full, in non-blocking mode", send_q(wo, "w", 1, 0));
  show("receive in non-blocking mode", sys(NR_mq_timedreceive, ro, buf, 8, 0, 0));
  show("again", sys(NR_mq_timedreceive, ro, buf, 8, 0, 0));
  show("empty in non-blocking mode", sys(NR_mq_timedreceive, ro, buf, 8, 0, 0));

  long t = open_q("q.t", O_CREAT | O_RDWR, 0600, 1, 8);
  sys(NR_mq_unlink, "q.t");
  struct timespec at = after_ms(60);
  long start = now_ms();
  show("receive waits for the time given", sys(NR_mq_timedreceive, t, buf, 8, 0, &at));
  yes("it waited", now_ms() - start >= 50);
  send_q(t, "x", 1, 0);
  at = after_ms(60);
  start = now_ms();
  show("send waits for the time given", sys(NR_mq_timedsend, t, "y", 1, 0, &at));
  yes("it waited", now_ms() - start >= 50);
}

static void waiting(void) {
  long q = open_q("q.w", O_CREAT | O_RDWR, 0600, 1, 8);
  sys(NR_mq_unlink, "q.w");
  if (fork() == 0) {
    sleep_ms(30);
    send_q(q, "late", 4, 2);
    quit(0);
  }
  recv_q("a receive blocked until the child sends", q, 8, 0);
  reap();
  send_q(q, "full", 4, 0);
  if (fork() == 0) {
    sleep_ms(30);
    sys(NR_mq_timedreceive, q, buf, 8, 0, 0);
    quit(0);
  }
  show("a send blocked until the child receives", send_q(q, "next", 4, 0));
  reap();
  recv_q("and it is queued", q, 8, PAST);

  show("the first message is gone", sys(NR_mq_timedreceive, q, buf, 8, 0, PAST));
  show("a handler is installed", sigaction(SIGUSR1, on_signal, 0, 0));
  long signaller = send_signals(SIGUSR1);
  show("a receive that a signal ends", sys(NR_mq_timedreceive, q, buf, 8, 0, 0));
  stop_signals(signaller);

  // Two senders waiting for room get their turn in the order of arrival.
  send_q(q, "1", 1, 0);
  if (fork() == 0) {
    send_q(q, "2", 1, 0);
    quit(0);
  }
  sleep_ms(20);
  sys(NR_mq_timedreceive, q, buf, 8, 0, 0);
  reap();
  recv_q("the blocked sender's message", q, 8, PAST);

  // poll
  struct pollfd p = { (int)q, POLLIN | POLLOUT, 0 };
  struct timespec zero = { 0, 0 };
  show("ppoll of an empty queue", sys(NR_ppoll, &p, 1, &zero, 0, 8));
  show("revents", p.revents);
  send_q(q, "p", 1, 0);
  p.revents = 0;
  show("ppoll of a full queue", sys(NR_ppoll, &p, 1, &zero, 0, 8));
  show("revents", p.revents);
  recv_q("drain", q, 8, PAST);
  if (fork() == 0) {
    sleep_ms(30);
    send_q(q, "w", 1, 0);
    quit(0);
  }
  p.events = POLLIN;
  p.revents = 0;
  struct timespec wait = { 2, 0 };
  show("ppoll waits for a message", sys(NR_ppoll, &p, 1, &wait, 0, 8));
  show("revents", p.revents);
  reap();
  recv_q("drain again", q, 8, PAST);
}

static void reading(void) {
  long q = open_q("q.x", O_CREAT | O_RDWR, 0600, 4, 16);
  sys(NR_mq_unlink, "q.x");
  send_q(q, "abc", 3, 0);
  send_q(q, "de", 2, 0);
  show("read of the descriptor", sys(NR_read, q, buf, 100));
  show_text("what it says", buf, 54);
  show("a short buffer", sys(NR_read, q, buf, 10));
  show("write", sys(NR_write, q, "x", 1));
  show("lseek to 0", sys(NR_lseek, q, 0, 0));
  show("read again", sys(NR_read, q, buf, 5));
  show_text("five bytes", buf, 5);
  show("lseek from the current position", sys(NR_lseek, q, 2, 1));
  show("read after it", sys(NR_read, q, buf, 4));
  show_text("four bytes", buf, 4);
  show("lseek to -1", sys(NR_lseek, q, -1, 0));
  show("lseek from the end", sys(NR_lseek, q, 0, 2));
  show("pread", sys(NR_pread64, q, buf, 6, 3));
  show_text("six bytes", buf, 6);
  show("pread past the end", sys(NR_pread64, q, buf, 6, 100));
  show("pwrite", sys(NR_pwrite64, q, "x", 1, 0));
  show("a read of 0 bytes", sys(NR_read, q, buf, 0));
  show("a read at a bad address", sys(NR_read, q, 0x10, 5));
  u64 fs[8] = { 0 };
  show("fstatfs", sys(NR_fstatfs, q, fs));
  show_hex("f_type", fs[0]);
}

static void notification(void) {
  long q = open_q("q.n", O_CREAT | O_RDWR, 0600, 4, 16);
  sys(NR_mq_unlink, "q.n");
  block(bit(SIGUSR1) | bit(SIGUSR2));
  struct sigevent ev = { 7, SIGUSR1, SIGEV_SIGNAL, { 0 } };
  show("remove with none registered", sys(NR_mq_notify, q, 0));
  show("register a signal", sys(NR_mq_notify, q, &ev));
  show("register again", sys(NR_mq_notify, q, &ev));
  sys(NR_lseek, q, 0, 0);
  show("read tells", sys(NR_read, q, buf, 100));
  yes("the pid is ours", ({ long pid = 0; for (int i = 0; i < 6; i++) { char c = buf[53 + i]; if (c >= '0' && c <= '9') pid = pid * 10 + c - '0'; } pid == sys(NR_getpid); }));
  show_text("the part before it", buf, 53);
  send_q(q, "a", 1, 0);
  notified("the signal", SIGUSR1);
  send_q(q, "b", 1, 0);
  notified("no second signal", SIGUSR1);
  show("register with messages queued", sys(NR_mq_notify, q, &ev));
  send_q(q, "c", 1, 0);
  notified("no signal, the queue was not empty", SIGUSR1);
  recv_q("r1", q, 16, PAST);
  recv_q("r2", q, 16, PAST);
  recv_q("r3", q, 16, PAST);
  send_q(q, "d", 1, 0);
  notified("the signal now", SIGUSR1);
  recv_q("r4", q, 16, PAST);
  show("register", sys(NR_mq_notify, q, &ev));
  show("remove", sys(NR_mq_notify, q, 0));
  send_q(q, "e", 1, 0);
  notified("no signal after remove", SIGUSR1);
  recv_q("r5", q, 16, PAST);
  struct sigevent none = { 0, 0, SIGEV_NONE, { 0 } };
  show("register SIGEV_NONE", sys(NR_mq_notify, q, &none));
  sys(NR_lseek, q, 0, 0);
  show("read tells", sys(NR_read, q, buf, 100));
  show_text("what it says", buf, 53);
  yes("the pid is ours", ({ long pid = 0; for (int i = 0; i < 6; i++) { char c = buf[53 + i]; if (c >= '0' && c <= '9') pid = pid * 10 + c - '0'; } pid == sys(NR_getpid); }));
  send_q(q, "f", 1, 0);
  notified("no signal", SIGUSR1);
  show("the registration is used up", sys(NR_mq_notify, q, &ev));
  recv_q("r6", q, 16, PAST);
  show("remove", sys(NR_mq_notify, q, 0));
  show("another registration", notify_with(q, 0, SIGUSR2, SIGEV_SIGNAL));
  if (fork() == 0) {
    show("a child registers while it is held", sys(NR_mq_notify, q, &ev));
    show("a child removes what it does not hold", sys(NR_mq_notify, q, 0));
    quit(0);
  }
  reap();
  show("still held", sys(NR_mq_notify, q, &ev));
  send_q(q, "g", 1, 0);
  notified("the second signal number", SIGUSR2);
  recv_q("r7", q, 16, PAST);
  show("SIGEV_THREAD_ID", notify_with(q, 0, SIGUSR1, SIGEV_THREAD_ID));
  show("signal number 65", notify_with(q, 0, 65, SIGEV_SIGNAL));
  show("signal number -1", notify_with(q, 0, -1, SIGEV_SIGNAL));
  show("notification 3", notify_with(q, 0, SIGUSR1, 3));
  show("signal 0", notify_with(q, 5, 0, SIGEV_SIGNAL));
  send_q(q, "h", 1, 0);
  notified("signal 0 is no signal", SIGUSR1);
  recv_q("r8", q, 16, PAST);
  show("a plain descriptor", sys(NR_mq_notify, 1, &ev));
  show("a bad descriptor", sys(NR_mq_notify, 99, &ev));
  show("a bad address", sys(NR_mq_notify, q, 0x10));
  show("SIGEV_THREAD without a socket", notify_with(q, 0, 0, SIGEV_THREAD));

  // The close of the descriptor that registered removes the registration.
  long q2 = open_q("q.n2", O_CREAT | O_RDWR, 0600, 4, 16);
  sys(NR_mq_unlink, "q.n2");
  show("register on another queue", sys(NR_mq_notify, q2, &ev));
  sys(NR_close, q2);
}

static void extended_attributes(void) {
  char name[300];
  show("removexattr of an attribute the file lacks", sys(NR_removexattr, "/file.txt", "user.x"));
  show("removexattr of a name without a namespace", sys(NR_removexattr, "/file.txt", "x"));
  show("removexattr of an empty name", sys(NR_removexattr, "/file.txt", ""));
  show("removexattr of a missing path", sys(NR_removexattr, "/missing", "user.x"));
  show("removexattr below a file", sys(NR_removexattr, "/file.txt/x", "user.x"));
  show("removexattr of a security attribute", sys(NR_removexattr, "/file.txt", "security.selinux"));
  show("removexattr of a trusted attribute", sys(NR_removexattr, "/file.txt", "trusted.x"));
  show("removexattr of a system attribute", sys(NR_removexattr, "/file.txt", "system.x"));
  show("removexattr of a directory", sys(NR_removexattr, "/dir", "user.x"));
  show("removexattr of a link", sys(NR_removexattr, "/link", "user.x"));
  show("lremovexattr of a link", sys(NR_lremovexattr, "/link", "user.x"));
  show("lremovexattr of a file", sys(NR_lremovexattr, "/file.txt", "user.x"));
  show("removexattr of a bad path", sys(NR_removexattr, 8, "user.x"));
  show("removexattr of a bad name", sys(NR_removexattr, "/file.txt", 8));
  for (int i = 0; i < 299; i++) name[i] = 'a';
  name[0] = 'u', name[1] = 's', name[2] = 'e', name[3] = 'r', name[4] = '.';
  name[299] = 0;
  show("removexattr of a name of 299 bytes", sys(NR_removexattr, "/file.txt", name));
  name[255] = 0;
  show("removexattr of a name of 255 bytes", sys(NR_removexattr, "/file.txt", name));
  name[254] = 0;
  show("removexattr of a name of 254 bytes", sys(NR_removexattr, "/file.txt", name));
  long fd = sys(NR_openat, AT_FDCWD, "/file.txt", 0, 0);
  show("fremovexattr", sys(NR_fremovexattr, fd, "user.x"));
  show("fremovexattr of a name without a namespace", sys(NR_fremovexattr, fd, "x"));
  sys(NR_close, fd);
  show("fremovexattr of a closed descriptor", sys(NR_fremovexattr, fd, "user.x"));
  long dir = sys(NR_openat, AT_FDCWD, "/dir", O_DIRECTORY, 0);
  show("fremovexattr of a directory", sys(NR_fremovexattr, dir, "user.x"));
  sys(NR_close, dir);
  long path = sys(NR_openat, AT_FDCWD, "/file.txt", 010000000, 0);
  show("fremovexattr of an O_PATH descriptor", sys(NR_fremovexattr, path, "user.x"));
  show("the same, getxattr", sys(NR_fgetxattr, path, "user.x", name, 16));
  sys(NR_close, path);
  show("fremovexattr of a pipe", ({ int fds[2]; sys(NR_pipe2, fds, 0); sys(NR_fremovexattr, fds[0], "user.x"); }));
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  opening();
  limits();
  messages();
  waiting();
  reading();
  notification();
  extended_attributes();
  return 0;
}
