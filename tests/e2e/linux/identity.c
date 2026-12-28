// The calls of the group identity (user and group ids, capabilities, priorities and limits), as the kernel answers them. This program holds the cases of
// crates/linux/src/calls/identity.rs and identity_state.rs.
// It starts as root, tries every call with the privilege to do it, then gives the privilege up and tries them again.
#include "sys.h"

enum {
  NR_setpriority = 140, NR_getpriority = 141, NR_setregid = 143, NR_setgid = 144, NR_setreuid = 145, NR_setuid = 146, NR_setresuid = 147, NR_setresgid = 149,
  NR_setfsuid = 151, NR_setfsgid = 152, NR_setgroups = 159, NR_setrlimit = 164,
  RLIMIT_CPU = 0, RLIMIT_STACK = 3, RLIMIT_CORE = 4, RLIMIT_NOFILE = 7, RLIMIT_AS = 9, RLIMIT_NICE = 13,
  PRIO_PROCESS = 0, PRIO_PGRP = 1, PRIO_USER = 2,
  NR_bind = 200, NR_mknodat = 33, NR_symlinkat = 36, NR_fchmodat = 53, NR_fchownat = 54,
  O_NOATIME = 01000000, O_PATH = 010000000,
  NONE = -1,
};

static long root_child;
static int wake[2];

static void ids(const char *what) {
  u32 r = 7, e = 7, s = 7, gr = 7, ge = 7, gs = 7;
  sys(NR_getresuid, &r, &e, &s);
  sys(NR_getresgid, &gr, &ge, &gs);
  label(what);
  say("uid ");
  num(r), say(" "), num(e), say(" "), num(s);
  say(" gid ");
  num(gr), say(" "), num(ge), say(" "), num(gs);
  say(" getuid ");
  num(sys(NR_getuid)), say(" "), num(sys(NR_geteuid));
  say(" getgid ");
  num(sys(NR_getgid)), say(" "), num(sys(NR_getegid));
  end();
}
static void groups(const char *what) {
  u32 g[8] = { 7, 7, 7, 7, 7, 7, 7, 7 };
  long n = sys(NR_getgroups, 8, g);
  label(what);
  result(n);
  for (long i = 0; i < n && i < 8; i++) say(" "), num(g[i]);
  end();
}
static void nice(const char *what) { show(what, sys(NR_getpriority, PRIO_PROCESS, 0)); }

// What the calls do for a process that may do anything.
static void owner(const char *what, const char *path) {
  struct stat s;
  long r = sys(NR_newfstatat, AT_FDCWD, path, &s, AT_SYMLINK_NOFOLLOW);
  label(what);
  if (r < 0) {
    result(r);
  } else {
    say("uid "), num(s.uid), say(" gid "), num(s.gid), say(" mode "), oct(s.mode);
  }
  end();
}
static void opened(const char *what, const char *path, long flags) {
  long fd = sys(NR_openat, AT_FDCWD, path, flags, 0666);
  label(what);
  if (fd < 0) result(fd); else say("opened");
  end();
  if (fd >= 0) sys(NR_close, fd);
}

// What a process creates belongs to its file-system ids, or in a directory with the set-group-id bit to the group of the directory.
// The directories are open to everyone, because the kernel checks the permissions of a process that gave up its privilege.
static void creation(void) {
  sys(NR_mkdirat, AT_FDCWD, "/work/own", 0755);
  sys(NR_fchmodat, AT_FDCWD, "/work/own", 0777);
  sys(NR_mkdirat, AT_FDCWD, "/work/own/sg", 0755);
  sys(NR_fchownat, AT_FDCWD, "/work/own/sg", 0, 77, 0);
  sys(NR_fchmodat, AT_FDCWD, "/work/own/sg", 02777);
  owner("the set-group-id directory", "/work/own/sg");
  sys(NR_close, sys(NR_openat, AT_FDCWD, "/work/own/mine", O_CREAT | O_WRONLY, 0666));
  sys(NR_fchmodat, AT_FDCWD, "/work/own/mine", 0666);
  owner("root creates a file", "/work/own/mine");
  show("the file-system user", sys(NR_setfsuid, 2000));
  show("the file-system group", sys(NR_setfsgid, 200));
  sys(NR_close, sys(NR_openat, AT_FDCWD, "/work/own/fs", O_CREAT | O_WRONLY, 0644));
  owner("a file made under the file-system ids", "/work/own/fs");
  opened("under the file-system ids, O_NOATIME of a file of root", "/file.txt", O_NOATIME);
  show("back to the file-system user", sys(NR_setfsuid, 0));
  show("back to the file-system group", sys(NR_setfsgid, 0));
  opened("root, O_NOATIME of a file of its own", "/file.txt", O_NOATIME);
  sys(NR_close, sys(NR_openat, AT_FDCWD, "/work/own/secret", O_CREAT | O_WRONLY, 0600));
  long child = fork();
  if (child == 0) {
    sys(NR_setgid, 100);
    sys(NR_setuid, 1000);
    show("umask", sys(NR_umask, 027));
    sys(NR_close, sys(NR_openat, AT_FDCWD, "/work/own/f", O_CREAT | O_WRONLY, 0666));
    owner("a file", "/work/own/f");
    show("a directory", sys(NR_mkdirat, AT_FDCWD, "/work/own/d", 0777));
    owner("the directory", "/work/own/d");
    show("a symbolic link", sys(NR_symlinkat, "f", AT_FDCWD, "/work/own/l"));
    owner("the link", "/work/own/l");
    show("a regular file by mknod", sys(NR_mknodat, AT_FDCWD, "/work/own/n", 0100644, 0));
    owner("the node", "/work/own/n");
    sys(NR_close, sys(NR_openat, AT_FDCWD, "/work/own/mine", O_CREAT | O_WRONLY, 0666));
    owner("a file that existed", "/work/own/mine");
    sys(NR_close, sys(NR_openat, AT_FDCWD, "/work/own/sg/f", O_CREAT | O_WRONLY, 0666));
    owner("a file in the set-group-id directory", "/work/own/sg/f");
    show("a directory in it", sys(NR_mkdirat, AT_FDCWD, "/work/own/sg/d", 0777));
    owner("the directory in it", "/work/own/sg/d");
    show("a link in it", sys(NR_symlinkat, "f", AT_FDCWD, "/work/own/sg/l"));
    owner("the link in it", "/work/own/sg/l");
    long sk = sys(NR_socket, 1, 1, 0);
    struct { u16 family; char path[16]; } name = { 1, "/work/own/sock" };
    show("bind of a socket to a path", sys(NR_bind, sk, &name, 2 + 15));
    owner("the file of the socket", "/work/own/sock");
    sys(NR_close, sk);
    // O_NOATIME: the owner of the file may, and so may a process with the privilege; the others have EPERM. O_PATH ignores it.
    opened("O_NOATIME of another user's file", "/file.txt", O_NOATIME);
    opened("O_NOATIME of another user's directory", "/dir", O_NOATIME | O_DIRECTORY);
    opened("O_NOATIME of its own file", "/work/own/f", O_NOATIME);
    opened("O_NOATIME of its own directory", "/work/own/d", O_NOATIME | O_DIRECTORY);
    opened("O_NOATIME that creates a file", "/work/own/c", O_NOATIME | O_CREAT | O_WRONLY);
    opened("O_NOATIME with O_PATH", "/file.txt", O_NOATIME | O_PATH);
    // The permission to open and O_EXCL are answered before O_NOATIME.
    opened("O_NOATIME of a file it may not read", "/work/own/secret", O_NOATIME);
    opened("O_NOATIME of a file it may not write", "/file.txt", O_NOATIME | O_WRONLY);
    opened("O_NOATIME that only creates, of a file that exists", "/file.txt", O_NOATIME | O_CREAT | O_EXCL);
    // What the type of the file refuses is answered before O_NOATIME.
    opened("O_NOATIME of a link it does not follow", "/link", O_NOATIME | O_NOFOLLOW);
    opened("O_NOATIME of another user's directory to write", "/dir", O_NOATIME | O_WRONLY);
    opened("O_NOATIME of another user's directory to truncate", "/dir", O_NOATIME | O_TRUNC);
    opened("O_NOATIME of another user's directory with O_CREAT", "/dir", O_NOATIME | O_CREAT);
    opened("O_NOATIME of another user's file as a directory", "/file.txt", O_NOATIME | O_DIRECTORY);
    quit(0);
  }
  sys(NR_wait4, child, 0, 0, 0);
}

static void as_root(void) {
  // A process that stays root while the first becomes nobody, until its pipe is closed.
  sys(NR_pipe2, wake, 0);
  root_child = fork();
  if (root_child == 0) {
    char c;
    sys(NR_close, wake[1]);
    sys(NR_read, wake[0], &c, 1);
    quit(0);
  }
  sys(NR_close, wake[0]);
  ids("at the start");
  groups("groups at the start");

  nice("getpriority at the start");
  show("setpriority 5", sys(NR_setpriority, PRIO_PROCESS, 0, 5));
  nice("getpriority after 5");
  show("setpriority -3", sys(NR_setpriority, PRIO_PROCESS, 0, -3));
  nice("getpriority after -3");
  show("setpriority 100 is 19", sys(NR_setpriority, PRIO_PROCESS, 0, 100));
  nice("getpriority after 100");
  show("setpriority -100 is -20", sys(NR_setpriority, PRIO_PROCESS, 0, -100));
  nice("getpriority after -100");
  show("setpriority by the process id", sys(NR_setpriority, PRIO_PROCESS, sys(NR_getpid), 2));
  nice("getpriority after the id");
  show("setpriority of the group", sys(NR_setpriority, PRIO_PGRP, 0, 4));
  show("getpriority of the group", sys(NR_getpriority, PRIO_PGRP, 0));
  show("setpriority of the user", sys(NR_setpriority, PRIO_USER, 0, 6));
  show("getpriority of the user", sys(NR_getpriority, PRIO_USER, 0));
  show("getpriority of the user 0", sys(NR_getpriority, PRIO_USER, 0));
  show("setpriority of a user nobody has", sys(NR_setpriority, PRIO_USER, 4242, 1));
  show("getpriority of a user nobody has", sys(NR_getpriority, PRIO_USER, 4242));
  show("setpriority of a process that is not there", sys(NR_setpriority, PRIO_PROCESS, 99999, 1));
  show("getpriority of a process that is not there", sys(NR_getpriority, PRIO_PROCESS, 99999));
  show("setpriority of a group that is not there", sys(NR_setpriority, PRIO_PGRP, 99999, 1));
  show("setpriority of something that is not a kind", sys(NR_setpriority, 3, 0, 1));
  show("getpriority of something that is not a kind", sys(NR_getpriority, 3, 0));
  show("setpriority of a negative id", sys(NR_setpriority, PRIO_PROCESS, -1, 1));
  show("setpriority 0", sys(NR_setpriority, PRIO_PROCESS, 0, 0));
  nice("getpriority after 0");

  show("setgroups of two", ({ u32 g[2] = { 5, 3 }; sys(NR_setgroups, 2, g); }));
  groups("groups after two");
  show("getgroups of a size that is the count", ({ u32 g[2] = { 7, 7 }; long n = sys(NR_getgroups, 2, g); n < 0 ? n : (long)(g[0] * 10 + g[1]); }));
  show("getgroups of a size that is too small", ({ u32 g[2] = { 7, 7 }; sys(NR_getgroups, 1, g); }));
  show("getgroups of a size that is zero", sys(NR_getgroups, 0, 0));
  show("getgroups into a bad address", sys(NR_getgroups, 2, 8));
  show("setgroups from a bad address", sys(NR_setgroups, 2, 8));
  groups("groups after the bad address");
  show("setgroups of too many", sys(NR_setgroups, 65537, 0));
  show("setgroups of a negative size", sys(NR_setgroups, -1, 0));
  show("setgroups of none", sys(NR_setgroups, 0, 0));
  groups("groups after none");

  show("setfsuid", sys(NR_setfsuid, 11));
  show("setfsuid -1 tells the id", sys(NR_setfsuid, NONE));
  show("setfsuid 12", sys(NR_setfsuid, 12));
  show("setfsuid back", sys(NR_setfsuid, 0));
  show("setfsgid", sys(NR_setfsgid, 13));
  show("setfsgid back", sys(NR_setfsgid, 0));
  show("setfsuid -1 after", sys(NR_setfsuid, NONE));

  // A process that keeps the saved id 0 keeps the privilege to come back: the kernel clears the permitted capabilities only when no id is 0.
  show("setresuid of nothing", sys(NR_setresuid, NONE, NONE, NONE));
  ids("after nothing");
  show("setresuid with the saved id kept", sys(NR_setresuid, 21, 22, 0));
  ids("after the saved id kept");
  show("setresuid back to root", sys(NR_setresuid, 0, 0, 0));
  ids("after back to root");
  show("setresgid of three", sys(NR_setresgid, 31, 32, 33));
  ids("after gids three");
  show("setresgid to root", sys(NR_setresgid, 0, 0, 0));
  show("setresuid of a bad id", sys(NR_setresuid, -2, NONE, NONE));
  show("setresgid of a bad id", sys(NR_setresgid, -2, NONE, NONE));
  ids("after the bad ids");
  show("setresuid back to root again", sys(NR_setresuid, 0, 0, 0));
  show("setresgid back to root again", sys(NR_setresgid, 0, 0, 0));

  show("setreuid of the real alone", sys(NR_setreuid, 43, NONE));
  ids("after the real alone");
  show("setreuid back", sys(NR_setreuid, 0, 0));
  ids("after setreuid back");
  show("setreuid of a bad id", sys(NR_setreuid, -2, NONE));
  show("setregid of a bad id", sys(NR_setregid, -2, NONE));
  ids("after the bad ids again");
  show("setreuid back to root", sys(NR_setreuid, 0, 0));
  show("setregid back to root", sys(NR_setregid, 0, 0));
  show("setregid", sys(NR_setregid, 51, 52));
  ids("after setregid");
  show("setregid back", sys(NR_setregid, 0, 0));
  show("setregid of the real alone", sys(NR_setregid, 53, NONE));
  ids("after setregid alone");
  show("setregid of the effective alone", sys(NR_setregid, NONE, 54));
  ids("after setregid effective alone");
  show("setresgid to root again", sys(NR_setresgid, 0, 0, 0));

  show("setgid of root sets the three", sys(NR_setgid, 62));
  ids("after setgid 62");
  show("setresgid to root", sys(NR_setresgid, 0, 0, 0));
  show("setuid of a bad id", sys(NR_setuid, -1));
  show("setgid of a bad id", sys(NR_setgid, -1));
  ids("after the bad ids once more");

  struct { u64 cur, max; } r;
  show("getrlimit of the core file", sys(NR_getrlimit, 4, &r));
  show("setrlimit of the same", sys(NR_setrlimit, 4, &r));
  show("setrlimit of a resource that is not there", sys(NR_setrlimit, 16, &r));
  show("setrlimit into a bad address", sys(NR_setrlimit, 4, 8));
  struct { u64 cur, max; } bad = { 10, 5 };
  show("setrlimit of a soft limit above the hard", sys(NR_setrlimit, 4, &bad));
  show("getrlimit of the descriptors", sys(NR_getrlimit, 7, &r));
  show("setrlimit of the descriptors as they are", sys(NR_setrlimit, 7, &r));
  show("setrlimit of a bad resource and a bad address", sys(NR_setrlimit, 16, 8));
  show("getrlimit of a bad resource", sys(NR_getrlimit, 16, &r));
  show("getrlimit into a bad address", sys(NR_getrlimit, 4, 8));
  show("getrlimit of a bad resource into a bad address", sys(NR_getrlimit, 16, 8));
  show("prlimit64 of a bad resource and a bad new address", sys(NR_prlimit64, 0, 16, 8, 0));
  show("prlimit64 of a bad resource and a bad old address", sys(NR_prlimit64, 0, 16, 0, 8));
  show("prlimit64 of a bad old address", sys(NR_prlimit64, 0, 4, 0, 8));
  show("setgroups of a negative size, as root", sys(NR_setgroups, -1, 0));
  show("setgroups of duplicates", ({ u32 g[3] = { 5, 3, 5 }; sys(NR_setgroups, 3, g); }));
  groups("groups after duplicates");
  // The id that stands for no change names no group, and the list stays as it was.
  show("setgroups with the id of no group", ({ u32 g[3] = { 7, NONE, 9 }; sys(NR_setgroups, 3, g); }));
  groups("groups after the id of no group");
  show("setgroups of the most, from a bad address", sys(NR_setgroups, 65536, 0));
  // Each id is checked as it is read: the last word of a page, with no memory behind it.
  char *page = (char *)sys(NR_mmap, 0, 8192, 3, 0x22, -1, 0);
  sys(NR_munmap, page + 4096, 4096);
  u32 *last = (u32 *)(page + 4096) - 1;
  *last = NONE;
  show("setgroups with the id of no group before a bad address", sys(NR_setgroups, 2, last));
  *last = 5;
  show("setgroups that runs into a bad address", sys(NR_setgroups, 2, last));
  groups("groups after the bad address part way");
  sys(NR_setgroups, 0, 0);

  // The limits of a new process, which the kernel gives by itself.
  static const int shown[] = { 0, 1, 2, 3, 4, 5, 8, 9, 10, 12, 13, 14, 15 };
  for (unsigned i = 0; i < sizeof shown / sizeof shown[0]; i++) {
    sys(NR_getrlimit, shown[i], &r);
    say("limit "), num(shown[i]), say(" soft ");
    if (r.cur == ~0ul) say("infinity"); else num((long)r.cur);
    say(" hard ");
    if (r.max == ~0ul) say("infinity"); else num((long)r.max);
    end();
  }

  // Setting a limit, as a process that may raise a hard limit.
  // (The layer enforces no limit on the cpu time: a limit below infinity stops the run by name, so the kernel's answers to it are not recorded here.)
  struct { u64 cur, max; } l = { ~0ul, ~0ul };
  show("setrlimit of the cpu time to infinity", sys(NR_setrlimit, RLIMIT_CPU, &l));
  l = (typeof(l)){ 7, 5 };
  show("setrlimit of a soft limit above the hard limit of the stack", sys(NR_setrlimit, RLIMIT_STACK, &l));
  l = (typeof(l)){ 4096, ~0ul };
  show("setrlimit of the stack", sys(NR_setrlimit, RLIMIT_STACK, &l));
  sys(NR_getrlimit, RLIMIT_STACK, &r);
  say("stack now "), num((long)r.cur), say(" "), r.max == ~0ul ? say("infinity") : say("finite"), end();
  l = (typeof(l)){ 8 << 20, ~0ul };
  sys(NR_setrlimit, RLIMIT_STACK, &l);
  l = (typeof(l)){ 1024, 1048577 };
  show("setrlimit of a hard limit of the descriptors above the table of a process", sys(NR_setrlimit, RLIMIT_NOFILE, &l));
  l = (typeof(l)){ 1024, 1048576 };
  show("setrlimit of a hard limit of the descriptors at the table", sys(NR_setrlimit, RLIMIT_NOFILE, &l));
  sys(NR_getrlimit, RLIMIT_NOFILE, &r);
  say("descriptors now "), num((long)r.cur), say(" "), num((long)r.max), end();
  l = (typeof(l)){ 1024, 1024 };
  sys(NR_setrlimit, RLIMIT_NOFILE, &l);
  struct { u64 cur, max; } old, now;
  l = (typeof(l)){ 4096, 1 << 30 };
  show("prlimit64 that sets and reads", ({ struct { u64 cur, max; } n = { 2000, 3000 }; sys(NR_prlimit64, 0, RLIMIT_CORE, &n, &old); }));
  sys(NR_prlimit64, 0, RLIMIT_CORE, 0, &now);
  say("core was "), num((long)old.cur), say(" is "), num((long)now.cur), say(" "), num((long)now.max), end();
  show("prlimit64 of nothing", sys(NR_prlimit64, 0, RLIMIT_CORE, 0, 0));
  show("prlimit64 of a bad new limit", sys(NR_prlimit64, 0, RLIMIT_CORE, 8, 0));
  show("prlimit64 of a bad resource that sets", ({ struct { u64 cur, max; } n = { 1, 1 }; sys(NR_prlimit64, 0, 16, &n, 0); }));

  // What a child gets of it all: the limits, groups, priority and every id, and what execve does to the saved id.
  long pid = fork();
  if (pid == 0) {
    sys(NR_setpriority, PRIO_PROCESS, 0, 7);
    sys(NR_setgroups, 2, ({ static u32 g[2] = { 9, 8 }; g; }));
    sys(NR_setresuid, 21, 22, 23);
    sys(NR_setresgid, 31, 32, 33);
    sys(NR_setfsuid, 24);
    long child = fork();
    if (child == 0) {
      ids("in the child");
      groups("groups in the child");
      nice("priority in the child");
      sys(NR_getrlimit, RLIMIT_CORE, &r);
      say("core in the child "), num((long)r.cur), end();
      show("setfsuid in the child tells the id", sys(NR_setfsuid, NONE));
      show("setfsuid -1 after that", sys(NR_setfsuid, NONE));
      char *args[] = { "/bin/identity", "exec", 0 };
      char *none[] = { 0 };
      sys(NR_execve, "/bin/identity", args, none);
      quit(99);
    }
    int ended = -1;
    sys(NR_wait4, child, &ended, 0, 0);
    show_hex("the child ended with", (u64)ended);
    quit(0);
  }
  int status = -1;
  sys(NR_wait4, pid, &status, 0, 0);
  show_hex("the process that made the child ended with", (u64)status);
  l = (typeof(l)){ 0, ~0ul };
  sys(NR_setrlimit, RLIMIT_CORE, &l);

  // The limits that act. Each runs in a child that keeps them to itself.
  pid = fork();
  if (pid == 0) {
    l = (typeof(l)){ 8, 1024 };
    show("setrlimit of the descriptors to 8", sys(NR_setrlimit, RLIMIT_NOFILE, &l));
    int opened = 0;
    long last = 0;
    for (int i = 0; i < 20; i++) {
      last = sys(NR_dup, 1);
      if (last < 0) break;
      opened++;
    }
    show("dup until the limit", last);
    show("descriptors that dup gave", opened);
    show("dup3 to a descriptor at the limit", sys(NR_dup3, 1, 8, 0));
    show("dup3 to the last descriptor", sys(NR_dup3, 1, 7, 0));
    show("fcntl F_DUPFD from the limit", sys(NR_fcntl, 1, F_DUPFD, 8));
    show("open at the limit", sys(NR_openat, AT_FDCWD, "/", O_DIRECTORY, 0));
    show("close one", sys(NR_close, wake[1]));
    show("open after a close", sys(NR_openat, AT_FDCWD, "/", O_DIRECTORY, 0));
    l = (typeof(l)){ 0, 1024 };
    show("setrlimit of the descriptors to none", sys(NR_setrlimit, RLIMIT_NOFILE, &l));
    show("open without a descriptor to give", sys(NR_openat, AT_FDCWD, "/", O_DIRECTORY, 0));
    quit(0);
  }
  sys(NR_wait4, pid, &status, 0, 0);
  pid = fork();
  if (pid == 0) {
    l = (typeof(l)){ 64 << 20, 64 << 20 };
    show("setrlimit of the address space", sys(NR_setrlimit, RLIMIT_AS, &l));
    long big = sys(NR_mmap, 0, 128 << 20, 3, 0x22, -1, 0);
    show("mmap above the limit", big > -4096 && big < 0 ? big : 0);
    long small = sys(NR_mmap, 0, 1 << 20, 3, 0x22, -1, 0);
    yes("mmap below the limit", small > 0 || small < -4096);
    long from = sys(NR_brk, 0);
    yes("brk above the limit", sys(NR_brk, from + (128 << 20)) == from);
    yes("brk below the limit", sys(NR_brk, from + 4096) == from + 4096);
    long grown = sys(NR_mremap, small, 1 << 20, 128 << 20, 1);
    show("mremap above the limit", grown > -4096 && grown < 0 ? grown : 0);
    l = (typeof(l)){ 1 << 30, 1 << 30 };
    show("setrlimit of the address space up", sys(NR_setrlimit, RLIMIT_AS, &l));
    quit(0);
  }
  sys(NR_wait4, pid, &status, 0, 0);
  pid = fork();
  if (pid == 0) {
    l = (typeof(l)){ 25, 25 };
    show("setrlimit of the nice limit", sys(NR_setrlimit, RLIMIT_NICE, &l));
    sys(NR_setresuid, 1000, 1000, 1000);
    show("setpriority -5 within the nice limit", sys(NR_setpriority, PRIO_PROCESS, 0, -5));
    nice("getpriority after -5");
    show("setpriority -6 beyond the nice limit", sys(NR_setpriority, PRIO_PROCESS, 0, -6));
    quit(0);
  }
  sys(NR_wait4, pid, &status, 0, 0);
}

// What they do once the process is nobody and has no privilege to keep.
static void as_nobody(void) {
  sys(NR_setgroups, 0, 0);
  show("setresgid to 1000", sys(NR_setresgid, 1000, 1000, 1000));
  show("setuid of root sets the three", sys(NR_setuid, 1000));
  ids("as nobody");

  show("setuid to root", sys(NR_setuid, 0));
  show("setresuid to root", sys(NR_setresuid, 0, 0, 0));
  show("setuid to the same", sys(NR_setuid, 1000));
  show("setgid to root", sys(NR_setgid, 0));
  show("setgid to the same", sys(NR_setgid, 1000));
  show("setreuid to another real", sys(NR_setreuid, 2000, NONE));
  show("setreuid to another effective", sys(NR_setreuid, NONE, 2000));
  show("setreuid to the same", sys(NR_setreuid, 1000, 1000));
  show("setregid to another real", sys(NR_setregid, 2000, NONE));
  show("setregid to another effective", sys(NR_setregid, NONE, 2000));
  show("setregid to the same", sys(NR_setregid, 1000, 1000));
  show("setresuid to another", sys(NR_setresuid, 2000, NONE, NONE));
  show("setresuid of the same", sys(NR_setresuid, 1000, NONE, 1000));
  show("setresgid to another", sys(NR_setresgid, NONE, NONE, 2000));
  show("setresgid of the same", sys(NR_setresgid, 1000, NONE, NONE));
  show("setgroups of none", sys(NR_setgroups, 0, 0));
  show("setgroups of one", ({ u32 g[1] = { 1000 }; sys(NR_setgroups, 1, g); }));
  groups("groups after one");
  show("setfsuid to another", sys(NR_setfsuid, 2000));
  show("setfsuid to the effective", sys(NR_setfsuid, 1000));
  show("setfsuid -1 tells the id", sys(NR_setfsuid, NONE));
  show("setfsgid to another", sys(NR_setfsgid, 2000));
  show("setfsgid to the effective", sys(NR_setfsgid, 1000));
  ids("after the refusals");

  show("setpriority up", sys(NR_setpriority, PRIO_PROCESS, 0, 10));
  nice("getpriority after 10");
  show("setpriority down", sys(NR_setpriority, PRIO_PROCESS, 0, 5));
  show("setpriority to the same", sys(NR_setpriority, PRIO_PROCESS, 0, 10));
  show("setpriority above 19", sys(NR_setpriority, PRIO_PROCESS, 0, 50));
  nice("getpriority after 50");
  show("setpriority of the user", sys(NR_setpriority, PRIO_USER, 0, 19));

  struct { u64 cur, max; } r;
  sys(NR_getrlimit, 7, &r);
  show("setrlimit of the descriptors as they are", sys(NR_setrlimit, 7, &r));
  struct { u64 cur, max; } above = { r.cur, r.max + 1 };
  show("setrlimit of a hard limit above", sys(NR_setrlimit, 7, &above));
  struct { u64 cur, max; } lower = { 10, 20 };
  show("setrlimit of a lower hard limit", sys(NR_setrlimit, 4, &lower));
  show("setrlimit that raises the soft limit to the hard", ({ lower.cur = 20; sys(NR_setrlimit, 4, &lower); }));
  show("setrlimit that raises the hard limit again", ({ lower.max = 21; sys(NR_setrlimit, 4, &lower); }));
  show("setgroups of a negative size without the privilege", sys(NR_setgroups, -1, 0));
  show("setgroups of too many without the privilege", sys(NR_setgroups, 65537, 0));
  show("setgroups from a bad address without the privilege", sys(NR_setgroups, 1, 8));
  show("setpriority of a process of another user", sys(NR_setpriority, PRIO_PROCESS, root_child, 10));
  show("getpriority of a process of another user", sys(NR_getpriority, PRIO_PROCESS, root_child) > 0 ? 1 : 0);
  show("setpriority of the user of another process", sys(NR_setpriority, PRIO_USER, 0, 12));
  nice("getpriority after the user");
  sys(NR_close, wake[1]);
  sys(NR_wait4, root_child, 0, 0, 0);
  show("setpriority of a process that ended", sys(NR_setpriority, PRIO_PROCESS, root_child, 10));
}

// The permission check of the file calls for a process that gave up its privilege: the class of the file (owner, group with the supplementary groups,
// other), the search permission of every directory on the way, the write permission of the directory that gains or loses a name, the sticky bit,
// the owner of a file for chmod and utimensat with a time, and the real ids for access. Root passes all of it, which every program above shows.
enum { NR_truncate = 45, NR_fchmod = 52, NR_fchown = 55, NR_linkat = 37, NR_ftruncate = 46, AT_EACCESS = 0x200, R_OK = 4, W_OK = 2, X_OK = 1,
  O_PATH_ = 010000000 };
static void stat_path(const char *what, const char *path, long flags) {
  struct stat s;
  long r = sys(NR_newfstatat, AT_FDCWD, path, &s, flags);
  label(what);
  if (r < 0) result(r); else say("mode "), oct(s.mode);
  end();
}
static void make_file(const char *path, long mode, u32 uid, u32 gid) {
  sys(NR_close, sys(NR_openat, AT_FDCWD, path, O_CREAT | O_WRONLY, 0666));
  sys(NR_fchmodat, AT_FDCWD, path, mode);
  sys(NR_fchownat, AT_FDCWD, path, uid, gid, 0);
}
static void make_dir(const char *path, long mode, u32 uid, u32 gid) {
  sys(NR_mkdirat, AT_FDCWD, path, 0777);
  sys(NR_fchmodat, AT_FDCWD, path, mode);
  sys(NR_fchownat, AT_FDCWD, path, uid, gid, 0);
}
static void permissions(void) {
  make_dir("/work/p", 0777, 0, 0);
  make_file("/work/p/priv", 0600, 0, 0);
  make_file("/work/p/ro", 0644, 0, 0);
  make_file("/work/p/mine", 0600, 1000, 1000);
  make_file("/work/p/grp", 0640, 0, 1000);
  make_file("/work/p/exec", 0755, 0, 0);
  make_file("/work/p/gone", 0644, 0, 0);
  make_dir("/work/p/dirw", 0755, 0, 0);
  make_file("/work/p/dirw/f", 0644, 0, 0);
  make_dir("/work/p/closed", 0700, 0, 0);
  make_file("/work/p/closed/f", 0666, 0, 0);
  make_dir("/work/p/dirx", 0711, 0, 0);
  make_file("/work/p/dirx/f", 0644, 0, 0);
  make_dir("/work/p/own", 0500, 1000, 1000);
  make_dir("/work/p/sticky", 01777, 0, 0);
  make_file("/work/p/sticky/rootfile", 0666, 0, 0);
  make_file("/work/p/sticky/mine", 0644, 1000, 1000);
  sys(NR_symlinkat, "priv", AT_FDCWD, "/work/p/link");
  make_dir("/work/p/closed/sub", 0755, 0, 0);
  make_file("/work/p/closed/sub/f", 0644, 0, 0);
  long below = sys(NR_openat, AT_FDCWD, "/work/p/closed/sub", 0, 0);   // opened while the way to it is still open to the process
  sys(NR_setgroups, 0, 0);
  sys(NR_setresgid, 1000, 1000, 1000);
  sys(NR_setresuid, 1000, 1000, 0);
  opened("a file of root read by another user", "/work/p/priv", 0);
  opened("a file of root read, mode 0644", "/work/p/ro", 0);
  opened("a file of root written, mode 0644", "/work/p/ro", O_WRONLY);
  opened("a file of root truncated, mode 0644", "/work/p/ro", O_TRUNC);
  opened("an own file read and written", "/work/p/mine", O_RDWR);
  opened("a file of the group read", "/work/p/grp", 0);
  opened("a file of the group written", "/work/p/grp", O_WRONLY);
  opened("a file in a directory without room to search", "/work/p/closed/f", 0);
  opened("a file in a directory with search only", "/work/p/dirx/f", 0);
  opened("a directory with search only", "/work/p/dirx", 0);
  opened("a directory read", "/work/p/dirw", 0);
  opened("a directory written", "/work/p/dirw", O_WRONLY);
  opened("a file of root by a link", "/work/p/link", 0);
  opened("a file created where the directory is not open to the user", "/work/p/dirw/new", O_CREAT | O_WRONLY);
  opened("a file created where it is", "/work/p/new", O_CREAT | O_WRONLY);
  opened("a file created in a directory of the user without write", "/work/p/own/new", O_CREAT | O_WRONLY);
  opened("a file only named by O_PATH", "/work/p/priv", O_PATH_);
  opened("a file of root in a closed directory by O_PATH", "/work/p/closed/f", O_PATH_);
  show("unlink in a directory that is not open to the user", sys(NR_unlinkat, AT_FDCWD, "/work/p/dirw/f", 0));
  show("unlink in a directory without search", sys(NR_unlinkat, AT_FDCWD, "/work/p/closed/f", 0));
  show("unlink a file of root in a directory open to all", sys(NR_unlinkat, AT_FDCWD, "/work/p/gone", 0));
  show("unlink a file of root in a sticky directory", sys(NR_unlinkat, AT_FDCWD, "/work/p/sticky/rootfile", 0));
  show("unlink an own file in a sticky directory", sys(NR_unlinkat, AT_FDCWD, "/work/p/sticky/mine", 0));
  show("mkdir in a directory that is not open to the user", sys(NR_mkdirat, AT_FDCWD, "/work/p/dirw/d", 0755));
  show("mkdir where it is open", sys(NR_mkdirat, AT_FDCWD, "/work/p/d", 0755));
  show("rmdir in a directory that is not open to the user", sys(NR_unlinkat, AT_FDCWD, "/work/p/own/none", AT_REMOVEDIR));
  show("rmdir a directory of the user", sys(NR_unlinkat, AT_FDCWD, "/work/p/d", AT_REMOVEDIR));
  show("rename out of a directory that is not open", sys(NR_renameat, AT_FDCWD, "/work/p/dirw/f", AT_FDCWD, "/work/p/f2"));
  show("rename into a directory that is not open", sys(NR_renameat, AT_FDCWD, "/work/p/ro", AT_FDCWD, "/work/p/dirw/ro"));
  show("rename in a directory that is open", sys(NR_renameat, AT_FDCWD, "/work/p/ro", AT_FDCWD, "/work/p/ro2"));
  show("rename a file of root in a sticky directory", sys(NR_renameat, AT_FDCWD, "/work/p/sticky/rootfile", AT_FDCWD, "/work/p/sticky/r2"));
  show("symlink in a directory that is not open", sys(NR_symlinkat, "x", AT_FDCWD, "/work/p/dirw/s"));
  show("link into a directory that is not open", sys(NR_linkat, AT_FDCWD, "/work/p/ro2", AT_FDCWD, "/work/p/dirw/l", 0));
  show("mknod in a directory that is not open", sys(NR_mknodat, AT_FDCWD, "/work/p/dirw/n", 0100644, 0));
  show("chmod a file of root", sys(NR_fchmodat, AT_FDCWD, "/work/p/priv", 0666));
  show("chmod an own file", sys(NR_fchmodat, AT_FDCWD, "/work/p/mine", 04755));
  owner("the mode of the own file", "/work/p/mine");
  show("chmod an own file in a directory without search", sys(NR_fchmodat, AT_FDCWD, "/work/p/closed/f", 0600));
  show("chown a file of root", sys(NR_fchownat, AT_FDCWD, "/work/p/priv", 1000, 1000, 0));
  show("chown an own file to another user", sys(NR_fchownat, AT_FDCWD, "/work/p/mine", 0, -1, 0));
  show("chown an own file to the same user", sys(NR_fchownat, AT_FDCWD, "/work/p/mine", 1000, -1, 0));
  show("chown an own file to its own group", sys(NR_fchownat, AT_FDCWD, "/work/p/mine", -1, 1000, 0));
  show("chown an own file to another group", sys(NR_fchownat, AT_FDCWD, "/work/p/mine", -1, 5, 0));
  show("chown a file of root to nothing", sys(NR_fchownat, AT_FDCWD, "/work/p/priv", -1, -1, 0));
  show("chown an own file to nothing", sys(NR_fchownat, AT_FDCWD, "/work/p/mine", -1, -1, 0));
  long fd = sys(NR_openat, AT_FDCWD, "/work/p/ro2", 0, 0);
  show("fchmod of a file of root", sys(NR_fchmod, fd, 0600));
  show("fchown of a file of root", sys(NR_fchown, fd, 1000, -1));
  sys(NR_close, fd);
  fd = sys(NR_openat, AT_FDCWD, "/work/p/mine", O_RDWR, 0);
  show("fchmod of an own file", sys(NR_fchmod, fd, 0600));
  show("fchown of an own file to another user", sys(NR_fchown, fd, 5, -1));
  show("ftruncate of an own file", sys(NR_ftruncate, fd, 1));
  sys(NR_close, fd);
  show("truncate a file of root", sys(NR_truncate, "/work/p/ro2", 0));
  show("truncate an own file", sys(NR_truncate, "/work/p/mine", 0));
  struct timespec now[2] = { { 0, (1L << 30) - 1 }, { 0, (1L << 30) - 1 } }, set[2] = { { 4000000000L, 0 }, { 4000000001L, 0 } };   // after the files were made, which a time before their birth would move on some systems
  show("times of a file of root to now", sys(NR_utimensat, AT_FDCWD, "/work/p/ro2", now, 0));
  show("times of a file of root to a time", sys(NR_utimensat, AT_FDCWD, "/work/p/ro2", set, 0));
  show("times of an own file to a time", sys(NR_utimensat, AT_FDCWD, "/work/p/mine", set, 0));
  show("times of a file of root to now, readable by the group", sys(NR_utimensat, AT_FDCWD, "/work/p/grp", now, 0));
  struct timespec omit[2] = { { 0, (1L << 30) - 2 }, { 0, (1L << 30) - 2 } };
  show("times of a file of root, both omitted", sys(NR_utimensat, AT_FDCWD, "/work/p/ro2", omit, 0));
  show("access to read a file of root", sys(NR_faccessat, AT_FDCWD, "/work/p/priv", R_OK));
  show("access to read a file of root, mode 0644", sys(NR_faccessat, AT_FDCWD, "/work/p/ro2", R_OK));
  show("access to write a file of root, mode 0644", sys(NR_faccessat, AT_FDCWD, "/work/p/ro2", W_OK));
  show("access to write an own file", sys(NR_faccessat, AT_FDCWD, "/work/p/mine", W_OK));
  show("access to read a file of the group", sys(NR_faccessat, AT_FDCWD, "/work/p/grp", R_OK));
  show("access to write a file of the group", sys(NR_faccessat, AT_FDCWD, "/work/p/grp", W_OK));
  show("access to execute a file without the bit", sys(NR_faccessat, AT_FDCWD, "/work/p/ro2", X_OK));
  show("access to execute a file with the bit", sys(NR_faccessat, AT_FDCWD, "/work/p/exec", X_OK));
  show("access to search a directory", sys(NR_faccessat, AT_FDCWD, "/work/p/dirx", X_OK));
  show("access to read a directory with search only", sys(NR_faccessat, AT_FDCWD, "/work/p/dirx", R_OK));
  show("access to find a file in a closed directory", sys(NR_faccessat, AT_FDCWD, "/work/p/closed/f", 0));
  show("chdir to a closed directory", sys(NR_chdir, "/work/p/closed"));
  show("chdir to a directory with search only", sys(NR_chdir, "/work/p/dirx"));
  sys(NR_chdir, "/");
  stat_path("stat in a closed directory", "/work/p/closed/f", 0);
  stat_path("stat a closed directory", "/work/p/closed", 0);
  stat_path("stat a file of root", "/work/p/priv", 0);
  show("the real id is the user but the effective id is root", sys(NR_setresuid, 1000, 0, 0));
  show("access with the real id", sys(NR_faccessat, AT_FDCWD, "/work/p/priv", R_OK));
  show("access with the effective id", sys(NR_faccessat2, AT_FDCWD, "/work/p/priv", R_OK, AT_EACCESS));
  opened("open as the effective root", "/work/p/priv", 0);
  show("the file-system user is the user", sys(NR_setfsuid, 1000));
  opened("open as the user by the file-system id", "/work/p/priv", 0);
  show("access with the effective id and a file-system id of the user", sys(NR_faccessat2, AT_FDCWD, "/work/p/priv", R_OK, AT_EACCESS));
  // A relative name starts at the directory and checks only what it walks from there, not the directories above it.
  opened("a file below a closed directory, by its whole path", "/work/p/closed/sub/f", 0);
  show("fchdir below a closed directory", sys(NR_fchdir, below));
  opened("a file below a closed directory, from the working directory", "f", 0);
  long at = sys(NR_openat, below, "f", 0, 0);
  label("a file below a closed directory, by openat");
  if (at < 0) result(at); else say("opened");
  end();
  show("a file in a closed directory, from the directory below it", sys(NR_faccessat, below, "../f", R_OK));
}

// The permission checks of the path walk and of execve, for a process that gave up its privilege: what a symbolic link and ".." lead through is searched
// as well as the names of the path, a name made through a dangling link is made in the directory the link leads to, the execute permission is the one of
// the class of the caller (and for root any execute bit), and the calls that take no name or an empty one.
enum { NR_removexattr = 14, NR_lremovexattr = 15, NR_fremovexattr = 16 };
static void paths(void) {
  make_dir("/work/q", 0777, 0, 0);
  make_dir("/work/q/open", 0755, 0, 0);
  make_dir("/work/q/open/closed", 0700, 0, 0);
  make_file("/work/q/open/x", 0644, 0, 0);
  make_file("/work/q/open/closed/f", 0644, 0, 0);
  make_dir("/work/q/secret", 0700, 0, 0);
  make_file("/work/q/secret/f", 0644, 0, 0);
  make_dir("/work/q/ro", 0555, 0, 0);
  sys(NR_symlinkat, "/work/q/secret/f", AT_FDCWD, "/work/q/l");
  sys(NR_symlinkat, "/work/q/secret", AT_FDCWD, "/work/q/sl");
  sys(NR_symlinkat, "/work/q/ro/new", AT_FDCWD, "/work/q/dl");
  make_file("/work/q/ox", 0601, 0, 0);   // the execute bit of the others only, and readable by its owner for a host that keeps the modes itself
  make_file("/work/q/none", 0600, 0, 0);
  make_file("/work/q/u700", 0700, 0, 0);
  make_file("/work/q/u755", 0755, 0, 0);
  make_file("/work/q/g010", 0610, 0, 1000);
  make_file("/work/q/mine", 0600, 1000, 1000);
  make_file("/work/q/root644", 0644, 0, 0);
  make_dir("/work/q/sticky", 01777, 0, 0);
  long closed = sys(NR_openat, AT_FDCWD, "/work/q/secret", O_PATH, 0);
  char *args[] = { "/work/q/ox", 0 };
  char *none[] = { 0 };
  show("root runs a file with only the execute bit of the others (and not the owner's)", sys(NR_execve, "/work/q/ox", args, none));
  show("root runs a file with no execute bit", sys(NR_execve, "/work/q/none", args, none));
  sys(NR_setgroups, 0, 0);
  sys(NR_setresgid, 1000, 1000, 1000);
  sys(NR_setresuid, 1000, 1000, 1000);
  opened("a file of root through a link into a closed directory", "/work/q/l", 0);
  opened("a file of root through a link to a closed directory", "/work/q/sl/f", 0);
  opened("a file by a path that goes through a closed directory and leaves it", "/work/q/open/closed/../x", 0);
  opened("a file made through a dangling link into a directory that is not open", "/work/q/dl", O_CREAT | O_WRONLY);
  stat_path("stat through a link into a closed directory", "/work/q/l", 0);
  stat_path("stat of the link", "/work/q/l", AT_SYMLINK_NOFOLLOW);
  show("access through a link into a closed directory", sys(NR_faccessat, AT_FDCWD, "/work/q/l", 0));
  show("chdir through a link to a closed directory", sys(NR_chdir, "/work/q/sl"));
  show("fchdir to a closed directory opened by O_PATH", sys(NR_fchdir, closed));
  show("execve of a file of root, mode 0700", sys(NR_execve, "/work/q/u700", args, none));
  show("execve of a file of root, mode 0755", sys(NR_execve, "/work/q/u755", args, none));
  show("execve of a file of the group of the user, mode 0610", sys(NR_execve, "/work/q/g010", args, none));
  show("execve of a file with only the execute bit of the others (and not the owner's)", sys(NR_execve, "/work/q/ox", args, none));
  show("mkdir of a name that is not there, with a dot after it", sys(NR_mkdirat, AT_FDCWD, "/work/q/new/.", 0755));
  show("mkdir of a directory, with a dot after it", sys(NR_mkdirat, AT_FDCWD, "/work/q/open/.", 0755));
  show("mkdir of a directory, with dot dot after it", sys(NR_mkdirat, AT_FDCWD, "/work/q/open/..", 0755));
  show("mkdir of a file, with a dot after it", sys(NR_mkdirat, AT_FDCWD, "/work/q/open/x/.", 0755));
  show("symlink of a file, with a dot after it", sys(NR_symlinkat, "t", AT_FDCWD, "/work/q/open/x/."));
  sys(NR_chdir, "/work/q/open");
  stat_path("stat of the working directory by an empty path", "", AT_EMPTY_PATH);
  show("chown of the working directory by an empty path", sys(NR_fchownat, AT_FDCWD, "", 5, -1, AT_EMPTY_PATH));
  sys(NR_chdir, "/");
  show("removexattr of a user attribute of an own file", sys(NR_removexattr, "/work/q/mine", "user.x"));
  show("removexattr of a user attribute of a file of root, mode 0644", sys(NR_removexattr, "/work/q/root644", "user.x"));
  show("removexattr of a user attribute of a file in a closed directory", sys(NR_removexattr, "/work/q/open/closed/f", "user.x"));
  show("removexattr of a trusted attribute of an own file", sys(NR_removexattr, "/work/q/mine", "trusted.x"));
  show("removexattr of a security attribute of an own file", sys(NR_removexattr, "/work/q/mine", "security.x"));
  show("removexattr of a user attribute of the sticky directory of root", sys(NR_removexattr, "/work/q/sticky", "user.x"));
  show("removexattr of a user attribute of a link", sys(NR_lremovexattr, "/work/q/l", "user.x"));
  long fd = sys(NR_openat, AT_FDCWD, "/work/q/root644", 0, 0);
  show("fremovexattr of a user attribute of a file of root, read only", sys(NR_fremovexattr, fd, "user.x"));
  sys(NR_close, fd);
  fd = sys(NR_openat, AT_FDCWD, "/work/q/mine", 0, 0);
  show("fremovexattr of a user attribute of an own file, read only", sys(NR_fremovexattr, fd, "user.x"));
  sys(NR_close, fd);
}

// What a program that execve started from the first sees.
static int exec_child(void) {
  ids("after execve");
  groups("groups after execve");
  nice("priority after execve");
  show("setfsuid -1 after execve", sys(NR_setfsuid, NONE));
  show("setfsgid -1 after execve", sys(NR_setfsgid, NONE));
  return 0;
}

int main(int argc, char **argv, char **envp) {
  (void)envp;
  if (argc > 1) return exec_child();
  creation();
  as_root();
  long pid = fork();
  if (pid == 0) {
    permissions();
    quit(0);
  }
  sys(NR_wait4, pid, 0, 0, 0);
  pid = fork();
  if (pid == 0) {
    paths();
    quit(0);
  }
  sys(NR_wait4, pid, 0, 0, 0);
  as_nobody();
  return 0;
}
