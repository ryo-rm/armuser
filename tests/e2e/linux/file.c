// File system calls: the calls the layer routes to the host table, and the descriptor table it keeps itself.
#include "sys.h"

static long open(const char *path, long flags, long mode) { return sys(NR_openat, AT_FDCWD, path, flags, mode); }
static void show_stat(const char *what, long r, const struct stat *s) {
  label(what);
  if (r < 0) {
    result(r);
  } else {
    say("mode ");
    oct(s->mode);
    say(" uid ");
    num(s->uid);
    say(" gid ");
    num(s->gid);
    // The size and the link count of a directory depend on the file system.
    if ((s->mode & 0170000) != 0040000) {
      say(" size ");
      num(s->size);
      say(" nlink ");
      num(s->nlink);
    }
  }
  end();
}
static void stat_path(const char *what, const char *path, long flags) {
  struct stat s;
  show_stat(what, sys(NR_newfstatat, AT_FDCWD, path, &s, flags), &s);
}

// copy_file_range, which cp makes: from a file to a file, at the positions of the files or at offsets that the call moves instead.
static void copies(void) {
  char buf[64];
  long in = open("/file.txt", 0, 0), out = open("/work/copy", O_CREAT | O_RDWR | O_TRUNC, 0644);
  show("copy 8 bytes", sys(NR_copy_file_range, in, 0, out, 0, 8, 0));
  show("the position of the input", sys(NR_lseek, in, 0, 1));
  show("the position of the output", sys(NR_lseek, out, 0, 1));
  long off_in = 4, off_out = 20;
  show("copy with offsets", sys(NR_copy_file_range, in, &off_in, out, &off_out, 6, 0));
  show("the input offset", off_in);
  show("the output offset", off_out);
  show("the position of the input stays", sys(NR_lseek, in, 0, 1));
  show("the position of the output stays", sys(NR_lseek, out, 0, 1));
  show_text("the output at 20", buf, sys(NR_pread64, out, buf, 6, 20));
  show_text("the gap before it", buf, sys(NR_pread64, out, buf, 4, 8));
  off_in = 1;
  show("copy with an offset for the input only", sys(NR_copy_file_range, in, &off_in, out, 0, 3, 0));
  show("the position of the output", sys(NR_lseek, out, 0, 1));
  show("copy more than is left", sys(NR_copy_file_range, in, 0, out, 0, 100, 0));
  show("copy at the end of the input", sys(NR_copy_file_range, in, 0, out, 0, 100, 0));
  show("copy 0 bytes", sys(NR_copy_file_range, in, 0, out, 0, 0, 0));
  show("copy with flags", sys(NR_copy_file_range, in, 0, out, 0, 1, 1));
  off_in = -1;
  show("copy from a negative offset", sys(NR_copy_file_range, in, &off_in, out, 0, 1, 0));
  off_in = 0;
  off_out = 0x7fffffffffffffff;
  show("copy to the last offset", sys(NR_copy_file_range, in, &off_in, out, &off_out, 4, 0));
  show("copy from a bad offset address", sys(NR_copy_file_range, in, 8, out, 0, 1, 0));
  show("copy to a bad offset address", sys(NR_copy_file_range, in, 0, out, 8, 1, 0));
  show("copy from a closed descriptor", sys(NR_copy_file_range, 99, 0, out, 0, 1, 0));
  show("copy to a closed descriptor", sys(NR_copy_file_range, in, 0, 99, 0, 1, 0));
  show("copy to a read-only descriptor", sys(NR_copy_file_range, in, 0, in, 0, 1, 0));
  // Two names of one file are one file: a copy that overlaps itself is refused, a copy that does not overlap goes on.
  sys(37, AT_FDCWD, "/work/copy", AT_FDCWD, "/work/copy-twin", 0);   // linkat
  long one = open("/work/copy", O_RDWR, 0), two = open("/work/copy-twin", O_RDWR, 0);
  off_in = 0;
  off_out = 2;
  show("copy over a file by two names, overlapping", sys(NR_copy_file_range, one, &off_in, two, &off_out, 4, 0));
  off_out = 4;
  show("copy over a file by two names, not overlapping", sys(NR_copy_file_range, one, &off_in, two, &off_out, 4, 0));
  sys(NR_close, one);
  sys(NR_close, two);
  long wr = open("/work/copy", O_WRONLY, 0), ap = open("/work/copy", O_WRONLY | O_APPEND, 0);
  sys(NR_lseek, in, 0, 0);
  show("copy from a write-only descriptor", sys(NR_copy_file_range, wr, 0, out, 0, 1, 0));
  show("copy to a descriptor that appends", sys(NR_copy_file_range, in, 0, ap, 0, 1, 0));
  int p[2];
  sys(NR_pipe2, p, 0);
  show("copy from a pipe", sys(NR_copy_file_range, p[0], 0, out, 0, 1, 0));
  show("copy to a pipe", sys(NR_copy_file_range, in, 0, p[1], 0, 1, 0));
  long dir = open("/dir", O_DIRECTORY, 0);
  show("copy from a directory", sys(NR_copy_file_range, dir, 0, out, 0, 1, 0));
  long a = 0, b = 2;
  show("copy within a file, over itself", sys(NR_copy_file_range, out, &a, out, &b, 8, 0));
  b = 40;
  show("copy within a file", sys(NR_copy_file_range, out, &a, out, &b, 8, 0));
  show("the input offset", a);
  show("the output offset", b);
  sys(NR_close, p[0]);
  sys(NR_close, p[1]);
  sys(NR_close, dir);
  sys(NR_close, wr);
  sys(NR_close, ap);
  sys(NR_close, in);
  sys(NR_close, out);
}

// Extended attributes: a file of the host has none. Only the reads are recorded, and the answers that come before them.
static void attributes(void) {
  static char list[64];
  show("listxattr, size of the list", sys(NR_listxattr, "/file.txt", 0, 0));
  show("listxattr into a buffer", sys(NR_listxattr, "/file.txt", list, 64));
  show("listxattr of a directory", sys(NR_listxattr, "/dir", list, 64));
  show("listxattr of a link", sys(NR_listxattr, "/link", list, 64));
  show("llistxattr of a link", sys(NR_llistxattr, "/link", list, 64));
  show("listxattr of a missing path", sys(NR_listxattr, "/missing", list, 64));
  show("listxattr below a file", sys(NR_listxattr, "/file.txt/x", list, 64));
  show("listxattr of a bad path", sys(NR_listxattr, 8, list, 64));
  long fd = open("/file.txt", 0, 0);
  show("flistxattr", sys(NR_flistxattr, fd, list, 64));
  sys(NR_close, fd);
  show("flistxattr of a closed descriptor", sys(NR_flistxattr, fd, list, 64));
  show("getxattr of an attribute the file lacks", sys(NR_getxattr, "/file.txt", "user.x", list, 64));
  show("getxattr, size query", sys(NR_getxattr, "/file.txt", "user.x", 0, 0));
  show("getxattr of a name without a namespace", sys(NR_getxattr, "/file.txt", "x", list, 64));
  show("getxattr of an empty name", sys(NR_getxattr, "/file.txt", "", list, 64));
  show("getxattr of a missing path", sys(NR_getxattr, "/missing", "user.x", list, 64));
  show("lgetxattr of a link", sys(NR_lgetxattr, "/link", "user.x", list, 64));
  show("fgetxattr of a closed descriptor", sys(NR_fgetxattr, fd, "user.x", list, 64));
  show("getxattr of a security attribute", sys(NR_getxattr, "/file.txt", "security.selinux", list, 64));
}

// FICLONE, the request cp makes first: a file system without reflinks says so.
static void clones(void) {
  long from = open("/file.txt", 0, 0), to = open("/work/clone", O_CREAT | O_RDWR, 0644);
  show("FICLONE", sys(NR_ioctl, to, 0x40049409, from));
  show("FICLONE from a closed descriptor", sys(NR_ioctl, to, 0x40049409, 99));
  show("FICLONE to a closed descriptor", sys(NR_ioctl, 99, 0x40049409, from));
  sys(NR_close, from);
  sys(NR_close, to);
}

// statx: the fields of struct stat that statx also reports (the struct is 256 bytes: mask, blksize, attributes, nlink, uid, gid, mode, ino, size, blocks, the
// attribute mask, then the timestamps atime, btime, ctime and mtime of 16 bytes each from offset 64).
static void statx_path(const char *what, long dirfd, const char *path, long flags, long mask) {
  static u8 x[256];
  struct stat s;
  long r = sys(NR_statx, dirfd, path, flags, mask, x);
  s.mode = *(u16 *)(x + 28);
  s.nlink = *(u32 *)(x + 16);
  s.uid = *(u32 *)(x + 20);
  s.gid = *(u32 *)(x + 24);
  s.size = *(long *)(x + 40);
  show_stat(what, r, &s);
  if (r >= 0) {
    label("   the basic fields of the mask");
    hex(*(u32 *)x & 0x7ff);
    end();
    show("   blksize", *(u32 *)(x + 4));
  }
}

static void statx_calls(void) {
  enum { BASIC = 0x7ff, SIZE = 0x200, EMPTY = 0x1000, NOFOLLOW = 0x100, SYNC = 0x6000 };
  statx_path("statx /file.txt", AT_FDCWD, "/file.txt", 0, BASIC);
  statx_path("statx /dir", AT_FDCWD, "/dir", 0, BASIC);
  statx_path("statx /link", AT_FDCWD, "/link", 0, BASIC);
  statx_path("statx /link without following", AT_FDCWD, "/link", NOFOLLOW, BASIC);
  statx_path("statx the size only", AT_FDCWD, "/file.txt", 0, SIZE);
  statx_path("statx no fields", AT_FDCWD, "/file.txt", 0, 0);
  statx_path("statx missing", AT_FDCWD, "/missing", 0, BASIC);
  statx_path("statx through a file", AT_FDCWD, "/file.txt/x", 0, BASIC);
  statx_path("statx empty path", AT_FDCWD, "", 0, BASIC);
  statx_path("statx with an unknown flag", AT_FDCWD, "/file.txt", 0x40000000, BASIC);
  statx_path("statx with a reserved mask bit", AT_FDCWD, "/file.txt", 0, 0x80000000);
  statx_path("statx with both sync flags", AT_FDCWD, "/file.txt", SYNC, BASIC);
  statx_path("statx with one sync flag", AT_FDCWD, "/file.txt", 0x2000, BASIC);
  show("statx into a bad address", sys(NR_statx, AT_FDCWD, "/file.txt", 0, BASIC, 8));
  show("statx of a bad path", sys(NR_statx, AT_FDCWD, 8, 0, BASIC, &(char[256]){0}));
  long fd = open("/file.txt", 0, 0);
  statx_path("statx AT_EMPTY_PATH of a file", fd, "", EMPTY, BASIC);
  statx_path("statx a relative path of a file", fd, "x", 0, BASIC);
  long dir = open("/dir", O_DIRECTORY, 0);
  statx_path("statx a relative path", dir, "a.txt", 0, BASIC);
  int p[2];
  sys(NR_pipe2, p, 0);
  statx_path("statx AT_EMPTY_PATH of a pipe", p[0], "", EMPTY, BASIC);
  sys(NR_close, p[0]);
  sys(NR_close, p[1]);
  sys(NR_close, fd);
  statx_path("statx AT_EMPTY_PATH of a closed descriptor", fd, "", EMPTY, BASIC);
  sys(NR_close, dir);
}

static void opens(void) {
  char buf[64];
  long fd = show("open /file.txt", open("/file.txt", 0, 0));
  show_text("read 4", buf, sys(NR_read, fd, buf, 4));
  show("lseek cur", sys(NR_lseek, fd, 0, 1));
  show("lseek set 8", sys(NR_lseek, fd, 8, 0));
  show_text("read 5", buf, sys(NR_read, fd, buf, 5));
  show("lseek end", sys(NR_lseek, fd, 0, 2));
  show("read at the end", sys(NR_read, fd, buf, 5));
  show("lseek end -5", sys(NR_lseek, fd, -5, 2));
  show_text("read to the end", buf, sys(NR_read, fd, buf, 64));
  show("lseek set -1", sys(NR_lseek, fd, -1, 0));
  show("lseek past the end", sys(NR_lseek, fd, 100, 0));
  show("read past the end", sys(NR_read, fd, buf, 5));
  show("read of 0 bytes", sys(NR_read, fd, buf, 0));
  sys(NR_lseek, fd, 0, 0);
  show("read into a bad address", sys(NR_read, fd, 8, 4));
  show("lseek cur after the failed read", sys(NR_lseek, fd, 0, 1));
  show("write to a read-only fd", sys(NR_write, fd, "x", 1));
  show_text("pread 3 at 4", buf, sys(NR_pread64, fd, buf, 3, 4));
  show("lseek cur after pread", sys(NR_lseek, fd, 0, 1));
  show("pread past the end", sys(NR_pread64, fd, buf, 3, 100));
  show("pread into a bad address", sys(NR_pread64, fd, 8, 3, 0));
  show("pread at -1", sys(NR_pread64, fd, buf, 3, -1));
  show("close", sys(NR_close, fd));
  show("close again", sys(NR_close, fd));
  show("read a closed fd", sys(NR_read, fd, buf, 1));
  show("lseek a closed fd", sys(NR_lseek, fd, 0, 0));
  show("close -1", sys(NR_close, -1));

  show("open missing", open("/missing", 0, 0));
  show("open missing/x", open("/missing/x", 0, 0));
  show("open through a file", open("/file.txt/x", 0, 0));
  show("open empty path", open("", 0, 0));
  show("open bad address", open((const char *)8, 0, 0));
  show("open O_CREAT|O_EXCL existing", open("/file.txt", O_CREAT | O_EXCL | O_WRONLY, 0644));
  show("open O_DIRECTORY a file", open("/file.txt", O_DIRECTORY, 0));
  show("open O_NOFOLLOW a link", open("/link", O_NOFOLLOW, 0));
  show("open a directory for writing", open("/dir", O_WRONLY, 0));
  show("open O_CREAT a directory", open("/dir", O_CREAT | O_RDWR, 0644));
  fd = show("open a link", open("/link", 0, 0));
  show_text("read through the link", buf, sys(NR_read, fd, buf, 3));
  sys(NR_close, fd);
  fd = show("open a directory", open("/dir", O_DIRECTORY, 0));
  show("read a directory", sys(NR_read, fd, buf, 8));
  show("write a directory", sys(NR_write, fd, buf, 8));
  long at = show("openat a.txt in the directory", sys(NR_openat, fd, "a.txt", 0, 0));
  show_text("read a.txt", buf, sys(NR_read, at, buf, 8));
  sys(NR_close, at);
  at = show("openat ../file.txt in the directory", sys(NR_openat, fd, "../file.txt", 0, 0));
  sys(NR_close, at);
  at = show("openat an absolute path with a bad fd", sys(NR_openat, 99, "/file.txt", 0, 0));
  sys(NR_close, at);
  show("openat a relative path with a bad fd", sys(NR_openat, 99, "file.txt", 0, 0));
  sys(NR_close, fd);
  fd = open("/file.txt", 0, 0);
  show("openat relative to a file", sys(NR_openat, fd, "a.txt", 0, 0));
  sys(NR_close, fd);
  // ".." is the parent of the directory a link leads to, not of the link.
  fd = show("open through a link to a directory", open("/dirlink/a.txt", 0, 0));
  sys(NR_close, fd);
  fd = show("open the parent of a link's directory", open("/deeplink/../a.txt", 0, 0));
  sys(NR_close, fd);
  show("open the parent of a missing directory", open("/missing/../file.txt", 0, 0));
  show("open the parent of a file", open("/file.txt/../file.txt", 0, 0));
  show("open the parent of a link that loops", open("/loop/../file.txt", 0, 0));
  fd = open("/deeplink", O_DIRECTORY, 0);
  at = show("openat .. of a directory opened through a link", sys(NR_openat, fd, "../a.txt", 0, 0));
  sys(NR_close, at);
  sys(NR_close, fd);
}

static void writes(void) {
  char buf[64];
  struct stat s;
  show("umask 027", sys(NR_umask, 027));
  long fd = show("create /work/new", open("/work/new", O_CREAT | O_EXCL | O_RDWR, 0666));
  show_stat("fstat new", sys(NR_fstat, fd, &s), &s);
  show("write 6", sys(NR_write, fd, "abcdef", 6));
  show("read after write", sys(NR_read, fd, buf, 8));
  show("pwrite 2 at 1", sys(NR_pwrite64, fd, "XY", 2, 1));
  show("lseek cur after pwrite", sys(NR_lseek, fd, 0, 1));
  show("lseek set 0", sys(NR_lseek, fd, 0, 0));
  show_text("read all", buf, sys(NR_read, fd, buf, 64));
  show("lseek set 10", sys(NR_lseek, fd, 10, 0));
  show("write past the end", sys(NR_write, fd, "z", 1));
  show_text("pread the gap", buf, sys(NR_pread64, fd, buf, 64, 4));
  show("write from a bad address", sys(NR_write, fd, 8, 4));
  show("write of 0 bytes", sys(NR_write, fd, buf, 0));
  sys(NR_close, fd);
  stat_path("stat new", "/work/new", 0);
  fd = show("open O_WRONLY", open("/work/new", O_WRONLY, 0));
  show("read a write-only fd", sys(NR_read, fd, buf, 1));
  show("pread a write-only fd", sys(NR_pread64, fd, buf, 1, 0));
  sys(NR_close, fd);
  fd = show("open O_APPEND", open("/work/new", O_WRONLY | O_APPEND, 0));
  show("lseek set 0", sys(NR_lseek, fd, 0, 0));
  show("append 2", sys(NR_write, fd, "++", 2));
  show("lseek cur after append", sys(NR_lseek, fd, 0, 1));
  sys(NR_close, fd);
  stat_path("stat after append", "/work/new", 0);
  fd = show("open O_TRUNC", open("/work/new", O_RDWR | O_TRUNC, 0));
  show_stat("fstat after O_TRUNC", sys(NR_fstat, fd, &s), &s);
  sys(NR_close, fd);
  fd = show("create with mode 0", open("/work/none", O_CREAT | O_WRONLY, 0));
  show_stat("fstat mode 0", sys(NR_fstat, fd, &s), &s);
  sys(NR_close, fd);
  fd = show("create with mode 0777", open("/work/all", O_CREAT | O_WRONLY, 0777));
  show_stat("fstat mode 0777", sys(NR_fstat, fd, &s), &s);
  sys(NR_close, fd);
  show("create in a missing directory", open("/work/missing/new", O_CREAT | O_WRONLY, 0644));
  show("umask 022", sys(NR_umask, 022));

  struct { const void *base; u64 len; } v[3] = { { "ab", 2 }, { "", 0 }, { "cde", 3 } };
  fd = open("/work/vec", O_CREAT | O_RDWR, 0644);
  show("writev 3 parts", sys(NR_writev, fd, v, 3));
  show("writev 0 parts", sys(NR_writev, fd, v, 0));
  show("writev -1 parts", sys(NR_writev, fd, v, -1));
  show("writev a bad vector", sys(NR_writev, fd, 8, 1));
  sys(NR_lseek, fd, 0, 0);
  char a[2], b[8];
  struct { void *base; u64 len; } r[2] = { { a, 2 }, { b, 8 } };
  long n = show("readv 2 parts", sys(NR_readv, fd, r, 2));
  show_text("readv part 1", a, 2);
  show_text("readv part 2", b, n - 2);
  sys(NR_close, fd);

  // A count is the whole count for a file, whatever the buffer is made of (a mapping of 4 MiB is one the layer holds in pieces), and a count that does
  // not end in the address space is EFAULT before a byte moves.
  char *big = (char *)sys(NR_mmap, 0, 4 << 20, 3, 0x22, -1, 0);
  long bf = open("/work/big", O_CREAT | O_RDWR | O_TRUNC, 0644);
  show("write 4 MiB from a mapping", sys(NR_write, bf, big, 4 << 20));
  sys(NR_lseek, bf, 0, 0);
  show("read 4 MiB into a mapping", sys(NR_read, bf, big, 4 << 20));
  show("pread 8 MiB from the start into a mapping of 4 MiB", sys(NR_pread64, bf, big, 8 << 20, 0));
  show("write a count past the address space", sys(NR_write, bf, big, ~0ul));
  show("read a count past the address space", sys(NR_read, bf, big, ~0ul));
  sys(NR_close, bf);
  sys(NR_munmap, big, 4 << 20);
  int fds[2];
  long in = open("/file.txt", 0, 0), out = open("/work/copy", O_CREAT | O_RDWR, 0644);
  show("sendfile 8 bytes to a file", sys(NR_sendfile, out, in, 0, 8));
  show("sendfile the rest", sys(NR_sendfile, out, in, 0, 100));
  show("sendfile at the end", sys(NR_sendfile, out, in, 0, 100));
  show("the position of the input", sys(NR_lseek, in, 0, 1));
  show("the position of the output", sys(NR_lseek, out, 0, 1));
  sys(NR_lseek, in, 4, 0);
  sys(NR_pipe2, fds, 0);
  show("sendfile to a pipe", sys(NR_sendfile, fds[1], in, 0, 100));
  show_text("the pipe holds", buf, sys(NR_read, fds[0], buf, 64));
  show("sendfile from a pipe", sys(NR_sendfile, out, fds[0], 0, 4));
  show("sendfile to a closed fd", sys(NR_sendfile, 99, in, 0, 4));
  show("sendfile from a closed fd", sys(NR_sendfile, out, 99, 0, 4));
  show("sendfile to a read-only fd", sys(NR_sendfile, in, in, 0, 4));
  long appended = open("/work/appended", O_CREAT | O_WRONLY | O_APPEND, 0644);
  show("sendfile to a file opened to append", sys(NR_sendfile, appended, in, 0, 4));
  sys(NR_close, appended);
  show("sendfile of 0 bytes", sys(NR_sendfile, out, in, 0, 0));
  sys(NR_close, fds[0]);
  sys(NR_close, fds[1]);
  sys(NR_close, in);
  sys(NR_close, out);
}

static void stats(void) {
  struct stat s;
  stat_path("stat /file.txt", "/file.txt", 0);
  stat_path("stat /dir", "/dir", 0);
  stat_path("stat /link", "/link", 0);
  stat_path("lstat /link", "/link", AT_SYMLINK_NOFOLLOW);
  stat_path("stat /bin/text", "/bin/text", 0);
  stat_path("stat /", "/", 0);
  stat_path("stat missing", "/missing", 0);
  stat_path("stat through a file", "/file.txt/x", 0);
  stat_path("stat empty path", "", 0);
  show("stat into a bad address", sys(NR_newfstatat, AT_FDCWD, "/file.txt", 8, 0));
  long fd = open("/dir", O_DIRECTORY, 0);
  show_stat("fstatat relative", sys(NR_newfstatat, fd, "a.txt", &s, 0), &s);
  show_stat("fstatat AT_EMPTY_PATH", sys(NR_newfstatat, fd, "", &s, AT_EMPTY_PATH), &s);
  show_stat("fstat a directory", sys(NR_fstat, fd, &s), &s);
  yes("blksize is positive", s.blksize > 0);
  sys(NR_close, fd);
  show_stat("fstat a closed fd", sys(NR_fstat, fd, &s), &s);
  show_stat("fstatat AT_EMPTY_PATH of a closed fd", sys(NR_newfstatat, fd, "", &s, AT_EMPTY_PATH), &s);
  fd = open("/file.txt", 0, 0);
  struct stat t;
  sys(NR_fstat, fd, &s);
  sys(NR_newfstatat, AT_FDCWD, "/link", &t, 0);
  yes("a link and its file have one inode", s.ino == t.ino && s.dev == t.dev);
  sys(NR_newfstatat, AT_FDCWD, "/dir/a.txt", &t, 0);
  yes("two files have two inodes", s.ino != t.ino);
  sys(NR_close, fd);

  struct timespec times[2] = { { 1000000000, 500000000 }, { 1234567890, 0 } };
  open("/work/t", O_CREAT | O_WRONLY, 0644);
  show("utimensat", sys(NR_utimensat, AT_FDCWD, "/work/t", times, 0));
  sys(NR_newfstatat, AT_FDCWD, "/work/t", &s, 0);
  show("atime", s.atime);
  show("atime nsec", s.atime_ns);
  show("mtime", s.mtime);
  show("mtime nsec", s.mtime_ns);
  times[0].nsec = 0x3ffffffe;   // UTIME_OMIT
  times[1].sec = 86400;
  times[1].nsec = 0;
  show("utimensat UTIME_OMIT", sys(NR_utimensat, AT_FDCWD, "/work/t", times, 0));
  sys(NR_newfstatat, AT_FDCWD, "/work/t", &s, 0);
  show("atime kept", s.atime);
  show("mtime set", s.mtime);
  times[1].nsec = 1000000000;
  show("utimensat bad nsec", sys(NR_utimensat, AT_FDCWD, "/work/t", times, 0));
  show("utimensat missing", sys(NR_utimensat, AT_FDCWD, "/work/missing", 0, 0));
  // A time is whole nanoseconds, and may lie before 1970 (negative seconds, the nanoseconds counting forward): stat reads what was set, to the last digit.
  struct timespec exact[2] = { { 1600000000, 123456789 }, { -100000, 999999999 } };
  show("utimensat to the nanosecond and before 1970", sys(NR_utimensat, AT_FDCWD, "/work/t", exact, 0));
  sys(NR_newfstatat, AT_FDCWD, "/work/t", &s, 0);
  show("exact atime", s.atime);
  show("exact atime nsec", s.atime_ns);
  show("mtime before 1970", s.mtime);
  show("mtime nsec before 1970", s.mtime_ns);

  // futimens: the path is null and the descriptor names the file, which may be open read-only.
  times[0].nsec = 0;
  times[1].nsec = 0;
  long fd_t = open("/work/t", 0, 0);
  show("futimens of a read-only descriptor", sys(NR_utimensat, fd_t, 0, times, 0));
  sys(NR_fstat, fd_t, &s);
  show("mtime", s.mtime);
  show("futimens without times", sys(NR_utimensat, fd_t, 0, 0, 0));
  sys(NR_fstat, fd_t, &s);
  yes("mtime is now", s.mtime > 1577836800);
  show("futimens with a bad nsec", sys(NR_utimensat, fd_t, 0, (times[0].nsec = -1, times), 0));
  show("futimens with a bad address", sys(NR_utimensat, fd_t, 0, 8, 0));
  show("futimens with AT_SYMLINK_NOFOLLOW", sys(NR_utimensat, fd_t, 0, 0, AT_SYMLINK_NOFOLLOW));
  sys(NR_close, fd_t);
  show("futimens of a closed descriptor", sys(NR_utimensat, fd_t, 0, 0, 0));
  show("futimens of AT_FDCWD", sys(NR_utimensat, AT_FDCWD, 0, 0, 0));
  int p[2];
  sys(NR_pipe2, p, 0);
  show("futimens of a pipe", sys(NR_utimensat, p[0], 0, 0, 0));
  sys(NR_close, p[0]);
  sys(NR_close, p[1]);
}

// statfs reports facts of a file system that differ between hosts, so only the failures are recorded: they come from the path or the descriptor.
static void file_systems(void) {
  static char buf[128];
  show("statfs of a missing path", sys(NR_statfs, "/missing", buf));
  show("statfs below a file", sys(NR_statfs, "/file.txt/x", buf));
  show("statfs of an empty path", sys(NR_statfs, "", buf));
  show("statfs of a bad address", sys(NR_statfs, 8, buf));
  show("statfs of a link that loops", sys(NR_statfs, "/loop", buf));
  show("fstatfs of a closed descriptor", sys(NR_fstatfs, 99, buf));
}

// The entries of a directory, sorted by name: the order a kernel lists them in is its own.
static void list(const char *path) {
  static char buf[4096];
  char *names[32];
  u8 types[32];
  int count = 0, aligned = 1;
  long fd = open(path, O_DIRECTORY, 0);
  long used = 0, n;
  while ((n = sys(NR_getdents64, fd, buf + used, sizeof buf - used)) > 0) used += n;
  show("getdents64 at the end", n);
  // d_ino (8), d_off (8), d_reclen (2), d_type (1), d_name
  for (long at = 0; at < used && count < 32;) {
    char *e = buf + at;
    u16 reclen = *(u16 *)(e + 16);
    if (reclen % 8 || reclen < 19 + len(e + 19) + 1) aligned = 0;
    names[count] = e + 19;
    types[count++] = (u8)e[18];
    at += reclen;
  }
  for (int i = 0; i < count; i++) {
    for (int j = i + 1; j < count; j++) {
      int k = 0;
      while (names[i][k] && names[i][k] == names[j][k]) k++;
      if ((u8)names[j][k] < (u8)names[i][k]) {
        char *n = names[i];
        names[i] = names[j];
        names[j] = n;
        u8 t = types[i];
        types[i] = types[j];
        types[j] = t;
      }
    }
  }
  for (int i = 0; i < count; i++) {
    label("entry");
    say(names[i]);
    say(" type ");
    num(types[i]);
    end();
  }
  yes("records are aligned and hold their names", aligned);
  show("getdents64 after the end", sys(NR_getdents64, fd, buf, 2048));
  show("rewind", sys(NR_lseek, fd, 0, 0));
  yes("getdents64 after the rewind", sys(NR_getdents64, fd, buf, 2048) > 0);
  sys(NR_lseek, fd, 0, 0);
  show("getdents64 with a small buffer", sys(NR_getdents64, fd, buf, 8));
  sys(NR_lseek, fd, 0, 0);
  show("getdents64 into a bad address", sys(NR_getdents64, fd, 8, 2048));
  // A buffer that runs out of memory: the records before the end, and EFAULT when the first one does not fit.
  char *page = (char *)sys(NR_mmap, 0, 8192, 3, 0x22, -1, 0);
  sys(NR_munmap, page + 4096, 4096);
  sys(NR_lseek, fd, 0, 0);
  show("getdents64 into a buffer whose first record runs out of memory", sys(NR_getdents64, fd, page + 4096 - 16, 2048));
  show("getdents64 into a buffer with room for two records", sys(NR_getdents64, fd, page + 4096 - 48, 2048));
  yes("getdents64 goes on after them", sys(NR_getdents64, fd, buf, 2048) > 0);
  sys(NR_munmap, page, 4096);
  sys(NR_close, fd);
}

// O_PATH: a descriptor that names a file and does nothing else. It reads and writes nothing; it is for fstat, for the path of openat, and for fchdir.
static void path_descriptors(void) {
  enum { O_PATH = 010000000 };
  char buf[16];
  struct stat s;
  long fd = open("/file.txt", O_PATH, 0);
  yes("open O_PATH", fd >= 0);
  show("read", sys(NR_read, fd, buf, 4));
  show("pread", sys(NR_pread64, fd, buf, 4, 0));
  show("write", sys(NR_write, fd, "x", 1));
  show("lseek", sys(NR_lseek, fd, 0, 0));
  show("sendfile", sys(NR_sendfile, 1, fd, 0, 1));
  show("mmap", sys(NR_mmap, 0, 4096, 1, 2, fd, 0));
  show("ioctl", sys(NR_ioctl, fd, 0x5401, buf));
  show("fadvise64", sys(NR_fadvise64, fd, 0, 0, 0));
  long times[4] = { 0, 0x3fffffff, 0, 0x3fffffff };
  show("futimens", sys(NR_utimensat, fd, 0, times, 0));
  show("fgetxattr", sys(NR_fgetxattr, fd, "user.x", buf, 16));
  show("flistxattr", sys(NR_flistxattr, fd, buf, 16));
  show_stat("fstat", sys(NR_fstat, fd, &s), &s);
  show_stat("fstatat AT_EMPTY_PATH", sys(NR_newfstatat, fd, "", &s, AT_EMPTY_PATH), &s);
  show_oct("F_GETFL", (u64)sys(NR_fcntl, fd, F_GETFL));
  show("F_GETFD", sys(NR_fcntl, fd, F_GETFD));
  long copy = sys(NR_dup, fd);
  yes("dup", copy >= 0);
  show_stat("fstat of the copy", sys(NR_fstat, copy, &s), &s);
  sys(NR_close, copy);
  show("close", sys(NR_close, fd));
  long dir = open("/dir", O_PATH | O_DIRECTORY | O_CLOEXEC, 0);
  yes("open a directory", dir >= 0);
  show("F_GETFD of an O_CLOEXEC open", sys(NR_fcntl, dir, F_GETFD));
  show("getdents64", sys(NR_getdents64, dir, buf, 16));
  long file = sys(NR_openat, dir, "a.txt", 0, 0);
  yes("openat relative to it", file >= 0);
  show_text("what that file holds", buf, sys(NR_read, file, buf, 8));
  sys(NR_close, file);
  show_stat("fstatat relative to it", sys(NR_newfstatat, dir, "a.txt", &s, 0), &s);
  sys(NR_close, dir);
  show("O_PATH of a missing file", open("/missing", O_PATH, 0));
  show("O_PATH | O_DIRECTORY of a file", open("/file.txt", O_PATH | O_DIRECTORY, 0));
  show("O_PATH ignores O_CREAT", open("/work/ghost", O_PATH | O_CREAT, 0644));
  fd = open("/file.txt", O_PATH | O_WRONLY, 0);
  yes("O_PATH ignores the access mode", fd >= 0);
  show_oct("F_GETFL", (u64)sys(NR_fcntl, fd, F_GETFL));
  sys(NR_close, fd);
}

static void directories(void) {
  char buf[64];
  list("/dir");
  long fd = open("/file.txt", 0, 0);
  show("getdents64 of a file", sys(NR_getdents64, fd, buf, 64));
  sys(NR_close, fd);
  show("getdents64 of a closed fd", sys(NR_getdents64, fd, buf, 64));

  show_text("readlink", buf, sys(NR_readlinkat, AT_FDCWD, "/link", buf, 64));
  show_text("readlink into 4 bytes", buf, sys(NR_readlinkat, AT_FDCWD, "/link", buf, 4));
  show("readlink of a file", sys(NR_readlinkat, AT_FDCWD, "/file.txt", buf, 64));
  show("readlink of a directory", sys(NR_readlinkat, AT_FDCWD, "/dir", buf, 64));
  show("readlink missing", sys(NR_readlinkat, AT_FDCWD, "/missing", buf, 64));
  show("readlink into 0 bytes", sys(NR_readlinkat, AT_FDCWD, "/link", buf, 0));
  show("readlink into a bad address", sys(NR_readlinkat, AT_FDCWD, "/link", 8, 64));

  show("umask 027", sys(NR_umask, 027));
  show("mkdir", sys(NR_mkdirat, AT_FDCWD, "/work/d", 0777));
  stat_path("stat the new directory", "/work/d", 0);
  show("umask 022", sys(NR_umask, 022));
  show("mkdir again", sys(NR_mkdirat, AT_FDCWD, "/work/d", 0777));
  show("mkdir over a file", sys(NR_mkdirat, AT_FDCWD, "/file.txt", 0777));
  show("mkdir in a missing directory", sys(NR_mkdirat, AT_FDCWD, "/work/missing/d", 0777));
  show("mkdir in a file", sys(NR_mkdirat, AT_FDCWD, "/file.txt/d", 0777));
  show("mkdir with a trailing slash", sys(NR_mkdirat, AT_FDCWD, "/work/slash/", 0755));
  sys(NR_close, open("/work/d/f", O_CREAT | O_WRONLY, 0644));
  sys(NR_close, open("/work/g", O_CREAT | O_WRONLY, 0644));
  show("unlink a directory", sys(NR_unlinkat, AT_FDCWD, "/work/d", 0));
  show("rmdir a file", sys(NR_unlinkat, AT_FDCWD, "/work/g", AT_REMOVEDIR));
  show("rmdir a directory with entries", sys(NR_unlinkat, AT_FDCWD, "/work/d", AT_REMOVEDIR));
  show("unlink missing", sys(NR_unlinkat, AT_FDCWD, "/work/missing", 0));
  show("rmdir missing", sys(NR_unlinkat, AT_FDCWD, "/work/missing", AT_REMOVEDIR));
  show("rename a file", sys(NR_renameat, AT_FDCWD, "/work/g", AT_FDCWD, "/work/h"));
  stat_path("stat the old name", "/work/g", 0);
  stat_path("stat the new name", "/work/h", 0);
  show("rename missing", sys(NR_renameat, AT_FDCWD, "/work/missing", AT_FDCWD, "/work/x"));
  show("rename a file over a file", sys(NR_renameat, AT_FDCWD, "/work/h", AT_FDCWD, "/work/d/f"));
  show("rename a file over a directory", sys(NR_renameat, AT_FDCWD, "/work/d/f", AT_FDCWD, "/work/slash"));
  show("rename a directory over a file", sys(NR_renameat, AT_FDCWD, "/work/slash", AT_FDCWD, "/work/d/f"));
  show("rename a directory over one with entries", sys(NR_renameat, AT_FDCWD, "/work/slash", AT_FDCWD, "/work/d"));
  show("rename a directory into itself", sys(NR_renameat, AT_FDCWD, "/work/d", AT_FDCWD, "/work/d/sub"));
  show("rename a directory over an empty one", sys(NR_renameat, AT_FDCWD, "/work/d", AT_FDCWD, "/work/slash"));
  show("rename a file to itself", sys(NR_renameat, AT_FDCWD, "/work/slash/f", AT_FDCWD, "/work/slash/f"));
  // renameat2 with RENAME_NOREPLACE: the target must not exist. RENAME_EXCHANGE is not recorded: the layer stops at it.
  sys(NR_close, open("/work/slash/n", O_CREAT | O_WRONLY, 0644));
  show("RENAME_NOREPLACE over a file", sys(NR_renameat2, AT_FDCWD, "/work/slash/n", AT_FDCWD, "/work/slash/f", 1));
  show("RENAME_NOREPLACE over itself", sys(NR_renameat2, AT_FDCWD, "/work/slash/f", AT_FDCWD, "/work/slash/f", 1));
  show("RENAME_NOREPLACE of a missing file", sys(NR_renameat2, AT_FDCWD, "/work/slash/missing", AT_FDCWD, "/work/slash/m", 1));
  show("RENAME_NOREPLACE to a new name", sys(NR_renameat2, AT_FDCWD, "/work/slash/n", AT_FDCWD, "/work/slash/m", 1));
  stat_path("stat the old name", "/work/slash/n", 0);
  stat_path("stat the new name", "/work/slash/m", 0);
  show("RENAME_NOREPLACE | RENAME_EXCHANGE", sys(NR_renameat2, AT_FDCWD, "/work/slash/m", AT_FDCWD, "/work/slash/n", 3));
  show("an unknown flag", sys(NR_renameat2, AT_FDCWD, "/work/slash/m", AT_FDCWD, "/work/slash/n", 8));
  show("flags 0", sys(NR_renameat2, AT_FDCWD, "/work/slash/m", AT_FDCWD, "/work/slash/f", 0));
  show("unlink a file", sys(NR_unlinkat, AT_FDCWD, "/work/slash/f", 0));
  show("unlink it again", sys(NR_unlinkat, AT_FDCWD, "/work/slash/f", 0));
  show("rmdir", sys(NR_unlinkat, AT_FDCWD, "/work/slash", AT_REMOVEDIR));
  long dir = open("/work", O_DIRECTORY, 0);
  show("mkdirat relative to a directory", sys(NR_mkdirat, dir, "rel", 0755));
  show("renameat relative to a directory", sys(NR_renameat, dir, "rel", dir, "rel2"));
  show("unlinkat relative to a directory", sys(NR_unlinkat, dir, "rel2", AT_REMOVEDIR));
  sys(NR_close, dir);
  show("unlink a link", sys(NR_unlinkat, AT_FDCWD, "/link", 0));
  stat_path("the file of the link stays", "/file.txt", 0);

  show("access F_OK", sys(NR_faccessat, AT_FDCWD, "/file.txt", 0));
  show("access R_OK|W_OK", sys(NR_faccessat, AT_FDCWD, "/file.txt", 6));
  show("access with AT_EACCESS", sys(NR_faccessat2, AT_FDCWD, "/file.txt", 4, 0x200));
  show("access with AT_EACCESS of a missing file", sys(NR_faccessat2, AT_FDCWD, "/missing", 0, 0x200));
  show("access X_OK of a file without x", sys(NR_faccessat, AT_FDCWD, "/file.txt", 1));
  show("access X_OK of a program", sys(NR_faccessat, AT_FDCWD, "/bin/file", 1));
  show("access X_OK of a directory", sys(NR_faccessat, AT_FDCWD, "/dir", 1));
  show("access W_OK of a file with mode 0", sys(NR_faccessat, AT_FDCWD, "/work/none", 2));
  show("access missing", sys(NR_faccessat, AT_FDCWD, "/missing", 0));
  show("access mode 8", sys(NR_faccessat, AT_FDCWD, "/file.txt", 8));
}

static void descriptors(void) {
  char buf[8];
  long fd = open("/file.txt", 0, 0);
  long copy = show("dup", sys(NR_dup, fd));
  show_text("read through the fd", buf, sys(NR_read, fd, buf, 4));
  show_text("read through the copy", buf, sys(NR_read, copy, buf, 4));
  show("dup a closed fd", sys(NR_dup, 99));
  show("dup3 to 10", sys(NR_dup3, fd, 10, 0));
  show("F_GETFD of the copy", sys(NR_fcntl, 10, F_GETFD));
  show("dup3 O_CLOEXEC to 11", sys(NR_dup3, fd, 11, O_CLOEXEC));
  show("F_GETFD of the O_CLOEXEC copy", sys(NR_fcntl, 11, F_GETFD));
  show("dup3 onto itself", sys(NR_dup3, fd, fd, 0));
  show("dup3 with a bad flag", sys(NR_dup3, fd, 12, O_NONBLOCK));
  show("dup3 from a closed fd", sys(NR_dup3, 99, 12, 0));
  show("dup3 to -1", sys(NR_dup3, fd, -1, 0));
  show("dup3 over an open fd", sys(NR_dup3, copy, 10, 0));
  show("F_DUPFD from 20", sys(NR_fcntl, fd, F_DUPFD, 20));
  show("F_DUPFD from 20 again", sys(NR_fcntl, fd, F_DUPFD, 20));
  show("F_GETFD after F_DUPFD", sys(NR_fcntl, 20, F_GETFD));
  show("F_DUPFD_CLOEXEC from 30", sys(NR_fcntl, fd, F_DUPFD_CLOEXEC, 30));
  show("F_GETFD after F_DUPFD_CLOEXEC", sys(NR_fcntl, 30, F_GETFD));
  show("F_DUPFD from -1", sys(NR_fcntl, fd, F_DUPFD, -1));
  show("F_SETFD", sys(NR_fcntl, fd, F_SETFD, 1));
  show("F_GETFD after F_SETFD", sys(NR_fcntl, fd, F_GETFD));
  show("F_GETFD of the first copy", sys(NR_fcntl, copy, F_GETFD));
  show_oct("F_GETFL read-only", (u64)sys(NR_fcntl, fd, F_GETFL));
  show("F_SETFL O_NONBLOCK", sys(NR_fcntl, fd, F_SETFL, O_NONBLOCK));
  show_oct("F_GETFL after F_SETFL", (u64)sys(NR_fcntl, copy, F_GETFL));
  show("F_GETFD of a closed fd", sys(NR_fcntl, 99, F_GETFD));
  show("close the fd", sys(NR_close, fd));
  show_text("read through the copy after the close", buf, sys(NR_read, copy, buf, 4));
  yes("open returns the lowest free fd", open("/file.txt", 0, 0) == fd);
  long w = open("/work/flags", O_CREAT | O_WRONLY | O_APPEND | O_CLOEXEC, 0644);
  show_oct("F_GETFL write-only append", (u64)sys(NR_fcntl, w, F_GETFL));
  show("F_GETFD of an O_CLOEXEC open", sys(NR_fcntl, w, F_GETFD));
  long rw = open("/work/flags", O_RDWR | O_NONBLOCK, 0);
  show_oct("F_GETFL read-write non-blocking", (u64)sys(NR_fcntl, rw, F_GETFL));
  show("ioctl TCGETS of a file", sys(NR_ioctl, fd, 0x5401, buf));
  show("ioctl TIOCGWINSZ of a file", sys(NR_ioctl, fd, 0x5413, buf));
  show("ioctl of a closed fd", sys(NR_ioctl, 99, 0x5401, buf));
}

// A trailing slash, a final "." and a final ".." mean something: the name has to be a directory (a symbolic link to one is followed), and the call
// refuses the final component of those kinds where it names an entry. The layer decides these before it calls the host.
enum { NR_fchmodat_ = 53, NR_symlinkat_ = 36, NR_linkat_ = 37, NR_readlinkat_ = 78 };
static void tried(const char *what, long fd) {
  show(what, fd);
  if (fd >= 0) sys(NR_close, fd);
}
static void tails(void) {
  sys(NR_close, open("/work/tf", O_CREAT | O_WRONLY, 0644));
  sys(NR_mkdirat, AT_FDCWD, "/work/td", 0755);
  sys(NR_mkdirat, AT_FDCWD, "/work/td/in", 0755);
  sys(NR_symlinkat_, "tf", AT_FDCWD, "/work/tl");
  sys(NR_symlinkat_, "td", AT_FDCWD, "/work/tdl");
  stat_path("stat a file with a slash", "/work/tf/", 0);
  stat_path("stat a file with a dot", "/work/tf/.", 0);
  stat_path("stat a directory with a slash", "/work/td/", 0);
  stat_path("stat a directory with a dot", "/work/td/.", 0);
  stat_path("stat a directory with a dot and a slash", "/work/td/./", 0);
  stat_path("stat the parent of a file", "/work/tf/..", 0);
  stat_path("stat the parent of a directory", "/work/td/in/..", 0);
  stat_path("stat a link to a file with a slash", "/work/tl/", 0);
  stat_path("stat a link to a directory with a slash", "/work/tdl/", 0);
  stat_path("lstat a link to a file with a slash", "/work/tl/", AT_SYMLINK_NOFOLLOW);
  stat_path("lstat a link to a directory with a slash", "/work/tdl/", AT_SYMLINK_NOFOLLOW);
  stat_path("lstat a link to a directory with a dot", "/work/tdl/.", AT_SYMLINK_NOFOLLOW);
  stat_path("lstat a link to a directory", "/work/tdl", AT_SYMLINK_NOFOLLOW);
  stat_path("stat a missing name with a slash", "/work/missing/", 0);
  tried("open a file with a slash", open("/work/tf/", 0, 0));
  tried("open a file with a slash for writing", open("/work/tf/", O_WRONLY, 0));
  tried("open a directory with a slash", open("/work/td/", 0, 0));
  tried("open a link to a directory with a slash", open("/work/tdl/", 0, 0));
  tried("open a link to a file with a slash", open("/work/tl/", 0, 0));
  tried("create a name with a slash", open("/work/tnew/", O_CREAT | O_WRONLY, 0644));
  tried("create a name with a slash for reading", open("/work/tnew/", O_CREAT, 0644));
  tried("create a name with a slash and O_EXCL", open("/work/tnew/", O_CREAT | O_EXCL | O_WRONLY, 0644));
  tried("create over a file with a slash", open("/work/tf/", O_CREAT | O_WRONLY, 0644));
  tried("create over a directory with a slash", open("/work/td/", O_CREAT | O_WRONLY, 0644));
  tried("create with a dot", open("/work/tnew/.", O_CREAT | O_WRONLY, 0644));
  stat_path("the name was not made", "/work/tnew", AT_SYMLINK_NOFOLLOW);
  tried("open a directory with a dot", open("/work/td/.", O_DIRECTORY, 0));
  tried("open a file with a dot", open("/work/tf/.", 0, 0));
  tried("O_DIRECTORY on a file with a slash", open("/work/tf/", O_DIRECTORY, 0));
  show("unlink a file with a slash", sys(NR_unlinkat, AT_FDCWD, "/work/tf/", 0));
  show("unlink a directory with a slash", sys(NR_unlinkat, AT_FDCWD, "/work/td/", 0));
  show("unlink a link to a file with a slash", sys(NR_unlinkat, AT_FDCWD, "/work/tl/", 0));
  show("unlink a link to a directory with a slash", sys(NR_unlinkat, AT_FDCWD, "/work/tdl/", 0));
  show("unlink a missing name with a slash", sys(NR_unlinkat, AT_FDCWD, "/work/missing/", 0));
  show("unlink a dot", sys(NR_unlinkat, AT_FDCWD, "/work/td/.", 0));
  show("unlink a dot-dot", sys(NR_unlinkat, AT_FDCWD, "/work/td/in/..", 0));
  stat_path("the file is there", "/work/tf", AT_SYMLINK_NOFOLLOW);
  stat_path("the link is there", "/work/tl", AT_SYMLINK_NOFOLLOW);
  show("rmdir a file with a slash", sys(NR_unlinkat, AT_FDCWD, "/work/tf/", AT_REMOVEDIR));
  show("rmdir a file", sys(NR_unlinkat, AT_FDCWD, "/work/tf", AT_REMOVEDIR));
  show("rmdir a link to a directory", sys(NR_unlinkat, AT_FDCWD, "/work/tdl", AT_REMOVEDIR));
  show("rmdir a link to a directory with a slash", sys(NR_unlinkat, AT_FDCWD, "/work/tdl/", AT_REMOVEDIR));
  show("rmdir a dot", sys(NR_unlinkat, AT_FDCWD, "/work/td/in/.", AT_REMOVEDIR));
  show("rmdir a dot after a slash", sys(NR_unlinkat, AT_FDCWD, "/work/td/in/./", AT_REMOVEDIR));
  show("rmdir a dot-dot", sys(NR_unlinkat, AT_FDCWD, "/work/td/in/..", AT_REMOVEDIR));
  show("rmdir a dot-dot of the root", sys(NR_unlinkat, AT_FDCWD, "/..", AT_REMOVEDIR));
  show("rmdir the root", sys(NR_unlinkat, AT_FDCWD, "/", AT_REMOVEDIR));
  show("unlink the root", sys(NR_unlinkat, AT_FDCWD, "/", 0));
  show("rmdir a directory with a slash and entries", sys(NR_unlinkat, AT_FDCWD, "/work/td/", AT_REMOVEDIR));
  sys(NR_chdir, "/work/td/in");
  show("rmdir . in the directory", sys(NR_unlinkat, AT_FDCWD, ".", AT_REMOVEDIR));
  show("rmdir .. in the directory", sys(NR_unlinkat, AT_FDCWD, "..", AT_REMOVEDIR));
  show("unlink . in the directory", sys(NR_unlinkat, AT_FDCWD, ".", 0));
  stat_path("the directory is there", "/work/td/in", 0);
  sys(NR_chdir, "/");
  show("mkdir over a file with a slash", sys(NR_mkdirat, AT_FDCWD, "/work/tf/", 0755));
  show("mkdir over a link to a directory with a slash", sys(NR_mkdirat, AT_FDCWD, "/work/tdl/", 0755));
  show("mkdir with a dot", sys(NR_mkdirat, AT_FDCWD, "/work/td/.", 0755));
  show("mkdir with a dot-dot", sys(NR_mkdirat, AT_FDCWD, "/work/td/..", 0755));
  show("mkdir below a file with a slash", sys(NR_mkdirat, AT_FDCWD, "/work/tf/x/", 0755));
  show("rename a file with a slash", sys(NR_renameat, AT_FDCWD, "/work/tf/", AT_FDCWD, "/work/tg"));
  show("rename a file to a name with a slash", sys(NR_renameat, AT_FDCWD, "/work/tf", AT_FDCWD, "/work/tg/"));
  show("rename a directory with a slash", sys(NR_renameat, AT_FDCWD, "/work/td/in/", AT_FDCWD, "/work/tin"));
  show("rename a directory to a name with a slash", sys(NR_renameat, AT_FDCWD, "/work/tin", AT_FDCWD, "/work/tin2/"));
  sys(NR_mkdirat, AT_FDCWD, "/work/td/in", 0755);
  show("rename a link to a directory with a slash", sys(NR_renameat, AT_FDCWD, "/work/tdl/", AT_FDCWD, "/work/tdm"));
  show("rename a dot", sys(NR_renameat, AT_FDCWD, "/work/tin2/.", AT_FDCWD, "/work/tin3"));
  show("rename a dot-dot", sys(NR_renameat, AT_FDCWD, "/work/tin2/..", AT_FDCWD, "/work/tin3"));
  show("rename to a dot", sys(NR_renameat, AT_FDCWD, "/work/tin2", AT_FDCWD, "/work/td/."));
  show("rename to a dot-dot", sys(NR_renameat, AT_FDCWD, "/work/tin2", AT_FDCWD, "/work/td/in/.."));
  show("rename a file over a directory with a slash", sys(NR_renameat, AT_FDCWD, "/work/tf", AT_FDCWD, "/work/tin2/"));
  show("link a file with a slash", sys(NR_linkat_, AT_FDCWD, "/work/tf/", AT_FDCWD, "/work/th", 0));
  show("link to a name with a slash", sys(NR_linkat_, AT_FDCWD, "/work/tf", AT_FDCWD, "/work/th/", 0));
  show("symlink to a name with a slash", sys(NR_symlinkat_, "x", AT_FDCWD, "/work/ts/"));
  show("readlink a link with a slash", sys(NR_readlinkat_, AT_FDCWD, "/work/tl/", line + 512, 64));
  show("readlink a link", sys(NR_readlinkat_, AT_FDCWD, "/work/tl", line + 512, 64));
  show("readlink a dot", sys(NR_readlinkat_, AT_FDCWD, "/work/td/.", line + 512, 64));
  show("chdir to a file with a slash", sys(NR_chdir, "/work/tf/"));
  show("chdir to a link to a directory with a slash", sys(NR_chdir, "/work/tdl/"));
  show("access a file with a slash", sys(NR_faccessat, AT_FDCWD, "/work/tf/", 0));
  show("chmod a file with a slash", sys(NR_fchmodat_, AT_FDCWD, "/work/tf/", 0600));
  show("chmod a file with a dot", sys(NR_fchmodat_, AT_FDCWD, "/work/tf/.", 0600));
  show("chmod a directory with a slash", sys(NR_fchmodat_, AT_FDCWD, "/work/td/", 0755));
  stat_path("the file is still there", "/work/tf", AT_SYMLINK_NOFOLLOW);
}

// A vector is checked whole before a byte moves: a length with the sign bit set, or a total past the largest count, is EINVAL; the descriptor is
// looked at before the count.
static long size_of(long fd) {
  struct stat s;
  long r = sys(NR_fstat, fd, &s);
  return r < 0 ? r : s.size;
}
static void vectors(void) {
  struct { const void *base; u64 len; } v[3] = { { "ab", 2 }, { "cd", (u64)-1 }, { "ef", 2 } };
  long fd = open("/work/vec2", O_CREAT | O_RDWR | O_TRUNC, 0644);
  show("writev with a negative length", sys(NR_writev, fd, v, 3));
  show("the file stays empty", size_of(fd));
  v[1].len = 0x7fffffffffffffffL;
  show("writev with a length past the largest count", sys(NR_writev, fd, v, 3));
  show("the file stays empty again", size_of(fd));
  show("writev with more than 1024 parts", sys(NR_writev, fd, v, 1025));
  show("writev of a closed descriptor with no parts", sys(NR_writev, 99, v, 0));
  show("readv of a closed descriptor with no parts", sys(NR_readv, 99, v, 0));
  show("readv with too many parts of a closed descriptor", sys(NR_readv, 99, v, 1025));
  show("readv with no parts", sys(NR_readv, fd, v, 0));
  v[1].len = 1;
  show("writev with a bad vector after a good one", sys(NR_writev, fd, v + 2, 1));
  struct { const void *base; u64 len; } bad[2] = { { "ab", 2 }, { "cd", 2 } };
  show("writev of a vector that ends in unmapped memory", sys(NR_writev, fd, (char *)bad + 4096 * 1024 * 1024L, 2));
  sys(NR_close, fd);
}

// A directory position: the d_off of an entry is where a seek to it goes on after the entry (seekdir and telldir of a C library), and a buffer that holds
// one record is enough for it.
static void directory_positions(void) {
  static char buf[64];
  char names[8][16];
  u64 offs[8];
  long fd = open("/dir", O_DIRECTORY, 0);
  int n = 0;
  while (n < 8) {
    long got = sys(NR_getdents64, fd, buf, 40);
    if (got <= 0) break;
    offs[n] = *(u64 *)(buf + 8);
    int k = 0;
    while (buf[19 + k] && k < 15) { names[n][k] = buf[19 + k]; k++; }
    names[n][k] = 0;
    n++;
  }
  show("entries read one at a time", n);
  yes("the d_off of each entry is not zero", offs[0] && offs[1] && offs[2]);
  yes("the d_off of the entries differ", offs[0] != offs[1] && offs[1] != offs[2]);
  long at = sys(NR_lseek, fd, 0, 1);
  yes("the position after the last entry is its d_off", at == (long)offs[n - 1]);
  show("seek to the d_off of the second entry", sys(NR_lseek, fd, (long)offs[1], 0) == (long)offs[1]);
  long got = sys(NR_getdents64, fd, buf, 40);
  yes("the next entry is the third", got > 0 && same(buf + 19, names[2]));
  yes("the position is the d_off of the third", sys(NR_lseek, fd, 0, 1) == (long)offs[2]);
  show("seek to the d_off of the last entry", sys(NR_lseek, fd, (long)offs[n - 1], 0) == (long)offs[n - 1]);
  show("nothing follows the last entry", sys(NR_getdents64, fd, buf, 40));
  show("seek to the d_off of the first entry", sys(NR_lseek, fd, (long)offs[0], 0) == (long)offs[0]);
  got = sys(NR_getdents64, fd, buf, 40);
  yes("the next entry is the second", got > 0 && same(buf + 19, names[1]));
  show("seek to the start", sys(NR_lseek, fd, 0, 0));
  got = sys(NR_getdents64, fd, buf, 40);
  yes("the next entry is the first", got > 0 && same(buf + 19, names[0]));
  show("seek to a negative position", sys(NR_lseek, fd, -1, 0));
  show("seek from the end", sys(NR_lseek, fd, 0, 2));
  // The first entry is "." or "..": 24 bytes hold it, 23 do not.
  sys(NR_lseek, fd, 0, 0);
  show("a buffer one byte short of the first entry", sys(NR_getdents64, fd, buf, 23));
  show("a buffer of exactly the first entry", sys(NR_getdents64, fd, buf, 24));
  sys(NR_close, fd);
}

// What utimensat refuses, and the permission bits of a new directory: the sticky bit stays, the set-id bits go. (What stat reports for a time before 1970 is in
// the unit tests: a host may not be able to hold such a time.)
static void old_times(void) {
  sys(NR_close, open("/work/old", O_CREAT | O_WRONLY, 0644));
  struct timespec bad[2] = { { 0, 1000000000 }, { 0, 0 } };
  show("set times with nanoseconds out of range", sys(NR_utimensat, AT_FDCWD, "/work/old", bad, 0));
  sys(NR_mkdirat, AT_FDCWD, "/work/sticky", 01777);
  stat_path("a directory made with the sticky bit", "/work/sticky", 0);
  sys(NR_mkdirat, AT_FDCWD, "/work/setid", 06777);
  stat_path("a directory made with the set-id bits", "/work/setid", 0);
}

int main(int argc, char **argv, char **envp) {
  opens();
  writes();
  stats();
  statx_calls();
  attributes();
  clones();
  copies();
  directories();
  tails();
  vectors();
  directory_positions();
  old_times();
  path_descriptors();
  descriptors();
  file_systems();
  return 0;
}
