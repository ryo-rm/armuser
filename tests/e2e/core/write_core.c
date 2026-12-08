/* Runs a static AArch64 Linux program on the Linux layer until it ends, and writes the core file of its process (include/armuser/diagnostics.h,
   "Core file"): the native half of the debugger test of tests/e2e/core (lldb.cmake).

   Usage: write_core PROGRAM CORE
   The program gets no files and an empty standard input. The exit status is 0 when the program was killed by a signal and its core was written to
   CORE, 1 when it ended otherwise or the core could not be written (the reason goes to the standard error), and 2 for a wrong use.
   The file is written at the offsets the writer gives, so the pages of zeros are holes of the file. */
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#pragma GCC diagnostic ignored "-Wunused-parameter"
#include "armuser/diagnostics.h"

static int32_t host_write(void *user, int32_t fd, const void *buf, size_t n) {
  (void) user;
  if (fd != 1 && fd != 2) return -ARMU_ERRNO_EBADF;
  return (int32_t) fwrite(buf, 1, n, fd == 1 ? stdout : stderr);
}
static int32_t host_read(void *user, int32_t fd, void *buf, size_t n) { (void) user; (void) fd; (void) buf; (void) n; return 0; }
static int64_t host_clock(void *user, int32_t id) {
  (void) user;
  struct timespec ts;
  clock_gettime(id == ARMU_HOST_CLOCK_REALTIME ? CLOCK_REALTIME : CLOCK_MONOTONIC, &ts);
  return (int64_t) ts.tv_sec * 1000000000 + ts.tv_nsec;
}
static int32_t host_random(void *user, void *buf, size_t n) { (void) user; memset(buf, 0x5a, n); return 0; }

/* The program opens no file: everything else the table must have answers ENOSYS. */
#define NONE(...) { (void) user; return -ARMU_ERRNO_ENOSYS; }
static int64_t no_seek(void *user, int32_t fd, int64_t offset, int32_t whence) NONE()
static int32_t no_close(void *user, int32_t fd) NONE()
static int32_t no_open(void *user, const char *path, size_t len, uint32_t flags, uint32_t mode) NONE()
static int32_t no_stat(void *user, const char *path, size_t len, uint32_t flags, armu_host_stat *out) NONE()
static int32_t no_fstat(void *user, int32_t fd, armu_host_stat *out) NONE()
static int32_t no_readdir(void *user, int32_t fd, void *buf, size_t n) NONE()
static int32_t no_mkdir(void *user, const char *path, size_t len, uint32_t mode) NONE()
static int32_t no_unlink(void *user, const char *path, size_t len, uint32_t flags) NONE()
static int32_t no_rename(void *user, const char *from, size_t from_len, const char *to, size_t to_len) NONE()
static int32_t no_utimens(void *user, const char *path, size_t len, uint32_t flags, int64_t atime_ns, int64_t mtime_ns) NONE()
static int32_t no_readlink(void *user, const char *path, size_t len, void *buf, size_t n) NONE()
static int32_t no_chmod(void *user, const char *path, size_t len, uint32_t flags, uint32_t mode) NONE()
static int32_t no_fchmod(void *user, int32_t fd, uint32_t mode) NONE()
static int32_t no_chown(void *user, const char *path, size_t len, uint32_t flags, uint32_t uid, uint32_t gid) NONE()
static int32_t no_fchown(void *user, int32_t fd, uint32_t uid, uint32_t gid) NONE()
static int32_t no_symlink(void *user, const char *target, size_t target_len, const char *path, size_t len) NONE()
static int32_t no_ftruncate(void *user, int32_t fd, int64_t size) NONE()
static int32_t no_statfs(void *user, const char *path, size_t len, armu_host_statfs *out) NONE()

/* The sink: the bytes at their offset, and at the end the size of the file, which a hole at the end needs. A file system with holes keeps the gaps
   as holes (ext4 does; APFS fills them with zeros). */
static int32_t sink(void *user, uint64_t offset, const void *bytes, size_t n) {
  const int fd = *(const int *) user;
  if (n == 0) return ftruncate(fd, (off_t) offset) == 0 ? ARMU_OK : ARMU_ERR_HOST;
  return pwrite(fd, bytes, n, (off_t) offset) == (ssize_t) n ? ARMU_OK : ARMU_ERR_HOST;
}

static void *slurp(const char *path, size_t *n) {
  FILE *f = fopen(path, "rb");
  if (!f) return NULL;
  fseek(f, 0, SEEK_END);
  const long len = ftell(f);
  fseek(f, 0, SEEK_SET);
  void *buf = malloc(len > 0 ? (size_t) len : 1);
  *n = buf && len > 0 && fread(buf, 1, (size_t) len, f) == (size_t) len ? (size_t) len : 0;
  fclose(f);
  return buf;
}

int main(int argc, char **argv) {
  if (argc != 3) {
    fprintf(stderr, "usage: write_core PROGRAM CORE\n");
    return 2;
  }
  size_t n = 0;
  void *elf = slurp(argv[1], &n);
  if (!n) {
    fprintf(stderr, "write_core: cannot read %s\n", argv[1]);
    return 1;
  }
  armu_host host = ARMU_HOST_INIT;
  host.read = host_read;
  host.write = host_write;
  host.clock = host_clock;
  host.random = host_random;
  host.seek = no_seek;
  host.close = no_close;
  host.open = no_open;
  host.stat = no_stat;
  host.fstat = no_fstat;
  host.readdir = no_readdir;
  host.mkdir = no_mkdir;
  host.unlink = no_unlink;
  host.rename = no_rename;
  host.utimens = no_utimens;
  host.readlink = no_readlink;
  host.chmod = no_chmod;
  host.fchmod = no_fchmod;
  host.chown = no_chown;
  host.fchown = no_fchown;
  host.symlink = no_symlink;
  host.ftruncate = no_ftruncate;
  host.statfs = no_statfs;
  armu_linux_config cfg = ARMU_LINUX_CONFIG_INIT;
  cfg.host = &host;
  armu_linux *p = NULL;
  const char *args[] = { "/bin/crash", NULL };
  const char *env[] = { NULL };
  int32_t r = armu_linux_new(&cfg, &p);
  if (r == ARMU_OK) r = armu_linux_exec(p, elf, n, args, env);
  if (r != ARMU_OK) {
    fprintf(stderr, "write_core: %s\n", armu_strerror(r));
    return 1;
  }
  armu_linux_outcome out;
  do {
    r = armu_linux_step(p, 0, &out);
  } while (r == ARMU_OK && out.kind != ARMU_LINUX_EXIT && out.kind != ARMU_LINUX_SIGNAL && out.kind != ARMU_LINUX_STOP);
  if (r != ARMU_OK || out.kind != ARMU_LINUX_SIGNAL) {
    fprintf(stderr, "write_core: the program was not killed by a signal: %s\n", armu_linux_message(p));
    return 1;
  }
  int fd = open(argv[2], O_WRONLY | O_CREAT | O_TRUNC, 0644);
  uint64_t size = 0;
  r = fd < 0 ? ARMU_ERR_HOST : armu_linux_core_write(p, out.pid, sink, &fd, &size);
  if (fd >= 0) close(fd);
  armu_linux_free(p);
  free(elf);
  if (r != ARMU_OK) {
    fprintf(stderr, "write_core: %s\n", armu_strerror(r));
    return 1;
  }
  printf("core of %llu bytes, signal %d\n", (unsigned long long) size, out.signal);
  return 0;
}
