/* Run a static AArch64 Linux program with the Linux layer, from C.

   The layer runs the program's processes and threads and answers their system calls. What is outside the guest it asks of a table of functions the
   embedder fills (include/armuser/host.h): files, clocks, random bytes. This host is as small as a program that reads files needs: it serves the
   files of one directory as the guest's root, read-only, and the three standard streams. Everything else it refuses, and the guest sees the errno.
   It follows symbolic links of the directory wherever they lead: use it with a directory you trust.

   Usage: run_static ROOT PROGRAM [ARG...]   ROOT is the directory the guest sees as "/"; PROGRAM is a file of this machine. */
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#if defined(__APPLE__)
#include <sys/random.h>
#endif
#include "armuser/linux.h"

static const char *root;

/* The functions return a value >= 0 or a negated errno of Linux. The few errors this host can meet have the same numbers everywhere. */
static int32_t failed(void) { return errno == ENOENT ? -ARMU_ERRNO_ENOENT : errno == ENOTDIR ? -ARMU_ERRNO_ENOTDIR : errno == EACCES ? -ARMU_ERRNO_EACCES : errno == EISDIR ? -ARMU_ERRNO_EISDIR : -ARMU_ERRNO_EIO; }
static int32_t read_only(void) { return -ARMU_ERRNO_EROFS; }

/* The layer hands over absolute, normalized paths without "." and "..": prefixing the root is all the mapping there is. */
static const char *host_path(const char *path, size_t len, char *buf, size_t n) {
  snprintf(buf, n, "%s%.*s", root, (int) len, path);
  return buf;
}

static void describe(const struct stat *st, armu_host_stat *out) {
  memset(out, 0, sizeof *out);
  out->ino = (uint64_t) st->st_ino;
  out->size = (uint64_t) st->st_size;
  out->atime_ns = out->mtime_ns = out->ctime_ns = (int64_t) st->st_mtime * 1000000000;
  out->mode = (uint32_t) st->st_mode;   /* the type and permission bits have the Linux values on the systems this builds on */
  out->nlink = (uint32_t) st->st_nlink;
}

/* A host fd is this process's descriptor: 0, 1 and 2 are the standard streams, as the layer expects. */
static int32_t host_read(void *user, int32_t fd, void *buf, size_t n) { (void) user; const ssize_t r = read(fd, buf, n); return r < 0 ? failed() : (int32_t) r; }
static int32_t host_write(void *user, int32_t fd, const void *buf, size_t n) {
  (void) user;
  if (fd != 1 && fd != 2) return read_only();
  return (int32_t) fwrite(buf, 1, n, fd == 1 ? stdout : stderr);
}
static int64_t host_seek(void *user, int32_t fd, int64_t offset, int32_t whence) {
  (void) user;
  const off_t r = lseek(fd, (off_t) offset, whence == ARMU_HOST_SEEK_SET ? SEEK_SET : whence == ARMU_HOST_SEEK_CUR ? SEEK_CUR : SEEK_END);
  return r < 0 ? (errno == ESPIPE ? -ARMU_ERRNO_ESPIPE : -ARMU_ERRNO_EINVAL) : (int64_t) r;
}
static int32_t host_close(void *user, int32_t fd) { (void) user; return fd > 2 && close(fd) < 0 ? -ARMU_ERRNO_EBADF : 0; }
static int32_t host_open(void *user, const char *path, size_t len, uint32_t flags, uint32_t mode) {
  (void) user;
  (void) mode;
  char buf[4096];
  if ((flags & ARMU_HOST_O_ACCMODE) != ARMU_HOST_O_RDONLY || (flags & (ARMU_HOST_O_CREAT | ARMU_HOST_O_TRUNC))) return read_only();
  const int fd = open(host_path(path, len, buf, sizeof buf), O_RDONLY | (flags & ARMU_HOST_O_DIRECTORY ? O_DIRECTORY : 0));
  return fd < 0 ? failed() : fd;
}
static int32_t host_stat(void *user, const char *path, size_t len, uint32_t flags, armu_host_stat *out) {
  (void) user;
  char buf[4096];
  struct stat st;
  if ((flags & ARMU_HOST_AT_SYMLINK_NOFOLLOW ? lstat : stat)(host_path(path, len, buf, sizeof buf), &st) < 0) return failed();
  describe(&st, out);
  return 0;
}
static int32_t host_fstat(void *user, int32_t fd, armu_host_stat *out) {
  (void) user;
  struct stat st;
  if (fstat(fd, &st) < 0) return failed();
  describe(&st, out);
  return 0;
}
static int32_t host_readdir(void *user, int32_t fd, void *buf, size_t n) { (void) user; (void) fd; (void) buf; (void) n; return -ARMU_ERRNO_ENOSYS; }   /* this host lists no directory */
static int64_t host_clock(void *user, int32_t id) {
  (void) user;
  struct timespec ts;
  clock_gettime(id == ARMU_HOST_CLOCK_REALTIME ? CLOCK_REALTIME : CLOCK_MONOTONIC, &ts);
  return (int64_t) ts.tv_sec * 1000000000 + ts.tv_nsec;
}
static int32_t host_random(void *user, void *buf, size_t n) {
  (void) user;
  for (size_t done = 0; done < n;) {   /* getentropy gives at most 256 bytes a call */
    const size_t k = n - done < 256 ? n - done : 256;
    if (getentropy((char *) buf + done, k) != 0) return -ARMU_ERRNO_EIO;
    done += k;
  }
  return 0;
}
static int32_t host_sleep(void *user, int64_t ns) {
  (void) user;
  const struct timespec ts = { (time_t) (ns / 1000000000), (long) (ns % 1000000000) };
  nanosleep(&ts, NULL);
  return 0;
}
static int32_t host_readlink(void *user, const char *path, size_t len, void *buf, size_t n) {
  (void) user;
  char host[4096];
  const ssize_t r = readlink(host_path(path, len, host, sizeof host), buf, n);
  return r < 0 ? (errno == EINVAL ? -ARMU_ERRNO_EINVAL : failed()) : (int32_t) r;
}
static int32_t host_poll(void *user, int32_t fd, uint32_t events) { (void) user; (void) fd; return (int32_t) events; }   /* the streams of this host never say "not now" */
/* What would change the directory. */
static int32_t host_mkdir(void *user, const char *path, size_t len, uint32_t mode) { (void) user; (void) path; (void) len; (void) mode; return read_only(); }
static int32_t host_unlink(void *user, const char *path, size_t len, uint32_t flags) { (void) user; (void) path; (void) len; (void) flags; return read_only(); }
static int32_t host_rename(void *user, const char *from, size_t from_len, const char *to, size_t to_len) { (void) user; (void) from; (void) from_len; (void) to; (void) to_len; return read_only(); }
static int32_t host_utimens(void *user, const char *path, size_t len, uint32_t flags, int64_t atime_ns, int64_t mtime_ns) {
  (void) user; (void) path; (void) len; (void) flags; (void) atime_ns; (void) mtime_ns;
  return read_only();
}
static int32_t host_chmod(void *user, const char *path, size_t len, uint32_t flags, uint32_t mode) { (void) user; (void) path; (void) len; (void) flags; (void) mode; return read_only(); }
static int32_t host_fchmod(void *user, int32_t fd, uint32_t mode) { (void) user; (void) fd; (void) mode; return read_only(); }
static int32_t host_chown(void *user, const char *path, size_t len, uint32_t flags, uint32_t uid, uint32_t gid) {
  (void) user; (void) path; (void) len; (void) flags; (void) uid; (void) gid;
  return read_only();
}
static int32_t host_fchown(void *user, int32_t fd, uint32_t uid, uint32_t gid) { (void) user; (void) fd; (void) uid; (void) gid; return read_only(); }
static int32_t host_symlink(void *user, const char *target, size_t target_len, const char *path, size_t len) { (void) user; (void) target; (void) target_len; (void) path; (void) len; return read_only(); }
static int32_t host_link(void *user, const char *from, size_t from_len, const char *to, size_t to_len) { (void) user; (void) from; (void) from_len; (void) to; (void) to_len; return read_only(); }
static int32_t host_ftruncate(void *user, int32_t fd, int64_t size) { (void) user; (void) fd; (void) size; return read_only(); }
static int32_t host_statfs(void *user, const char *path, size_t len, armu_host_statfs *out) { (void) user; (void) path; (void) len; (void) out; return -ARMU_ERRNO_ENOSYS; }

static const armu_host host = {
  sizeof(armu_host), 0,   /* the size of the table as this file was compiled: armu_linux_new reads no further */
  NULL, host_read, host_write, host_seek, host_close, host_open, host_stat, host_fstat, host_readdir, host_clock, host_random, host_mkdir, host_unlink,
  host_rename, host_utimens, host_readlink, host_sleep, host_chmod, host_fchmod, host_chown, host_fchown, host_symlink, host_link, host_ftruncate,
  host_statfs, host_poll,
  NULL, NULL, NULL,   /* connect, connect_status, shutdown: this host has no streams, and a connect to an address outside the run stops the run by name */
  NULL, NULL, NULL,   /* open_datagram, sendto, recvfrom: nor datagrams, and the first one a guest sends outside the run stops the run by name */
  NULL, NULL,         /* ioctl, mappable: no devices of the host */
  NULL, NULL, NULL, NULL,
};

int main(int argc, char **argv) {
  if (argc < 3) { fprintf(stderr, "usage: %s ROOT PROGRAM [ARG...]\n", argv[0]); return 2; }
  root = argv[1];
  FILE *f = fopen(argv[2], "rb");
  if (!f) { perror(argv[2]); return 1; }
  fseek(f, 0, SEEK_END);
  const long size = ftell(f);
  rewind(f);
  unsigned char *program = malloc((size_t) size);
  if (!program || fread(program, 1, (size_t) size, f) != (size_t) size) { fprintf(stderr, "%s: cannot read\n", argv[2]); return 1; }
  fclose(f);

  /* One armu_linux is one run: the program and every process it makes. The guest's argv starts at PROGRAM, under its file name. */
  armu_linux_config cfg = ARMU_LINUX_CONFIG_INIT;
  cfg.host = &host;
  armu_linux *run;
  if (armu_linux_new(&cfg, &run) != 0) { fprintf(stderr, "armu_linux_new failed\n"); return 1; }
  const char *slash = strrchr(argv[2], '/');
  argv[2] = (char *) (slash ? slash + 1 : argv[2]);
  const char *const envp[] = { "PATH=/bin", NULL };
  if (armu_linux_exec(run, program, (size_t) size, (const char *const *) argv + 2, envp) != 0) {
    fprintf(stderr, "%s\n", armu_linux_message(run));
    return 1;
  }

  /* Run to the end. Budget 0 returns only when the run ends or every thread waits; a host whose functions block, like this one, sees
     ARMU_LINUX_WAIT only for a sleep it declined, which it never does. */
  armu_linux_outcome outcome;
  const int32_t stepped = armu_linux_step(run, 0, &outcome);
  fflush(stdout);
  if (stepped != ARMU_OK || outcome.kind != ARMU_LINUX_EXIT) {
    /* A run that cannot go on without computing something wrong stops, and the message names why. */
    fprintf(stderr, "stopped: %s\n", armu_linux_message(run));
    armu_linux_free(run);
    return 70;
  }
  printf("exit status %d\n", outcome.code);
  armu_linux_free(run);
  free(program);
  return 0;
}
