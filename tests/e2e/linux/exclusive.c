// EPOLLEXCLUSIVE: how many of several processes, each blocked in epoll_wait on its own set that watches one file, an event of the file wakes.
// A waiter also watches a pipe that all of them share and that the parent writes after the events, so that every waiter returns: it reports
// whether an event of the file was among what it was told.
#include "sys.h"

enum { EPOLLIN = 1, EPOLLOUT = 4, EPOLLEXCLUSIVE = 1 << 28, EPOLL_CTL_ADD = 1, NR_bind = 200, NR_listen = 201, AF_UNIX = 1, AF_INET = 2, SOCK_STREAM = 1 };
#define EPOLLET (1u << 31)
#define NR_waiters 4
struct epoll_event { u32 events, pad; u64 data; };
struct sockaddr_in { u16 family; u16 port; u8 addr[4]; u8 zero[8]; };

static void add(long ep, int fd, u32 events, u64 data) {
  struct epoll_event e = { events, 0, data };
  sys(NR_epoll_ctl, ep, EPOLL_CTL_ADD, fd, &e);
}
static long watching(int fd, u32 events) {
  long ep = sys(NR_epoll_create1, 0);
  add(ep, fd, events, 1);
  return ep;
}
static long wait_on(long ep, int ms) {
  struct epoll_event got;
  return sys(NR_epoll_pwait, ep, &got, 1, ms, 0, 8);
}

static long pids[NR_waiters];
static int stop[2], reports[2], started;
// A waiter on fd that first closes its copy of other, unless that is -1.
static void waiter_without(int fd, u32 events, int other) {
  long pid = fork();
  if (pid == 0) {
    if (other >= 0) sys(NR_close, other);
    long ep = watching(fd, events);
    add(ep, stop[0], EPOLLIN, 2);
    struct epoll_event got[2];
    long n = sys(NR_epoll_pwait, ep, got, 2, -1, 0, 8);
    int told = 0;
    for (long i = 0; i < n; i++) told |= got[i].data == 1;
    sys(NR_write, reports[1], told ? "y" : "n", 1);
    quit(0);
  }
  wait_blocked(pid);
  pids[started++] = pid;
}
static void waiter(int fd, u32 events) { waiter_without(fd, events, -1); }
static void begin(void) {
  sys(NR_pipe2, stop, 0);
  sys(NR_pipe2, reports, 0);
  started = 0;
}
static void woken(const char *what) {
  sys(NR_write, stop[1], "x", 1);
  long told = 0;
  for (int i = 0; i < started; i++) {
    sys(NR_wait4, pids[i], 0, 0, 0);
    char c = 0;
    sys(NR_read, reports[0], &c, 1);
    told += c == 'y';
  }
  label(what);
  say("woke "), num(told);
  end();
  sys(NR_close, stop[0]), sys(NR_close, stop[1]), sys(NR_close, reports[0]), sys(NR_close, reports[1]);
}

static void writes_of_a_pipe(const char *what, u32 trigger, int shared, int writes) {
  int data[2];
  sys(NR_pipe2, data, 0);
  begin();
  for (int i = 0; i < NR_waiters; i++) waiter(data[0], EPOLLIN | trigger | (i < shared ? 0 : EPOLLEXCLUSIVE));
  for (int i = 0; i < writes; i++) sys(NR_write, data[1], "x", 1);
  woken(what);
  sys(NR_close, data[0]), sys(NR_close, data[1]);
}
static void connects(void) {
  int l = (int)sys(NR_socket, AF_INET, SOCK_STREAM, 0), c[2];
  struct sockaddr_in at = { AF_INET, 0, { 127, 0, 0, 1 }, { 0 } };
  u32 n = sizeof at;
  sys(NR_bind, l, &at, sizeof at);
  sys(NR_listen, l, 4);
  sys(NR_getsockname, l, &at, &n);
  begin();
  for (int i = 0; i < NR_waiters; i++) waiter(l, EPOLLIN | EPOLLEXCLUSIVE);
  for (int i = 0; i < 2; i++) {
    c[i] = (int)sys(NR_socket, AF_INET, SOCK_STREAM, 0);
    sys(NR_connect, c[i], &at, sizeof at);
  }
  woken("two connections");
  sys(NR_close, c[0]), sys(NR_close, c[1]), sys(NR_close, l);
}
// Bytes for a reader and room for a writer of one socket, each with a waiter of its own.
static void both_sides(void) {
  static char buf[4096];
  int fds[2];
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM | O_NONBLOCK, 0, fds);
  while (sys(NR_write, fds[0], buf, sizeof buf) > 0) {}
  begin();
  waiter(fds[0], EPOLLIN | EPOLLEXCLUSIVE);
  waiter(fds[0], EPOLLOUT | EPOLLEXCLUSIVE);
  sys(NR_write, fds[1], "x", 1);
  while (sys(NR_read, fds[1], buf, sizeof buf) > 0) {}
  woken("bytes and room of one socket");
  sys(NR_close, fds[0]), sys(NR_close, fds[1]);
}

// The other end closes or shuts down: every waiter is told.
static void closes(const char *what, u32 trigger, int write_first) {
  int data[2];
  sys(NR_pipe2, data, 0);
  begin();
  for (int i = 0; i < NR_waiters; i++) waiter_without(data[0], EPOLLIN | EPOLLEXCLUSIVE | trigger, data[1]);
  if (write_first) sys(NR_write, data[1], "x", 1);
  sys(NR_close, data[1]);
  woken(what);
  sys(NR_close, data[0]);
}
static void peer_ends(const char *what, int shut) {
  int fds[2];
  sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, fds);
  begin();
  for (int i = 0; i < NR_waiters; i++) waiter_without(fds[0], EPOLLIN | EPOLLEXCLUSIVE, fds[1]);
  if (shut) sys(NR_shutdown, fds[1], 1);
  else sys(NR_close, fds[1]);
  woken(what);
  sys(NR_close, fds[0]);
  if (shut) sys(NR_close, fds[1]);
}
// wait_blocked on a process that ended ends its caller with 99 instead of waiting for ever.
static void exited_is_not_blocked(void) {
  long pid = fork();
  if (pid == 0) {
    long child = fork();
    if (child == 0) quit(3);
    wait_blocked(child);
    quit(0);
  }
  int status = 0;
  sys(NR_wait4, pid, &status, 0, 0);
  show("waiting for an exited child to block ends with", status >> 8);
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  writes_of_a_pipe("edge-triggered, one write", EPOLLET, 0, 1);
  writes_of_a_pipe("edge-triggered, three writes", EPOLLET, 0, 3);
  writes_of_a_pipe("level-triggered, one write", 0, 0, 1);
  writes_of_a_pipe("level-triggered, two writes", 0, 0, 2);
  writes_of_a_pipe("two shared sets, one write", EPOLLET, 2, 1);
  writes_of_a_pipe("two shared sets, two writes", EPOLLET, 2, 2);
  connects();
  both_sides();
  closes("the write end closed, level-triggered", 0, 0);
  closes("the write end closed, edge-triggered", EPOLLET, 0);
  closes("a write and then the close", EPOLLET, 1);
  peer_ends("a unix peer closed", 0);
  peer_ends("a unix peer shut down", 1);
  exited_is_not_blocked();

  int data[2];
  sys(NR_pipe2, data, 0);
  long a = watching(data[0], EPOLLIN | EPOLLEXCLUSIVE), b = watching(data[0], EPOLLIN | EPOLLEXCLUSIVE);
  sys(NR_write, data[1], "x", 1);
  show("the first set nobody waited on", wait_on(a, 0));
  show("the second set nobody waited on", wait_on(b, 0));
  show("the first set again", wait_on(a, 0));
  show("a set made afterwards", wait_on(watching(data[0], EPOLLIN | EPOLLEXCLUSIVE), 0));
  return 0;
}
