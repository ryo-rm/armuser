// The files a program reads to learn about its own process and the processor: /proc/self/status, /proc/stat and the cpu lists of /sys/devices/system/cpu.
// A kernel prints more fields than the layer knows. The program looks only at the fields the layer answers, and at the shape of every value.
#include "sys.h"

enum { NR_sched_getaffinity = 123 };

static long open(const char *path, long flags) { return sys(NR_openat, AT_FDCWD, path, flags, 0); }

// The whole file in buf, NUL terminated; the length, or the negated errno of the open.
static long slurp(const char *path, char *buf, long cap) {
  long fd = open(path, 0);
  if (fd < 0) return fd;
  long n = 0, r;
  while (n < cap - 1 && (r = sys(NR_read, fd, buf + n, cap - 1 - n)) > 0) n += r;
  buf[n] = 0;
  sys(NR_close, fd);
  return n;
}

static int starts(const char *s, const char *prefix) {
  for (; *prefix; s++, prefix++)
    if (*s != *prefix) return 0;
  return 1;
}

// The text after "KEY:\t" of the line that starts with KEY, up to the end of the line, or 0.
static const char *field(const char *file, const char *key) {
  for (const char *l = file; *l;) {
    if (starts(l, key) && l[len(key)] == ':' && l[len(key) + 1] == '\t') return l + len(key) + 2;
    while (*l && *l != '\n') l++;
    if (*l) l++;
  }
  return 0;
}
static long line_len(const char *s) {
  long n = 0;
  while (s[n] && s[n] != '\n') n++;
  return n;
}
static void show_field(const char *file, const char *key) {
  const char *v = field(file, key);
  show_text(key, v, v ? line_len(v) : -2);
}

// A count in kilobytes, as the kernel lines of memory have it: spaces, digits, " kB".
static int kilobytes(const char *v) {
  if (!v) return 0;
  long i = 0;
  while (v[i] == ' ') i++;
  long digits = 0;
  while (v[i] >= '0' && v[i] <= '9') i++, digits++;
  return digits > 0 && starts(v + i, " kB\n");
}
static u64 number(const char *v) {
  u64 n = 0;
  while (*v == ' ') v++;
  for (; *v >= '0' && *v <= '9'; v++) n = n * 10 + (u64)(*v - '0');
  return n;
}

static void status(void) {
  static char file[8192];
  long n = slurp("/proc/self/status", file, sizeof file);
  show("read /proc/self/status", n > 0 ? 1 : n);
  show_field(file, "Name");
  show_field(file, "Umask");
  show_field(file, "State");
  show_field(file, "TracerPid");
  show_field(file, "Uid");
  show_field(file, "Gid");
  show_field(file, "Threads");
  struct stat st;
  long sfd = open("/proc/self/status", 0);
  show("fstat status", sys(NR_fstat, sfd, &st));
  show_oct("   mode", st.mode);
  show("   size", st.size);
  show("   nlink", st.nlink);
  show("stat by name", sys(NR_newfstatat, AT_FDCWD, "/proc/self/status", &st, 0));
  show_oct("   mode", st.mode);
  sys(NR_close, sfd);
  yes("Tgid is the process id", number(field(file, "Tgid") ?: "") == (u64)sys(NR_getpid));
  yes("Pid is the process id", number(field(file, "Pid") ?: "") == (u64)sys(NR_getpid));
  yes("PPid is the parent", number(field(file, "PPid") ?: "") == (u64)sys(NR_getppid));
  yes("VmSize in kB", kilobytes(field(file, "VmSize")));
  yes("VmRSS in kB", kilobytes(field(file, "VmRSS")));
  yes("VmHWM in kB", kilobytes(field(file, "VmHWM")));
  yes("VmHWM is at least VmRSS", number(field(file, "VmHWM") ?: "") >= number(field(file, "VmRSS") ?: ""));
  yes("VmSize is at least VmRSS", number(field(file, "VmSize") ?: "") >= number(field(file, "VmRSS") ?: ""));
  // The order of the lines the layer prints is the kernel's.
  const char *order[] = { "Name", "Umask", "State", "Tgid", "Pid", "PPid", "TracerPid", "Uid", "Gid", "VmSize", "VmRSS", "Threads" };
  int sorted = 1;
  const char *last = file;
  for (int i = 0; i < 12; i++) {
    const char *at = field(file, order[i]);
    if (!at || at < last) sorted = 0;
    else last = at;
  }
  yes("the fields come in the order of a kernel", sorted);
}

static void cpu_list(const char *path) {
  static char file[256];
  long n = slurp(path, file, sizeof file);
  show_text(path, file, n);
  struct stat s;
  long fd = open(path, 0);
  show("   fstat", sys(NR_fstat, fd, &s));
  show_oct("   mode", s.mode);
  show("   size", s.size);
  show("   nlink", s.nlink);
  show("   write", open(path, 1));
  sys(NR_close, fd);
}

static void stat_file(void) {
  static char file[16384];
  long n = slurp("/proc/stat", file, sizeof file);
  show("read /proc/stat", n > 0 ? 1 : n);
  // The cpu lines: the sum of the processors, then one line for the one processor. Ten counters each.
  int lines = 0, fields_ok = 1;
  for (const char *l = file; *l;) {
    if (starts(l, "cpu")) {
      lines++;
      int numbers = 0;
      const char *c = l + 3;
      while (*c != '\n' && *c) {
        if (*c == ' ' && c[1] >= '0' && c[1] <= '9') numbers++;
        c++;
      }
      if (numbers != 10) fields_ok = 0;
    }
    while (*l && *l != '\n') l++;
    if (*l) l++;
  }
  show("cpu lines", lines);
  yes("ten counters in each", fields_ok);
  yes("the first line is the sum, with two spaces", starts(file, "cpu  "));
  yes("the second is cpu0", starts(file + line_len(file) + 1, "cpu0 "));
  int btime = 0;
  for (const char *l = file; *l; l++)
    if ((l == file || l[-1] == '\n') && starts(l, "btime ")) btime = 1;
  yes("a line btime", btime);
  struct stat s;
  long fd = open("/proc/stat", 0);
  sys(NR_fstat, fd, &s);
  show_oct("mode", s.mode);
  show("size", s.size);
  show("directory", open("/proc/stat", 040000));
  // A kernel opens these for writing (root is not refused) and the write is what fails.
  long w = open("/proc/stat", 1);
  show("open for writing", w >= 0 ? 0 : w);
  if (w >= 0) show("write", sys(NR_write, w, "x", 1));
  long sw = open("/proc/self/status", 1);
  show("write open of status", sw >= 0);
  if (sw >= 0) show("write to status", sys(NR_write, sw, "x", 1));
  show("stat with a slash", sys(NR_newfstatat, AT_FDCWD, "/proc/stat/", &s, 0));
  show("open with a slash", open("/proc/stat/", 0));
  long mapped = sys(NR_mmap, 0, 4096, 1, 2, fd, 0);
  show("map /proc/stat", mapped);
  // A file of sysfs and a file of a process, which are other kinds of file system file than /proc/stat.
  long sysfd = open("/sys/devices/system/cpu/possible", 0);
  show("map a sysfs attribute", sys(NR_mmap, 0, 4096, 1, 2, sysfd, 0));
  sys(NR_close, sysfd);
  long stfd = open("/proc/self/status", 0);
  show("map /proc/self/status", sys(NR_mmap, 0, 4096, 1, 2, stfd, 0));
  sys(NR_close, stfd);
  long again = sys(NR_lseek, fd, 0, 0);
  show("seek to the start", again);
  char head[4];
  show_text("read again", head, sys(NR_read, fd, head, 4));
  show("seek past the end", sys(NR_lseek, fd, 1L << 30, 0));
  show("read there", sys(NR_read, fd, head, 4));
  sys(NR_close, fd);
}

// The links of /proc/self that name the working directory and a descriptor, through renames and removals.
static void link_of(const char *what, const char *path) {
  static char to[256];
  show_text(what, to, sys(NR_readlinkat, AT_FDCWD, path, to, sizeof to));
}
static void names(void) {
  // The descriptor is 9, so that its link is known by name.
  sys(NR_mkdirat, AT_FDCWD, "/work/m", 0755);
  long fd = open("/work/m", O_DIRECTORY);
  sys(NR_dup3, fd, 9, 0);
  sys(NR_close, fd);
  sys(NR_chdir, "/work/m");
  sys(NR_renameat, AT_FDCWD, "/work/m", AT_FDCWD, "/work/m2");
  link_of("cwd of a renamed directory", "/proc/self/cwd");
  link_of("descriptor of a renamed directory", "/proc/self/fd/9");
  sys(NR_unlinkat, AT_FDCWD, "/work/m2", AT_REMOVEDIR);
  link_of("cwd of a removed directory", "/proc/self/cwd");
  link_of("descriptor of a removed directory", "/proc/self/fd/9");
  show("open through the cwd link", open("/proc/self/cwd/x", 0));
  sys(NR_chdir, "/");
  sys(NR_close, 9);
  long f = sys(NR_openat, AT_FDCWD, "/work/kept", O_CREAT | O_WRONLY, 0644);
  sys(NR_dup3, f, 9, 0);
  sys(NR_close, f);
  sys(NR_renameat, AT_FDCWD, "/work/kept", AT_FDCWD, "/work/kept2");
  link_of("descriptor of a renamed file", "/proc/self/fd/9");
  sys(NR_unlinkat, AT_FDCWD, "/work/kept2", 0);
  link_of("descriptor of a removed file", "/proc/self/fd/9");
  sys(NR_close, 9);
  show("rmdir /proc", sys(NR_unlinkat, AT_FDCWD, "/proc", AT_REMOVEDIR));
  show("rename /proc", sys(NR_renameat, AT_FDCWD, "/proc", AT_FDCWD, "/work/proc"));
  show("rename over /sys", sys(NR_renameat, AT_FDCWD, "/work", AT_FDCWD, "/sys"));
}

// A file opened through symbolic links is the file they lead to, under whatever name it has after.
static void through_links(void) {
  sys(NR_mkdirat, AT_FDCWD, "/work/t", 0755);
  sys(NR_close, sys(NR_openat, AT_FDCWD, "/work/t/b", O_CREAT | O_WRONLY, 0644));
  sys(36 /* symlinkat */, "t", AT_FDCWD, "/work/tv");
  long f = open("/work/tv/b", O_RDWR);
  sys(NR_dup3, f, 9, 0);
  sys(NR_close, f);
  sys(NR_renameat, AT_FDCWD, "/work/t", AT_FDCWD, "/work/t2");
  link_of("a file opened through a link, after its directory was renamed", "/proc/self/fd/9");
  show("set its times", sys(NR_utimensat, 9, 0, 0, 0));
  sys(NR_renameat, AT_FDCWD, "/work/t2/b", AT_FDCWD, "/work/t2/c");
  link_of("after it was renamed", "/proc/self/fd/9");
  show("set its times", sys(NR_utimensat, 9, 0, 0, 0));
  sys(36, "c", AT_FDCWD, "/work/t2/last");
  f = open("/work/t2/last", O_RDWR);
  sys(NR_dup3, f, 9, 0);
  sys(NR_close, f);
  sys(NR_renameat, AT_FDCWD, "/work/t2/c", AT_FDCWD, "/work/t2/d");
  link_of("a file opened by a link, after it was renamed", "/proc/self/fd/9");
  f = open("/proc/self/status", 0);
  sys(NR_dup3, f, 9, 0);
  sys(NR_close, f);
  char to[64];
  long n = sys(NR_readlinkat, AT_FDCWD, "/proc/self/fd/9", to, sizeof to);
  yes("a file of /proc is named by its process", n > 6 && to[6] >= '0' && to[6] <= '9');
  sys(NR_close, 9);
  show("rename a missing name over /proc", sys(NR_renameat, AT_FDCWD, "/work/none", AT_FDCWD, "/proc"));
}

int main(int argc, char **argv, char **envp) {
  status();
  stat_file();
  cpu_list("/sys/devices/system/cpu/possible");
  cpu_list("/sys/devices/system/cpu/present");
  cpu_list("/sys/devices/system/cpu/online");
  cpu_list("/sys/devices/system/cpu/kernel_max");
  u64 mask[16] = { 0 };
  show("sched_getaffinity", sys(NR_sched_getaffinity, 0, sizeof mask, mask));
  show_hex("   first word", mask[0]);
  names();
  through_links();
  return 0;
}
