// The ancillary data of the local family, as the kernel answers it: descriptors (SCM_RIGHTS), credentials (SCM_CREDENTIALS, SO_PASSCRED, SO_PEERCRED),
// what a receive with too little room keeps, and where a receive of a stream stops. Descriptor numbers are printed: both sides choose the lowest free one.
#include "sys.h"

enum {
  NR_bind = 200, NR_listen = 201, NR_accept = 202, NR_setuid = 146, NR_recvmmsg = 243, NR_sendmmsg = 269,
  AF_UNIX = 1, AF_INET = 2, SOCK_STREAM = 1, SOL_SOCKET = 1, SCM_RIGHTS = 1, SCM_CREDENTIALS = 2, SO_PASSCRED = 16, SO_PEERCRED = 17,
  MSG_PEEK = 2, MSG_CTRUNC = 8, MSG_DONTWAIT = 0x40, MSG_WAITALL = 0x100, MSG_NOSIGNAL = 0x4000, MSG_CMSG_CLOEXEC = 0x40000000,
  RLIMIT_NOFILE = 7, IPPROTO_TCP = 6,
};
struct iovec { void *base; u64 len; };
struct msghdr { void *name; u32 namelen, pad0; struct iovec *iov; u64 iovlen; void *control; u64 controllen; u32 flags, pad1; };
struct cmsghdr { u64 len; int level, type; };
struct ucred { int pid; u32 uid, gid; };
struct mmsghdr { struct msghdr h; u32 len, pad; };
struct sockaddr_un { u16 family; char path[108]; };

static char data[256];
static u64 control_words[160];
#define control ((char *)control_words)
static int got[260];
static int got_n;

static void shown(const char *what, long v) { show(what, v); }

// One header at control + at, with n bytes of data after it. Answers where the next one starts.
static u64 put_header(u64 at, u64 n, int level, int type, const void *body) {
  struct cmsghdr *h = (struct cmsghdr *)(control + at);
  h->len = 16 + n;
  h->level = level;
  h->type = type;
  memcpy(control + at + 16, body, n);
  return at + ((16 + n + 7) & ~7ul);
}

static long send_raw(int s, const char *text_of, u64 n, u64 control_n, int flags) {
  struct iovec v = { (void *)text_of, n };
  struct msghdr m = { 0, 0, 0, &v, 1, control_n ? control : 0, control_n, 0, 0 };
  return sys(NR_sendmsg, s, &m, flags);
}
static long send_fds(int s, const char *text_of, u64 n, const int *fds, int count) {
  u64 at = put_header(0, 4 * (u64)count, SOL_SOCKET, SCM_RIGHTS, fds);
  return send_raw(s, text_of, n, at, MSG_NOSIGNAL);
}

// A receive of at most want bytes with room bytes for ancillary data. Prints everything the receive says and collects the descriptors in got.
static long receive(const char *what, int s, u64 want, u64 room, int flags) {
  struct iovec v = { data, want };
  struct msghdr m = { 0, 0, 0, &v, 1, room == ~0ul ? 0 : control, room == ~0ul ? 0 : room, 77, 0 };
  got_n = 0;
  memset(control, 0, sizeof control_words);
  long r = sys(NR_recvmsg, s, &m, flags);
  say(what);
  say(": ");
  if (r < 0) {
    result(r);
    end();
    return r;
  }
  text(data, (u64)r);
  say(" flags ");
  hex(m.flags);
  say(" control ");
  num((long)m.controllen);
  end();
  for (u64 at = 0; at + 16 <= m.controllen;) {
    struct cmsghdr *h = (struct cmsghdr *)(control + at);
    say("  cmsg len ");
    num((long)h->len);
    say(" level ");
    num(h->level);
    say(" type ");
    num(h->type);
    if (h->type == SCM_CREDENTIALS && h->len >= 28) {
      struct ucred *c = (struct ucred *)(control + at + 16);
      say(c->pid == 0 ? " pid 0" : c->pid == sys(NR_getpid) ? " pid self" : " pid other");
      say(" uid ");
      num(c->uid);
      say(" gid ");
      num(c->gid);
    }
    if (h->type == SCM_RIGHTS) {
      int *fds = (int *)(control + at + 16);
      for (u64 i = 0; i < (h->len - 16) / 4; i++) got[got_n++] = fds[i];
      say(" fds ");
      num((long)((h->len - 16) / 4));
      if (got_n) {
        say(" from ");
        num(got[0]);
        say(" to ");
        num(got[got_n - 1]);
      }
    }
    end();
    if (h->len < 16) break;
    at += (h->len + 7) & ~7ul;
  }
  return r;
}
static void close_got(void) {
  for (int i = 0; i < got_n; i++) sys(NR_close, got[i]);
  got_n = 0;
}
static void pair(int *s) { sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, s); }
// Whether nothing holds the write end of the pipe any more: a read that does not wait finds the end.
static void ended(const char *what, int rd) {
  sys(NR_fcntl, rd, F_SETFL, O_NONBLOCK);
  show(what, sys(NR_read, rd, data, 8));
  sys(NR_fcntl, rd, F_SETFL, 0);
}

static void passing(void) {
  int s[2], p[2], q[2];
  pair(s);
  sys(NR_pipe2, p, 0);
  shown("send the write end of a pipe", send_fds(s[0], "a", 1, &p[1], 1));
  sys(NR_close, p[1]);
  ended("the pipe while the end is in flight", p[0]);
  receive("receive it", s[1], 16, 64, 0);
  show("its close-on-exec", sys(NR_fcntl, got[0], F_GETFD));
  show("write through it", sys(NR_write, got[0], "xy", 2));
  show_text("read at the other end", data, sys(NR_read, p[0], data, 8));
  close_got();
  ended("the pipe after it is closed", p[0]);
  sys(NR_close, p[0]);

  sys(NR_pipe2, p, 0);
  send_fds(s[0], "b", 1, &p[1], 1);
  receive("receive with MSG_CMSG_CLOEXEC", s[1], 16, 64, MSG_CMSG_CLOEXEC);
  show("its close-on-exec", sys(NR_fcntl, got[0], F_GETFD));
  close_got();
  sys(NR_close, p[0]);
  sys(NR_close, p[1]);

  long f = sys(NR_openat, AT_FDCWD, "/work/passed", O_RDWR | O_CREAT, 0600);
  sys(NR_write, f, "hello", 5);
  int ff = (int)f;
  send_fds(s[0], "f", 1, &ff, 1);
  sys(NR_close, f);
  receive("receive a file", s[1], 16, 64, 0);
  show("its position", sys(NR_lseek, got[0], 0, 1));
  sys(NR_lseek, got[0], 1, 0);
  show_text("its bytes", data, sys(NR_read, got[0], data, 8));
  close_got();

  pair(q);
  send_fds(s[0], "s", 1, &q[0], 1);
  sys(NR_close, q[0]);
  receive("receive a socket", s[1], 16, 64, 0);
  show("write into its peer", sys(NR_write, q[1], "through", 7));
  show_text("read from it", data, sys(NR_read, got[0], data, 16));
  close_got();
  show_text("its peer after it is closed", data, sys(NR_read, q[1], data, 16));
  sys(NR_close, q[1]);

  long pid = fork();
  if (pid == 0) {
    sys(NR_pipe2, p, 0);
    sys(NR_write, p[1], "child", 5);
    send_fds(s[1], "c", 1, &p[0], 1);
    quit(0);
  }
  sys(NR_wait4, pid, 0, 0, 0);
  receive("receive from a child that exited", s[0], 16, 64, 0);
  show_text("what it put in its pipe", data, sys(NR_read, got[0], data, 8));
  close_got();

  sys(NR_pipe2, p, 0);
  send_fds(s[0], "u", 1, &p[1], 1);
  sys(NR_close, p[1]);
  ended("a pipe end in a queue nobody read", p[0]);
  sys(NR_close, s[1]);
  ended("after the receiver closed", p[0]);
  sys(NR_close, p[0]);
  sys(NR_close, s[0]);
}

static void truncation(void) {
  int s[2], p[2][2], w[3];
  pair(s);
  static const u64 rooms[] = { 64, 32, 24, 23, 20, 19, 16, 8, 0, ~0ul };
  static const char *const names[] = { "room 64", "room 32", "room 24", "room 23", "room 20", "room 19", "room 16", "room 8", "room 0", "no control buffer" };
  for (int i = 0; i < 10; i++) {
    sys(NR_pipe2, p[0], 0);
    sys(NR_pipe2, p[1], 0);
    w[0] = p[0][1];
    w[1] = p[1][1];
    w[2] = p[1][1];
    send_fds(s[0], "t", 1, w, 3);
    sys(NR_close, p[0][1]);
    sys(NR_close, p[1][1]);
    receive(names[i], s[1], 16, rooms[i], 0);
    close_got();
    ended("  the first pipe", p[0][0]);
    ended("  the second pipe", p[1][0]);
    sys(NR_close, p[0][0]);
    sys(NR_close, p[1][0]);
  }
  sys(NR_pipe2, p[0], 0);
  send_fds(s[0], "r", 1, &p[0][1], 1);
  sys(NR_close, p[0][1]);
  show("read takes the byte", sys(NR_read, s[1], data, 8));
  ended("  and drops the descriptor", p[0][0]);
  sys(NR_close, p[0][0]);

  // A table with room for one more descriptor, and with none.
  sys(NR_pipe2, p[0], 0);
  w[0] = w[1] = p[0][1];
  struct { u64 cur, max; } old, low;
  sys(NR_prlimit64, 0, RLIMIT_NOFILE, 0, &old);
  long free_fd = sys(NR_dup, 0);
  sys(NR_close, free_fd);
  for (int room = 1; room >= 0; room--) {
    send_fds(s[0], "m", 1, w, 2);
    low.cur = (u64)(free_fd + room);
    low.max = old.max;
    sys(NR_prlimit64, 0, RLIMIT_NOFILE, &low, 0);
    receive(room ? "a table with room for one" : "a full table", s[1], 16, 64, 0);
    sys(NR_prlimit64, 0, RLIMIT_NOFILE, &old, 0);
    close_got();
  }
  sys(NR_close, p[0][0]);
  sys(NR_close, p[0][1]);
  sys(NR_close, s[0]);
  sys(NR_close, s[1]);
}

// A receive with no room for bytes still takes what rides on the first message, and leaves the bytes. A read of no bytes takes nothing.
static void no_room(void) {
  int s[2], p[2];
  pair(s);
  sys(NR_pipe2, p, 0);
  send_fds(s[0], "zz", 2, &p[1], 1);
  show("a read of no bytes", sys(NR_read, s[1], data, 0));
  receive("a peek of no bytes", s[1], 0, 64, MSG_PEEK);
  close_got();
  receive("a receive of no bytes", s[1], 0, 64, 0);
  close_got();
  receive("the bytes after it", s[1], 8, 64, 0);
  send_raw(s[0], "ab", 2, 0, 0);
  send_fds(s[0], "cd", 2, &p[1], 1);
  receive("no bytes of a message without a descriptor", s[1], 0, 64, 0);
  receive("the first message", s[1], 8, 64, 0);
  close_got();
  sys(NR_close, p[0]);
  sys(NR_close, p[1]);
  sys(NR_close, s[0]);
  sys(NR_close, s[1]);
}

// A receive whose control buffer cannot be written.
static void unwritable(const char *what, int s) {
  struct iovec v = { data, 8 };
  struct msghdr m = { 0, 0, 0, &v, 1, (void *)8, 64, 0, 0 };
  long r = sys(NR_recvmsg, s, &m, 0);
  say(what);
  say(": ");
  num(r);
  say(" flags ");
  hex(m.flags);
  say(" control ");
  num((long)m.controllen);
  end();
}

static void boundaries(void) {
  int s[2], p[2];
  pair(s);
  sys(NR_pipe2, p, 0);
  send_raw(s[0], "ab", 2, 0, 0);
  send_fds(s[0], "cd", 2, &p[1], 1);
  send_fds(s[0], "ef", 2, &p[1], 1);
  send_raw(s[0], "gh", 2, 0, 0);
  send_raw(s[0], "ij", 2, 0, 0);
  for (int i = 0; i < 3; i++) {
    receive("a read of the queue", s[1], 64, 64, 0);
    close_got();
  }

  send_fds(s[0], "wxyz", 4, &p[1], 1);
  receive("one byte of a message with a descriptor", s[1], 1, 64, 0);
  close_got();
  send_raw(s[0], "12", 2, 0, 0);
  receive("the rest of it and what follows", s[1], 64, 64, 0);

  send_raw(s[0], "pre", 3, 0, 0);
  send_fds(s[0], "peek", 4, &p[1], 1);
  receive("peek", s[1], 64, 64, MSG_PEEK);
  close_got();
  receive("peek again", s[1], 5, 64, MSG_PEEK);
  close_got();
  receive("the receive", s[1], 64, 64, 0);
  close_got();

  send_fds(s[0], "v", 1, &p[1], 1);
  struct iovec v[2] = { { data, 1 }, { data + 1, 1 } };
  struct mmsghdr m[1] = { { { 0, 0, 0, v, 2, control, 64, 0, 0 }, 0, 0 } };
  show("recvmmsg", sys(NR_recvmmsg, s[1], m, 1, MSG_DONTWAIT, 0));
  show("its control", (long)m[0].h.controllen);
  show("its descriptor", *(int *)(control + 16));
  sys(NR_close, *(int *)(control + 16));
  u64 at = put_header(0, 4, SOL_SOCKET, SCM_RIGHTS, &p[1]);
  struct iovec one = { data, 1 };
  struct mmsghdr out[1] = { { { 0, 0, 0, &one, 1, control, at, 0, 0 }, 0, 0 } };
  show("sendmmsg", sys(NR_sendmmsg, s[0], out, 1, 0));
  receive("receive what it sent", s[1], 8, 64, 0);
  close_got();
  sys(NR_close, p[0]);
  sys(NR_close, p[1]);
  sys(NR_close, s[0]);
  sys(NR_close, s[1]);
}

static void refusals(void) {
  static int many[260];
  int s[2], p[2], bad = 999;
  pair(s);
  sys(NR_pipe2, p, 0);
  for (int i = 0; i < 260; i++) many[i] = p[1];
  show("253 descriptors", send_fds(s[0], "m", 1, many, 253));
  receive("receive them", s[1], 8, sizeof control_words, 0);
  close_got();
  show("254 descriptors", send_fds(s[0], "m", 1, many, 254));
  u64 at = put_header(0, 4 * 200, SOL_SOCKET, SCM_RIGHTS, many);
  at = put_header(at, 4 * 54, SOL_SOCKET, SCM_RIGHTS, many);
  show("254 in two headers", send_raw(s[0], "m", 1, at, 0));
  show("a descriptor that is not open", send_fds(s[0], "m", 1, &bad, 1));
  show("no descriptor in the header", send_fds(s[0], "n", 1, many, 0));
  receive("what came with it", s[1], 8, 64, 0);
  put_header(0, 4, SOL_SOCKET, SCM_RIGHTS, &p[1]);
  ((struct cmsghdr *)control)->len = 8;
  show("a length shorter than a header", send_raw(s[0], "m", 1, 24, 0));
  ((struct cmsghdr *)control)->len = 40;
  show("a length past the buffer", send_raw(s[0], "m", 1, 24, 0));
  put_header(0, 4, SOL_SOCKET, 99, &p[1]);
  show("an unknown type", send_raw(s[0], "m", 1, 24, 0));
  put_header(0, 4, IPPROTO_TCP, 99, &p[1]);
  show("a header of another level", send_raw(s[0], "o", 1, 24, 0));
  receive("what came with it", s[1], 8, 64, 0);
  put_header(0, 4, SOL_SOCKET, 99, &p[1]);
  show("a buffer shorter than a header", send_raw(s[0], "h", 1, 8, 0));
  receive("what came with it", s[1], 8, 64, 0);
  show("a control buffer outside memory", ({
    struct iovec v = { data, 1 };
    struct msghdr m = { 0, 0, 0, &v, 1, (void *)8, 24, 0, 0 };
    sys(NR_sendmsg, s[0], &m, 0);
  }));
  show("a control buffer of 1 MiB", send_raw(s[0], "m", 1, 1 << 20, 0));
  // net.core.optmem_max bounds the control buffer of a send.
  static u64 long_words[16384];
  static const u64 lengths[] = { 131064, 131071, 131072 };
  static const char *const names[] = { "a control buffer of 131064 bytes", "a control buffer of 131071 bytes", "a control buffer of 131072 bytes" };
  for (int i = 0; i < 3; i++) {
    struct cmsghdr *h = (struct cmsghdr *)long_words;
    h->len = lengths[i];
    h->level = IPPROTO_TCP;
    struct iovec v = { data, 1 };
    struct msghdr m = { 0, 0, 0, &v, 1, long_words, lengths[i], 0, 0 };
    show(names[i], sys(NR_sendmsg, s[0], &m, 0));
  }
  receive("what came with them", s[1], 8, 64, 0);
  send_fds(s[0], "w", 1, &p[1], 1);
  unwritable("a descriptor to a control buffer outside memory", s[1]);
  show("two descriptors in two headers", ({
    at = put_header(0, 4, SOL_SOCKET, SCM_RIGHTS, &p[1]);
    at = put_header(at, 4, SOL_SOCKET, SCM_RIGHTS, &p[0]);
    send_raw(s[0], "2", 1, at, 0);
  }));
  receive("receive them", s[1], 8, 64, 0);
  close_got();
  show("no byte on a stream", send_fds(s[0], "", 0, &p[1], 1));
  receive("what came with it", s[1], 8, 64, MSG_DONTWAIT);
  sys(NR_close, p[1]);
  ended("  the pipe", p[0]);
  int in = p[0];
  sys(NR_close, s[1]);
  show("to a closed peer", send_fds(s[0], "m", 1, &in, 1));
  sys(NR_close, s[0]);

  struct { u16 family, port; u8 ip[4], zero[8]; } a = { AF_INET, 0, { 127, 0, 0, 1 }, { 0 } };
  long l = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  sys(NR_bind, l, &a, 16);
  sys(NR_listen, l, 1);
  u32 n = 16;
  sys(NR_getsockname, l, &a, &n);
  long c = sys(NR_socket, AF_INET, SOCK_STREAM, 0);
  sys(NR_connect, c, &a, 16);
  long t = sys(NR_accept, l, 0, 0);
  show("over an internet socket", send_fds((int)c, "i", 1, &in, 1));
  receive("what came with it", (int)t, 8, 64, 0);
  sys(NR_close, t);
  sys(NR_close, c);
  sys(NR_close, l);
  sys(NR_close, p[0]);
}

// A kernel looks for sockets that nothing holds when a socket of the local family goes away, and takes its time.
static void collect(void) {
  int x[2];
  pair(x);
  sys(NR_close, x[0]);
  sys(NR_close, x[1]);
}

// A user without privilege has no more descriptors in flight than it may have open.
static void limit(void) {
  int s[2];
  pair(s);
  // The limit is a user's: what root has on its way does not count against another user.
  for (int i = 0; i < 30; i++) send_fds(s[0], "r", 1, &s[0], 1);
  long pid = fork();
  if (pid == 0) {
    struct { u64 cur, max; } low = { 16, 16 };
    sys(NR_prlimit64, 0, RLIMIT_NOFILE, &low, 0);
    sys(NR_setuid, 7);
    long sent = 0, r;
    while ((r = send_fds(s[0], "l", 1, &s[0], 1)) == 1 && sent < 100) sent++;
    show("descriptors a user may have in flight", sent);
    show("the next one", r);
    quit(0);
  }
  sys(NR_wait4, pid, 0, 0, 0);
  sys(NR_close, s[0]);
  sys(NR_close, s[1]);
  collect();
}

static void passcred(int s, int on) { sys(NR_setsockopt, s, SOL_SOCKET, SO_PASSCRED, &on, 4); }

static void credentials(void) {
  int s[2], p[2], on = -1;
  u32 n = 4;
  pair(s);
  show("SO_PASSCRED", sys(NR_getsockopt, s[1], SOL_SOCKET, SO_PASSCRED, &on, &n));
  show("  is", on);
  struct ucred peer;
  n = sizeof peer;
  show("SO_PEERCRED", sys(NR_getsockopt, s[1], SOL_SOCKET, SO_PEERCRED, &peer, &n));
  yes("  is the process itself", peer.pid == sys(NR_getpid) && peer.uid == 0 && peer.gid == 0);
  struct ucred me = { (int)sys(NR_getpid), 0, 0 };
  u64 at = put_header(0, 12, SOL_SOCKET, SCM_CREDENTIALS, &me);
  show("credentials to a receiver that does not ask", send_raw(s[0], "n", 1, at, 0));
  receive("it receives", s[1], 8, 64, 0);
  send_raw(s[0], "early", 5, 0, 0);
  passcred(s[1], 1);
  n = 4;
  sys(NR_getsockopt, s[1], SOL_SOCKET, SO_PASSCRED, &on, &n);
  show("SO_PASSCRED after the set", on);
  send_raw(s[0], "later", 5, 0, 0);
  receive("a message from before the option", s[1], 64, 64, 0);
  receive("a message from after it", s[1], 64, 64, 0);
  show("write", sys(NR_write, s[0], "w", 1));
  receive("what a write carries", s[1], 8, 64, 0);
  sys(NR_pipe2, p, 0);
  send_fds(s[0], "r", 1, &p[1], 1);
  receive("credentials and a descriptor", s[1], 8, 64, 0);
  close_got();
  static const u64 rooms[] = { 48, 36, 32, 28, 20, 16, 8, 0 };
  static const char *const names[] = { "room 48", "room 36", "room 32", "room 28", "room 20", "room 16", "room 8", "room 0" };
  for (int i = 0; i < 8; i++) {
    send_fds(s[0], "r", 1, &p[1], 1);
    receive(names[i], s[1], 8, rooms[i], 0);
    close_got();
  }
  send_raw(s[0], "z", 1, 0, 0);
  receive("no control buffer", s[1], 8, ~0ul, 0);
  send_fds(s[0], "n", 1, &p[1], 1);
  receive("no room for the bytes", s[1], 0, 64, 0);
  close_got();
  receive("the byte after it", s[1], 8, 64, 0);
  send_raw(s[0], "c", 1, 0, 0);
  unwritable("credentials to a control buffer outside memory", s[1]);
  send_fds(s[0], "d", 1, &p[1], 1);
  unwritable("credentials and a descriptor to a control buffer outside memory", s[1]);

  send_raw(s[0], "one", 3, 0, 0);
  long pid = fork();
  if (pid == 0) {
    send_raw(s[0], "two", 3, 0, 0);
    quit(0);
  }
  sys(NR_wait4, pid, 0, 0, 0);
  send_raw(s[0], "six", 3, 0, 0);
  send_raw(s[0], "ten", 3, 0, 0);
  for (int i = 0; i < 3; i++) receive("messages of two writers", s[1], 64, 64, 0);

  pid = fork();
  if (pid == 0) quit(0);
  struct ucred other = { (int)pid, 0, 0 };
  at = put_header(0, 12, SOL_SOCKET, SCM_CREDENTIALS, &other);
  show("root names another process", send_raw(s[0], "p", 1, at, 0));
  receive("it receives", s[1], 8, 64, 0);
  sys(NR_wait4, pid, 0, 0, 0);
  show("root names a process that is gone", send_raw(s[0], "p", 1, at, 0));
  other.pid = 4000000;
  at = put_header(0, 12, SOL_SOCKET, SCM_CREDENTIALS, &other);
  show("root names a process id nobody has", send_raw(s[0], "p", 1, at, 0));
  other.pid = 0;
  at = put_header(0, 12, SOL_SOCKET, SCM_CREDENTIALS, &other);
  show("root names the process id 0", send_raw(s[0], "p", 1, at, 0));
  other.pid = me.pid;
  other.uid = 7;
  other.gid = 8;
  at = put_header(0, 12, SOL_SOCKET, SCM_CREDENTIALS, &other);
  show("root names another user", send_raw(s[0], "u", 1, at, 0));
  receive("it receives", s[1], 8, 64, 0);
  at = put_header(0, 8, SOL_SOCKET, SCM_CREDENTIALS, &me);
  show("credentials of 8 bytes", send_raw(s[0], "b", 1, at, 0));
  at = put_header(0, 16, SOL_SOCKET, SCM_CREDENTIALS, control + 100);
  show("credentials of 16 bytes", send_raw(s[0], "b", 1, at, 0));
  int t[2];
  pair(t);
  passcred(t[1], 1);
  pid = fork();
  if (pid == 0) {
    sys(NR_setuid, 7);
    struct ucred mine = { (int)sys(NR_getpid), 7, 0 };
    at = put_header(0, 12, SOL_SOCKET, SCM_CREDENTIALS, &mine);
    show("a user names itself", send_raw(s[0], "k", 1, at, 0));
    mine.uid = 0;
    at = put_header(0, 12, SOL_SOCKET, SCM_CREDENTIALS, &mine);
    show("a user names root", send_raw(s[0], "k", 1, at, 0));
    mine.uid = 7;
    mine.pid = 1;
    at = put_header(0, 12, SOL_SOCKET, SCM_CREDENTIALS, &mine);
    show("a user names another process", send_raw(s[0], "k", 1, at, 0));
    mine.pid = (int)sys(NR_getpid);
    mine.gid = 5;
    at = put_header(0, 12, SOL_SOCKET, SCM_CREDENTIALS, &mine);
    show("a user names another group", send_raw(s[0], "k", 1, at, 0));
    sys(NR_write, t[0], "w", 1);
    // Close only after the receiver has copied the byte and is waiting for more.
    int queued;
    while (!sys(NR_ioctl, t[1], 0x541b, &queued) && queued) sleep_ms(1);
    quit(0);
  }
  sys(NR_close, t[0]);
  receive("what the user sent before EOF", t[1], 8, 64, MSG_WAITALL);
  sys(NR_close, t[1]);
  sys(NR_wait4, pid, 0, 0, 0);
  sys(NR_write, s[1], "unread", 6);
  sys(NR_close, s[0]);
  receive("what the user sent before reset", s[1], 8, 64, MSG_WAITALL);
  receive("the end of the stream", s[1], 8, 64, 0);
  sys(NR_close, s[1]);
  sys(NR_close, p[0]);
  sys(NR_close, p[1]);
}

// A listener: what a client sends before the accept waits for the accepted socket, which has the option of its listener.
static void listener(void) {
  struct sockaddr_un a = { AF_UNIX, { 0, 'p', 'a', 's', 's' } };
  int p[2], on = 0;
  u32 n = 4;
  long l = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  sys(NR_bind, l, &a, 7);
  sys(NR_listen, l, 2);
  passcred((int)l, 1);
  long c = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  sys(NR_connect, c, &a, 7);
  sys(NR_pipe2, p, 0);
  show("send before the accept", send_fds((int)c, "early", 5, &p[1], 1));
  long t = sys(NR_accept, l, 0, 0);
  sys(NR_getsockopt, t, SOL_SOCKET, SO_PASSCRED, &on, &n);
  show("the option of the accepted socket", on);
  receive("it receives", (int)t, 16, 64, 0);
  close_got();
  // A client with the option has a name the kernel chose.
  long d = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  passcred((int)d, 1);
  sys(NR_connect, d, &a, 7);
  struct sockaddr_un name;
  n = sizeof name;
  sys(NR_getsockname, d, &name, &n);
  show("the length of the name of a client with SO_PASSCRED", n);
  // The name is given before the listener is looked for.
  struct sockaddr_un nobody = { AF_UNIX, { 0, 'n', 'o', 'n', 'e' } };
  long e = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  passcred((int)e, 1);
  show("a connect to a name nobody has", sys(NR_connect, e, &nobody, 7));
  n = sizeof name;
  sys(NR_getsockname, e, &name, &n);
  show("the length of the name after it", n);
  sys(NR_close, e);
  // A listener that closes with a connection nobody accepted drops what was sent to it.
  sys(NR_close, p[0]);
  sys(NR_pipe2, p, 0);
  send_fds((int)d, "q", 1, &p[1], 1);
  sys(NR_close, p[1]);
  ended("a pipe end sent to a connection nobody accepted", p[0]);
  sys(NR_close, l);
  ended("after the listener closed", p[0]);
  sys(NR_close, p[0]);
  sys(NR_close, c);
  sys(NR_close, d);
  sys(NR_close, t);
}

// A netlink socket has the control messages of the local family, but carries no descriptor.
static void netlink(void) {
  int p[2], bad = 999;
  long s = sys(NR_socket, 16, 3, 0);
  sys(NR_pipe2, p, 0);
  // NLMSG_NOOP, which asks for nothing.
  static const struct { u32 len; u16 type, flags; u32 seq, pid; } noop = { 16, 1, 0, 1, 0 };
  const char *ask = (const char *)&noop;
  u64 at = put_header(0, 4, SOL_SOCKET, SCM_RIGHTS, &p[1]);
  show("netlink: a descriptor", send_raw((int)s, ask, 16, at, 0));
  at = put_header(0, 4, SOL_SOCKET, SCM_RIGHTS, &bad);
  show("netlink: a descriptor that is not open", send_raw((int)s, ask, 16, at, 0));
  at = put_header(0, 0, SOL_SOCKET, SCM_RIGHTS, &bad);
  show("netlink: no descriptor in the header", send_raw((int)s, ask, 16, at, 0));
  struct ucred me = { (int)sys(NR_getpid), 0, 0 };
  at = put_header(0, 8, SOL_SOCKET, SCM_CREDENTIALS, &me);
  show("netlink: credentials of 8 bytes", send_raw((int)s, ask, 16, at, 0));
  at = put_header(0, 12, SOL_SOCKET, SCM_CREDENTIALS, &me);
  show("netlink: its own credentials", send_raw((int)s, ask, 16, at, 0));
  me.pid = 4000000;
  at = put_header(0, 12, SOL_SOCKET, SCM_CREDENTIALS, &me);
  show("netlink: a process id nobody has", send_raw((int)s, ask, 16, at, 0));
  at = put_header(0, 4, SOL_SOCKET, 99, &p[1]);
  show("netlink: an unknown type", send_raw((int)s, ask, 16, at, 0));
  at = put_header(0, 4, IPPROTO_TCP, 99, &p[1]);
  show("netlink: a header of another level", send_raw((int)s, ask, 16, at, 0));
  sys(NR_close, s);
  sys(NR_close, p[0]);
  sys(NR_close, p[1]);
}

// Sockets in flight inside sockets that nothing holds: what they held is dropped. The read waits for that, however long the kernel takes.
static void cycles(void) {
  int s[2], t[2], p[2];
  pair(s);
  sys(NR_pipe2, p, 0);
  send_fds(s[0], "a", 1, &s[1], 1);
  send_fds(s[0], "b", 1, &p[1], 1);
  sys(NR_close, p[1]);
  sys(NR_close, s[0]);
  ended("a socket in its own queue, still held", p[0]);
  sys(NR_close, s[1]);
  collect();
  show("after its last descriptor is closed", sys(NR_read, p[0], data, 8));
  sys(NR_close, p[0]);

  pair(s);
  pair(t);
  sys(NR_pipe2, p, 0);
  send_fds(s[0], "a", 1, &t[1], 1);
  send_fds(t[0], "b", 1, &s[1], 1);
  send_fds(t[0], "c", 1, &p[1], 1);
  sys(NR_close, p[1]);
  sys(NR_close, s[0]);
  sys(NR_close, t[0]);
  sys(NR_close, t[1]);
  ended("two sockets in each other, one still held", p[0]);
  receive("it receives", s[1], 8, 64, 0);
  send_fds(got[0], "", 0, 0, 0);
  int back = got[0];
  receive("and from what it received", back, 8, 64, 0);
  receive("and the pipe end", back, 8, 64, 0);
  close_got();
  sys(NR_close, back);
  sys(NR_close, s[1]);
  collect();
  show("after all are closed", sys(NR_read, p[0], data, 8));
  sys(NR_close, p[0]);
}

int main(int argc, char **argv, char **envp) {
  (void)argc, (void)argv, (void)envp;
  sigaction(SIGPIPE, (void *)1, 0, 0);
  passing();
  truncation();
  no_room();
  boundaries();
  refusals();
  limit();
  credentials();
  listener();
  netlink();
  cycles();
  return 0;
}
