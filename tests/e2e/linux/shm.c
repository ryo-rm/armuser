#include "sys.h"

enum { NR_shmget = 194, NR_shmctl = 195, NR_shmat = 196, NR_shmdt = 197,
       PAGE = 4096, IPC_PRIVATE = 0, SHM_CREAT = 01000, RMID = 0, STAT = 2, RDONLY = 010000, RND = 020000, MREMAP_MAYMOVE = 1 };

static int status;
static u64 ds[14];

static long attach(long id, u64 at, int flags) { return sys(NR_shmat, id, at, flags); }
static long detach(long at) { return sys(NR_shmdt, at); }
static long stat_of(long id) { return sys(NR_shmctl, id, STAT, ds); }
static long attached(long id) { return stat_of(id) ? -1 : (long)ds[11]; }
static int last_pid(long id) {
  stat_of(id);
  return (int)(ds[10] >> 32);
}
static void reap(long pid) {
  sys(NR_wait4, pid, &status, 0, 0);
  show("child status", status);
}

static void maps_line(const volatile char *at) {
  static char all[16384];
  long fd = sys(NR_openat, AT_FDCWD, "/proc/self/maps", 0, 0), n = 0, r;
  while ((r = sys(NR_read, fd, all + n, sizeof all - 1 - n)) > 0) n += r;
  sys(NR_close, fd);
  for (long i = 0, start = 0; i < n; i++) {
    if (all[i] != '\n') continue;
    u64 lo = 0;
    for (long k = start; all[k] != '-'; k++) lo = lo * 16 + (u64)(all[k] <= '9' ? all[k] - '0' : all[k] - 'a' + 10);
    if (lo == (u64)at) {
      long k = start, path = i;
      while (all[k] != ' ') k++;
      while (path > k && all[path - 1] != '/') path--;
      label("maps line");
      text(all + k + 1, 13);
      say(" /");
      text(all + path, (u64)(i - path));
      end();
    }
    start = i + 1;
  }
}

static void two_views(void) {
  long id = sys(NR_shmget, IPC_PRIVATE, PAGE + 100, SHM_CREAT | 0600);
  volatile char *a = (volatile char *)attach(id, 0, 0), *b = (volatile char *)attach(id, 0, 0);
  yes("two attaches", (long)a > 0 && (long)b > 0 && a != b);
  a[0] = 'a';
  a[PAGE + 500] = 'z';
  show("the second shows a store", b[0]);
  show("past the size, in the last page", b[PAGE + 500]);
  show("attached", attached(id));
  show("the last process is this one", last_pid(id) == sys(NR_getpid));
  yes("attach time", ds[7] != 0);
  yes("no detach time yet", ds[8] == 0);
  maps_line(a);
  show("shmdt inside an attach", detach((long)a + PAGE));
  show("shmdt of an address that is not a multiple of the page", detach((long)a + 1));
  show("shmdt", detach((long)a));
  show("shmdt again", detach((long)a));
  show("attached", attached(id));
  yes("detach time", ds[8] != 0);
  show("the other attach keeps the bytes", b[0]);

  show("attach at the address that is free", attach(id, (u64)a, 0) == (long)a);
  show("and it shows the bytes", a[0]);
  show("attach at an address that is taken", attach(id, (u64)b, 0));
  show("attach at an unaligned address", attach(id, (u64)a + 1, 0));
  detach((long)a);
  show("SHM_RND rounds the address down", attach(id, (u64)a + 100, RND) == (long)a);

  volatile char *r = (volatile char *)attach(id, 0, RDONLY);
  yes("an attach for reading", (long)r > 0);
  show("it shows the bytes", r[0]);
  show("mprotect to writing", sys(NR_mprotect, r, PAGE, 3));
  detach((long)r);

  show("munmap of the first page of an attach", sys(NR_munmap, a, PAGE));
  show("attached", attached(id));
  a[PAGE] = 'y';
  show("the second page is still the segment", b[PAGE]);
  show("shmdt at the first address", detach((long)a));
  show("attached", attached(id));
  detach((long)b);
  show("attached", attached(id));
  show("remove", sys(NR_shmctl, id, RMID, 0));
  show("stat of the removed one", stat_of(id));
}

static void processes(void) {
  long id = sys(NR_shmget, IPC_PRIVATE, PAGE, SHM_CREAT | 0600);
  volatile char *a = (volatile char *)attach(id, 0, 0);
  a[0] = 'p';
  long pid = fork();
  if (pid == 0) {
    show("attached in the child of a fork", attached(id));
    show("the last process is the parent", last_pid(id) == sys(NR_getppid));
    volatile char *mine = (volatile char *)attach(id, 0, 0);
    show("the child's own attach shows the bytes", mine[0]);
    mine[1] = 'c';
    a[2] = 'd';
    show("attached", attached(id));
    quit(0);
  }
  reap(pid);
  show("attached after the child ended", attached(id));
  show("the last process is the child", last_pid(id) == pid);
  show("the child's stores", a[1] == 'c' && a[2] == 'd');

  long key = 0x5e11e203;
  pid = fork();
  if (pid == 0) {
    long made = sys(NR_shmget, key, PAGE, SHM_CREAT | 0600);
    volatile char *m = (volatile char *)attach(made, 0, 0);
    m[0] = 'm';
    quit(0);
  }
  reap(pid);
  long theirs = sys(NR_shmget, key, 0, 0);
  volatile char *t = (volatile char *)attach(theirs, 0, 0);
  show("the bytes of a segment the child made and left", t[0]);
  maps_line(t);
  show("remove while attached", sys(NR_shmctl, theirs, RMID, 0));
  show("its key finds nothing", sys(NR_shmget, key, 0, 0));
  show("stat", stat_of(theirs));
  show_oct("mode", (ds[2] >> 32) & 07777);
  volatile char *again = (volatile char *)attach(theirs, 0, 0);
  yes("attach by the id of a removed segment", (long)again > 0);
  again[1] = 'n';
  show("shows the bytes", t[1]);
  detach((long)again);
  detach((long)t);
  show("stat after the last detach", stat_of(theirs));
  detach((long)a);
  sys(NR_shmctl, id, RMID, 0);
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  two_views();
  processes();
  return 0;
}
