// Pipes: the layer keeps them itself. Blocking and non-blocking ends, the end of the data, a write without a reader, and writes that go in whole.
#include "sys.h"

static char block[65536];
static long sigpipes;
static void on_sigpipe(int sig) {
  (void)sig;
  sigpipes++;
}
struct pollfd {
  int fd;
  short events, revents;
};
static void poll_one(const char *what, int fd, short events) {
  struct pollfd p = { fd, events, 0 };
  struct timespec zero = { 0, 0 };
  long r = sys(NR_ppoll, &p, 1, &zero, 0, 8);
  label(what);
  result(r);
  say(" revents ");
  hex((u16)p.revents);
  end();
}

static void basics(void) {
  int fds[2];
  char buf[16];
  struct stat s;
  show("pipe2", sys(NR_pipe2, fds, 0));
  yes("the read end is the lower fd", fds[1] == fds[0] + 1);
  show("pipe2 into a bad address", sys(NR_pipe2, 8, 0));
  show("write 5", sys(NR_write, fds[1], "hello", 5));
  show_text("read 3", buf, sys(NR_read, fds[0], buf, 3));
  show_text("read 16", buf, sys(NR_read, fds[0], buf, 16));
  show("fstat", sys(NR_fstat, fds[0], &s));
  show_oct("mode", s.mode);
  show("size", s.size);
  show("lseek", sys(NR_lseek, fds[0], 0, 1));
  show("pread", sys(NR_pread64, fds[0], buf, 1, 0));
  show("read the write end", sys(NR_read, fds[1], buf, 1));
  show("write the read end", sys(NR_write, fds[0], "x", 1));
  show("getdents64", sys(NR_getdents64, fds[0], buf, 16));
  show_oct("F_GETFL read end", (u64)sys(NR_fcntl, fds[0], F_GETFL));
  show_oct("F_GETFL write end", (u64)sys(NR_fcntl, fds[1], F_GETFL));
  show("F_GETFD", sys(NR_fcntl, fds[0], F_GETFD));
  show("write of 0 bytes", sys(NR_write, fds[1], "x", 0));
  show("read of 0 bytes from an empty pipe", sys(NR_read, fds[0], buf, 0));
  poll_one("poll an empty read end", fds[0], 1);
  poll_one("poll a write end with room", fds[1], 4);
  sys(NR_write, fds[1], "x", 1);
  poll_one("poll a read end with data", fds[0], 1 | 4);
  show("close the write end", sys(NR_close, fds[1]));
  poll_one("poll a read end with data and no writer", fds[0], 1);
  show_text("read the rest", buf, sys(NR_read, fds[0], buf, 16));
  show("read at the end of the data", sys(NR_read, fds[0], buf, 16));
  poll_one("poll a read end with no writer", fds[0], 1);
  sys(NR_close, fds[0]);
  poll_one("poll a closed fd", fds[0], 1);

  show("pipe2 O_CLOEXEC", sys(NR_pipe2, fds, O_CLOEXEC));
  show("F_GETFD read end", sys(NR_fcntl, fds[0], F_GETFD));
  show("F_GETFD write end", sys(NR_fcntl, fds[1], F_GETFD));
  sys(NR_close, fds[0]);
  sys(NR_close, fds[1]);
}

static void nonblocking(void) {
  int fds[2];
  show("pipe2 O_NONBLOCK", sys(NR_pipe2, fds, O_NONBLOCK));
  show_oct("F_GETFL read end", (u64)sys(NR_fcntl, fds[0], F_GETFL));
  show_oct("F_GETFL write end", (u64)sys(NR_fcntl, fds[1], F_GETFL));
  show("read an empty pipe", sys(NR_read, fds[0], block, 16));
  long total = 0, r;
  while ((r = sys(NR_write, fds[1], block, 4096)) > 0) total += r;
  show("bytes a pipe holds", total);
  show("write to a full pipe", r);
  show("write 1 to a full pipe", sys(NR_write, fds[1], block, 1));
  poll_one("poll a full write end", fds[1], 4);
  show("read 4096", sys(NR_read, fds[0], block, 4096));
  show("write 4097 with room for 4096", sys(NR_write, fds[1], block, 4097));
  show("read 8192", sys(NR_read, fds[0], block, 8192));
  show("write 8192 with room for 8192", sys(NR_write, fds[1], block, 8192));
  show("read all", sys(NR_read, fds[0], block, 65536));
  show("write 65537 to an empty pipe", sys(NR_write, fds[1], block, 65537));
  show("read more than the pipe holds", sys(NR_read, fds[0], block, 65536));
  show("clear O_NONBLOCK of the read end", sys(NR_fcntl, fds[0], F_SETFL, 0));
  show_oct("F_GETFL write end after it", (u64)sys(NR_fcntl, fds[1], F_GETFL));
  sys(NR_close, fds[0]);
  sys(NR_close, fds[1]);
}

// O_APPEND of a pipe or of a standard stream: a kernel records it and does nothing with it.
static void appending(void) {
  int fds[2];
  sys(NR_pipe2, fds, 0);
  show("F_SETFL O_APPEND on a pipe", sys(NR_fcntl, fds[1], F_SETFL, O_APPEND));
  show_oct("F_GETFL after", (u64)sys(NR_fcntl, fds[1], F_GETFL));
  show("F_SETFL back to 0", sys(NR_fcntl, fds[1], F_SETFL, 0));
  show_oct("F_GETFL after", (u64)sys(NR_fcntl, fds[1], F_GETFL));
  long was = sys(NR_fcntl, 1, F_GETFL);
  show("F_SETFL O_APPEND on the standard output", sys(NR_fcntl, 1, F_SETFL, was | O_APPEND));
  yes("F_GETFL shows it", (sys(NR_fcntl, 1, F_GETFL) & O_APPEND) != 0);
  show("F_SETFL back", sys(NR_fcntl, 1, F_SETFL, was));
  yes("F_GETFL shows it gone", (sys(NR_fcntl, 1, F_GETFL) & O_APPEND) == 0);
  sys(NR_close, fds[0]);
  sys(NR_close, fds[1]);
}

static void broken(void) {
  int fds[2];
  sys(NR_pipe2, fds, 0);
  sys(NR_close, fds[0]);
  show("handle SIGPIPE", sigaction(SIGPIPE, on_sigpipe, 0, 0));
  show("write without a reader", sys(NR_write, fds[1], "x", 1));
  show("SIGPIPE handlers run", sigpipes);
  show("ignore SIGPIPE", sigaction(SIGPIPE, (void *)1, 0, 0));
  show("write without a reader, SIGPIPE ignored", sys(NR_write, fds[1], "x", 1));
  show("SIGPIPE handlers run", sigpipes);
  poll_one("poll a write end without a reader", fds[1], 4);
  sys(NR_close, fds[1]);
  show("default SIGPIPE", sigaction(SIGPIPE, (void *)0, 0, 0));
  sys(NR_pipe2, fds, 0);
  // The read end is closed before the fork: closed after it in the parent, a child that ran first would still find a reader.
  sys(NR_close, fds[0]);
  long pid = fork();
  if (pid == 0) {
    sys(NR_write, fds[1], "x", 1);   // ends the child
    quit(1);
  }
  int status = 0;
  yes("wait for the child", sys(NR_wait4, pid, &status, 0, 0) == pid);
  show_hex("status of a child that wrote without a reader", (u64)status);
  sys(NR_close, fds[1]);
}

// Reads n bytes, however many reads that takes. Returns the bytes read.
static long read_all(int fd, char *to, long n) {
  long got = 0, r;
  while (got < n && (r = sys(NR_read, fd, to + got, n - got)) > 0) got += r;
  return got;
}

static void blocking(void) {
  int fds[2];
  char buf[8];
  sys(NR_pipe2, fds, 0);
  long pid = fork();
  if (pid == 0) {
    sys(NR_close, fds[0]);
    sleep_ms(50);
    sys(NR_write, fds[1], "late", 4);
    quit(0);
  }
  sys(NR_close, fds[1]);
  show_text("a read waits for a writer", buf, sys(NR_read, fds[0], buf, 8));
  show("and ends when the writer is gone", sys(NR_read, fds[0], buf, 8));
  sys(NR_wait4, pid, 0, 0, 0);
  sys(NR_close, fds[0]);

  // A writer of more than a pipe holds waits for the reader.
  sys(NR_pipe2, fds, 0);
  pid = fork();
  if (pid == 0) {
    sys(NR_close, fds[0]);
    for (int i = 0; i < 65536; i++) block[i] = (char)(i * 7);
    long sent = 0;
    for (int i = 0; i < 5; i++) sent += sys(NR_write, fds[1], block, 65536);
    quit(sent == 5 * 65536 ? 0 : 1);
  }
  sys(NR_close, fds[1]);
  long total = 0, n, wrong = 0;
  while ((n = sys(NR_read, fds[0], block, 30000)) > 0) {
    for (long i = 0; i < n; i++) wrong += block[i] != (char)(((total + i) % 65536) * 7);
    total += n;
  }
  show("bytes through a pipe", total);
  show("bytes out of order", wrong);
  int status = -1;
  sys(NR_wait4, pid, &status, 0, 0);
  show_hex("the writer wrote all of it", (u64)status);
  sys(NR_close, fds[0]);

  // Two writers of PIPE_BUF bytes at a time: each write arrives whole.
  sys(NR_pipe2, fds, 0);
  long writers[2];
  for (int w = 0; w < 2; w++) {
    writers[w] = fork();
    if (writers[w] == 0) {
      sys(NR_close, fds[0]);
      for (int i = 0; i < 4096; i++) block[i] = (char)('a' + w);
      for (int i = 0; i < 64; i++) sys(NR_write, fds[1], block, 4096);
      quit(0);
    }
  }
  sys(NR_close, fds[1]);
  long chunks = 0, mixed = 0, of_a = 0;
  while (read_all(fds[0], block, 4096) == 4096) {
    chunks++;
    of_a += block[0] == 'a';
    for (int i = 1; i < 4096; i++) mixed += block[i] != block[0];
  }
  show("writes of PIPE_BUF bytes", chunks);
  show("of the first writer", of_a);
  show("bytes of another write inside one", mixed);
  sys(NR_wait4, writers[0], 0, 0, 0);
  sys(NR_wait4, writers[1], 0, 0, 0);
  sys(NR_close, fds[0]);
}

int main(int argc, char **argv, char **envp) {
  basics();
  nonblocking();
  appending();
  broken();
  blocking();
  return 0;
}
