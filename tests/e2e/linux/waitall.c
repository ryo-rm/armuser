#include "sys.h"

enum { AF_UNIX = 1, AF_INET = 2, SOCK_STREAM = 1, NR_bind = 200, NR_listen = 201, NR_accept = 202,
       MSG_WAITALL = 0x100, MSG_DONTWAIT = 0x40, MSG_PEEK = 2 };
struct iovec { void *base; u64 len; };
struct msghdr { void *name; u64 namelen; struct iovec *iov; u64 iovlen; void *control; u64 controllen, flags; };
static char large[65537];
static void caught(int sig) {}

static void receive(int reader, int writer) {
  char buf[8] = { 0 };
  struct iovec v[] = { { buf, 2 }, { buf + 2, 3 } };
  struct msghdr m = { .iov = v, .iovlen = 2 };
  large[sizeof large - 1] = 0;
  sys(NR_write, writer, "a", 1);
  show("nonblocking peek", sys(NR_recvfrom, reader, buf, 5, MSG_WAITALL | MSG_PEEK | MSG_DONTWAIT));
  long pid = fork();
  if (!pid) {
    sleep_ms(10);
    sys(NR_write, writer, "bcde", 4);
    large[sizeof large - 1] = 'z';
    sys(NR_write, writer, large, sizeof large);
    sys(NR_write, writer, "end", 3);
    sys(NR_shutdown, writer, 1);
    quit(0);
  }
  show_text("scatter", buf, sys(NR_recvmsg, reader, &m, MSG_WAITALL));
  show("large", sys(NR_recvfrom, reader, large, sizeof large, MSG_WAITALL));
  yes("last byte", large[sizeof large - 1] == 'z');
  show_text("short at EOF", buf, sys(NR_recvfrom, reader, buf, sizeof buf, MSG_WAITALL));
  show("EOF", sys(NR_recvfrom, reader, buf, sizeof buf, MSG_WAITALL));
  sys(NR_wait4, pid);
}

static void edges(int reader, int writer) {
  int ep = sys(NR_epoll_create1, 0), mark = 4;
  u64 event[] = { 0x80000001u, 0 }; // EPOLLET | EPOLLIN
  char buf[4];
  sys(NR_setsockopt, reader, 1, 18, &mark, 4);
  show("watch", sys(NR_epoll_ctl, ep, 1, reader, event));
  sys(NR_write, writer, "abcd", 4);
  show("at mark", sys(NR_epoll_pwait, ep, event, 1, 1000));
  sys(NR_read, reader, buf, 1);
  show("after read", sys(NR_epoll_pwait, ep, event, 1, 0));
  for (mark = 3; mark >= 2; mark--) {
    sys(NR_setsockopt, reader, 1, 18, &mark, 4);
    show("lowered", sys(NR_epoll_pwait, ep, event, 1, 0));
  }
  sys(NR_write, writer, "e", 1);
  show("more data", sys(NR_epoll_pwait, ep, event, 1, 1000));
  sys(NR_read, reader, buf, 4);
  sys(NR_setsockopt, reader, 1, 18, &mark, 4);
  sys(NR_close, ep);
}

int main(int argc, char **argv, char **envp) {
  int pair[2];
  if (sys(NR_socketpair, AF_UNIX, SOCK_STREAM, 0, pair)) return 1;
  sigaction(SIGUSR1, caught, SA_RESTART, 0);
  sys(NR_write, pair[1], "x", 1);
  long child = send_signals(SIGUSR1);
  show("interrupted", sys(NR_recvfrom, pair[0], large, 2, MSG_WAITALL));
  stop_signals(child);
  edges(pair[0], pair[1]);
  receive(pair[0], pair[1]);
  struct { u16 family, port; u8 ip[4], pad[8]; } addr = { AF_INET, 0, { 127, 0, 0, 1 }, { 0 } };
  u32 size = sizeof addr;
  int server = sys(NR_socket, AF_INET, SOCK_STREAM), client = sys(NR_socket, AF_INET, SOCK_STREAM);
  if (sys(NR_bind, server, &addr, size) || sys(NR_listen, server, 1) || sys(NR_getsockname, server, &addr, &size)
      || sys(NR_connect, client, &addr, size)) return 2;
  int reader = sys(NR_accept, server);
  edges(reader, client);
  for (int wait = 0; wait <= 1; wait++) {
    int fd = sys(NR_socket, AF_INET, SOCK_STREAM), linger[] = { 1, 0 };
    if (sys(NR_connect, fd, &addr, size)) return 3;
    int peer = sys(NR_accept, server);
    if (!wait) sys(NR_setsockopt, fd, 1, 18, &(int){4}, 4);
    sys(NR_setsockopt, peer, 1, 13, linger, sizeof linger);
    sys(NR_write, peer, "ab", 2);
    sys(NR_close, peer);
    show_text(wait ? "waitall" : "low water", large, sys(NR_recvfrom, fd, large, 4, wait ? MSG_WAITALL : 0));
    show("reset", sys(NR_recvfrom, fd, large, 4));
    show("EOF", sys(NR_recvfrom, fd, large, 4));
    sys(NR_close, fd);
  }
  long timeout[] = { 0, 30000 };
  int mark = 6, offset = 2;
  char buf[8];
  show("timeout", sys(NR_setsockopt, reader, 1, 20, timeout, sizeof timeout));
  show("low water", sys(NR_setsockopt, reader, 1, 18, &mark, 4));
  sys(NR_write, client, "abc", 3);
  show_text("partial peek", buf, sys(NR_recvfrom, reader, buf, 6, MSG_PEEK));
  sys(NR_write, client, "d", 1);
  show("offset", sys(NR_setsockopt, reader, 1, 42, &offset, 4));
  timeout[1] = 0;
  sys(NR_setsockopt, reader, 1, 20, timeout, sizeof timeout);
  long pid = fork();
  if (!pid) {
    sleep_ms(10);
    sys(NR_write, client, "ef", 2);
    quit(0);
  }
  show_text("wait from offset", buf, sys(NR_recvfrom, reader, buf, 4, MSG_WAITALL | MSG_PEEK));
  sys(NR_wait4, pid);
  show("consume", sys(NR_read, reader, buf, 6));
  mark = 1;
  timeout[1] = 0;
  sys(NR_setsockopt, reader, 1, 20, timeout, sizeof timeout);
  sys(NR_setsockopt, reader, 1, 18, &mark, 4);
  receive(reader, client);
  return 0;
}
