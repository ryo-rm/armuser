/* The runner of the system-call test programs on the Linux layer from C (the native CTest entries of tests/e2e/linux).

   Usage: run_linux ROOT PROGRAM EXPECTED [--virtual-time] [--workers N | --core-every N | --stop-at N CORE | --from-core CORE]
   ROOT is a directory the guest sees as "/" (root.cmake makes one); PROGRAM is the name of a program in its bin/, run as /bin/PROGRAM with no environment
   and an empty standard input; EXPECTED is the file recorded from a Linux kernel (tests/e2e/linux/expected): what the program printed on the standard output
   and the standard error, then "exit STATUS". The exit status of the runner is 0 when the layer printed the same, 1 when it did not, and 2 for a wrong use.

   The host table serves the files of ROOT, which the run changes: it is a copy that the test makes and removes. The host keeps no owner of its own, so
   the owners that chown gives are kept in memory, and the files that belong to the user of this process are root's. With --virtual-time a reading of
   a clock costs a microsecond and a sleep passes at once, as under the JavaScript hosts of timers.c.
   With --core-every N the run is cut after every step of N instructions: the core file of the program is written (armu_linux_core_write), the run is
   freed, and a new run started from the core (armu_linux_exec_core) goes on, so the output must be that of the run without cuts.
   The other two hand a run to another build (packages/linux/test/integration/core_across.test.ts): --stop-at N CORE writes the core file CORE at the first cut after N
   instructions, the output so far to CORE.out, and succeeds when that output begins the recorded one; --from-core CORE starts from CORE in place of
   PROGRAM, with the output of CORE.out before what it prints. */
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <sched.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>
#if defined(__APPLE__)
#include <sys/random.h>
#endif
#include "armuser/linux.h"
#include "armuser/diagnostics.h"

#define MAX_FDS 4096
#define MAX_OWNERS 4096

static const char *root;
static int virtual_time, rofs;
static uint64_t cut_every;   /* not 0 for a run that a core file cuts or starts: its files are opened again by their paths */
static int64_t elapsed_ns;
static char *output;
static size_t output_len, output_cap;
static DIR *dirs[MAX_FDS];
static struct owner { dev_t dev; ino_t ino; uint32_t uid, gid; } owners[MAX_OWNERS];
static size_t owner_count;

/* The Linux number of an error of this system. */
static int32_t lx(void) {
  switch (errno) {
  case EPERM: return -ARMU_ERRNO_EPERM;
  case ENOENT: return -ARMU_ERRNO_ENOENT;
  case EIO: return -ARMU_ERRNO_EIO;
  case EBADF: return -ARMU_ERRNO_EBADF;
  case EACCES: return -ARMU_ERRNO_EACCES;
  case EEXIST: return -ARMU_ERRNO_EEXIST;
  case ENOTDIR: return -ARMU_ERRNO_ENOTDIR;
  case EISDIR: return -ARMU_ERRNO_EISDIR;
  case EINVAL: return -ARMU_ERRNO_EINVAL;
  case EMFILE: return -ARMU_ERRNO_EMFILE;
  case EFBIG: return -ARMU_ERRNO_EFBIG;
  case ENOSPC: return -ARMU_ERRNO_ENOSPC;
  case ESPIPE: return -ARMU_ERRNO_ESPIPE;
  case EROFS: return -ARMU_ERRNO_EROFS;
  case ENAMETOOLONG: return -ARMU_ERRNO_ENAMETOOLONG;
  case ENOTEMPTY: return -ARMU_ERRNO_ENOTEMPTY;
  case ELOOP: return -ARMU_ERRNO_ELOOP;
  default: return -ARMU_ERRNO_EIO;
  }
}

/* The file of the host that a path of the guest names. A symbolic link of the root leads to a path of the guest, which has its own root: absolute targets start at ROOT, and ".." at
   the root stays there. The last name is a link that is followed only when follow is set. A name that does not exist is kept as it is: the call that uses the path fails with ENOENT. */
static int32_t resolve(const char *path, size_t len, int follow, char *out, size_t n) {
  char todo[8192], cur[4096] = "", full[8192];
  if (len >= sizeof todo) return -ARMU_ERRNO_ENAMETOOLONG;
  memcpy(todo, path, len);
  todo[len] = 0;
  int links = 0;
  char *rest = todo;
  for (;;) {
    while (*rest == '/') rest++;
    if (!*rest) break;
    char *end = strchr(rest, '/');
    const size_t k = end ? (size_t) (end - rest) : strlen(rest);
    if (k == 1 && rest[0] == '.') { rest += k; continue; }
    if (k == 2 && rest[0] == '.' && rest[1] == '.') {
      char *slash = strrchr(cur, '/');
      if (slash) *slash = 0;
      rest += k;
      continue;
    }
    const size_t at = strlen(cur);
    if (at + 1 + k >= sizeof cur) return -ARMU_ERRNO_ENAMETOOLONG;
    cur[at] = '/';
    memcpy(cur + at + 1, rest, k);
    cur[at + 1 + k] = 0;
    rest += k;
    while (*rest == '/') rest++;
    struct stat st;
    snprintf(full, sizeof full, "%s%s", root, cur);
    if (lstat(full, &st) == 0 && S_ISLNK(st.st_mode) && (*rest || follow)) {
      char target[4096];
      const ssize_t t = readlink(full, target, sizeof target - 1);
      if (t < 0) return lx();
      target[t] = 0;
      if (++links > 40) return -ARMU_ERRNO_ELOOP;
      cur[at] = 0;   /* the link is replaced by its target, then what followed it */
      char again[8192];
      if (snprintf(again, sizeof again, "%s/%s", target, rest) >= (int) sizeof again) return -ARMU_ERRNO_ENAMETOOLONG;
      if (target[0] == '/') cur[0] = 0;
      strcpy(todo, again);
      rest = todo;
    }
  }
  return snprintf(out, n, "%s%s", root, cur) >= (int) n ? -ARMU_ERRNO_ENAMETOOLONG : 0;
}
#define PATH(p, n, follow) char buf_[4096]; { const int32_t e_ = resolve(p, n, follow, buf_, sizeof buf_); if (e_) return e_; } const char *full = buf_

static struct owner *owner_of(const struct stat *st, int make) {
  for (size_t i = 0; i < owner_count; i++) if (owners[i].dev == st->st_dev && owners[i].ino == st->st_ino) return &owners[i];
  if (!make || owner_count == MAX_OWNERS) return NULL;
  owners[owner_count] = (struct owner) { st->st_dev, st->st_ino, 0, 0 };
  return &owners[owner_count++];
}
/* Once the host creates an inode, any saved owner under that number belongs to a previous file. Waiting until creation keeps the owner on an
   unlinked file while a descriptor still holds it open, and on the remaining names of a hard link. Only this runner changes its private root. */
static void forget_previous_owner(const char *path) {
  struct stat st;
  if (owner_count && lstat(path, &st) == 0) {
    struct owner *old = owner_of(&st, 0);
    if (old) *old = owners[--owner_count];
  }
}
static void describe(const struct stat *st, armu_host_stat *out) {
  memset(out, 0, sizeof *out);
  const struct owner *o = owner_of(st, 0);
  out->ino = (uint64_t) st->st_ino;
  out->size = (uint64_t) st->st_size;
#if defined(__APPLE__)
  const struct timespec at = st->st_atimespec, mt = st->st_mtimespec, ct = st->st_ctimespec;
#else
  const struct timespec at = st->st_atim, mt = st->st_mtim, ct = st->st_ctim;
#endif
  out->atime_ns = (int64_t) at.tv_sec * 1000000000 + at.tv_nsec;
  out->mtime_ns = (int64_t) mt.tv_sec * 1000000000 + mt.tv_nsec;
  out->ctime_ns = (int64_t) ct.tv_sec * 1000000000 + ct.tv_nsec;
  out->mode = (uint32_t) st->st_mode | (S_ISLNK(st->st_mode) ? 0777 : 0);   /* a link keeps 0777 (host.h), whatever the host's file system says */
  out->nlink = (uint32_t) st->st_nlink;
  out->uid = o ? o->uid : st->st_uid == getuid() ? 0 : (uint32_t) st->st_uid;
  out->gid = o ? o->gid : st->st_gid == getgid() ? 0 : (uint32_t) st->st_gid;
}

static void emit(const void *buf, size_t n) {
  if (output_len + n > output_cap) { output_cap = (output_len + n) * 2 + 4096; output = realloc(output, output_cap); }
  memcpy(output + output_len, buf, n);
  output_len += n;
}

static int32_t host_read(void *user, int32_t fd, void *buf, size_t n) {
  (void) user;
  if (fd == 0) return 0;
  const ssize_t r = read(fd, buf, n);
  return r < 0 ? lx() : (int32_t) r;
}
static int32_t host_write(void *user, int32_t fd, const void *buf, size_t n) {
  (void) user;
  if (fd == 1 || fd == 2) { emit(buf, n); return (int32_t) n; }
  const ssize_t r = write(fd, buf, n);
  return r < 0 ? lx() : (int32_t) r;
}
static int64_t host_seek(void *user, int32_t fd, int64_t offset, int32_t whence) {
  (void) user;
  if (fd < 3) return -ARMU_ERRNO_ESPIPE;
  if (fd < MAX_FDS && dirs[fd]) {
    if (offset != 0 || whence != ARMU_HOST_SEEK_SET) return -ARMU_ERRNO_EINVAL;
    rewinddir(dirs[fd]);
    return 0;
  }
  const off_t r = lseek(fd, (off_t) offset, whence == ARMU_HOST_SEEK_SET ? SEEK_SET : whence == ARMU_HOST_SEEK_CUR ? SEEK_CUR : SEEK_END);
  return r < 0 ? lx() : (int64_t) r;
}
static int32_t host_close(void *user, int32_t fd) {
  (void) user;
  if (fd <= 2) return 0;
  if (fd < MAX_FDS && dirs[fd]) { closedir(dirs[fd]); dirs[fd] = NULL; return 0; }
  return close(fd) < 0 ? lx() : 0;
}
static int32_t host_open(void *user, const char *path, size_t len, uint32_t flags, uint32_t mode) {
  (void) user;
  PATH(path, len, !(flags & ARMU_HOST_O_NOFOLLOW));
  int f = (flags & ARMU_HOST_O_ACCMODE) == ARMU_HOST_O_WRONLY ? O_WRONLY : (flags & ARMU_HOST_O_ACCMODE) == ARMU_HOST_O_RDWR ? O_RDWR : O_RDONLY;
  if (flags & ARMU_HOST_O_CREAT) f |= O_CREAT;
  if (flags & ARMU_HOST_O_EXCL) f |= O_EXCL;
  if (flags & ARMU_HOST_O_TRUNC) f |= O_TRUNC;
  if (flags & ARMU_HOST_O_APPEND) f |= O_APPEND;
  if (flags & ARMU_HOST_O_DIRECTORY) f |= O_DIRECTORY;
  if (flags & ARMU_HOST_O_NOFOLLOW) f |= O_NOFOLLOW;
  struct stat before;
  const int existed = lstat(full, &before) == 0;
  int fd = open(full, f, (mode_t) mode);
  /* A file of this user is root's, whom its permission bits do not stop: one made with mode 0 opens, and so does a cut that opens it again by its
     path. The owner's read and write bits are lent for the call. */
  if (fd < 0 && errno == EACCES && existed && S_ISREG(before.st_mode) && before.st_uid == getuid()
      && chmod(full, before.st_mode | S_IRUSR | S_IWUSR) == 0) {
    fd = open(full, f, (mode_t) mode);
    const int saved = errno;
    chmod(full, before.st_mode & 07777);
    errno = saved;
  }
  if (fd < 0) return lx();
  if ((flags & ARMU_HOST_O_CREAT) && !existed) {
    forget_previous_owner(full);
    if (mode & 07000) fchmod(fd, (mode_t) (mode & 07777));   /* the special bits, which open may drop */
  }
  if (fd >= MAX_FDS) { close(fd); return -ARMU_ERRNO_EMFILE; }
  return fd;
}
static int32_t host_stat(void *user, const char *path, size_t len, uint32_t flags, armu_host_stat *out) {
  (void) user;
  PATH(path, len, !(flags & ARMU_HOST_AT_SYMLINK_NOFOLLOW));
  struct stat st;
  if ((flags & ARMU_HOST_AT_SYMLINK_NOFOLLOW ? lstat : stat)(full, &st) < 0) return lx();
  describe(&st, out);
  const char *guest = full + strlen(root);
  if (rofs && (!strcmp(guest, "/dir") || !strncmp(guest, "/dir/", 5))) out->reserved[0] = ARMU_HOST_ST_RDONLY;
  return 0;
}
static int32_t host_fstat(void *user, int32_t fd, armu_host_stat *out) {
  (void) user;
  struct stat st;
  if (fd < 3) {   /* a stream */
    memset(out, 0, sizeof *out);
    out->mode = 010600;
    out->nlink = 1;
    return 0;
  }
  if (fstat(fd, &st) < 0) return lx();
  describe(&st, out);
  /* The root is a copy that only this run changes: an inode there names one file, for a shared mapping of it and for a cut that opens it again by its
     path (host.h, file_identity). */
  if ((S_ISREG(st.st_mode) || S_ISDIR(st.st_mode))) out->file_identity = UINT64_MAX;
  return 0;
}
static int32_t host_readdir(void *user, int32_t fd, void *buf, size_t n) {
  (void) user;
  if (fd < 3 || fd >= MAX_FDS) return -ARMU_ERRNO_EBADF;
  if (!dirs[fd]) {
    const int again = dup(fd);
    if (again < 0 || !(dirs[fd] = fdopendir(again))) return lx();
    rewinddir(dirs[fd]);
  }
  size_t used = 0;
  for (;;) {
    const long at = telldir(dirs[fd]);
    const struct dirent *e = readdir(dirs[fd]);
    if (!e) break;
    if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
    const size_t name = strlen(e->d_name);
    if (used + 11 + name > n) {
      seekdir(dirs[fd], at);
      return used ? (int32_t) used : -ARMU_ERRNO_EINVAL;
    }
    unsigned char *r = (unsigned char *) buf + used;
    const uint64_t ino = (uint64_t) e->d_ino;
    for (int i = 0; i < 8; i++) r[i] = (unsigned char) (ino >> (8 * i));
    r[8] = (unsigned char) name;
    r[9] = (unsigned char) (name >> 8);
    r[10] = (unsigned char) ((e->d_type == DT_DIR ? 004 : e->d_type == DT_LNK ? 012 : e->d_type == DT_FIFO ? 001 : e->d_type == DT_CHR ? 002 : e->d_type == DT_SOCK ? 014 : 010));
    memcpy(r + 11, e->d_name, name);
    used += 11 + name;
  }
  return (int32_t) used;
}
static int64_t host_clock(void *user, int32_t id) {
  (void) user;
  if (virtual_time) {
    elapsed_ns += 1000;
    return id == ARMU_HOST_CLOCK_REALTIME ? INT64_C(1735689600000000000) + elapsed_ns : elapsed_ns + 1000000000;
  }
  struct timespec ts;
  clock_gettime(id == ARMU_HOST_CLOCK_REALTIME ? CLOCK_REALTIME : CLOCK_MONOTONIC, &ts);
  const int64_t now = (int64_t) ts.tv_sec * 1000000000 + ts.tv_nsec;
  if (id == ARMU_HOST_CLOCK_REALTIME) return now;
  /* No two readings of the monotonic clock are equal, as with the nanoseconds of a Node host: a timeout that is not used up reads as changed. */
  static int64_t last;
  last = now > last ? now : last + 1;
  return last;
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
  if (virtual_time) { elapsed_ns += ns; return 0; }
  const struct timespec ts = { (time_t) (ns / 1000000000), (long) (ns % 1000000000) };
  nanosleep(&ts, NULL);
  return 0;
}
static int32_t host_mkdir(void *user, const char *path, size_t len, uint32_t mode) {
  (void) user;
  PATH(path, len, 0);
  if (mkdir(full, (mode_t) mode) < 0) return lx();
  forget_previous_owner(full);
  return mode & 07000 && chmod(full, (mode_t) (mode & 07777)) < 0 ? lx() : 0;   /* the special bits, which mkdir may drop */
}
static int32_t host_unlink(void *user, const char *path, size_t len, uint32_t flags) {
  (void) user;
  PATH(path, len, 0);
  struct stat st;
  if (lstat(full, &st) < 0) return lx();
  if (flags & ARMU_HOST_AT_REMOVEDIR) return S_ISDIR(st.st_mode) ? (rmdir(full) < 0 ? lx() : 0) : -ARMU_ERRNO_ENOTDIR;
  return S_ISDIR(st.st_mode) ? -ARMU_ERRNO_EISDIR : (unlink(full) < 0 ? lx() : 0);
}
static int32_t host_rename(void *user, const char *from, size_t from_len, const char *to, size_t to_len) {
  (void) user;
  char a[4096], b[4096];
  int32_t e = resolve(from, from_len, 0, a, sizeof a);
  if (!e) e = resolve(to, to_len, 0, b, sizeof b);
  return e ? e : rename(a, b) < 0 ? lx() : 0;
}
static int32_t host_utimens(void *user, const char *path, size_t len, uint32_t flags, int64_t atime_ns, int64_t mtime_ns) {
  (void) user;
  PATH(path, len, !(flags & ARMU_HOST_AT_SYMLINK_NOFOLLOW));
  struct timespec ts[2];
  const int64_t t[2] = { atime_ns, mtime_ns };
  for (int i = 0; i < 2; i++) {
    if (t[i] == ARMU_HOST_TIME_OMIT) { ts[i].tv_sec = 0; ts[i].tv_nsec = UTIME_OMIT; continue; }
    int64_t s = t[i] / 1000000000, ns = t[i] % 1000000000;
    if (ns < 0) { ns += 1000000000; s--; }
    ts[i].tv_sec = (time_t) s;
    ts[i].tv_nsec = (long) ns;
  }
  return utimensat(AT_FDCWD, full, ts, flags & ARMU_HOST_AT_SYMLINK_NOFOLLOW ? AT_SYMLINK_NOFOLLOW : 0) < 0 ? lx() : 0;
}
static int32_t host_readlink(void *user, const char *path, size_t len, void *buf, size_t n) {
  (void) user;
  PATH(path, len, 0);
  const ssize_t r = readlink(full, buf, n);
  return r < 0 ? lx() : (int32_t) r;
}
static int32_t host_chmod(void *user, const char *path, size_t len, uint32_t flags, uint32_t mode) {
  (void) user;
  PATH(path, len, !(flags & ARMU_HOST_AT_SYMLINK_NOFOLLOW));
  if (flags & ARMU_HOST_AT_SYMLINK_NOFOLLOW) {
    struct stat st;
    if (lstat(full, &st) < 0) return lx();
    if (S_ISLNK(st.st_mode)) return -ARMU_ERRNO_EPERM;
  }
  return chmod(full, (mode_t) (mode & 07777)) < 0 ? lx() : 0;
}
static int32_t host_fchmod(void *user, int32_t fd, uint32_t mode) { (void) user; return fd < 3 ? -ARMU_ERRNO_EBADF : fchmod(fd, (mode_t) (mode & 07777)) < 0 ? lx() : 0; }
static int32_t set_owner(const struct stat *st, uint32_t uid, uint32_t gid) {
  struct owner *o = owner_of(st, 1);
  if (!o) return -ARMU_ERRNO_ENOSPC;
  if (o->uid == 0 && o->gid == 0) {   /* a file nobody gave an owner: the host's, which is root's */
    o->uid = st->st_uid == getuid() ? 0 : (uint32_t) st->st_uid;
    o->gid = st->st_gid == getgid() ? 0 : (uint32_t) st->st_gid;
  }
  if (uid != ARMU_HOST_ID_KEEP) o->uid = uid;
  if (gid != ARMU_HOST_ID_KEEP) o->gid = gid;
  return 0;
}
static int32_t host_chown(void *user, const char *path, size_t len, uint32_t flags, uint32_t uid, uint32_t gid) {
  (void) user;
  PATH(path, len, !(flags & ARMU_HOST_AT_SYMLINK_NOFOLLOW));
  struct stat st;
  if ((flags & ARMU_HOST_AT_SYMLINK_NOFOLLOW ? lstat : stat)(full, &st) < 0) return lx();
  return set_owner(&st, uid, gid);
}
static int32_t host_fchown(void *user, int32_t fd, uint32_t uid, uint32_t gid) {
  (void) user;
  struct stat st;
  if (fd < 3 || fstat(fd, &st) < 0) return -ARMU_ERRNO_EBADF;
  return set_owner(&st, uid, gid);
}
static int32_t host_symlink(void *user, const char *target, size_t target_len, const char *path, size_t len) {
  (void) user;
  PATH(path, len, 0);
  char t[4096];
  snprintf(t, sizeof t, "%.*s", (int) target_len, target);
  if (symlink(t, full) < 0) return lx();
  forget_previous_owner(full);
  return 0;
}
static int32_t host_link(void *user, const char *from, size_t from_len, const char *to, size_t to_len) {
  (void) user;
  char a[4096], b[4096];
  const char *source = a, *target = b;
  int32_t e = resolve(from, from_len, 0, a, sizeof a);
  if (!e) e = resolve(to, to_len, 0, b, sizeof b);
  if (e) return e;
  struct stat st;
  if (lstat(source, &st) < 0) return lx();
  if (S_ISDIR(st.st_mode)) return -ARMU_ERRNO_EPERM;
#if defined(__APPLE__)
  if (S_ISLNK(st.st_mode)) return -ARMU_ERRNO_ENOSYS;   /* link of macOS names the target of a symbolic link */
#endif
  return link(source, target) < 0 ? lx() : 0;
}
static int32_t host_ftruncate(void *user, int32_t fd, int64_t size) {
  (void) user;
  return fd < 3 ? -ARMU_ERRNO_EINVAL : ftruncate(fd, (off_t) size) < 0 ? lx() : 0;
}
static int32_t host_statfs(void *user, const char *path, size_t len, armu_host_statfs *out) {
  (void) user;
  PATH(path, len, 1);
  struct stat st;
  if (stat(full, &st) < 0) return lx();
  memset(out, 0, sizeof *out);
  out->type = 0x01021994;
  out->bsize = out->frsize = 4096;
  out->blocks = out->bfree = out->bavail = 1 << 20;
  out->files = out->ffree = 1 << 20;
  out->namelen = 255;
  return 0;
}
static int32_t host_poll(void *user, int32_t fd, uint32_t events) { (void) user; (void) fd; return (int32_t) events; }

/* The host has no network: every address is without a route. */
static int32_t host_connect(void *user, uint32_t kind, const void *name, size_t name_len) { (void) user; (void) kind; (void) name; (void) name_len; return -ARMU_ERRNO_ENETUNREACH; }
static int32_t host_connect_status(void *user, int32_t fd) { (void) user; (void) fd; return -ARMU_ERRNO_EBADF; }
static int32_t host_shutdown(void *user, int32_t fd, uint32_t how) { (void) user; (void) fd; (void) how; return -ARMU_ERRNO_EBADF; }

static const armu_host host = {
  sizeof(armu_host), 0,
  NULL, host_read, host_write, host_seek, host_close, host_open, host_stat, host_fstat, host_readdir, host_clock, host_random, host_mkdir, host_unlink,
  host_rename, host_utimens, host_readlink, host_sleep, host_chmod, host_fchmod, host_chown, host_fchown, host_symlink, host_link, host_ftruncate,
  host_statfs, host_poll,
  host_connect, host_connect_status, host_shutdown,
  NULL, NULL, NULL,   /* no datagrams */
  NULL, NULL,         /* no devices of the host */
  NULL, NULL, NULL, NULL,
};

static unsigned char *slurp(const char *file, size_t *size) {
  FILE *f = fopen(file, "rb");
  if (!f) { perror(file); return NULL; }
  fseek(f, 0, SEEK_END);
  const long n = ftell(f);
  rewind(f);
  unsigned char *data = malloc((size_t) n + 1);
  if (!data || fread(data, 1, (size_t) n, f) != (size_t) n) { fprintf(stderr, "%s: cannot read\n", file); fclose(f); return NULL; }
  fclose(f);
  data[n] = 0;
  *size = (size_t) n;
  return data;
}

/* The core file of a cut, in memory: the pieces at their offsets, and the read function of a run started from it. */
static unsigned char *core;
static size_t core_len, core_cap;
static int32_t core_sink(void *user, uint64_t offset, const void *bytes, size_t n) {
  (void) user;
  if (offset + n > core_cap) {
    size_t cap = core_cap ? core_cap : 1 << 20;
    while (cap < offset + n) cap *= 2;
    unsigned char *grown = realloc(core, cap);
    if (!grown) return ARMU_ERR_NOMEM;
    memset(grown + core_cap, 0, cap - core_cap);
    core = grown;
    core_cap = cap;
  }
  memcpy(core + offset, bytes, n);
  if (offset + n > core_len) core_len = (size_t) (offset + n);
  return ARMU_OK;
}
struct kept_core { size_t len; unsigned char bytes[]; };
static int32_t core_read(void *user, uint64_t offset, void *dst, size_t n) {
  const struct kept_core *file = user;
  if (offset > file->len || n > file->len - offset) return ARMU_ERR_ARG;
  memcpy(dst, file->bytes + offset, n);
  return ARMU_OK;
}
/* Writes the core of the initial process of *run, frees the run and starts a new one from the core in its place. The core of the run before is kept
   until the new run is freed, as the read function of a run is. */
static int cut(armu_linux **run, const armu_linux_config *cfg, struct kept_core **kept) {
  memset(core, 0, core_cap);
  core_len = 0;
  int32_t r = armu_linux_core_write(*run, 100, core_sink, NULL, NULL);
  if (r != ARMU_OK) { fprintf(stderr, "armu_linux_core_write: %d: %s\n", r, armu_linux_message(*run)); return 0; }
  struct kept_core *file = malloc(sizeof *file + core_len);
  if (!file) return 0;
  file->len = core_len;
  memcpy(file->bytes, core, core_len);
  armu_linux *next;
  if (armu_linux_new(cfg, &next) != 0) return 0;
  r = armu_linux_exec_core(next, file->len, core_read, file);
  if (r != ARMU_OK) { fprintf(stderr, "armu_linux_exec_core: %d: %s\n", r, armu_linux_message(next)); armu_linux_free(next); free(file); return 0; }
  armu_linux_free(*run);
  free(*kept);
  *kept = file;
  *run = next;
  return 1;
}

/* Writes the n bytes at bytes to the file path, or returns 0. */
static int put_file(const char *path, const void *bytes, size_t n) {
  FILE *f = fopen(path, "wb");
  if (!f) return 0;
  const int ok = fwrite(bytes, 1, n, f) == n;
  return fclose(f) == 0 && ok;
}

static void *worker(void *run) {
  const int32_t result = armu_linux_worker_run(run);
  if (result != ARMU_OK) { fprintf(stderr, "armu_linux_worker_run: %d\n", result); exit(2); }
  return NULL;
}

int main(int argc, char **argv) {
  uint64_t every = 0;
  pthread_t threads[64];
  unsigned workers = 0;
  const char *stop_core = NULL, *from_core = NULL;
  int bad_use = argc < 4;
  for (int i = 4; i < argc; i++) {
    if (!strcmp(argv[i], "--virtual-time")) virtual_time = 1;
    else if (!strcmp(argv[i], "--workers") && i + 1 < argc) {
      char *end;
      const unsigned long n = strtoul(argv[++i], &end, 10);
      if (end == argv[i] || *end || n > 64) bad_use = 1;
      else workers = (unsigned) n;
    }
    else if (!strcmp(argv[i], "--core-every") && i + 1 < argc) every = cut_every = strtoull(argv[++i], NULL, 10);
    else if (!strcmp(argv[i], "--stop-at") && i + 2 < argc) { every = cut_every = strtoull(argv[++i], NULL, 10); stop_core = argv[++i]; }
    else if (!strcmp(argv[i], "--from-core") && i + 1 < argc) { from_core = argv[++i]; cut_every = 1; }
    else bad_use = 1;
  }
  if (bad_use || (workers && cut_every)) { fprintf(stderr, "usage: %s ROOT PROGRAM EXPECTED [--virtual-time] [--workers N | --core-every N | --stop-at N CORE | --from-core CORE]\n", argv[0]); return 2; }
  root = argv[1];
  rofs = !strcmp(argv[2], "rofs");
  umask(0);   /* the layer applies the umask of the guest: the host makes what it is told to */
  char file[4096], name[4096];
  snprintf(file, sizeof file, "%s/bin/%s", root, argv[2]);
  snprintf(name, sizeof name, "/bin/%s", argv[2]);
  size_t size, want_size;
  unsigned char *program = slurp(file, &size);
  unsigned char *want = slurp(argv[3], &want_size);
  if (!program || !want) return 2;

  armu_linux_config cfg = ARMU_LINUX_CONFIG_INIT;
  cfg.host = &host;
  armu_linux *run;
  if (armu_linux_new(&cfg, &run) != 0) { fprintf(stderr, "armu_linux_new failed\n"); return 2; }
  const char *const args[] = { name, NULL };
  const char *const envp[] = { NULL };
  struct kept_core *kept = NULL;
  if (from_core) {
    char before[4096];
    size_t core_size, before_size;
    unsigned char *bytes = slurp(from_core, &core_size);
    snprintf(before, sizeof before, "%s.out", from_core);
    unsigned char *printed = slurp(before, &before_size);
    if (!bytes || !printed || !(kept = malloc(sizeof *kept + core_size))) return 2;
    kept->len = core_size;
    memcpy(kept->bytes, bytes, core_size);
    free(bytes);
    emit(printed, before_size);
    free(printed);
    if (armu_linux_exec_core(run, kept->len, core_read, kept) != 0) { fprintf(stderr, "%s\n", armu_linux_message(run)); return 2; }
  } else if (armu_linux_exec(run, program, size, args, envp) != 0) { fprintf(stderr, "%s\n", armu_linux_message(run)); return 2; }

  for (unsigned i = 0; i < workers; i++) {
    const int err = pthread_create(&threads[i], NULL, worker, run);
    if (err) { fprintf(stderr, "pthread_create: %s\n", strerror(err)); return 2; }
  }
  while (armu_linux_workers_attached(run) != workers) sched_yield();
  armu_linux_outcome outcome;
  char ending[512];
  uint64_t cuts = 0;
  for (;;) {
    const int32_t stepped = armu_linux_step(run, every, &outcome);
    if (stop_core && stepped == ARMU_OK && (outcome.kind == ARMU_LINUX_YIELD || outcome.kind == ARMU_LINUX_WAIT)) {
      char printed[4096];
      snprintf(printed, sizeof printed, "%s.out", stop_core);
      memset(core, 0, core_cap);
      core_len = 0;
      const int32_t r = armu_linux_core_write(run, 100, core_sink, NULL, NULL);
      armu_linux_free(run);
      if (r != ARMU_OK || !put_file(stop_core, core, core_len) || !put_file(printed, output, output_len)) { fprintf(stderr, "cannot write %s: %d\n", stop_core, r); return 2; }
      if (output_len > want_size || memcmp(output, want, output_len) != 0) { fprintf(stderr, "%s: the output before the core is not the recorded one\n", argv[2]); return 1; }
      return 0;
    }
    if (stepped == ARMU_OK && every && (outcome.kind == ARMU_LINUX_YIELD || outcome.kind == ARMU_LINUX_WAIT)) {
      if (!cut(&run, &cfg, &kept)) { snprintf(ending, sizeof ending, "stopped: cut %llu failed\n", (unsigned long long) cuts); break; }
      cuts++;
      if (outcome.kind == ARMU_LINUX_YIELD) continue;
    }
    if (stepped != ARMU_OK) { snprintf(ending, sizeof ending, "stopped: step failed with %d\n", stepped); break; }
    if (outcome.kind == ARMU_LINUX_WAIT) {   /* a sleep the host declined: wait for it as the host does */
      host_sleep(NULL, outcome.timeout_ns > 0 ? outcome.timeout_ns : 1000000);
      continue;
    }
    if (outcome.kind == ARMU_LINUX_EXIT) snprintf(ending, sizeof ending, "exit %d\n", outcome.code);
    else if (outcome.kind == ARMU_LINUX_SIGNAL) snprintf(ending, sizeof ending, "stopped: the program was killed by signal %d\n", outcome.signal);
    else snprintf(ending, sizeof ending, "stopped: %s\n", armu_linux_message(run));
    break;
  }
  emit(ending, strlen(ending));
  if (workers) {
    armu_linux_workers_stop(run);
    while (armu_linux_workers_attached(run)) sched_yield();
    for (unsigned i = 0; i < workers; i++) pthread_join(threads[i], NULL);
  }
  armu_linux_free(run);
  free(kept);
  if (every && !stop_core) fprintf(stderr, "%s: %llu cuts\n", argv[2], (unsigned long long) cuts);
  /* A cut test that never cut tests nothing: the program ended before the first cut, or the interval was ignored. */
  if (every && !stop_core && cuts == 0) {
    fprintf(stderr, "%s: no cut was made\n", argv[2]);
    return 1;
  }

  if (output_len == want_size && !memcmp(output, want, want_size)) return 0;
  fprintf(stderr, "%s: output differs from %s\n", argv[2], argv[3]);
  return 1;
}
