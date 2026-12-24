// Working directories and directory descriptors through renames and removals: what they reach is the directory, whatever has its old name.
#include "sys.h"

static long open(const char *path, long flags) { return sys(NR_openat, AT_FDCWD, path, flags, 0644); }
static long dir(const char *path) { return open(path, O_DIRECTORY); }
static void make(const char *path) { sys(NR_mkdirat, AT_FDCWD, path, 0755); }
static void move(const char *from, const char *to) { show(to, sys(NR_renameat, AT_FDCWD, from, AT_FDCWD, to)); }
static void drop(const char *path) { show(path, sys(NR_unlinkat, AT_FDCWD, path, AT_REMOVEDIR)); }
static void put_at(long fd, const char *name, const char *data) {
  long f = sys(NR_openat, fd, name, O_CREAT | O_WRONLY | O_TRUNC, 0644);
  sys(NR_write, f, data, len(data));
  sys(NR_close, f);
}
static void put(const char *path, const char *data) { put_at(AT_FDCWD, path, data); }
static void read_at(const char *what, long fd, const char *name) {
  char buf[64];
  long f = sys(NR_openat, fd, name, 0, 0);
  show_text(what, buf, f < 0 ? f : sys(NR_read, f, buf, sizeof buf));
  if (f >= 0) sys(NR_close, f);
}
static void cwd(const char *what) {
  char buf[128];
  long n = sys(NR_getcwd, buf, sizeof buf);
  show_text(what, buf, n < 0 ? n : n - 1);
}
static long stat_at(long fd, const char *name, struct stat *s) { return sys(NR_newfstatat, fd, name, s, 0); }
// The inode number that a listing gives a name.
static u64 listed(long fd, const char *name) {
  static char buf[4096];
  sys(NR_lseek, fd, 0, 0);
  long n;
  while ((n = sys(NR_getdents64, fd, buf, sizeof buf)) > 0) {
    for (long at = 0; at < n; at += *(u16 *)(buf + at + 16)) {
      if (same(buf + at + 19, name)) return *(u64 *)(buf + at);
    }
  }
  return 0;
}
static u64 number(const char *path) {
  struct stat s;
  return stat_at(AT_FDCWD, path, &s) < 0 ? 1 : s.ino;
}

static void renamed_cwd(void) {
  say("-- a renamed working directory");
  end();
  make("/work/c");
  put("/work/c/f", "of c");
  sys(NR_chdir, "/work/c");
  move("/work/c", "/work/c2");
  cwd("getcwd");
  read_at("f", AT_FDCWD, "f");
  make("/work/c");
  put("/work/c/f", "of the new c");
  read_at("f beside a new directory of the old name", AT_FDCWD, "f");
  cwd("getcwd");
  make("/work/p");
  make("/work/p/q");
  put("/work/p/q/f", "of q");
  sys(NR_chdir, "/work/p/q");
  move("/work/p", "/work/p2");
  cwd("getcwd below a renamed parent");
  read_at("f", AT_FDCWD, "f");
  read_at("../q/f", AT_FDCWD, "../q/f");
  sys(NR_chdir, "/");
}

static void renamed_descriptor(void) {
  say("-- a descriptor of a renamed directory");
  end();
  make("/work/d");
  put("/work/d/f", "of d");
  long fd = dir("/work/d"), path_fd = open("/work/d", 010000000);
  move("/work/d", "/work/moved");
  read_at("openat f", fd, "f");
  struct stat s;
  show("fstatat f", stat_at(fd, "f", &s));
  yes("listing f", listed(fd, "f") != 0);
  make("/work/d");
  put("/work/d/f", "impostor");
  read_at("openat f beside a new directory of the old name", fd, "f");
  put_at(fd, "made", "made");
  read_at("made in moved", AT_FDCWD, "/work/moved/made");
  read_at("made in the new d", AT_FDCWD, "/work/d/made");
  show("unlinkat f", sys(NR_unlinkat, fd, "f", 0));
  read_at("moved/f", AT_FDCWD, "/work/moved/f");
  read_at("d/f", AT_FDCWD, "/work/d/f");
  show("fchdir", sys(NR_fchdir, fd));
  cwd("getcwd");
  show("fchdir to the O_PATH one", sys(NR_fchdir, path_fd));
  cwd("getcwd");
  sys(NR_chdir, "/");

  make("/work/r");
  make("/work/r/s");
  put("/work/r/s/f", "of s");
  long deep = dir("/work/r/s");
  move("/work/r", "/work/r2");
  read_at("openat f below a renamed parent", deep, "f");
  make("/work/other");
  put("/work/other/marker", "of other");
  move("/work/r2/s", "/work/other/s");
  read_at("../marker of the new parent", deep, "../marker");
  yes("the listed .. is the new parent", listed(deep, "..") == number("/work/other"));
  yes("the listed . is the directory", listed(deep, ".") == number("/work/other/s"));
  show("fchdir", sys(NR_fchdir, deep));
  cwd("getcwd");
  sys(NR_chdir, "/");
}

static void opened_through_a_link(void) {
  say("-- a directory opened through a symbolic link");
  end();
  make("/work/real");
  make("/work/real/in");
  put("/work/real/in/f", "of real");
  sys(36 /* symlinkat */, "real", AT_FDCWD, "/work/via");
  long fd = dir("/work/via/in");
  sys(NR_chdir, "/work/via/in");
  move("/work/real", "/work/real2");
  read_at("openat f", fd, "f");
  read_at("f in the working directory", AT_FDCWD, "f");
  cwd("getcwd");
  move("/work/via/in", "/work/nowhere");
  sys(NR_unlinkat, AT_FDCWD, "/work/via", 0);
  sys(36, "real2", AT_FDCWD, "/work/via");
  move("/work/via/in", "/work/real2/in2");
  cwd("getcwd after a rename through a link");
  read_at("openat f", fd, "f");
  sys(NR_chdir, "/");
}

static void replaced(void) {
  say("-- a rename over an open empty directory");
  end();
  make("/work/old");
  make("/work/new");
  put("/work/new/f", "of new");
  long old = dir("/work/old"), new = dir("/work/new");
  move("/work/new", "/work/old");
  read_at("openat f through the moved one", new, "f");
  show("openat through the replaced one", sys(NR_openat, old, "f", 0, 0));
  show("create through the replaced one", sys(NR_openat, old, "x", O_CREAT | O_WRONLY, 0644));
  static char buf[512];
  show("getdents64 of the replaced one", sys(NR_getdents64, old, buf, sizeof buf));
  sys(NR_fchdir, old);
  cwd("getcwd in the replaced one");
  sys(NR_chdir, "/");
}

static void two_names(void) {
  say("-- a rename between two names of one file");
  end();
  put("/work/one", "one");
  sys(37 /* linkat */, AT_FDCWD, "/work/one", AT_FDCWD, "/work/two", 0);
  long fd = open("/work/one", O_RDWR);
  move("/work/one", "/work/two");
  show("set the times of the descriptor", sys(NR_utimensat, fd, 0, 0, 0));
  move("/work/one", "/work/three");
  show("set the times of the descriptor of a renamed file", sys(NR_utimensat, fd, 0, 0, 0));
}

static void removed_cwd(void) {
  say("-- a removed working directory");
  end();
  make("/work/g");
  sys(NR_chdir, "/work/g");
  drop("/work/g");
  cwd("getcwd");
  show("create", sys(NR_openat, AT_FDCWD, "x", O_CREAT | O_WRONLY, 0644));
  show("mkdir", sys(NR_mkdirat, AT_FDCWD, "x", 0755));
  show("symlink", sys(36, "x", AT_FDCWD, "l"));
  struct stat s;
  show("stat of a name", stat_at(AT_FDCWD, "x", &s));
  make("/work/g");
  put("/work/g/x", "of the new g");
  read_at("a file of a new directory of the old name", AT_FDCWD, "x");
  put("/work/beside", "beside");
  read_at("../beside", AT_FDCWD, "../beside");
  show("chdir ..", sys(NR_chdir, ".."));
  cwd("getcwd");
  make("/work/h");
  make("/work/h/i");
  sys(NR_chdir, "/work/h/i");
  drop("/work/h/i");
  move("/work/h", "/work/h2");
  put("/work/h2/beside", "of h2");
  read_at("../beside after the parent was renamed", AT_FDCWD, "../beside");
  sys(NR_chdir, "/");
}

static void removed_descriptor(void) {
  say("-- a descriptor of a removed directory");
  end();
  make("/work/k");
  make("/work/k/l");
  long fd = dir("/work/k/l");
  drop("/work/k/l");
  struct stat s;
  show("fstat", sys(NR_fstat, fd, &s));
  show("fchmod", sys(52 /* fchmod */, fd, 0700));
  static char buf[512];
  show("getdents64", sys(NR_getdents64, fd, buf, sizeof buf));
  show("openat", sys(NR_openat, fd, "x", 0, 0));
  show("create", sys(NR_openat, fd, "x", O_CREAT | O_WRONLY, 0644));
  show("mkdirat", sys(NR_mkdirat, fd, "x", 0755));
  show("fstatat", stat_at(fd, "x", &s));
  make("/work/k/l");
  put("/work/k/l/x", "of the new l");
  read_at("a file of a new directory of the old name", fd, "x");
  put("/work/k/y", "of k");
  read_at("../y", fd, "../y");
  show("fchdir", sys(NR_fchdir, fd));
  cwd("getcwd");
  sys(NR_chdir, "/");
}

int main(int argc, char **argv, char **envp) {
  renamed_cwd();
  renamed_descriptor();
  opened_through_a_link();
  replaced();
  two_names();
  removed_cwd();
  removed_descriptor();
  return 0;
}
