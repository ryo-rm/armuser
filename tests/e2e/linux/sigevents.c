// The calls of the group sigevents (signalfd4, rt_sigsuspend, rt_sigqueueinfo and rt_tgsigqueueinfo), as the kernel answers them. This program holds the cases
// of crates/linux/src/calls/sigevents_state.rs. The inotify calls are not here: the layer has no source of file-change events.
#include "sys.h"

enum {
  NR_signalfd4 = 74, NR_rt_sigsuspend = 133, NR_rt_sigtimedwait = 137, NR_rt_sigqueueinfo = 138, NR_rt_tgsigqueueinfo = 240, NR_tgkill = 131, NR_ppoll_ = 73,
  SFD_NONBLOCK = 04000, SFD_CLOEXEC = 02000000, SIGINT = 2, SIGRT1 = 40, SIGRT2 = 41, SIGRTMAX = 64, SI_QUEUE = -1, SI_TKILL = -6, SI_USER = 0, POLLIN = 1,
};

// struct signalfd_siginfo: 128 bytes.
struct ssi {
  u32 signo;
  int errno_, code;
  u32 pid, uid;
  int fd;
  u32 tid, band, overrun, trapno;
  int status, int_;
  u64 ptr, utime, stime, addr;
  u8 rest[48];
};
// struct siginfo as rt_sigqueueinfo takes it and rt_sigtimedwait gives it: si_signo, si_errno, si_code, si_pid and si_uid at 16 and 20, si_value at 24.
struct info {
  int signo, errno_, code, pad;
  int pid, uid;
  u64 value;
  char rest[96];
};
struct pollfd {
  int fd;
  short events, revents;
};

static long handled, handled_code;
static u64 handled_value, handled_mask;
static void on_signal(int sig) {
  handled = sig;
  handled_mask = 0;
  sys(NR_rt_sigprocmask, 0, 0, &handled_mask, 8);
}
static void on_info(int sig, struct info *i, void *uc) {
  (void)uc;
  handled = sig;
  handled_code = i->code;
  handled_value = i->value;
}

static void block(u64 set) { sys(NR_rt_sigprocmask, 0, &set, 0, 8); }
static void unblock(u64 set) { sys(NR_rt_sigprocmask, 1, &set, 0, 8); }
static u64 pending(void) {
  u64 m = 0;
  sys(NR_rt_sigpending, &m, 8);
  return m;
}
static u64 mask_now(void) {
  u64 m = 0;
  sys(NR_rt_sigprocmask, 0, 0, &m, 8);
  return m;
}
static long take(u64 set, struct info *in) {
  struct timespec now = { 0, 0 };
  return sys(NR_rt_sigtimedwait, &set, in, &now, 8);
}
static long signalfd(long fd, u64 mask, long flags) { return sys(NR_signalfd4, fd, &mask, 8, flags); }
static long poll_in(int fd) {
  struct pollfd p = { fd, POLLIN, 0 };
  struct timespec now = { 0, 0 };
  long r = sys(NR_ppoll_, &p, 1, &now, 0, 0);
  return r < 0 ? r : p.revents;
}
// A number that may be negative and is not an errno (an si_code).
static void shown(const char *what, long v) {
  label(what);
  num(v);
  end();
}
static void drain(void) {
  struct info in;
  while (take(~0ul, &in) > 0) {}
}

static void create(void) {
  u64 m = bit(SIGUSR1) | bit(SIGUSR2);
  block(m);
  long fd = signalfd(-1, m, 0);
  yes("a descriptor is made", fd >= 0);
  show("F_GETFL of a blocking one", sys(NR_fcntl, fd, F_GETFL));
  show("F_GETFD of a blocking one", sys(NR_fcntl, fd, F_GETFD));
  long nb = signalfd(-1, m, SFD_NONBLOCK | SFD_CLOEXEC);
  show("F_GETFL of a non-blocking one", sys(NR_fcntl, nb, F_GETFL));
  show("F_GETFD of a close-on-exec one", sys(NR_fcntl, nb, F_GETFD));
  show("a flag the call does not know", signalfd(-1, m, 1));
  show("a set size of 4", sys(NR_signalfd4, -1, &m, 4, 0));
  show("a set size of 16", sys(NR_signalfd4, -1, &m, 16, 0));
  show("a bad set", sys(NR_signalfd4, -1, 8, 8, 0));
  show("a bad set and a bad flag", sys(NR_signalfd4, -1, 8, 8, 1));
  show("a bad size and a bad flag", sys(NR_signalfd4, -1, &m, 4, 1));
  show("a descriptor that is not open", signalfd(99, m, 0));
  show("a descriptor that is not a signalfd", signalfd(1, m, 0));
  show("a descriptor of -2", signalfd(-2, m, 0));
  show("an update returns the descriptor", signalfd(nb, m, 0) == nb);
  show("an update with a bad flag", signalfd(nb, m, 1));
  show("an update does not change the flags", sys(NR_fcntl, nb, F_GETFL));
  show("write", sys(NR_write, nb, "x", 1));
  show("lseek", sys(NR_lseek, nb, 5, 0));
  show("pread64", sys(NR_pread64, nb, &m, 8, 0));
  show("close", sys(NR_close, fd));
  show("close of the other", sys(NR_close, nb));
}

static void reading(void) {
  struct ssi s[3];
  u64 m = bit(SIGUSR1) | bit(SIGUSR2);
  long me = sys(NR_getpid), tid = sys(NR_gettid);
  block(m | bit(SIGRT1));
  long fd = signalfd(-1, m, SFD_NONBLOCK);
  show("nothing is pending", sys(NR_read, fd, s, 128));
  show("a buffer of 127 bytes", sys(NR_read, fd, s, 127));
  show("a buffer of 0 bytes", sys(NR_read, fd, s, 0));
  show("a bad buffer, nothing pending", sys(NR_read, fd, 8, 128));
  show("poll, nothing pending", poll_in(fd));

  sys(NR_kill, me, SIGUSR1);
  show("poll, one pending", poll_in(fd));
  show("a buffer of 127 bytes, one pending", sys(NR_read, fd, s, 127));
  show_hex("the signal is still pending", pending());
  show("a read", sys(NR_read, fd, s, 128));
  show("ssi_signo", s[0].signo);
  show("ssi_errno", s[0].errno_);
  shown("ssi_code", s[0].code);
  yes("ssi_pid is the sender", s[0].pid == me);
  yes("ssi_uid is the sender's", s[0].uid == sys(NR_getuid));
  show("ssi_int", s[0].int_);
  show("ssi_tid", s[0].tid);
  show_hex("nothing is pending", pending());
  show("poll after", poll_in(fd));
  show("a read after", sys(NR_read, fd, s, 128));

  sys(NR_kill, me, SIGUSR2);
  sys(NR_kill, me, SIGUSR1);
  show("poll, two pending", poll_in(fd));
  show("one slot of 128 bytes takes one", sys(NR_read, fd, s, 128));
  show("the lowest number first", s[0].signo);
  show("a buffer of 300 bytes takes the one left", sys(NR_read, fd, s, 300));
  show("then the other", s[0].signo);
  sys(NR_kill, me, SIGUSR1);
  sys(NR_kill, me, SIGUSR2);
  show("two in a buffer of 384 bytes", sys(NR_read, fd, s, 384));
  show("the first", s[0].signo);
  show("the second", s[1].signo);

  // A signal that is not in the mask stays pending.
  sys(NR_kill, me, SIGRT1);
  show("a signal of another number", sys(NR_read, fd, s, 128));
  show("poll, a signal of another number", poll_in(fd));
  show_hex("it is pending", pending());
  show("the mask is changed", signalfd(fd, bit(SIGRT1), 0) == fd);
  show("the signal is read", sys(NR_read, fd, s, 128));
  show("its number", s[0].signo);
  sys(NR_kill, me, SIGUSR1);
  show("the old mask no longer applies", sys(NR_read, fd, s, 128));
  show("SIGKILL and SIGSTOP in the mask are dropped", signalfd(fd, bit(SIGKILL) | bit(SIGSTOP), 0) == fd);
  sys(NR_kill, me, SIGUSR1);
  show("an empty mask", sys(NR_read, fd, s, 128));
  drain();

  // A signal sent to this thread by tgkill, and one with a value.
  signalfd(fd, m | bit(SIGRT1), 0);
  sys(NR_tgkill, me, tid, SIGUSR1);
  show("tgkill", sys(NR_read, fd, s, 128));
  shown("its code", s[0].code);
  yes("its sender", s[0].pid == me);
  struct info q = { 0, 0, SI_QUEUE, 0, 777, 55, 0x1122334455667788ul, {0} };
  show("sigqueue", sys(NR_rt_sigqueueinfo, me, SIGRT1, &q));
  show("a read", sys(NR_read, fd, s, 128));
  shown("its code", s[0].code);
  show("its pid as given", s[0].pid);
  show("its uid as given", s[0].uid);
  show_hex("its int", (u32)s[0].int_);
  show_hex("its ptr", s[0].ptr);
  q.code = SI_USER;
  show("sigqueue with SI_USER", sys(NR_rt_sigqueueinfo, me, SIGRT1, &q));
  show("a read", sys(NR_read, fd, s, 128));
  shown("its code", s[0].code);
  show("its pid as given", s[0].pid);
  show_hex("its ptr", s[0].ptr);
  sys(NR_close, fd);
  drain();

  // A bad buffer after a signal is pending: the signal is taken, as in rt_sigtimedwait.
  fd = signalfd(-1, m, SFD_NONBLOCK);
  sys(NR_kill, me, SIGUSR1);
  show("a bad buffer, one pending", sys(NR_read, fd, 8, 128));
  show_hex("the signal", pending());
  drain();
  sys(NR_close, fd);
}

static void blocking(void) {
  struct ssi s;
  u64 m = bit(SIGUSR1);
  long me = sys(NR_getpid);
  block(m);
  long fd = signalfd(-1, m, 0);
  long child = fork();
  if (child == 0) {
    sleep_ms(30);
    sys(NR_kill, me, SIGUSR1);
    quit(0);
  }
  show("a read that waits for a signal", sys(NR_read, fd, &s, 128));
  show("ssi_signo", s.signo);
  yes("ssi_pid is the child", s.pid == child);
  sys(NR_wait4, child, 0, 0, 0);
  // A signal that is handled interrupts the wait.
  sigaction(SIGINT, on_signal, 0, 0);
  handled = 0;
  child = send_signals(SIGINT);
  show("a handler interrupts the read", sys(NR_read, fd, &s, 128));
  stop_signals(child);
  show("the handler ran", handled);
  sys(NR_close, fd);
  unblock(m);
}

static void suspend(void) {
  u64 empty = 0, all = ~0ul, orig;
  long me = sys(NR_getpid);
  show("a set size of 4", sys(NR_rt_sigsuspend, &empty, 4));
  show("a set size of 16", sys(NR_rt_sigsuspend, &empty, 16));
  show("a bad set", sys(NR_rt_sigsuspend, 8, 8));
  show("a bad set and a bad size", sys(NR_rt_sigsuspend, 8, 4));
  block(bit(SIGUSR1));
  orig = mask_now();
  sigaction(SIGUSR1, on_signal, 0, bit(SIGUSR2));
  // A signal that is pending and unblocked by the new mask ends the call at once.
  sys(NR_kill, me, SIGUSR1);
  handled = 0;
  show("a pending signal", sys(NR_rt_sigsuspend, &empty, 8));
  show("the handler ran", handled);
  show_hex("the mask in the handler", handled_mask);
  show_hex("the mask after", mask_now());
  yes("the mask is as it was", mask_now() == orig);
  show_hex("nothing is pending", pending());

  // A signal from a child: an ignored one does not end the call, a handled one does.
  struct ksigaction ign = { (void *)1, 0, 0, 0 };
  sys(NR_rt_sigaction, SIGUSR2, &ign, 0, 8);
  long child = fork();
  if (child == 0) {
    sleep_ms(30);
    sys(NR_kill, me, SIGUSR2);
    sleep_ms(30);
    sys(NR_kill, me, SIGUSR1);
    quit(0);
  }
  handled = 0;
  show("a signal from a child", sys(NR_rt_sigsuspend, &empty, 8));
  show("the handler ran", handled);
  yes("the mask is as it was", mask_now() == orig);
  sys(NR_wait4, child, 0, 0, 0);

  // SIGKILL and SIGSTOP in the set change nothing: they are never blocked.
  child = fork();
  if (child == 0) {
    sleep_ms(30);
    sys(NR_kill, me, SIGUSR1);
    quit(0);
  }
  handled = 0;
  all = ~bit(SIGUSR1);
  show("a set of every signal but one", sys(NR_rt_sigsuspend, &all, 8));
  show("the handler ran", handled);
  show_hex("the mask in the handler", handled_mask);
  yes("the mask is as it was", mask_now() == orig);
  sys(NR_wait4, child, 0, 0, 0);
  unblock(bit(SIGUSR1));
}

static void queue(void) {
  struct info q, in;
  long me = sys(NR_getpid), tid = sys(NR_gettid);
  u64 rt = bit(SIGRT1) | bit(SIGRT2) | bit(SIGRTMAX);
  block(rt | bit(SIGUSR1));
  q = (struct info){ 0, 0, SI_QUEUE, 0, 4321, 77, 0, {0} };

  show("signal 0 is a check", sys(NR_rt_sigqueueinfo, me, 0, &q));
  show("signal 65", sys(NR_rt_sigqueueinfo, me, 65, &q));
  show("signal 64", sys(NR_rt_sigqueueinfo, me, SIGRTMAX, &q));
  show_hex("pending", pending());
  show("a bad process", sys(NR_rt_sigqueueinfo, 99999, SIGRT1, &q));
  show("process 0", sys(NR_rt_sigqueueinfo, 0, SIGRT1, &q));
  show("process -1", sys(NR_rt_sigqueueinfo, -1, SIGRT1, &q));
  show("a bad info", sys(NR_rt_sigqueueinfo, me, SIGRT1, 8));
  show("a bad info and signal 65", sys(NR_rt_sigqueueinfo, me, 65, 8));
  show("a bad process and signal 65", sys(NR_rt_sigqueueinfo, 99999, 65, &q));
  show("a bad process and a bad info", sys(NR_rt_sigqueueinfo, 99999, SIGRT1, 8));
  show("signal 0, a bad process", sys(NR_rt_sigqueueinfo, 99999, 0, &q));
  drain();

  // Queued instances of a real-time signal each arrive, in the order they were sent.
  for (u64 v = 1; v <= 3; v++) {
    q.value = v;
    show("sigqueue", sys(NR_rt_sigqueueinfo, me, SIGRT1, &q));
  }
  show_hex("pending", pending());
  for (int i = 0; i < 4; i++) {
    in.value = 0;
    show("take", take(bit(SIGRT1), &in));
    show("its value", in.value);
  }
  show_hex("pending after", pending());
  // The lowest number goes first, the instances of one number in order.
  q.value = 5;
  sys(NR_rt_sigqueueinfo, me, SIGRT2, &q);
  q.value = 6;
  sys(NR_rt_sigqueueinfo, me, SIGRT1, &q);
  q.value = 7;
  sys(NR_rt_sigqueueinfo, me, SIGRT2, &q);
  q.value = 8;
  sys(NR_rt_sigqueueinfo, me, SIGRT1, &q);
  for (int i = 0; i < 5; i++) {
    in.value = 0;
    long r = take(rt, &in);
    show("take", r);
    show("its value", in.value);
  }
  // A signal of the ordinary kind is queued once.
  q.value = 1;
  show("sigqueue of SIGUSR1", sys(NR_rt_sigqueueinfo, me, SIGUSR1, &q));
  q.value = 2;
  show("again", sys(NR_rt_sigqueueinfo, me, SIGUSR1, &q));
  in.value = 0;
  show("take", take(bit(SIGUSR1), &in));
  show("its value", in.value);
  show("take again", take(bit(SIGUSR1), &in));

  // The siginfo that arrives: code, sender and value as given. The layout depends on the code.
  q = (struct info){ 0, 0, SI_QUEUE, 0, 4321, 77, 0x0102030405060708ul, {0} };
  sys(NR_rt_sigqueueinfo, me, SIGRT1, &q);
  in = (struct info){ -1, -1, -1, 0, -1, -1, 0, {0} };
  show("take", take(bit(SIGRT1), &in));
  show("si_signo", in.signo);
  shown("si_code", in.code);
  show("si_pid", in.pid);
  show("si_uid", in.uid);
  show_hex("si_value", in.value);
  q = (struct info){ 0, 0, 0, 0, 4321, 77, 0x0102030405060708ul, {0} };
  show("with SI_USER", sys(NR_rt_sigqueueinfo, me, SIGRT1, &q));
  in = (struct info){ -1, -1, -1, 0, -1, -1, 5, {0} };
  show("take", take(bit(SIGRT1), &in));
  shown("si_code", in.code);
  show("si_pid", in.pid);
  show("si_uid", in.uid);
  show_hex("si_value", in.value);
  q = (struct info){ 99, 0, -100, 0, 4321, 77, 0x0102030405060708ul, {0} };
  show("with another si_signo and a code of -100", sys(NR_rt_sigqueueinfo, me, SIGRT1, &q));
  in = (struct info){ -1, -1, -1, 0, -1, -1, 5, {0} };
  show("take", take(bit(SIGRT1), &in));
  show("si_signo", in.signo);
  shown("si_code", in.code);
  show_hex("si_value", in.value);
  q.code = SI_TKILL;
  show("with SI_TKILL", sys(NR_rt_sigqueueinfo, me, SIGRT1, &q));
  in = (struct info){ -1, -1, -1, 0, -1, -1, 5, {0} };
  show("take", take(bit(SIGRT1), &in));
  shown("si_code", in.code);
  show_hex("si_value", in.value);
  q.code = 7;
  show("with a positive code", sys(NR_rt_sigqueueinfo, me, SIGRT1, &q));
  in = (struct info){ -1, -1, -1, 0, -1, -1, 5, {0} };
  show("take", take(bit(SIGRT1), &in));
  shown("si_code", in.code);
  show("si_pid", in.pid);
  show_hex("si_value", in.value);
  drain();

  // To another process: only a code below zero that is not SI_TKILL.
  long child = fork();
  if (child == 0) {
    struct timespec far = { 5, 0 };
    u64 set = bit(SIGRT1); // blocked already: the mask is inherited
    struct info got = { 0, 0, 0, 0, 0, 0, 0, {0} };
    long r = sys(NR_rt_sigtimedwait, &set, &got, &far, 8);
    show("the child takes", r);
    shown("si_code", got.code);
    yes("si_pid as given", got.pid == 4321);
    show_hex("si_value", got.value);
    quit(0);
  }
  q = (struct info){ 0, 0, 0, 0, 4321, 77, 9, {0} };
  show("SI_USER to a child", sys(NR_rt_sigqueueinfo, child, SIGRT1, &q));
  q.code = SI_TKILL;
  show("SI_TKILL to a child", sys(NR_rt_sigqueueinfo, child, SIGRT1, &q));
  q.code = 5;
  show("a positive code to a child", sys(NR_rt_sigqueueinfo, child, SIGRT1, &q));
  show("signal 0 with SI_USER to a child", sys(NR_rt_sigqueueinfo, child, 0, &q));
  q.code = SI_QUEUE;
  q.value = 0xabcdef;
  long sent = sys(NR_rt_sigqueueinfo, child, SIGRT1, &q);
  sys(NR_wait4, child, 0, 0, 0);
  show("SI_QUEUE to a child", sent);
  show("to a process that was waited for", sys(NR_rt_sigqueueinfo, child, SIGRT1, &q));

  // A handler gets the siginfo.
  struct ksigaction a = { on_info, SA_SIGINFO | SA_RESTORER, restorer, 0 };
  sys(NR_rt_sigaction, SIGRT2, &a, 0, 8);
  q = (struct info){ 0, 0, SI_QUEUE, 0, 1, 2, 0x55aa, {0} };
  sys(NR_rt_sigqueueinfo, me, SIGRT2, &q);
  handled = 0;
  unblock(bit(SIGRT2));
  show("the handler ran", handled);
  shown("its si_code", handled_code);
  show_hex("its si_value", handled_value);
  block(bit(SIGRT2));

  // rt_tgsigqueueinfo.
  q = (struct info){ 0, 0, SI_QUEUE, 0, 4321, 77, 0x99, {0} };
  show("tgsigqueue", sys(NR_rt_tgsigqueueinfo, me, tid, SIGRT1, &q));
  in = (struct info){ -1, -1, -1, 0, -1, -1, 5, {0} };
  show("take", take(bit(SIGRT1), &in));
  shown("si_code", in.code);
  show_hex("si_value", in.value);
  show("a bad thread", sys(NR_rt_tgsigqueueinfo, me, 99999, SIGRT1, &q));
  show("a bad process", sys(NR_rt_tgsigqueueinfo, 99999, tid, SIGRT1, &q));
  show("process 0", sys(NR_rt_tgsigqueueinfo, 0, tid, SIGRT1, &q));
  show("thread 0", sys(NR_rt_tgsigqueueinfo, me, 0, SIGRT1, &q));
  show("thread -1", sys(NR_rt_tgsigqueueinfo, me, -1, SIGRT1, &q));
  show("signal 65", sys(NR_rt_tgsigqueueinfo, me, tid, 65, &q));
  show("signal 65 and a bad thread", sys(NR_rt_tgsigqueueinfo, me, 99999, 65, &q));
  show("signal 65 and thread 0", sys(NR_rt_tgsigqueueinfo, me, 0, 65, &q));
  show("signal 0", sys(NR_rt_tgsigqueueinfo, me, tid, 0, &q));
  show("a bad info", sys(NR_rt_tgsigqueueinfo, me, tid, SIGRT1, 8));
  show("a bad info and signal 65", sys(NR_rt_tgsigqueueinfo, me, 99999, 65, 8));
  show("a bad thread and thread 0", sys(NR_rt_tgsigqueueinfo, 0, 0, SIGRT1, &q));
  q.code = 0;
  show("SI_USER to this thread", sys(NR_rt_tgsigqueueinfo, me, tid, SIGRT1, &q));
  drain();
  // The signal goes to the thread, not the process.
  q.code = SI_QUEUE;
  sys(NR_rt_tgsigqueueinfo, me, tid, SIGRT1, &q);
  show_hex("pending", pending());
  drain();
  unblock(rt | bit(SIGUSR1));
}

// What becomes of a signal that is sent while one of its number waits: a real-time signal waits behind it, whoever sends it, and a signal below
// SIGRTMIN is not sent again, so the siginfo that waits is the first sender's.
static void instances(void) {
  long me = sys(NR_getpid), tid = sys(NR_gettid);
  u64 rt = bit(SIGRT1);
  struct info in, q = { 0, 0, SI_QUEUE, 0, 777, 55, 7, {0} };
  block(rt | bit(SIGUSR1) | bit(SIGCHLD));
  sys(NR_kill, me, SIGRT1);
  sys(NR_kill, me, SIGRT1);
  sys(NR_rt_sigqueueinfo, me, SIGRT1, &q);
  show("a real-time signal sent twice by kill and once by sigqueue: the first", take(rt, &in));
  shown("its code", in.code);
  show("the second", take(rt, &in));
  shown("its code", in.code);
  show("the third", take(rt, &in));
  shown("its code", in.code);
  show("its value", (long)in.value);
  show("then none", take(rt, &in));
  sys(NR_tgkill, me, tid, SIGRT1);
  sys(NR_tgkill, me, tid, SIGRT1);
  show("a real-time signal sent twice by tgkill: the first", take(rt, &in));
  shown("its code", in.code);
  show("the second", take(rt, &in));
  show("then none", take(rt, &in));
  sys(NR_rt_sigqueueinfo, me, SIGUSR1, &q);
  sys(NR_kill, me, SIGUSR1);
  show("SIGUSR1 sent by sigqueue and then by kill", take(bit(SIGUSR1), &in));
  shown("its code", in.code);
  show("its value", (long)in.value);
  show("then none", take(bit(SIGUSR1), &in));
  // Two children exit, one after the other: the SIGCHLD that waits tells of the first.
  long first = fork();
  if (first == 0) quit(3);
  sys(NR_wait4, first, 0, 0, 0);
  long second = fork();
  if (second == 0) quit(4);
  sys(NR_wait4, second, 0, 0, 0);
  show("SIGCHLD after two children exited", take(bit(SIGCHLD), &in));
  shown("its code", in.code);
  yes("it names the first child", in.pid == first);
  show("with the status of the first", (int)in.value);
  show("then none", take(bit(SIGCHLD), &in));
  unblock(rt | bit(SIGUSR1) | bit(SIGCHLD));
}

// An action that ignores a signal discards the one that waits.
static void ignoring(void) {
  long me = sys(NR_getpid);
  u64 rt = bit(SIGRT1);
  struct info in;
  block(rt | bit(SIGUSR1) | bit(SIGCHLD));
  sigaction(SIGUSR1, on_signal, 0, 0);
  sys(NR_kill, me, SIGUSR1);
  show_hex("SIGUSR1 is pending", pending());
  sigaction(SIGUSR1, (void *)1, 0, 0);
  show_hex("pending after SIG_IGN", pending());
  handled = 0;
  sigaction(SIGUSR1, on_signal, 0, 0);
  unblock(bit(SIGUSR1));
  show("the handler set afterwards did not run", handled);
  sigaction(SIGUSR1, 0, 0, 0);
  sigaction(SIGCHLD, on_signal, 0, 0);
  sys(NR_kill, me, SIGCHLD);
  show_hex("SIGCHLD is pending", pending());
  sigaction(SIGCHLD, 0, 0, 0);
  show_hex("pending after SIG_DFL, which ignores it", pending());
  sys(NR_kill, me, SIGRT1);
  sys(NR_kill, me, SIGRT1);
  sigaction(SIGRT1, (void *)1, 0, 0);
  sigaction(SIGRT1, 0, 0, 0);
  show("two instances of a real-time signal after SIG_IGN", take(rt, &in));
  unblock(rt | bit(SIGCHLD));
}

// Which signal is taken first: one sent to the thread before one sent to the process, and a signal that a fault raises before the others.
static long order[4];
static int order_n;
static void on_order(int sig) {
  if (order_n < 4) order[order_n++] = sig;
}
static void ordering(void) {
  long me = sys(NR_getpid), tid = sys(NR_gettid);
  u64 both = bit(SIGUSR1) | bit(SIGUSR2), faults = bit(1) | bit(11);
  struct info in;
  block(both | faults);
  sys(NR_kill, me, SIGUSR1);
  sys(NR_tgkill, me, tid, SIGUSR2);
  show("SIGUSR1 for the process and SIGUSR2 for the thread: the first taken", take(both, &in));
  show("the second", take(both, &in));
  sys(NR_kill, me, 1);
  sys(NR_kill, me, 11);
  show("SIGHUP and SIGSEGV for the process: the first taken", take(faults, &in));
  show("the second", take(faults, &in));
  sigaction(SIGUSR1, on_order, 0, 0);
  sigaction(SIGUSR2, on_order, 0, 0);
  sys(NR_kill, me, SIGUSR1);
  sys(NR_tgkill, me, tid, SIGUSR2);
  unblock(both | faults);
  show("the handlers that ran", order_n);
  show("the first to run", order[0]);
  show("the second", order[1]);
  sigaction(SIGUSR1, 0, 0, 0);
  sigaction(SIGUSR2, 0, 0, 0);
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  create();
  reading();
  blocking();
  suspend();
  queue();
  instances();
  ignoring();
  ordering();
  return 0;
}
