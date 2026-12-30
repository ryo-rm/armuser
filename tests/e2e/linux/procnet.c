// Select by socket inode in descriptor order. The kernel's hash order varies between boots.
#include "sys.h"

enum { NR_setuid = 146, NR_bind = 200, NR_listen = 201, NR_accept = 202, AF_UNIX = 1, SOCK_STREAM = 1, SOCK_DGRAM = 2 };
static char table[65536];

static char *next(char *p, char sep) {
  while (*p && *p != sep) p++;
  return *p ? p + 1 : p;
}

static void row(long fd) {
  struct stat st = {0};
  if (fd >= 0 && sys(NR_fstat, fd, &st) < 0) quit(2);
  for (char *p = next(table, '\n'); *p; p = next(p, '\n')) {
    char *colon = next(p, ':');
    char *at = colon;
    for (int i = 0; i < 6; ++i) at = next(at, ' ');
    u64 ino = 0;
    char *tail = at;
    while (*tail == ' ') tail++;
    while (*tail >= '0' && *tail <= '9') ino = ino * 10 + (*tail++ - '0');
    if (ino != st.ino) continue;
    say("ADDRESS:");
    bytes(colon, at - colon);
    say(fd < 0 ? "0" : "INODE");
    bytes(tail, next(tail, '\n') - tail - 1);
    end();
    return;
  }
  quit(3);
}

static long open(const char *path, long flags) { return sys(NR_openat, AT_FDCWD, path, flags, 0); }

static long read_table(void) {
  long fd = open("/proc/net/unix", 0);
  long used = 0, n = 0;
  while (used < (long)sizeof table - 1 && (n = sys(NR_read, fd, table + used, sizeof table - 1 - used)) > 0) used += n;
  if (n || !used) quit(6);
  table[used] = 0;
  sys(NR_close, fd);
  long rows = 0;
  for (char *p = next(table, '\n'); *p; p = next(p, '\n')) rows++;
  return rows;
}

static void open_table(void *arg) {
  long *fd = arg;
  *fd = open("/proc/thread-self/net/unix", 0);
}

int main(int argc, char **argv, char **envp) {
  char link[64];
  long n = sys(NR_readlinkat, AT_FDCWD, "/proc/net", link, sizeof link);
  if (n < 0) return 4;
  bytes(link, n);
  end();
  static char stack[16384] __attribute__((aligned(16)));
  u32 tid = 1;
  long fd = -1;
  if (start_thread(stack + sizeof stack, &tid, open_table, &fd) < 0) return 7;
  join_thread(&tid);
  show("read after thread exit", sys(NR_read, fd, table, 3));
  sys(NR_close, fd);
  long baseline = read_table();
  const char path[] = "\1\0/work/procnet";
  const char abstract[] = "\1\0\0procnet\0client";
  long server = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  long client = sys(NR_socket, AF_UNIX, SOCK_STREAM, 0);
  show("bind path", sys(NR_bind, server, path, sizeof path));
  show("bind abstract", sys(NR_bind, client, abstract, sizeof abstract - 1));
  show("listen", sys(NR_listen, server, 1));
  if (show("connect", sys(NR_connect, client, path, sizeof path)) < 0) return 5;
  show("rows before accept", read_table() - baseline);
  bytes(table, next(table, '\n') - table - 1);
  end();
  row(-1); // The connection in the accept queue has no file yet.
  long accepted = sys(NR_accept, server, 0, 0);
  long other = sys(NR_socket, AF_UNIX, SOCK_DGRAM, 0);
  show("rows after accept", read_table() - baseline);
  row(server);
  row(client);
  row(accepted);
  row(other);
  const char dest[] = "\1\0\0procnet-dgram";
  long sender = sys(NR_socket, AF_UNIX, SOCK_DGRAM, 0);
  show("bind datagram", sys(NR_bind, other, dest, sizeof dest - 1));
  show("connect datagram", sys(NR_connect, sender, dest, sizeof dest - 1));
  show("rows connected", read_table() - baseline);
  row(other);
  row(sender);
  sys(NR_close, sender);
  show("rows after close", read_table() - baseline);
  row(other);
  show("privileged write", open("/proc/net/unix", O_WRONLY));
  show("missing", open("/proc/self/net/absent", 0));
  show("below unix", open("/proc/thread-self/net/unix/file", 0));
  show("directory", open("/proc/net/unix", O_DIRECTORY));
  show("setuid", sys(NR_setuid, 1000));
  show("write", open("/proc/net/unix", O_WRONLY));
  return 0;
}
