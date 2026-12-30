// The tree of /proc and /sys as a program walks it: the links of a process, its descriptors, the files of the process and of the system, and what the walk
// of a path answers inside them. What depends on the machine or on the run is printed as a relation or as the shape of the text.
#include "sys.h"

enum { NR_sysinfo = 179, NR_sched_yield = 124, NR_memfd_create = 279 };

static long open(const char *path, long flags) { return sys(NR_openat, AT_FDCWD, path, flags, 0); }

// The whole file in buf, NUL terminated; the length, or the negated errno.
static long slurp(const char *path, char *buf, long cap) {
  long fd = open(path, 0);
  if (fd < 0) return fd;
  long n = 0, r = 0;
  while (n < cap - 1 && (r = sys(NR_read, fd, buf + n, cap - 1 - n)) > 0) n += r;
  buf[n] = 0;
  sys(NR_close, fd);
  return r < 0 ? r : n;
}

static char file[65536], other[4096];

static int starts(const char *s, const char *prefix) {
  for (; *prefix; s++, prefix++)
    if (*s != *prefix) return 0;
  return 1;
}
static const char *next_line(const char *l) {
  while (*l && *l != '\n') l++;
  return *l ? l + 1 : l;
}
static long line_len(const char *s) {
  long n = 0;
  while (s[n] && s[n] != '\n') n++;
  return n;
}
// The line that starts with prefix, or 0.
static const char *line_of(const char *f, const char *prefix) {
  for (; *f; f = next_line(f))
    if (starts(f, prefix)) return f;
  return 0;
}
static int holds(const char *f, const char *part) {
  for (; *f; f++)
    if (starts(f, part)) return 1;
  return 0;
}
static int lines(const char *f) {
  int n = 0;
  for (; *f; f = next_line(f)) n++;
  return n;
}
static u64 number(const char *s) {
  u64 n = 0;
  while (*s == ' ' || *s == '\t') s++;
  for (; *s >= '0' && *s <= '9'; s++) n = n * 10 + (u64)(*s - '0');
  return n;
}
static char *put(char *at, const char *s) {
  while (*s) *at++ = *s++;
  *at = 0;
  return at;
}
static char *put_number(char *at, u64 v) {
  char t[24];
  int n = 0;
  do t[n++] = (char)('0' + v % 10);
  while (v /= 10);
  while (n) *at++ = t[--n];
  *at = 0;
  return at;
}
// "/proc/PID" and the rest of the path.
static const char *of(long pid, const char *rest) {
  static char path[128];
  put(put_number(put(path, "/proc/"), (u64)pid), rest);
  return path;
}

static void content(const char *path) {
  long n = slurp(path, file, sizeof file);
  show_text(path, file, n);
}
static void link_of(const char *path) {
  char to[256];
  show_text(path, to, sys(NR_readlinkat, AT_FDCWD, path, to, sizeof to));
}
static void mode_of(const char *path) {
  struct stat s;
  long r = sys(NR_newfstatat, AT_FDCWD, path, &s, AT_SYMLINK_NOFOLLOW);
  if (r < 0) show(path, r);
  else show_oct(path, s.mode);
}

// Whether the listing of the directory at path, read with a buffer of cap bytes, holds name once.
static int lists(const char *path, const char *name, long cap) {
  static u8 buf[4096];
  long fd = open(path, O_DIRECTORY), n, found = 0;
  if (fd < 0) return 0;
  while ((n = sys(NR_getdents64, fd, buf, cap)) > 0)
    for (long at = 0; at < n; at += buf[at + 16] | buf[at + 17] << 8) found += same((char *)buf + at + 19, name);
  sys(NR_close, fd);
  return n == 0 && found == 1;
}

static void links(long pid) {
  char to[256], expected[64];
  long n = sys(NR_readlinkat, AT_FDCWD, "/proc/self", to, sizeof to - 1);
  to[n > 0 ? n : 0] = 0;
  put_number(expected, (u64)pid);
  yes("/proc/self is the pid", same(to, expected));
  n = sys(NR_readlinkat, AT_FDCWD, "/proc/thread-self", to, sizeof to - 1);
  to[n > 0 ? n : 0] = 0;
  put_number(put(put_number(expected, (u64)pid), "/task/"), (u64)pid);
  yes("/proc/thread-self is the thread", same(to, expected));
  link_of("/proc/mounts");
  link_of("/proc/self/exe");
  link_of("/proc/self/cwd");
  link_of("/proc/self/root");
  show("readlink of a file", sys(NR_readlinkat, AT_FDCWD, "/proc/self/status", to, sizeof to));
  long fd = open("/proc/self/exe", 0);
  show_text("the program", to, sys(NR_read, fd, to, 4));
  sys(NR_close, fd);
  show("open exe without following", open("/proc/self/exe", O_NOFOLLOW));
}

static void descriptors(void) {
  int ends[2];
  show("file", open("/file.txt", 0));
  show("pipe", sys(NR_pipe2, ends, 0));
  show("epoll", sys(NR_epoll_create1, 0));
  show("socket", sys(NR_socket, 1, 1, 0));
  char head[8];
  show("read", sys(NR_read, 3, head, 4));
  for (int i = 0; i < 5; i++) {
    const char *const names[] = { "3", "4", "6", "7", "9" };
    yes(names[i], lists("/proc/self/fd", names[i], sizeof other));
  }
  link_of("/proc/self/fd/3");
  char to[64];
  long n = sys(NR_readlinkat, AT_FDCWD, "/proc/self/fd/4", to, sizeof to - 1);
  to[n > 0 ? n : 0] = 0;
  yes("fd 4 is a pipe", starts(to, "pipe:["));
  link_of("/proc/self/fd/6");
  n = sys(NR_readlinkat, AT_FDCWD, "/proc/self/fd/7", to, sizeof to - 1);
  to[n > 0 ? n : 0] = 0;
  yes("fd 7 is a socket", starts(to, "socket:["));
  mode_of("/proc/self/fd/3");
  mode_of("/proc/self/fd/4");
  mode_of("/proc/self/fd/5");
  long again = open("/proc/self/fd/3", 0);
  show_text("the file again, from its start", head, sys(NR_read, again, head, 4));
  sys(NR_close, again);
  long writer = open("/proc/self/fd/5", O_WRONLY);
  yes("the write end opens again", writer >= 0);
  show("   write", sys(NR_write, writer, "piped", 5));
  show_text("   read", head, sys(NR_read, 4, head, sizeof head));
  sys(NR_close, writer);
  struct stat a, b;
  sys(NR_fstat, 3, &a);
  sys(NR_newfstatat, AT_FDCWD, "/proc/self/fd/3", &b, 0);
  yes("stat through the link is the file", a.ino == b.ino && a.size == b.size);
  show("open of no descriptor", open("/proc/self/fd/99", 0));
  show("through a pipe", open("/proc/self/fd/4/x", 0));
  long info = slurp("/proc/self/fdinfo/3", file, sizeof file);
  yes("fdinfo", info > 0);
  const char *l = line_of(file, "pos:");
  show_text("   first", l ? l : "", l ? line_len(l) : -2);
  l = line_of(file, "flags:");
  show_text("   second", l ? l : "", l ? line_len(l) : -2);
  for (int fd = 3; fd <= 7; fd++) sys(NR_close, fd);
  yes("a closed descriptor is gone", !lists("/proc/self/fd", "7", sizeof other));
}

static void process_files(long pid) {
  content("/proc/self/comm");
  content("/proc/self/cmdline");
  content("/proc/self/environ");

  slurp("/proc/self/stat", file, sizeof file);
  yes("stat starts with the pid", number(file) == (u64)pid);
  const char *close = file;
  while (*close && *close != ')') close++;
  yes("stat has the name", holds(file, " (proctree) R "));
  int fields = 2;
  for (const char *c = close + 1; *c && *c != '\n'; c++) fields += *c == ' ';
  show("fields of stat", fields);
  yes("its fourth field is the parent", number(close + 4) == (u64)sys(NR_getppid));

  slurp("/proc/self/statm", file, sizeof file);
  int numbers = 1;
  for (const char *c = file; *c && *c != '\n'; c++) numbers += *c == ' ';
  show("numbers of statm", numbers);

  slurp("/proc/self/status", file, sizeof file);
  const char *const keys[] = { "Name:", "Ngid:", "TracerPid:", "Threads:", "SigBlk:", "SigIgn:", "SigCgt:", "NoNewPrivs:" };
  for (int i = 0; i < 8; i++) {
    const char *l = line_of(file, keys[i]);
    show_text("status", l ? l : "", l ? line_len(l) : -2);
  }

  u64 brk = (u64)sys(NR_brk, 0);
  sys(NR_brk, brk + 8192);
  slurp("/proc/self/maps", file, sizeof file);
  yes("maps names the stack", holds(file, "[stack]\n"));
  yes("maps names the heap", holds(file, "[heap]\n"));
  yes("maps names the program", holds(file, "/bin/proctree\n"));
  int column = 1;
  for (const char *l = file; *l; l = next_line(l)) {
    long n = line_len(l), i = 0;
    while (i < n && l[i] != '/' && l[i] != '[') i++;
    if (i < n && i != 73) column = 0;
  }
  yes("maps names start in column 73", column);

  slurp("/proc/self/limits", file, sizeof file);
  show("lines of limits", lines(file));
  for (const char *l = file; *l; l = next_line(l)) show_text("limit", l, 26);

  slurp("/proc/self/auxv", file, sizeof file);
  const u64 *aux = (const u64 *)file;
  u64 page = 0;
  for (int i = 0; aux[2 * i]; i++)
    if (aux[2 * i] == 6) page = aux[2 * i + 1];
  show("AT_PAGESZ of auxv", (long)page);

  slurp("/proc/self/mounts", file, sizeof file);
  yes("mounts has proc", holds(file, " /proc proc "));
  yes("mounts has sysfs", holds(file, " /sys sysfs "));
  slurp("/proc/self/mountinfo", file, sizeof file);
  yes("mountinfo has proc", holds(file, " /proc ") && holds(file, " - proc "));

  char name[24];
  put_number(name, (u64)pid);
  yes("task lists the thread", lists("/proc/self/task", name, sizeof other));
  yes("a thread has a stat", slurp(of(pid, "/task/"), other, sizeof other) != 0);
}

static void walks(long pid) {
  char name[24], to[64];
  put_number(name, (u64)pid);
  const char *const top[] = { "self", "thread-self", "meminfo", "stat", "cpuinfo", "uptime", "loadavg", "version", "filesystems", "mounts", "sys" };
  for (int i = 0; i < 11; i++) yes(top[i], lists("/proc", top[i], sizeof other));
  yes("/proc lists the process", lists("/proc", name, sizeof other));
  yes("and does so record by record", lists("/proc", name, 48));
  const char *const per[] = { "exe", "cwd", "root", "fd", "fdinfo", "cmdline", "environ", "comm", "stat", "statm", "status", "maps", "limits", "task", "auxv", "cgroup", "mounts", "mountinfo" };
  int all = 1;
  for (int i = 0; i < 18; i++) all &= lists("/proc/self", per[i], sizeof other);
  yes("/proc/self lists its files", all);
  mode_of("/proc");
  mode_of("/proc/self");
  mode_of("/proc/self/fd");
  mode_of("/proc/self/fdinfo");
  mode_of("/proc/self/task");
  mode_of("/proc/self/exe");
  mode_of("/proc/self/status");
  mode_of("/proc/self/environ");
  mode_of("/proc/self/auxv");
  mode_of("/proc/self/comm");
  mode_of("/proc/meminfo");
  mode_of("/proc/sys");
  mode_of("/proc/sys/kernel/hostname");
  mode_of("/sys/devices/system/cpu");
  mode_of("/sys/devices/system/cpu/cpu0");
  mode_of("/sys/devices/system/cpu/online");
  u64 statfs[15];
  show("statfs /proc", sys(NR_statfs, "/proc/self/status", statfs));
  show_hex("   type", statfs[0]);
  show("statfs /sys", sys(NR_statfs, "/sys/devices", statfs));
  show_hex("   type", statfs[0]);
  show("a file as a directory", open("/proc/self/status", O_DIRECTORY));
  show("a name under a file", open("/proc/self/status/x", 0));
  show("a missing name", open("/proc/self/nothing", 0));
  show("a directory for writing", open("/proc/self", O_WRONLY));
  show("read of a directory", sys(NR_read, open("/proc/self/fd", O_DIRECTORY), to, 8));
  show("chdir", sys(NR_chdir, "/proc/self"));
  show_text("   comm from there", to, slurp("comm", to, sizeof to));
  long n = sys(NR_getcwd, to, sizeof to);
  yes("   getcwd names the process", n > 0 && same(to, of(pid, "")));
  long dir = open("..", O_DIRECTORY);
  long fd = sys(NR_openat, dir, "version", 0, 0);
  yes("openat from the parent", fd >= 0);
  show("chdir back", sys(NR_chdir, "/"));
}

static void system_files(void) {
  slurp("/proc/meminfo", file, sizeof file);
  const char *const keys[] = { "MemTotal:", "MemFree:", "MemAvailable:", "Buffers:", "Cached:", "SwapCached:", "Active:", "Inactive:", "SwapTotal:", "SwapFree:", "Shmem:", "Slab:", "SReclaimable:", "CommitLimit:", "Committed_AS:" };
  for (int i = 0; i < 15; i++) {
    const char *l = line_of(file, keys[i]);
    yes(keys[i], l && starts(l + line_len(l) - 3, " kB"));
  }
  u64 total = number(line_of(file, "MemTotal:") + 9), available = number(line_of(file, "MemAvailable:") + 13), unused = number(line_of(file, "MemFree:") + 8);
  yes("MemFree and MemAvailable are within MemTotal", total > 0 && unused <= total && available <= total);

  slurp("/proc/uptime", file, sizeof file);
  u64 info[14];
  struct timespec mono, before, after;
  sys(NR_clock_gettime, 1, &mono);
  sys(NR_clock_gettime, 7, &before);
  sys(NR_sysinfo, info);
  sys(NR_clock_gettime, 7, &after);
  yes("boot time includes monotonic", before.sec > mono.sec || (before.sec == mono.sec && before.nsec >= mono.nsec));
  yes("rounded boot time", info[0] >= (u64)before.sec + !!before.nsec && info[0] <= (u64)after.sec + !!after.nsec);
  yes("uptime is the seconds of sysinfo", number(file) <= info[0] + 1 && info[0] <= number(file) + 2);
  int dots = 0;
  for (const char *c = file; *c; c++) dots += *c == '.';
  yes("two times with fractions", dots == 2);
  slurp("/proc/loadavg", file, sizeof file);
  int slash = 0, spaces = 0;
  for (const char *c = file; *c; c++) slash += *c == '/', spaces += *c == ' ';
  yes("loadavg has its five parts", slash == 1 && spaces == 4);

  struct { char sysname[65], nodename[65], release[65], version[65], machine[65], domain[65]; } u;
  sys(NR_uname, &u);
  slurp("/proc/version", file, sizeof file);
  yes("version starts with Linux version and the release", starts(file, "Linux version ") && starts(file + 14, u.release));
  slurp("/proc/sys/kernel/osrelease", file, sizeof file);
  yes("osrelease is the release of uname", starts(file, u.release) && file[len(u.release)] == '\n');
  slurp("/proc/sys/kernel/hostname", file, sizeof file);
  yes("hostname is the node name of uname", starts(file, u.nodename) && file[len(u.nodename)] == '\n');
  content("/proc/sys/kernel/ostype");
  slurp("/proc/sys/kernel/pid_max", file, sizeof file);
  yes("pid_max", number(file) > 300);
  content("/proc/sys/vm/overcommit_memory");
  content("/proc/sys/vm/max_map_count");
  slurp("/proc/sys/kernel/random/uuid", file, sizeof file);
  yes("uuid is of version 4", len(file) == 37 && file[8] == '-' && file[14] == '4' && file[36] == '\n');
  slurp("/proc/sys/kernel/random/boot_id", file, sizeof file);
  slurp("/proc/sys/kernel/random/boot_id", other, sizeof other);
  yes("boot_id stays", len(file) == 37 && same(file, other));
  slurp("/proc/filesystems", file, sizeof file);
  yes("filesystems has proc and sysfs", holds(file, "nodev\tproc\n") && holds(file, "nodev\tsysfs\n"));

  slurp("/proc/cpuinfo", file, sizeof file);
  int blocks = 0, cpus = 0;
  for (const char *l = file; *l; l = next_line(l)) blocks += starts(l, "processor\t: ");
  char name[24];
  for (int i = 0; i < 1024; i++) {
    put_number(put(name, "cpu"), (u64)i);
    cpus += lists("/sys/devices/system/cpu", name, sizeof other);
  }
  yes("one block of cpuinfo for each cpu of sys", blocks == cpus && cpus > 0);
  yes("Features", holds(file, "\nFeatures\t: fp asimd "));
  yes("CPU architecture", holds(file, "\nCPU architecture: 8\n"));
}

static void child(long pid) {
  int wait[2];
  sys(NR_pipe2, wait, 0);
  long c = fork();
  if (c == 0) {
    char byte;
    sys(NR_close, wait[1]);
    sys(NR_read, wait[0], &byte, 1);
    quit(0);
  }
  char name[24];
  put_number(name, (u64)c);
  yes("/proc lists the child", lists("/proc", name, sizeof other));
  slurp(of(c, "/status"), file, sizeof file);
  const char *l = line_of(file, "PPid:");
  yes("the parent of the child", l && number(l + 5) == (u64)pid);
  long n = slurp(of(c, "/comm"), file, sizeof file);
  show_text("its comm", file, n);
  n = sys(NR_readlinkat, AT_FDCWD, of(c, "/cwd"), file, sizeof file);
  show_text("its cwd", file, n);
  long net = open(of(c, "/net/unix"), 0);
  sys(NR_close, wait[1]);
  sys(NR_wait4, c, 0, 0, 0);
  show("a reaped child", open(of(c, "/status"), 0));
  show("read its open socket table", sys(NR_read, net, file, 3));
  sys(NR_close, net);
}

// A child that has ended and is not waited for: what is left of it.
static void zombie(void) {
  long c = fork();
  if (c == 0) quit(3);
  const char *l = 0;
  while (!l || l[7] != 'Z') {
    sys(NR_sched_yield);
    slurp(of(c, "/status"), file, sizeof file);
    l = line_of(file, "State:");
  }
  l = line_of(file, "Uid:");
  show_text("zombie", l ? l : "", l ? line_len(l) : -2);
  slurp(of(c, "/stat"), file, sizeof file);
  int fields = 1;
  const char *last = file, *threads = file;
  for (const char *p = file; *p && *p != '\n'; p++)
    if (*p == ' ') {
      fields++;
      last = p + 1;
      if (fields == 9) yes("exiting", number(p + 1) & 4);
      if (fields == 20) threads = p + 1;
    }
  show("fields of a zombie", fields);
  show("its threads", (long)number(threads));
  show("its exit code", (long)number(last));
  struct stat st;
  long net = open(of(c, "/net"), O_DIRECTORY);
  show("zombie net directory", net < 0 ? net : 0);
  show("zombie net getdents", sys(NR_getdents64, net, file, sizeof file));
  sys(NR_close, net);
  show("zombie unix stat", sys(NR_newfstatat, AT_FDCWD, of(c, "/net/unix"), &st, 0));
  show("zombie unix open", open(of(c, "/net/unix"), 0));
  sys(NR_wait4, c, 0, 0, 0);
}

static void again(void) {
  char head[16];
  long m = sys(NR_memfd_create, "m", 0);
  sys(NR_write, m, "hello", 5);
  char path[64];
  put_number(put(path, "/proc/self/fd/"), (u64)m);
  long r = open(path, 0), w = open(path, O_WRONLY);
  show_text("memfd to read", head, sys(NR_read, r, head, sizeof head));
  show("   a write to it", sys(NR_write, r, "x", 1));
  show("   a read of the other", sys(NR_read, w, head, 1));
  show("   a write to the other", sys(NR_write, w, "J", 1));
  show_text("   the first one sees", head, sys(NR_pread64, m, head, 5, 0));
  show("   the offset of the first", sys(NR_lseek, m, 0, 1));
  show("   a lock", sys(NR_flock, m, 2 | 4));
  show("   a lock of the other", sys(NR_flock, r, 2 | 4));
  sys(NR_close, m);
  sys(NR_close, r);
  sys(NR_close, w);
}

static void spellings(void) {
  yes("//proc/self/root/file.txt", open("//proc/self/root/file.txt", 0) >= 0);
  yes("/./proc/self/root/file.txt", open("/./proc/self/root/file.txt", 0) >= 0);
  int ends[2];
  sys(NR_pipe2, ends, 0);
  char path[64];
  put_number(put(path, "/proc/self/fd/"), (u64)ends[0]);
  long p = open(path, 010000000);
  show_oct("O_PATH of a pipe", (u64)sys(NR_fcntl, p, 3, 0));
  sys(NR_close, p);
  sys(NR_close, ends[0]);
  sys(NR_close, ends[1]);
  long f = open("/proc/self/status", 0);
  show("times of a file of proc", sys(NR_utimensat, f, 0, 0, 0));
  sys(NR_close, f);
  long n = sys(NR_openat, AT_FDCWD, "/a\nb", O_CREAT | O_RDWR, 0600);
  sys(NR_write, n, "data", 4);
  sys(NR_mmap, 0, 4096, 1, 2, n, 0);
  slurp("/proc/self/maps", file, sizeof file);
  yes("maps escapes a newline", holds(file, "/a\\012b\n"));
  slurp("/proc/self/limits", file, sizeof file);
  const char *l = line_of(file, "Max nice priority");
  show("length of a row without a unit", l ? line_len(l) : -2);
}

int main(int argc, char **argv, char **envp) {
  long pid = sys(NR_getpid);
  links(pid);
  descriptors();
  process_files(pid);
  walks(pid);
  system_files();
  child(pid);
  zombie();
  again();
  spellings();
  const char *names[] = { "kernel/cap_last_cap", "kernel/overflowuid", "kernel/overflowgid", "kernel/randomize_va_space",
    "kernel/shmmax", "kernel/shmall", "kernel/shmmni", "kernel/sem", "kernel/msgmni", "kernel/msgmax", "kernel/msgmnb",
    "user/max_user_namespaces", "vm/mmap_min_addr" };
  for (u64 i = 0; i < sizeof names / sizeof names[0]; ++i) {
    char path[128];
    put(put(path, "/proc/sys/"), names[i]);
    show_text(path, file, slurp(path, file, sizeof file));
  }
  slurp("/proc/sys/fs/file-max", file, sizeof file);
  u64 max = number(file);
  slurp("/proc/sys/fs/file-nr", file, sizeof file);
  char *field = file;
  for (int i = 0; i < 2; i++) {
    while (*field && *field != '\t') field++;
    if (*field) field++;
  }
  yes("open files", number(file) > 0 && max && number(field) == max);
  yes("boot arguments", slurp("/proc/cmdline", file, sizeof file) > 0);
  yes("memory devices", slurp("/proc/devices", file, sizeof file) > 0 && holds(file, "1 mem\n"));
  u64 st[16];
  if (sys(NR_newfstatat, AT_FDCWD, "/proc", st, 0)) return 1;
  show("proc inode", st[1]);
  char fdpath[64];
  put_number(put(fdpath, "/proc/self/fd/"), sys(NR_eventfd2, 0, 0));
  show("truncate event", sys(45, fdpath, 0));
  show("create in proc", open("/proc/missing", O_CREAT));
  show("link in proc", sys(37, AT_FDCWD, "/proc/self/task", AT_FDCWD, "/proc/missing", 0));
  show("mkdir in proc", sys(NR_mkdirat, AT_FDCWD, "/proc/missing", 0700));
  show("link in sys", sys(37, AT_FDCWD, "/a\nb", AT_FDCWD, "/sys/newfile", 0));
  char longname[300];
  char *end = put(longname, "/proc/");
  while (end < longname + sizeof longname - 1) *end++ = 'a';
  *end = 0;
  show("existing proc directory", sys(NR_mkdirat, AT_FDCWD, "/proc/fs/.", 0700));
  show("long name", open(longname, O_CREAT));
  const char *topology[] = { "core_id", "cluster_id", "physical_package_id", "thread_siblings", "core_cpus_list",
    "core_siblings", "package_cpus_list", "cluster_cpus_list" };
  for (int i = 0; i < 8; ++i) {
    char path[128];
    put(put(path, "/sys/devices/system/cpu/cpu0/topology/"), topology[i]);
    show_text(topology[i], file, slurp(path, file, sizeof file));
  }
  show("proc seek", sys(NR_lseek, open("/proc", 0), 0, 2));
  show("sys seek", sys(NR_lseek, open("/sys", 0), 0, 2));
  return 0;
}
