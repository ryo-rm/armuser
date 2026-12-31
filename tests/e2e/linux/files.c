// The calls of the group files (files, descriptors and the file system), as the kernel answers them. This program holds the cases of crates/linux/src/calls/files.rs.
#include "sys.h"

// Numbers sys.h does not list.
enum { NR_mknodat = 33, NR_fallocate = 47, NR_vmsplice = 75, NR_splice = 76, NR_tee = 77, NR_sync_file_range = 84, NR_readahead = 213, NR_openat2 = 437 };
enum { FALLOC_KEEP_SIZE = 1, FALLOC_PUNCH_HOLE = 2, FALLOC_ZERO_RANGE = 16, SPLICE_F_NONBLOCK = 2 };
struct iovec {
  void *base;
  u64 len;
};
struct open_how {
  u64 flags, mode, resolve;
};

static long open(const char *path, long flags, long mode) { return sys(NR_openat, AT_FDCWD, path, flags, mode); }
static long size_of(long fd) {
  struct stat s;
  long r = sys(NR_fstat, fd, &s);
  return r < 0 ? r : s.size;
}
static void contents(const char *what, const char *path) {
  char buf[64];
  long fd = open(path, 0, 0);
  show_text(what, buf, fd < 0 ? fd : sys(NR_read, fd, buf, sizeof buf));
  sys(NR_close, fd);
}

static void allocation(void) {
  int fd = (int)open("/work/fa", O_CREAT | O_RDWR | O_TRUNC, 0644);
  show("allocate 100 bytes", sys(NR_fallocate, fd, 0, 0, 100));
  show("the size", size_of(fd));
  show("allocate less than the size", sys(NR_fallocate, fd, 0, 0, 50));
  show("the size stays", size_of(fd));
  show("allocate past the end and keep the size", sys(NR_fallocate, fd, FALLOC_KEEP_SIZE, 100, 4096));
  show("the size stays again", size_of(fd));
  show("allocate past the end", sys(NR_fallocate, fd, 0, 200, 10));
  show("the size grows", size_of(fd));
  show("allocate 0 bytes", sys(NR_fallocate, fd, 0, 0, 0));
  show("allocate a negative length", sys(NR_fallocate, fd, 0, 0, -1));
  show("allocate at a negative offset", sys(NR_fallocate, fd, 0, -1, 10));
  show("allocate past the largest file", sys(NR_fallocate, fd, 0, 0x7fffffffffffffffL, 1));
  show("allocate with an unknown mode", sys(NR_fallocate, fd, 0x1000, 0, 10));
  sys(NR_pwrite64, fd, "abcdefgh", 8, 0);
  show("punch a hole", sys(NR_fallocate, fd, FALLOC_PUNCH_HOLE | FALLOC_KEEP_SIZE, 2, 3));
  char buf[8];
  show_text("what is left", buf, sys(NR_pread64, fd, buf, 8, 0));
  show("the size after the hole", size_of(fd));
  show("punch a hole without keeping the size", sys(NR_fallocate, fd, FALLOC_PUNCH_HOLE, 2, 3));
  sys(NR_close, fd);
  fd = (int)open("/file.txt", 0, 0);
  show("allocate in a file opened for reading", sys(NR_fallocate, fd, 0, 0, 10));
  sys(NR_close, fd);
  fd = (int)open("/dir", O_DIRECTORY, 0);
  show("allocate in a directory", sys(NR_fallocate, fd, 0, 0, 10));
  sys(NR_close, fd);
  int p[2];
  sys(NR_pipe2, p, 0);
  show("allocate in a pipe", sys(NR_fallocate, p[1], 0, 0, 10));
  sys(NR_close, p[0]);
  sys(NR_close, p[1]);
  show("allocate in a descriptor that is closed", sys(NR_fallocate, 99, 0, 0, 10));
}

static void write_back(void) {
  int fd = (int)open("/work/sr", O_CREAT | O_RDWR | O_TRUNC, 0644);
  show("sync nothing", sys(NR_sync_file_range, fd, 0, 0, 0));
  show("sync a range, all the ways", sys(NR_sync_file_range, fd, 0, 4096, 7));
  show("sync with an unknown flag", sys(NR_sync_file_range, fd, 0, 4096, 8));
  show("sync at a negative offset", sys(NR_sync_file_range, fd, -1, 4096, 1));
  show("sync a negative length", sys(NR_sync_file_range, fd, 0, -1, 1));
  show("sync a range past the largest file", sys(NR_sync_file_range, fd, 0x7fffffffffffffffL, 1, 1));
  show("sync a descriptor that is closed", sys(NR_sync_file_range, 99, 0, 0, 0));
  sys(NR_close, fd);
  fd = (int)open("/dir", O_DIRECTORY, 0);
  show("sync a directory", sys(NR_sync_file_range, fd, 0, 0, 0));
  sys(NR_close, fd);
  int p[2];
  sys(NR_pipe2, p, 0);
  show("sync a pipe", sys(NR_sync_file_range, p[0], 0, 0, 0));
  sys(NR_close, p[0]);
  sys(NR_close, p[1]);
}

static void read_ahead(void) {
  int fd = (int)open("/file.txt", 0, 0);
  show("read ahead of a file", sys(NR_readahead, fd, 0, 4096));
  show("read ahead of nothing", sys(NR_readahead, fd, 0, 0));
  sys(NR_close, fd);
  fd = (int)open("/work/ra", O_CREAT | O_WRONLY | O_TRUNC, 0644);
  show("read ahead of a file opened for writing", sys(NR_readahead, fd, 0, 4096));
  sys(NR_close, fd);
  fd = (int)open("/dir", O_DIRECTORY, 0);
  show("read ahead of a directory", sys(NR_readahead, fd, 0, 4096));
  sys(NR_close, fd);
  int p[2];
  sys(NR_pipe2, p, 0);
  show("read ahead of a pipe", sys(NR_readahead, p[0], 0, 4096));
  sys(NR_close, p[0]);
  sys(NR_close, p[1]);
  show("read ahead of a descriptor that is closed", sys(NR_readahead, 99, 0, 4096));
}

static void open_how_at(const char *what, long dirfd, const char *path, u64 flags, u64 mode, u64 resolve, u64 size) {
  struct open_how how = { flags, mode, resolve };
  show(what, sys(NR_openat2, dirfd, path, &how, size));
}
static void open2(void) {
  char buf[8];
  struct open_how how = { 0, 0, 0 };
  long fd = sys(NR_openat2, AT_FDCWD, "/file.txt", &how, sizeof how);
  yes("open a file", fd >= 0);
  show_text("read it", buf, sys(NR_read, fd, buf, 3));
  sys(NR_close, fd);
  long root = open("/", O_DIRECTORY, 0);
  how = (struct open_how){ 0, 0, 0 };
  fd = sys(NR_openat2, root, "dir/a.txt", &how, sizeof how);
  show_text("read a file by a directory", buf, sys(NR_read, fd, buf, 3));
  sys(NR_close, fd);
  sys(NR_close, root);
  how = (struct open_how){ O_CREAT | O_WRONLY | O_EXCL, 0600, 0 };
  fd = sys(NR_openat2, AT_FDCWD, "/work/oa", &how, sizeof how);
  yes("create a file", fd >= 0);
  sys(NR_close, fd);
  struct stat s;
  sys(NR_newfstatat, AT_FDCWD, "/work/oa", &s, 0);
  show_oct("its mode", s.mode);
  fd = sys(NR_openat2, AT_FDCWD, "/work/oa", &how, sizeof how);
  show("create it again with O_EXCL", fd);
  open_how_at("a mode without O_CREAT", AT_FDCWD, "/file.txt", 0, 0644, 0, 24);
  open_how_at("a mode with an unknown bit", AT_FDCWD, "/work/ob", O_CREAT, 0100000, 0, 24);
  open_how_at("an unknown flag", AT_FDCWD, "/file.txt", 1ul << 40, 0, 0, 24);
  open_how_at("an unknown resolve bit", AT_FDCWD, "/file.txt", 0, 0, 1ul << 20, 24);
  open_how_at("a file that is missing", AT_FDCWD, "/missing", 0, 0, 0, 24);
  open_how_at("a descriptor that is closed", 99, "file.txt", 0, 0, 0, 24);
  open_how_at("a descriptor that is no directory", 0, "file.txt", 0, 0, 0, 24);
  open_how_at("a size of 8", AT_FDCWD, "/file.txt", 0, 0, 0, 8);
  open_how_at("a size of 0", AT_FDCWD, "/file.txt", 0, 0, 0, 0);
  open_how_at("a size of 32", AT_FDCWD, "/file.txt", 0, 0, 0, 32);
  struct { struct open_how how; u64 more; } big = { { 0, 0, 0 }, 1 };
  show("a size of 32 with a byte set past the struct", sys(NR_openat2, AT_FDCWD, "/file.txt", &big, sizeof big));
  show("a size above a page", sys(NR_openat2, AT_FDCWD, "/file.txt", &big, 4097));
  show("a pointer that is no memory", sys(NR_openat2, AT_FDCWD, "/file.txt", 8, 24));
  show("a path that is no memory", sys(NR_openat2, AT_FDCWD, 8, &how, 24));
  open_how_at("a symbolic link that is followed", AT_FDCWD, "/link", 0, 0, 0, 24);
  open_how_at("a symbolic link that is not", AT_FDCWD, "/link", O_NOFOLLOW, 0, 0, 24);
}

static void node(void) {
  struct stat s;
  show("make a regular file", sys(NR_mknodat, AT_FDCWD, "/work/n1", 0100644, 0));
  show("its mode", sys(NR_newfstatat, AT_FDCWD, "/work/n1", &s, 0) < 0 ? -1 : (long)s.mode);
  show("its size", s.size);
  show("make it again", sys(NR_mknodat, AT_FDCWD, "/work/n1", 0100644, 0));
  show("make a file with no type", sys(NR_mknodat, AT_FDCWD, "/work/n2", 0640, 0));
  show("its mode", sys(NR_newfstatat, AT_FDCWD, "/work/n2", &s, 0) < 0 ? -1 : (long)s.mode);
  show("make a directory", sys(NR_mknodat, AT_FDCWD, "/work/n3", 040755, 0));
  show("make a symbolic link", sys(NR_mknodat, AT_FDCWD, "/work/n4", 0120777, 0));
  show("make a file in a directory that is missing", sys(NR_mknodat, AT_FDCWD, "/missing/n5", 0100644, 0));
  show("make a file by a descriptor that is closed", sys(NR_mknodat, 99, "n6", 0100644, 0));
  long dir = open("/work", O_DIRECTORY, 0);
  show("make a file by a directory", sys(NR_mknodat, dir, "n7", 0100600, 0));
  show("its mode", sys(NR_newfstatat, dir, "n7", &s, 0) < 0 ? -1 : (long)s.mode);
  sys(NR_close, dir);
  show("make a file with an empty name", sys(NR_mknodat, AT_FDCWD, "", 0100644, 0));
}

static void pipes(void) {
  char buf[32];
  int a[2], b[2];
  show("splice of 0 bytes from a closed descriptor", sys(NR_splice, 99, 0, 98, 0, 0, 0));
  show("tee of 0 bytes from a closed descriptor", sys(NR_tee, 99, 98, 0, 0));
  sys(NR_pipe2, a, 0);
  sys(NR_pipe2, b, 0);
  sys(NR_write, a[1], "hello world", 11);
  show("tee 5 bytes", sys(NR_tee, a[0], b[1], 5, 0));
  show_text("the source keeps them", buf, sys(NR_read, a[0], buf, 32));
  show_text("the copy has 5", buf, sys(NR_read, b[0], buf, 32));
  show("tee out of an empty pipe without waiting", sys(NR_tee, a[0], b[1], 5, SPLICE_F_NONBLOCK));
  show("tee into the same pipe", sys(NR_tee, a[0], a[1], 5, 0));
  show("tee with an unknown flag", sys(NR_tee, a[0], b[1], 5, 16));
  show("tee of 0 bytes", sys(NR_tee, a[0], b[1], 0, 0));
  show("tee from the write end", sys(NR_tee, a[1], b[1], 5, 0));
  show("tee to the read end", sys(NR_tee, a[0], b[0], 5, 0));
  long f = open("/file.txt", 0, 0);
  show("tee from a file", sys(NR_tee, f, b[1], 5, 0));
  show("tee to a file", sys(NR_tee, a[0], f, 5, 0));
  sys(NR_close, f);

  // A pipe to a file, at the position of the file and at an offset that the call moves instead.
  long out = open("/work/sp", O_CREAT | O_RDWR | O_TRUNC, 0644);
  sys(NR_write, a[1], "abcdefghij", 10);
  show("splice 4 bytes to a file", sys(NR_splice, a[0], 0, out, 0, 4, 0));
  show("the position of the file", sys(NR_lseek, out, 0, 1));
  long off = 8;
  show("splice 3 bytes to an offset", sys(NR_splice, a[0], 0, out, &off, 3, 0));
  show("the offset", off);
  show("the position stays", sys(NR_lseek, out, 0, 1));
  show("splice what is left, and more", sys(NR_splice, a[0], 0, out, 0, 100, SPLICE_F_NONBLOCK));
  show("splice out of an empty pipe without waiting", sys(NR_splice, a[0], 0, out, 0, 100, SPLICE_F_NONBLOCK));
  contents("the file", "/work/sp");
  show("the size", size_of(out));
  // A file to a pipe.
  long in = open("/file.txt", 0, 0);
  show("splice 5 bytes of a file to a pipe", sys(NR_splice, in, 0, b[1], 0, 5, 0));
  show("the position of the input", sys(NR_lseek, in, 0, 1));
  off = 4;
  show("splice 3 bytes from an offset", sys(NR_splice, in, &off, b[1], 0, 3, 0));
  show("the offset", off);
  show("the position stays", sys(NR_lseek, in, 0, 1));
  show_text("the pipe has them", buf, sys(NR_read, b[0], buf, 32));
  show("splice at the end of the file", sys(NR_splice, in, 0, b[1], 0, 0, 0));
  sys(NR_lseek, in, 0, 2);
  show("splice from the end of the file", sys(NR_splice, in, 0, b[1], 0, 5, 0));
  // Pipe to pipe.
  sys(NR_write, a[1], "xyz", 3);
  show("splice from a pipe to a pipe", sys(NR_splice, a[0], 0, b[1], 0, 3, 0));
  show_text("the second pipe has it", buf, sys(NR_read, b[0], buf, 32));
  off = 0;
  show("splice from a pipe with an offset", sys(NR_splice, a[0], &off, b[1], 0, 3, 0));
  show("splice to a pipe with an offset", sys(NR_splice, in, 0, b[1], &off, 3, 0));
  // What the kernel refuses.
  show("splice from a file to a file", sys(NR_splice, in, 0, out, 0, 3, 0));
  show("splice with an unknown flag", sys(NR_splice, in, 0, b[1], 0, 3, 64));
  show("splice out of the write end", sys(NR_splice, a[1], 0, out, 0, 3, 0));
  show("splice into the read end", sys(NR_splice, in, 0, a[0], 0, 3, 0));
  show("splice into a file opened for reading", sys(NR_splice, a[0], 0, in, 0, 3, 0));
  show("splice from a closed descriptor", sys(NR_splice, 99, 0, b[1], 0, 3, 0));
  sys(NR_close, b[0]);
  sys(NR_write, a[1], "q", 1);
  show("splice into a pipe nobody reads", sys(NR_splice, in, 0, b[1], 0, 0, 0));
  sys(NR_close, a[1]);
  show("splice what is left", sys(NR_splice, a[0], 0, out, 0, 10, 0));
  show("splice at the end of a pipe with no writer", sys(NR_splice, a[0], 0, out, 0, 10, 0));
  sys(NR_close, a[0]);
  sys(NR_close, b[1]);
  sys(NR_close, in);
  sys(NR_close, out);
}

static void gift(void) {
  char buf[32], text1[] = "one ", text2[] = "two";
  int p[2];
  sys(NR_pipe2, p, 0);
  struct iovec v[2] = { { text1, 4 }, { text2, 3 } };
  show("vmsplice two pieces into a pipe", sys(NR_vmsplice, p[1], v, 2, 0));
  show_text("the pipe has them", buf, sys(NR_read, p[0], buf, 32));
  show("vmsplice nothing", sys(NR_vmsplice, p[1], v, 0, 0));
  sys(NR_write, p[1], "pipe", 4);
  struct iovec w[2] = { { buf, 2 }, { buf + 8, 8 } };
  show("vmsplice out of a pipe", sys(NR_vmsplice, p[0], w, 2, 0));
  show_text("the first piece", buf, 2);
  show_text("the second piece", buf + 8, 2);
  show("vmsplice out of an empty pipe without waiting", sys(NR_vmsplice, p[0], w, 2, SPLICE_F_NONBLOCK));
  show("vmsplice with an unknown flag", sys(NR_vmsplice, p[1], v, 2, 16));
  show("vmsplice with a piece that is no memory", sys(NR_vmsplice, p[1], 8, 2, 0));
  struct iovec huge = { text1, 1ul << 63 }, past = { (void *)(1ul << 47), (1ul << 47) + 1 };
  show("vmsplice with a length that is negative", sys(NR_vmsplice, p[1], &huge, 1, 0));
  show("vmsplice with a piece that ends past the address space", sys(NR_vmsplice, p[1], &past, 1, 0));
  show("vmsplice with more pieces than a vector has", sys(NR_vmsplice, p[1], v, 1025, 0));
  long f = open("/file.txt", 0, 0);
  show("vmsplice into a file", sys(NR_vmsplice, f, v, 2, 0));
  sys(NR_close, f);
  show("vmsplice into a closed descriptor", sys(NR_vmsplice, 99, v, 2, 0));
  sys(NR_close, p[0]);
  show("vmsplice into a pipe nobody reads", sys(NR_vmsplice, p[1], v, 2, 0));
  sys(NR_close, p[1]);

  static char pages[18 * 4096] __attribute__((aligned(4096)));
  struct iovec large = { pages + 4095, 17 * 4096 };
  sys(NR_pipe2, p, 0);
  show("vmsplice returns when the last slot fills", sys(NR_vmsplice, p[1], &large, 1, 0));
  show("vmsplice into the full pipe", sys(NR_vmsplice, p[1], v, 2, SPLICE_F_NONBLOCK));
  show("read the first page fragment", sys(NR_read, p[0], buf, 1));
  show("vmsplice two pieces with one slot free", sys(NR_vmsplice, p[1], v, 2, SPLICE_F_NONBLOCK));
  sys(NR_close, p[0]);
  sys(NR_close, p[1]);
}

// The kernel's answer for a file system that does not tell holes: data up to the end of the file, and one hole at the end. The layer's files come from the host
// table, which knows no holes.
enum { SEEK_SET_ = 0, SEEK_CUR_ = 1, SEEK_END_ = 2, SEEK_DATA_ = 3, SEEK_HOLE_ = 4 };
static void holes(void) {
  int fd = (int)open("/work/holes", O_CREAT | O_RDWR | O_TRUNC, 0644);
  sys(NR_write, fd, "abcdefghij", 10);
  show("data from 0", sys(NR_lseek, fd, 0, SEEK_DATA_));
  show("data from 3", sys(NR_lseek, fd, 3, SEEK_DATA_));
  show("hole from 3", sys(NR_lseek, fd, 3, SEEK_HOLE_));
  show("hole from 0", sys(NR_lseek, fd, 0, SEEK_HOLE_));
  show("hole from 9", sys(NR_lseek, fd, 9, SEEK_HOLE_));
  show("the position moved", sys(NR_lseek, fd, 0, SEEK_CUR_));
  show("data at the end", sys(NR_lseek, fd, 10, SEEK_DATA_));
  show("hole at the end", sys(NR_lseek, fd, 10, SEEK_HOLE_));
  show("data past the end", sys(NR_lseek, fd, 11, SEEK_DATA_));
  show("hole past the end", sys(NR_lseek, fd, 11, SEEK_HOLE_));
  show("data from a negative offset", sys(NR_lseek, fd, -1, SEEK_DATA_));
  show("hole from a negative offset", sys(NR_lseek, fd, -1, SEEK_HOLE_));
  show("the position after the refusals", sys(NR_lseek, fd, 0, SEEK_CUR_));
  show("whence 5", sys(NR_lseek, fd, 0, 5));
  sys(NR_close, fd);
  fd = (int)open("/work/holes_empty", O_CREAT | O_RDWR | O_TRUNC, 0644);
  show("data of an empty file", sys(NR_lseek, fd, 0, SEEK_DATA_));
  show("hole of an empty file", sys(NR_lseek, fd, 0, SEEK_HOLE_));
  sys(NR_close, fd);
  fd = (int)open("/file.txt", 0, 0);
  show("data of a file opened to read", sys(NR_lseek, fd, 4, SEEK_DATA_));
  show("hole of a file opened to read", sys(NR_lseek, fd, 4, SEEK_HOLE_));
  sys(NR_close, fd);
  fd = (int)open("/dir", O_DIRECTORY, 0);
  show("data of a directory", sys(NR_lseek, fd, 0, SEEK_DATA_));
  show("hole of a directory", sys(NR_lseek, fd, 0, SEEK_HOLE_));
  sys(NR_close, fd);
  int p[2];
  sys(NR_pipe2, p, 0);
  show("data of a pipe", sys(NR_lseek, p[0], 0, SEEK_DATA_));
  show("hole of a pipe", sys(NR_lseek, p[1], 0, SEEK_HOLE_));
  sys(NR_close, p[0]);
  sys(NR_close, p[1]);
}

int main(int argc, char **argv, char **envp) {
  (void)argc;
  (void)argv;
  (void)envp;
  long guard[4] = { 0, 0, 20, 0 };
  sys(NR_setitimer, 0, guard, 0);
  sigaction(SIGPIPE, (void *)1, 0, 0);
  allocation();
  write_back();
  read_ahead();
  open2();
  node();
  pipes();
  gift();
  holes();
  return 0;
}
