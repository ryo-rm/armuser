// What a program sees after it changes a file's permissions, owner, size or names: chmod, chown, truncate, symbolic and hard links, statfs, and
// a file that is renamed, unlinked or truncated while a descriptor holds it open.
#include "sys.h"

enum { NR_truncate = 45, NR_ftruncate = 46, NR_fchmod = 52, NR_fchmodat = 53, NR_fchownat = 54, NR_fchown = 55, NR_symlinkat = 36, NR_linkat = 37, AT_SYMLINK_FOLLOW = 0x400 };

static long open(const char *path, long flags, long mode) { return sys(NR_openat, AT_FDCWD, path, flags, mode); }
static void make(const char *path, const char *data, long mode) {
  long fd = open(path, O_CREAT | O_WRONLY | O_TRUNC, mode);
  sys(NR_write, fd, data, len(data));
  sys(NR_close, fd);
}
static void owner(const char *what, const char *path, long flags) {
  struct stat s;
  long r = sys(NR_newfstatat, AT_FDCWD, path, &s, flags);
  label(what);
  if (r < 0) {
    result(r);
  } else {
    say("mode ");
    oct(s.mode);
    say(" uid ");
    num(s.uid);
    say(" gid ");
    num(s.gid);
    // The size and the link count of a directory depend on the file system.
    if ((s.mode & 0170000) != 0040000) {
      say(" size ");
      num(s.size);
      say(" nlink ");
      num(s.nlink);
    }
  }
  end();
}

static void modes(void) {
  make("/work/m", "m", 0644);
  owner("created", "/work/m", 0);
  show("chmod 0600", sys(NR_fchmodat, AT_FDCWD, "/work/m", 0600));
  owner("after chmod 0600", "/work/m", 0);
  show("chmod 04755", sys(NR_fchmodat, AT_FDCWD, "/work/m", 04755));
  owner("after chmod 04755", "/work/m", 0);
  show("chmod with the type bits", sys(NR_fchmodat, AT_FDCWD, "/work/m", 0170640));
  owner("after chmod with the type bits", "/work/m", 0);
  show("chmod missing", sys(NR_fchmodat, AT_FDCWD, "/work/missing", 0600));
  show("chmod below a file", sys(NR_fchmodat, AT_FDCWD, "/work/m/x", 0600));
  show("chmod of an empty path", sys(NR_fchmodat, AT_FDCWD, "", 0600));
  show("chmod of a bad path", sys(NR_fchmodat, AT_FDCWD, 8, 0600));
  show("chmod of a link that loops", sys(NR_fchmodat, AT_FDCWD, "/loop", 0600));
  show("chmod a directory", sys(NR_fchmodat, AT_FDCWD, "/work", 0711));
  owner("a directory after chmod", "/work", 0);
  sys(NR_fchmodat, AT_FDCWD, "/work", 0755);
  sys(NR_symlinkat, "m", AT_FDCWD, "/work/ml");
  show("chmod through a link", sys(NR_fchmodat, AT_FDCWD, "/work/ml", 0400));
  owner("the file after chmod through a link", "/work/m", 0);
  owner("the link after chmod through a link", "/work/ml", AT_SYMLINK_NOFOLLOW);
  long fd = open("/work/m", 0, 0);
  show("fchmod", sys(NR_fchmod, fd, 0640));
  owner("after fchmod", "/work/m", 0);
  show("fchmod of a closed descriptor", sys(NR_fchmod, 99, 0640));
  long p = open("/work/m", 010000000, 0);
  show("fchmod of an O_PATH descriptor", sys(NR_fchmod, p, 0600));
  sys(NR_close, p);
  int pipes[2];
  sys(NR_pipe2, pipes, 0);
  show("fchmod of a pipe", sys(NR_fchmod, pipes[0], 0600));
  sys(NR_close, pipes[0]);
  sys(NR_close, pipes[1]);
  show("unlink", sys(NR_unlinkat, AT_FDCWD, "/work/m", 0));
  show("fchmod of an unlinked file", sys(NR_fchmod, fd, 0600));
  sys(NR_close, fd);
  sys(NR_unlinkat, AT_FDCWD, "/work/ml", 0);
}

static void owners(void) {
  make("/work/o", "o", 0644);
  sys(NR_symlinkat, "o", AT_FDCWD, "/work/ol");
  show("chown to 0:0", sys(NR_fchownat, AT_FDCWD, "/work/o", 0, 0, 0));
  show("chown to 1000:100", sys(NR_fchownat, AT_FDCWD, "/work/o", 1000, 100, 0));
  owner("after chown to 1000:100", "/work/o", 0);
  show("chown the group only", sys(NR_fchownat, AT_FDCWD, "/work/o", -1, 7, 0));
  owner("after chown of the group", "/work/o", 0);
  show("chown the user only", sys(NR_fchownat, AT_FDCWD, "/work/o", 5, -1, 0));
  owner("after chown of the user", "/work/o", 0);
  show("chown nothing", sys(NR_fchownat, AT_FDCWD, "/work/o", -1, -1, 0));
  owner("after chown of nothing", "/work/o", 0);
  show("chown through a link", sys(NR_fchownat, AT_FDCWD, "/work/ol", 11, 12, 0));
  owner("the file after chown through a link", "/work/o", 0);
  owner("the link after chown through a link", "/work/ol", AT_SYMLINK_NOFOLLOW);
  show("chown a link itself", sys(NR_fchownat, AT_FDCWD, "/work/ol", 21, 22, AT_SYMLINK_NOFOLLOW));
  owner("the link after chown of the link", "/work/ol", AT_SYMLINK_NOFOLLOW);
  owner("the file after chown of the link", "/work/o", 0);
  show("chown missing", sys(NR_fchownat, AT_FDCWD, "/work/missing", 0, 0, 0));
  show("chown below a file", sys(NR_fchownat, AT_FDCWD, "/work/o/x", 0, 0, 0));
  show("chown with an unknown flag", sys(NR_fchownat, AT_FDCWD, "/work/o", 0, 0, 0x40000000));
  show("chown to the user -2", sys(NR_fchownat, AT_FDCWD, "/work/o", 0xfffffffe, 0, 0));
  long fd = open("/work/o", 0, 0);
  show("fchown", sys(NR_fchown, fd, 3, 4));
  owner("after fchown", "/work/o", 0);
  show("fchownat of an empty path", sys(NR_fchownat, fd, "", 8, 9, AT_EMPTY_PATH));
  owner("after fchownat of an empty path", "/work/o", 0);
  show("fchown of a closed descriptor", sys(NR_fchown, 99, 0, 0));
  show("unlink", sys(NR_unlinkat, AT_FDCWD, "/work/o", 0));
  show("fchown of an unlinked file", sys(NR_fchown, fd, 1, 2));
  sys(NR_close, fd);
  sys(NR_unlinkat, AT_FDCWD, "/work/ol", 0);
}

static void sizes(void) {
  static char buf[64];
  make("/work/t", "0123456789", 0644);
  show("truncate to 4", sys(NR_truncate, "/work/t", 4));
  owner("after truncate to 4", "/work/t", 0);
  show("truncate to 12", sys(NR_truncate, "/work/t", 12));
  long fd = open("/work/t", O_RDWR, 0);
  show_text("the bytes", buf, sys(NR_pread64, fd, buf, 16, 0));
  show("truncate missing", sys(NR_truncate, "/work/missing", 0));
  show("truncate a directory", sys(NR_truncate, "/work", 0));
  show("truncate below a file", sys(NR_truncate, "/work/t/x", 0));
  show("truncate to -1", sys(NR_truncate, "/work/t", -1));
  show("truncate of a bad path", sys(NR_truncate, 8, 0));
  show("truncate of a link", sys(NR_truncate, "/link", 4));
  owner("the file behind the link", "/file.txt", 0);
  sys(NR_truncate, "/link", 19);
  sys(NR_lseek, fd, 8, 0);
  show("ftruncate to 3", sys(NR_ftruncate, fd, 3));
  show("the position stays", sys(NR_lseek, fd, 0, 1));
  show("read at a position past the end", sys(NR_read, fd, buf, 4));
  show("write at a position past the end", sys(NR_write, fd, "ab", 2));
  show_text("the bytes, with a hole", buf, sys(NR_pread64, fd, buf, 16, 0));
  show("ftruncate to 0", sys(NR_ftruncate, fd, 0));
  show("read after ftruncate to 0", sys(NR_pread64, fd, buf, 16, 0));
  show("ftruncate to -1", sys(NR_ftruncate, fd, -1));
  show("ftruncate of a closed descriptor", sys(NR_ftruncate, 99, 0));
  long ro = open("/work/t", 0, 0);
  show("ftruncate of a read-only descriptor", sys(NR_ftruncate, ro, 0));
  long p = open("/work/t", O_RDWR | 010000000, 0);
  show("ftruncate of an O_PATH descriptor", sys(NR_ftruncate, p, 0));
  long d = open("/work", O_DIRECTORY, 0);
  show("ftruncate of a directory", sys(NR_ftruncate, d, 0));
  int pipes[2];
  sys(NR_pipe2, pipes, 0);
  show("ftruncate of a pipe", sys(NR_ftruncate, pipes[0], 0));
  long ap = open("/work/t", O_WRONLY | O_APPEND, 0);
  show("ftruncate of a descriptor that appends", sys(NR_ftruncate, ap, 5));
  owner("after ftruncate to 5", "/work/t", 0);
  show("ftruncate to a size of 1 MiB", sys(NR_ftruncate, fd, 1L << 20));
  owner("after ftruncate to 1 MiB", "/work/t", 0);
  sys(NR_close, fd);
  sys(NR_close, ro);
  sys(NR_close, p);
  sys(NR_close, d);
  sys(NR_close, ap);
  sys(NR_close, pipes[0]);
  sys(NR_close, pipes[1]);
  sys(NR_unlinkat, AT_FDCWD, "/work/t", 0);
}

static void links(void) {
  static char buf[64];
  show("symlink", sys(NR_symlinkat, "../file.txt", AT_FDCWD, "/work/s"));
  show_text("readlink", buf, sys(NR_readlinkat, AT_FDCWD, "/work/s", buf, 64));
  owner("lstat", "/work/s", AT_SYMLINK_NOFOLLOW);
  owner("stat", "/work/s", 0);
  show("symlink again", sys(NR_symlinkat, "x", AT_FDCWD, "/work/s"));
  show("symlink over a file", sys(NR_symlinkat, "x", AT_FDCWD, "/file.txt"));
  show("symlink into a missing directory", sys(NR_symlinkat, "x", AT_FDCWD, "/work/missing/s"));
  show("symlink below a file", sys(NR_symlinkat, "x", AT_FDCWD, "/file.txt/s"));
  show("symlink with an empty target", sys(NR_symlinkat, "", AT_FDCWD, "/work/e"));
  show("symlink with an empty name", sys(NR_symlinkat, "x", AT_FDCWD, ""));
  show("symlink with a bad target", sys(NR_symlinkat, 8, AT_FDCWD, "/work/b"));
  show("symlink with a bad name", sys(NR_symlinkat, "x", AT_FDCWD, 8));
  show("symlink that dangles", sys(NR_symlinkat, "nothing", AT_FDCWD, "/work/dangling"));
  owner("stat of a link that dangles", "/work/dangling", 0);
  owner("lstat of a link that dangles", "/work/dangling", AT_SYMLINK_NOFOLLOW);
  show("symlink to a long target", sys(NR_symlinkat, "a/b/c/d/e/f/g/h/i/j/k/l/m/n/o/p/q/r/s/t/u/v/w/x/y/z", AT_FDCWD, "/work/long"));
  show_text("readlink of it", buf, sys(NR_readlinkat, AT_FDCWD, "/work/long", buf, 64));
  long dir = open("/work", O_DIRECTORY, 0);
  show("symlink relative to a directory", sys(NR_symlinkat, "t", dir, "rel"));
  show_text("readlink of it", buf, sys(NR_readlinkat, AT_FDCWD, "/work/rel", buf, 64));
  show("symlink relative to a closed descriptor", sys(NR_symlinkat, "t", 99, "rel2"));
  show("symlink relative to a file", sys(NR_symlinkat, "t", open("/file.txt", 0, 0), "rel2"));

  make("/work/h", "hard", 0644);
  show("link", sys(NR_linkat, AT_FDCWD, "/work/h", AT_FDCWD, "/work/h2", 0));
  owner("the name", "/work/h", 0);
  owner("the new name", "/work/h2", 0);
  struct stat a, b;
  sys(NR_newfstatat, AT_FDCWD, "/work/h", &a, 0);
  sys(NR_newfstatat, AT_FDCWD, "/work/h2", &b, 0);
  yes("the same inode", a.ino == b.ino);
  long fd = open("/work/h2", O_WRONLY | O_APPEND, 0);
  sys(NR_write, fd, "!", 1);
  sys(NR_close, fd);
  fd = open("/work/h", 0, 0);
  show_text("read through the other name", buf, sys(NR_read, fd, buf, 16));
  show("unlink the first name", sys(NR_unlinkat, AT_FDCWD, "/work/h", 0));
  owner("the second name", "/work/h2", 0);
  show_text("the second name still reads", buf, sys(NR_pread64, fd, buf, 16, 0));
  sys(NR_close, fd);
  show("link again", sys(NR_linkat, AT_FDCWD, "/work/h2", AT_FDCWD, "/work/h2", 0));
  show("link over a name", sys(NR_linkat, AT_FDCWD, "/work/h2", AT_FDCWD, "/file.txt", 0));
  show("link of a missing file", sys(NR_linkat, AT_FDCWD, "/work/missing", AT_FDCWD, "/work/h3", 0));
  show("link into a missing directory", sys(NR_linkat, AT_FDCWD, "/work/h2", AT_FDCWD, "/work/missing/h3", 0));
  show("link of a directory", sys(NR_linkat, AT_FDCWD, "/dir", AT_FDCWD, "/work/d", 0));
  show("link below a file", sys(NR_linkat, AT_FDCWD, "/work/h2/x", AT_FDCWD, "/work/h3", 0));
  show("link with an unknown flag", sys(NR_linkat, AT_FDCWD, "/work/h2", AT_FDCWD, "/work/h3", 0x40000000));
  show("link of a link, following it", sys(NR_linkat, AT_FDCWD, "/work/s", AT_FDCWD, "/work/s3", AT_SYMLINK_FOLLOW));
  owner("the new name of its target", "/work/s3", AT_SYMLINK_NOFOLLOW);
  owner("the target", "/file.txt", 0);
  show("link relative to directories", sys(NR_linkat, dir, "h2", dir, "h4", 0));
  owner("the new name", "/work/h4", 0);
  show("link relative to a closed descriptor", sys(NR_linkat, 99, "h2", dir, "h5", 0));
  show("link into a closed descriptor", sys(NR_linkat, dir, "h2", 99, "h5", 0));
  owner("the file after unlinking one of three names", "/work/h2", 0);
  sys(NR_unlinkat, AT_FDCWD, "/work/h4", 0);
  owner("the file after unlinking another", "/work/h2", 0);
  sys(NR_close, dir);
}

// A descriptor follows its file through a rename, an unlink and a truncation.
static void descriptors(void) {
  static char buf[64];
  make("/work/r", "rename me", 0644);
  long fd = open("/work/r", O_RDWR, 0);
  show_text("read 3", buf, sys(NR_read, fd, buf, 3));
  show("rename", sys(NR_renameat, AT_FDCWD, "/work/r", AT_FDCWD, "/work/r2"));
  show_text("read after the rename", buf, sys(NR_read, fd, buf, 3));
  show("write after the rename", sys(NR_write, fd, "!", 1));
  owner("the new name", "/work/r2", 0);
  show("open the old name", open("/work/r", 0, 0));
  show("unlink", sys(NR_unlinkat, AT_FDCWD, "/work/r2", 0));
  show_text("read after the unlink", buf, sys(NR_read, fd, buf, 16));
  show("write after the unlink", sys(NR_write, fd, "xyz", 3));
  show_text("read it back", buf, sys(NR_pread64, fd, buf, 16, 0));
  struct stat s;
  show("fstat after the unlink", sys(NR_fstat, fd, &s));
  show("the link count", s.nlink);
  show("the size", s.size);
  show("ftruncate after the unlink", sys(NR_ftruncate, fd, 2));
  show("the size", sys(NR_lseek, fd, 0, 2));
  show("create the name again", open("/work/r2", O_CREAT | O_EXCL | O_WRONLY, 0644));
  show("the size of the new file", sys(NR_newfstatat, AT_FDCWD, "/work/r2", &s, 0));
  show("the size", s.size);
  show("the old descriptor still has its own size", sys(NR_lseek, fd, 0, 2));
  sys(NR_close, fd);
  sys(NR_unlinkat, AT_FDCWD, "/work/r2", 0);

  make("/work/q", "0123456789", 0644);
  fd = open("/work/q", 0, 0);
  show("seek to 6", sys(NR_lseek, fd, 6, 0));
  show("truncate by name", sys(NR_truncate, "/work/q", 3));
  show("read at 6 of 3 bytes", sys(NR_read, fd, buf, 4));
  show("the position", sys(NR_lseek, fd, 0, 1));
  show("grow by name", sys(NR_truncate, "/work/q", 8));
  show_text("read at 3 of 8 bytes", buf, sys(NR_pread64, fd, buf, 8, 3));
  sys(NR_close, fd);
  sys(NR_unlinkat, AT_FDCWD, "/work/q", 0);

  make("/work/v", "victim", 0644);
  make("/work/w", "winner", 0644);
  fd = open("/work/v", 0, 0);
  show("rename over a file that is open", sys(NR_renameat, AT_FDCWD, "/work/w", AT_FDCWD, "/work/v"));
  show_text("the open file is the old one", buf, sys(NR_read, fd, buf, 16));
  fd = open("/work/v", 0, 0);
  show_text("the name is the new one", buf, sys(NR_read, fd, buf, 16));
  sys(NR_close, fd);
  sys(NR_unlinkat, AT_FDCWD, "/work/v", 0);
}

static void file_systems(void) {
  struct {
    long type, bsize, blocks, bfree, bavail, files, ffree;
    int fsid[2];
    long namelen, frsize, flags, spare[4];
  } f;
  long r = sys(NR_statfs, "/file.txt", &f);
  show("statfs of a file", r);
  yes("   the free blocks are at most the blocks", f.bfree <= f.blocks);
  yes("   the blocks available are at most the free blocks", f.bavail <= f.bfree);
  yes("   the free files are at most the files", f.ffree <= f.files);
  yes("   a block size that is a power of two", f.bsize > 0 && (f.bsize & (f.bsize - 1)) == 0);
  yes("   a name length of at least 255", f.namelen >= 255);
  yes("   a fragment size", f.frsize > 0);
  yes("   a type", f.type != 0);
  show("statfs of a directory", sys(NR_statfs, "/dir", &f));
  show("statfs of a link", sys(NR_statfs, "/link", &f));
  long fd = open("/file.txt", 0, 0);
  show("fstatfs of a file", sys(NR_fstatfs, fd, &f));
  yes("   the free blocks are at most the blocks", f.bfree <= f.blocks);
  yes("   a name length of at least 255", f.namelen >= 255);
  long p = open("/file.txt", 010000000, 0);
  show("fstatfs of an O_PATH descriptor", sys(NR_fstatfs, p, &f));
  long d = open("/dir", O_DIRECTORY, 0);
  show("fstatfs of a directory", sys(NR_fstatfs, d, &f));
  show("fstatfs into a bad address", sys(NR_fstatfs, fd, 8));
  int pipes[2];
  sys(NR_pipe2, pipes, 0);
  show("fstatfs of a pipe", sys(NR_fstatfs, pipes[0], &f));
  show_hex("   the type of a pipe", f.type);
  show("   the name length", f.namelen);
  show("   the block size", f.bsize);
  show("   the blocks", f.blocks);
  show("   the files", f.files);
  make("/work/gone", "g", 0644);
  long g = open("/work/gone", 0, 0);
  sys(NR_unlinkat, AT_FDCWD, "/work/gone", 0);
  show("fstatfs of an unlinked file", sys(NR_fstatfs, g, &f));
  yes("   a name length of at least 255", f.namelen >= 255);
  sys(NR_close, fd);
  sys(NR_close, p);
  sys(NR_close, d);
  sys(NR_close, g);
  sys(NR_close, pipes[0]);
  sys(NR_close, pipes[1]);
}

int main(int argc, char **argv, char **envp) {
  modes();
  owners();
  sizes();
  links();
  descriptors();
  file_systems();
  return 0;
}
