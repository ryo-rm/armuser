// Record locks of fcntl (F_GETLK, F_SETLK and F_SETLKW), the locks of a database file. A lock belongs to a process: the process that holds one does not
// conflict with itself, a process that is not the holder is told, the locks go with the process, and any close of the file by the holder drops them.
#include "sys.h"

enum { NR_symlinkat = 36, NR_linkat = 37, F_GETLK = 5, F_SETLK = 6, F_SETLKW = 7, F_RDLCK = 0, F_WRLCK = 1, F_UNLCK = 2, SEEK_SET_ = 0, SEEK_CUR_ = 1, SEEK_END_ = 2 };
struct flock { short type, whence; long start, len; int pid; };

static struct flock lock_of(int type, int whence, long start, long len) {
  struct flock l = { (short)type, (short)whence, start, len, -1 };
  return l;
}
// What a probe, a process of its own that is not the holder, finds: the answer of the call, and for F_GETLK the lock that stands in the way.
static void probe(const char *what, int fd, int cmd, int type, int whence, long start, long len) {
  long parent = sys(NR_getpid);
  long pid = fork();
  if (pid == 0) {
    struct flock l = lock_of(type, whence, start, len);
    label(what);
    long r = sys(NR_fcntl, fd, cmd, &l);
    result(r);
    if (cmd == F_GETLK && r == 0) {
      say(l.type == F_UNLCK ? ", free" : l.type == F_WRLCK ? ", write lock" : ", read lock");
      if (l.type != F_UNLCK) {
        say(" at "); num(l.start); say(" for "); num(l.len); say(l.pid == parent ? " of the parent" : " of another process");
      }
    }
    end();
    quit(0);
  }
  int status;
  sys(NR_wait4, pid, &status, 0, 0);
}
static long lock(int fd, int cmd, int type, int whence, long start, long len) {
  struct flock l = lock_of(type, whence, start, len);
  return sys(NR_fcntl, fd, cmd, &l);
}

// Two processes that each hold a lock and wait for the other's: the wait that would close the circle fails with EDEADLK (35), and when the process
// that was told gives its lock up, the other gets the lock it waited for. Which of the two is told depends on which asks second, so the line is
// the same either way.
static void deadlock(void) {
  enum { EDEADLK_ = 35 };
  int fd = (int)sys(NR_openat, AT_FDCWD, "/work/dead", O_RDWR | O_CREAT, 0644), go[2];
  sys(NR_write, fd, "ab", 2);
  sys(NR_pipe2, go, 0);
  show("the parent locks the first byte", lock(fd, F_SETLK, F_WRLCK, SEEK_SET_, 0, 1));
  long child = fork();
  if (child == 0) {
    lock(fd, F_SETLK, F_WRLCK, SEEK_SET_, 1, 1);
    sys(NR_write, go[1], "x", 1);
    long r = lock(fd, F_SETLKW, F_WRLCK, SEEK_SET_, 0, 1);
    // The child that is told ends, which gives its lock up.
    quit(r == -EDEADLK_ ? EDEADLK_ : r == 0 ? 0 : 99);
  }
  char c;
  sys(NR_read, go[0], &c, 1);   // the child holds the second byte
  long r = lock(fd, F_SETLKW, F_WRLCK, SEEK_SET_, 1, 1);
  if (r == -EDEADLK_) lock(fd, F_SETLK, F_UNLCK, SEEK_SET_, 0, 1);
  int status = 0;
  sys(NR_wait4, child, &status, 0, 0);
  int code = (status >> 8) & 255;
  yes("one of the two waits fails with EDEADLK and the other gets its lock", (r == -EDEADLK_ && code == 0) || (r == 0 && code == EDEADLK_));
  sys(NR_close, fd);
  sys(NR_close, go[0]);
  sys(NR_close, go[1]);
}

enum { F_OFD_GETLK = 36, F_OFD_SETLK = 37, F_OFD_SETLKW = 38 };
static long ofd_lock(int fd, int cmd, int type, long start, long len) {
  struct flock l = lock_of(type, SEEK_SET_, start, len);
  l.pid = 0;
  return sys(NR_fcntl, fd, cmd, &l);
}
static void open_file_locks(void) {
  int fd = (int)sys(NR_openat, AT_FDCWD, "/work/ofd", O_RDWR | O_CREAT, 0644);
  show("a lock of the open file", ofd_lock(fd, F_OFD_SETLK, F_WRLCK, 0, 10));
  struct flock l = lock_of(F_UNLCK, SEEK_SET_, 5, 0);
  l.pid = 0;
  show("F_OFD_GETLK of an unlock", sys(NR_fcntl, fd, F_OFD_GETLK, &l));
  label("it tells of the open file's own lock");
  say(l.type == F_WRLCK ? "write lock" : l.type == F_UNLCK ? "free" : "read lock");
  say(" at "), num(l.start), say(" for "), num(l.len), say(" pid "), num(l.pid);
  end();
  sys(NR_close, fd);
}
// The open file x holds byte 3 and waits (in a child) for a byte that the parent holds. A kernel finds no deadlock through an open file: the parent's
// wait for `byte` ends once another child, which shares x, has unlocked byte 3.
static void parent_waits_for_the_open_file(const char *what, int x, int fd, long byte) {
  long parent = sys(NR_getpid), pid = fork();
  if (pid == 0) {
    wait_blocked(parent);
    ofd_lock(x, F_OFD_SETLK, F_UNLCK, 3, 1);
    quit(0);
  }
  show(what, lock(fd, F_SETLKW, F_WRLCK, SEEK_SET_, byte, 1));
  sys(NR_wait4, pid, 0, 0, 0);
}
static void open_file_waits(void) {
  int fd = (int)sys(NR_openat, AT_FDCWD, "/work/ofd", O_RDWR, 0), x = (int)sys(NR_openat, AT_FDCWD, "/work/ofd", O_RDWR, 0), ready[2];
  lock(fd, F_SETLK, F_WRLCK, SEEK_SET_, 1, 1);
  ofd_lock(x, F_OFD_SETLK, F_WRLCK, 3, 1);
  long waiter = fork();
  if (waiter == 0) {
    ofd_lock(x, F_OFD_SETLKW, F_WRLCK, 1, 1);
    quit(0);
  }
  wait_blocked(waiter);
  sys(NR_pipe2, ready, 0);
  long holder = fork();
  if (holder == 0) {
    lock(fd, F_SETLK, F_WRLCK, SEEK_SET_, 2, 1);
    sys(NR_write, ready[1], "x", 1);
    lock(fd, F_SETLKW, F_WRLCK, SEEK_SET_, 3, 1);
    quit(0);
  }
  char c;
  sys(NR_read, ready[0], &c, 1);
  wait_blocked(holder);
  parent_waits_for_the_open_file("F_SETLKW while a process waits for an open file that waits", x, fd, 2);
  sys(NR_wait4, holder, 0, 0, 0);
  sys(NR_kill, waiter, SIGKILL);
  sys(NR_wait4, waiter, 0, 0, 0);
  ofd_lock(x, F_OFD_SETLK, F_WRLCK, 3, 1);
  parent_waits_for_the_open_file("F_SETLKW after the waiter of an open file was killed", x, fd, 3);
  sys(NR_close, x), sys(NR_close, fd), sys(NR_close, ready[0]), sys(NR_close, ready[1]);
}

int main(int argc, char **argv, char **envp) {
  int fd = (int)sys(NR_openat, AT_FDCWD, "/work/lock", O_RDWR | O_CREAT, 0644);
  char zeros[200] = { 0 };
  sys(NR_write, fd, zeros, sizeof zeros);
  int rd = (int)sys(NR_openat, AT_FDCWD, "/file.txt", 0, 0);
  int wr = (int)sys(NR_openat, AT_FDCWD, "/work/lock", O_WRONLY, 0);
  show("a write lock on a file open for reading", lock(rd, F_SETLK, F_WRLCK, SEEK_SET_, 0, 0));
  show("a read lock on a file open for writing", lock(wr, F_SETLK, F_RDLCK, SEEK_SET_, 0, 0));
  show("a read lock on a file open for reading", lock(rd, F_SETLK, F_RDLCK, SEEK_SET_, 0, 0));
  show("an unlock", lock(rd, F_SETLK, F_UNLCK, SEEK_SET_, 0, 0));
  show("a lock of a closed descriptor", lock(99, F_SETLK, F_WRLCK, SEEK_SET_, 0, 0));
  show("an unknown type", lock(fd, F_SETLK, 3, SEEK_SET_, 0, 0));
  show("an unknown whence", lock(fd, F_SETLK, F_WRLCK, 5, 0, 0));
  show("a start before the file", lock(fd, F_SETLK, F_WRLCK, SEEK_SET_, -1, 0));
  show("a negative length before the start", lock(fd, F_SETLK, F_WRLCK, SEEK_SET_, 5, -10));
  show("a lock from a bad address", sys(NR_fcntl, fd, F_SETLK, 8));
  show("F_GETLK from a bad address", sys(NR_fcntl, fd, F_GETLK, 8));
  int p[2];
  sys(NR_pipe2, p, 0);
  show("a lock of a pipe", lock(p[0], F_SETLK, F_RDLCK, SEEK_SET_, 0, 0));
  int dir = (int)sys(NR_openat, AT_FDCWD, "/dir", O_DIRECTORY, 0);
  show("a read lock of a directory", lock(dir, F_SETLK, F_RDLCK, SEEK_SET_, 0, 0));

  show("a write lock of the whole file", lock(fd, F_SETLK, F_WRLCK, SEEK_SET_, 0, 0));
  struct flock own = lock_of(F_WRLCK, SEEK_SET_, 0, 0);
  show("F_GETLK of the holder", sys(NR_fcntl, fd, F_GETLK, &own));
  show("the holder finds no lock in its way", own.type == F_UNLCK);
  probe("F_GETLK of another process", fd, F_GETLK, F_WRLCK, SEEK_SET_, 0, 10);
  probe("F_GETLK for a read lock", fd, F_GETLK, F_RDLCK, SEEK_SET_, 50, 1);
  probe("F_SETLK of a write lock", fd, F_SETLK, F_WRLCK, SEEK_SET_, 0, 1);
  probe("F_SETLK of a read lock", fd, F_SETLK, F_RDLCK, SEEK_SET_, 0, 1);
  probe("F_SETLK of an unlock", fd, F_SETLK, F_UNLCK, SEEK_SET_, 0, 0);
  probe("F_GETLK past the end of the file", fd, F_GETLK, F_WRLCK, SEEK_SET_, 5000, 1);
  show("a read lock of the holder", lock(fd, F_SETLK, F_RDLCK, SEEK_SET_, 0, 0));
  probe("a read lock beside a read lock", fd, F_SETLK, F_RDLCK, SEEK_SET_, 0, 0);
  probe("F_GETLK for a read lock beside a read lock", fd, F_GETLK, F_RDLCK, SEEK_SET_, 0, 0);
  probe("F_GETLK for a write lock against a read lock", fd, F_GETLK, F_WRLCK, SEEK_SET_, 7, 3);
  show("the unlock of everything", lock(fd, F_SETLK, F_UNLCK, SEEK_SET_, 0, 0));
  probe("F_GETLK after the unlock", fd, F_GETLK, F_WRLCK, SEEK_SET_, 0, 0);

  // Ranges: a lock of bytes 10 to 19 and one of bytes 100 to the end.
  show("a write lock of bytes 10 to 19", lock(fd, F_SETLK, F_WRLCK, SEEK_SET_, 10, 10));
  show("a read lock from byte 100 on", lock(fd, F_SETLK, F_RDLCK, SEEK_SET_, 100, 0));
  probe("F_GETLK of bytes 0 to 9", fd, F_GETLK, F_WRLCK, SEEK_SET_, 0, 10);
  probe("F_GETLK of bytes 5 to 14", fd, F_GETLK, F_WRLCK, SEEK_SET_, 5, 10);
  probe("F_GETLK of bytes 19 to 29", fd, F_GETLK, F_WRLCK, SEEK_SET_, 19, 11);
  probe("F_GETLK of bytes 20 to 29", fd, F_GETLK, F_WRLCK, SEEK_SET_, 20, 10);
  probe("F_GETLK of bytes 150 on", fd, F_GETLK, F_WRLCK, SEEK_SET_, 150, 0);
  probe("F_GETLK of bytes 150 on for reading", fd, F_GETLK, F_RDLCK, SEEK_SET_, 150, 0);
  probe("F_GETLK of bytes 20 to 11 given as a negative length", fd, F_GETLK, F_WRLCK, SEEK_SET_, 20, -10);
  probe("F_GETLK from the end of the file", fd, F_GETLK, F_WRLCK, SEEK_END_, -95, 10);
  sys(NR_lseek, fd, 12, 0);
  probe("F_GETLK from the position 12", fd, F_GETLK, F_WRLCK, SEEK_CUR_, -2, 1);
  show("the unlock of the middle of bytes 10 to 19", lock(fd, F_SETLK, F_UNLCK, SEEK_SET_, 13, 4));
  probe("F_GETLK of byte 12", fd, F_GETLK, F_WRLCK, SEEK_SET_, 12, 1);
  probe("F_GETLK of byte 15", fd, F_GETLK, F_WRLCK, SEEK_SET_, 15, 1);
  probe("F_GETLK of byte 17", fd, F_GETLK, F_WRLCK, SEEK_SET_, 17, 1);
  show("a read lock over bytes 12 to 17", lock(fd, F_SETLK, F_RDLCK, SEEK_SET_, 12, 6));
  probe("F_GETLK of byte 15 for reading", fd, F_GETLK, F_RDLCK, SEEK_SET_, 15, 1);
  probe("F_GETLK of byte 15 for writing", fd, F_GETLK, F_WRLCK, SEEK_SET_, 15, 1);
  probe("F_GETLK of byte 11 for reading", fd, F_GETLK, F_RDLCK, SEEK_SET_, 11, 1);
  show("a lock that merges with the one beside it", lock(fd, F_SETLK, F_WRLCK, SEEK_SET_, 18, 2));
  probe("F_GETLK of bytes 10 to 19 for reading", fd, F_GETLK, F_RDLCK, SEEK_SET_, 10, 10);

  // A close of any descriptor of the file by its holder drops the locks.
  probe("before the other descriptor is closed", fd, F_SETLK, F_WRLCK, SEEK_SET_, 10, 1);
  int other = (int)sys(NR_openat, AT_FDCWD, "/work/lock", 0, 0);
  sys(NR_close, other);
  probe("after the other descriptor was closed", fd, F_SETLK, F_WRLCK, SEEK_SET_, 10, 1);
  sys(NR_close, fd);
  fd = (int)sys(NR_openat, AT_FDCWD, "/work/lock", O_RDWR, 0);

  // The holder ends: its locks end with it.
  long pid = fork();
  if (pid == 0) {
    lock(fd, F_SETLK, F_WRLCK, SEEK_SET_, 0, 0);
    quit(0);
  }
  int status;
  sys(NR_wait4, pid, &status, 0, 0);
  show("a write lock after the holder exited", lock(fd, F_SETLK, F_WRLCK, SEEK_SET_, 0, 0));

  // F_SETLKW waits for the lock. The child asks for it, the parent lets it go after a while.
  pid = fork();
  if (pid == 0) {
    quit((int)lock(fd, F_SETLKW, F_WRLCK, SEEK_SET_, 0, 0));
  }
  sleep_ms(30);
  yes("the child still waits", sys(NR_wait4, pid, &status, WNOHANG, 0) == 0);
  show("the parent lets the lock go", lock(fd, F_SETLK, F_UNLCK, SEEK_SET_, 0, 0));
  sys(NR_wait4, pid, &status, 0, 0);
  show("the child waited for the lock and got it", status);
  // A lock the parent took in a new process is its own: a fork does not give it to the child.
  show("a write lock again", lock(fd, F_SETLK, F_WRLCK, SEEK_SET_, 0, 0));
  pid = fork();
  if (pid == 0) {
    struct flock l = lock_of(F_WRLCK, SEEK_SET_, 0, 0);
    show("F_SETLK of a child on a lock of its parent", sys(NR_fcntl, fd, F_SETLK, &l));
    quit(0);
  }
  sys(NR_wait4, pid, &status, 0, 0);

  // A lock belongs to the file, not to the name: another name of it (a link, a path through a linked directory, a name after a rename) meets the same lock.
  sys(NR_close, fd);
  sys(NR_unlinkat, AT_FDCWD, "/work/lock", 0);
  fd = (int)sys(NR_openat, AT_FDCWD, "/work/lock", O_RDWR | O_CREAT, 0644);
  sys(NR_write, fd, zeros, sizeof zeros);
  sys(NR_mkdirat, AT_FDCWD, "/work/real", 0755);
  sys(NR_symlinkat, "real", AT_FDCWD, "/work/via");
  sys(NR_symlinkat, "lock", AT_FDCWD, "/work/lock_link");
  sys(NR_linkat, AT_FDCWD, "/work/lock", AT_FDCWD, "/work/real/hard", 0);
  show("a write lock of the file", lock(fd, F_SETLK, F_WRLCK, SEEK_SET_, 0, 0));
  int by_link = (int)sys(NR_openat, AT_FDCWD, "/work/lock_link", O_RDWR, 0);
  int by_hard = (int)sys(NR_openat, AT_FDCWD, "/work/via/hard", O_RDWR, 0);
  probe("F_SETLK through a symbolic link", by_link, F_SETLK, F_WRLCK, SEEK_SET_, 0, 1);
  probe("F_SETLK through a hard link in a linked directory", by_hard, F_SETLK, F_WRLCK, SEEK_SET_, 0, 1);
  sys(NR_renameat, AT_FDCWD, "/work/lock", AT_FDCWD, "/work/moved");
  int by_new = (int)sys(NR_openat, AT_FDCWD, "/work/moved", O_RDWR, 0);
  probe("F_SETLK through the name after a rename", by_new, F_SETLK, F_WRLCK, SEEK_SET_, 0, 1);
  int other_file = (int)sys(NR_openat, AT_FDCWD, "/work/lock", O_RDWR | O_CREAT, 0644);
  probe("F_SETLK of another file that took the old name", other_file, F_SETLK, F_WRLCK, SEEK_SET_, 0, 1);
  sys(NR_close, other_file);
  probe("F_SETLK through the name after the old name was closed", by_new, F_SETLK, F_WRLCK, SEEK_SET_, 0, 1);
  enum { O_PATH_ = 010000000 };
  int named = (int)sys(NR_openat, AT_FDCWD, "/work/moved", O_PATH_, 0);
  show("F_SETLK on a descriptor that only names the file", lock(named, F_SETLK, F_WRLCK, SEEK_SET_, 0, 0));
  show("F_GETLK on a descriptor that only names the file", lock(named, F_GETLK, F_WRLCK, SEEK_SET_, 0, 0));
  show("F_SETLK of an unlock on a descriptor that only names the file", lock(named, F_SETLK, F_UNLCK, SEEK_SET_, 0, 0));
  deadlock();
  open_file_locks();
  open_file_waits();
  return 0;
}
