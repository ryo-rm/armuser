#include "sys.h"

enum {
  NR_setuid = 146, NR_bind = 200, NR_listen = 201, NR_accept = 202, NR_recvmmsg = 243,
  AF_UNIX = 1, AF_INET = 2, SOCK_STREAM = 1, SOCK_SEQPACKET = 5, SOL_SOCKET = 1, SO_LINGER = 13, SO_PASSCRED = 16,
  SO_RCVLOWAT = 18, SO_RCVTIMEO = 20, SCM_RIGHTS = 1, SCM_CREDENTIALS = 2,
  MSG_PEEK = 2, MSG_DONTWAIT = 64, MSG_WAITALL = 256
};
enum call { READ, READV2, READV3, PREADV2, RECV, MSG, MSGV, RIGHTS, SHORT, BATCH };
enum event { READY, LATER, SHUT, RESET, SIGNAL, RESTART, EMPTY_SIGNAL, EMPTY_RESTART, TIMEOUT };
static const char *const calls[] = { "read", "readv2", "readv3", "preadv2", "recv", "msg", "msgv", "rights", "short", "batch" };
static const char *const events[] = { "ready", "later", "shut", "reset", "signal", "restart", "empty-signal", "empty-restart", "timeout" };
static const int flags[] = { 0, MSG_WAITALL, MSG_PEEK, MSG_DONTWAIT, MSG_WAITALL | MSG_PEEK };
static const int lengths[] = { 0, 1, 2, 4 };
struct iovec { char *base; u64 size; };
struct control { u64 len; int level, type, data[4]; };
struct message {
  void *name;
  u64 namelen;
  struct iovec *iov;
  u64 iovlen;
  void *control;
  u64 space;
  u32 flags, reserved;
  u32 count, pad;
};
static int server, self;
static struct { u16 family, port; u8 ip[4], pad[8]; } addr = { AF_INET, 0, { 127, 0, 0, 1 }, { 0 } };

static void check(long r) {
  if (r < 0) { show("setup", r); quit(1); }
}
static void option(int fd, int key, int value) {
  check(sys(NR_setsockopt, fd, SOL_SOCKET, key, &value, 4));
}
static void pair(int tcp, int *s) {
  if (!tcp) {
    check(sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, s));
    option(s[0], SO_PASSCRED, 1);
    return;
  }
  s[0] = sys(NR_socket, AF_INET, SOCK_STREAM);
  check(sys(NR_connect, s[0], &addr, sizeof addr));
  check(s[1] = sys(NR_accept, server));
}
static void send_data(int fd, int queued, int rights) {
  int pipe[2] = { 0 };
  if (rights) {
    check(sys(NR_pipe2, pipe, 0));
    // A peek and a subsequent receive share the same open file description.
    check(sys(NR_write, pipe[1], "XY", 2));
    check(sys(NR_close, pipe[1]));
  }
  struct iovec v = { "abcdefgh", queued };
  struct control c = { 20, SOL_SOCKET, SCM_RIGHTS, { pipe[0] } };
  struct message m = { .iov = &v, .iovlen = 1, .control = &c, .space = rights ? 24 : 0 };
  check(sys(NR_sendmsg, fd, &m, 0));
  if (rights) check(sys(NR_close, pipe[0]));
}
enum { UNTOUCHED = 0x5a5a5a5a, WIDTH = 8 };
static void describe(struct message *m, long n, int child) {
  int success = n >= 0;
  if (!success) n = 0;
  for (u64 i = 0; i < m->iovlen; i++) {
    long got = (u64)n < m->iov[i].size ? n : (long)m->iov[i].size;
    char *base = m->iov[i].base;
    if (success) { say("["); text(base, got); say("]"); }
    for (int j = got; j < WIDTH; j++)
      if (base[j] != 'Z') {
        say(" tail="); num(i); say("["); text(base + got, WIDTH - got); say("]");
        break;
      }
    n -= got;
  }
  if (!m->control || (!success && m->flags == UNTOUCHED)) return;
  say(" flags="); hex(m->flags);
  if (!success) return;
  for (u64 at = 0; at + 16 <= m->space; ) {
    struct control *c = m->control + at;
    if (c->len < 16 || c->len > m->space - at) { say(" invalid"); break; }
    if (c->level == SOL_SOCKET && c->type == SCM_CREDENTIALS) {
      int pid = c->data[0];
      say(" cred="); say(pid == self ? "self" : !pid ? "0" : pid == child ? "child" : "other");
      say("/"); num(c->data[1]); say("/"); num(c->data[2]);
    } else if (c->level == SOL_SOCKET && c->type == SCM_RIGHTS) {
      say(" fds="); num((c->len - 16) / 4);
      for (u64 i = 0; i < (c->len - 16) / 4; i++) {
        char byte;
        long got = sys(NR_read, c->data[i], &byte, 1);
        say("[");
        if (got > 0) text(&byte, got); else result(got);
        say("]");
        check(sys(NR_close, c->data[i]));
      }
    } else say(" unknown");
    at += (c->len + 7) & ~7ul;
  }
}
static int vectors(enum call call) {
  if (call == READV3 || call == MSGV) return 3;
  if (call == READV2 || call == PREADV2) return 2;
  return 1;
}
static volatile int signals;
static void receive(int fd, enum call call, int n, int f, int child) {
  char buf[2][3][WIDTH];
  memset(buf, 'Z', sizeof buf);
  struct control control[2][2] = { 0 };
  struct iovec v[2][3];
  struct message m[2];
  int count = vectors(call);
  for (int i = 0; i < 2; i++) {
    for (int j = 0; j < count; j++)
      v[i][j] = (struct iovec){ buf[i][j], j == count - 1 ? n : 1 };
    m[i] = (struct message){ .iov = v[i], .iovlen = count, .flags = UNTOUCHED };
    if (call >= MSG) {
      m[i].control = control[i];
      m[i].space = call == SHORT ? sizeof control[i][0] : sizeof control[i];
    }
  }
  long r;
  signals = 0;
  switch (call) {
    case READ: r = sys(NR_read, fd, buf, n); break;
    case READV2: case READV3: r = sys(NR_readv, fd, v, count); break;
    case PREADV2: r = sys(NR_preadv2, fd, v, count, -1, 0, 0); break;
    case RECV: r = sys(NR_recvfrom, fd, buf, n, f); break;
    case BATCH: r = sys(NR_recvmmsg, fd, m, 2, f); break;
    default: r = sys(NR_recvmsg, fd, m, f); break;
  }
  // A signal that interrupts the completion pipe must not count towards the receive.
  int during = signals;
  result(r);
  if (call == BATCH) {
    for (int i = 0; i < 2; i++) {
      if (i < r) { say(" "); result(m[i].count); }
      describe(m + i, i < r ? (long)m[i].count : -1, child);
    }
  } else describe(m, r, child);
  if (during) { say(" signals="); num(during); }
}
static void poll(int fd) {
  struct { int fd; u16 events, revents; } p = { fd, 0x2001, 0 };
  check(sys(NR_ppoll, &p, 1, &(struct timespec){0}));
  say(" poll="); hex(p.revents);
}
static int ack[2], done[2];
static void caught(int sig) {
  signals |= sig == SIGUSR1 ? 1 : 2;
  sys(NR_write, sig == SIGUSR1 ? ack[1] : done[1], "!", 1);
}
static void cell(int tcp, enum call call, int n, int f, int low, enum event event) {
  int s[2], child = 0;
  pair(tcp, s);
  option(s[0], SO_RCVLOWAT, low);
  // Bound even a second batch slot that has no more input in the ready case.
  if (event == READY || event == TIMEOUT) {
    long timeout[] = { 0, 1000 };
    check(sys(NR_setsockopt, s[0], SOL_SOCKET, SO_RCVTIMEO, timeout, sizeof timeout));
  }
  int count = vectors(call), queued = count > 1 ? 3 : 2;
  int empty = event == EMPTY_SIGNAL || event == EMPTY_RESTART;
  int rights = call == RIGHTS || call == SHORT;
  if (!empty && (event != TIMEOUT || n + count - 1 > queued))
    send_data(s[1], queued, rights);
  if (event == RESET) {
    int linger[] = { 1, 0 };
    if (tcp) check(sys(NR_setsockopt, s[1], SOL_SOCKET, SO_LINGER, linger, sizeof linger));
    else check(sys(NR_write, s[0], "unread", 6));
    check(sys(NR_close, s[1]));
  } else if (event == SHUT) {
    check(sys(NR_shutdown, s[1], 1));
  } else if (event == LATER || event == SIGNAL || event == RESTART || empty) {
    check(sigaction(SIGUSR1, caught, event == RESTART || event == EMPTY_RESTART ? SA_RESTART : 0, 0));
    check(child = fork());
    if (!child) {
      // The parent sleeps in the receive or, for an immediate result, on the completion pipe.
      wait_blocked(self);
      if (event == LATER) check(sys(NR_write, s[1], &"abcdefgh"[queued], 8 - queued));
      else {
        check(sys(NR_kill, self, SIGUSR1));
        char byte;
        check(sys(NR_read, ack[0], &byte, 1));
        wait_blocked(self);
        if (empty) {
          send_data(s[1], 8, rights);
          check(sys(NR_write, done[1], "!", 1));
        } else check(sys(NR_kill, self, SIGUSR2));
      }
      quit(0);
    }
  }
  say(tcp ? "tcp " : "unix "); say(calls[call]); say(" ");
  for (int i = 1; i < count; i++) say("1+");
  num(n);
  if (call >= RECV) { say(" "); hex(f); }
  say(" low="); num(low); say(" "); say(events[event]); say(" = ");
  receive(s[0], call, n, f, child);
  if (child) {
    if (event != LATER) {
      char byte;
      long r;
      do r = sys(NR_read, done[0], &byte, 1); while (r == -4);
      check(r);
    }
    check(sys(NR_wait4, child));
  }
  poll(s[0]);
  say(" next=");
  receive(s[0], MSG, 8, MSG_DONTWAIT, child);
  poll(s[0]);
  end();
  check(sys(NR_close, s[0]));
  if (event != RESET) check(sys(NR_close, s[1]));
}

int main(int argc, char **argv, char **envp) {
  self = sys(NR_getpid);
  check(sys(NR_setuid, 7));
  check(sys(NR_pipe2, ack, 0));
  check(sys(NR_pipe2, done, 0));
  check(sigaction(SIGUSR2, caught, 0, 0));
  server = sys(NR_socket, AF_INET, SOCK_STREAM);
  u32 size = sizeof addr;
  check(sys(NR_bind, server, &addr, size));
  check(sys(NR_listen, server, 1));
  check(sys(NR_getsockname, server, &addr, &size));
  for (int tcp = 0; tcp <= 1; tcp++)
    for (enum call c = READ; c <= BATCH; c++) {
      if (tcp && (c == RIGHTS || c == SHORT)) continue;
      for (int i = 0; i < 4; i++)
        for (int j = 0; j < (c < RECV ? 1 : 5); j++)
          for (int low = 1; low <= 4; low += 3)
            for (enum event e = READY; e <= TIMEOUT; e++)
              cell(tcp, c, lengths[i], flags[j], low, e);
    }
  // Record sockets expose truncation and any end-of-record flag the kernel supplies.
  int s[2];
  check(sys(NR_socketpair, AF_UNIX, SOCK_SEQPACKET, 0, s));
  for (int n = 1; n <= 2; n++) {
    send_data(s[1], 2, 0);
    say("seqpacket msg "); num(n); say(" = ");
    receive(s[0], MSG, n, 0, 0);
    end();
  }
  check(sys(NR_close, s[0]));
  check(sys(NR_close, s[1]));
  return 0;
}
