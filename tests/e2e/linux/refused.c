// Calls of administration and privilege, made by a process without privilege: the kernel refuses each with an errno and the program goes on.
#include "sys.h"

enum {
  NR_lookup_dcookie = 18, NR_umount2 = 39, NR_mount = 40, NR_pivot_root = 41, NR_chroot = 51, NR_vhangup = 58, NR_quotactl = 60, NR_acct = 89,
  NR_unshare = 97, NR_kexec_load = 104, NR_init_module = 105, NR_delete_module = 106, NR_clock_settime = 112, NR_syslog = 116, NR_ptrace = 117,
  NR_reboot = 142, NR_setgid = 144, NR_setuid = 146, NR_sethostname = 161, NR_setdomainname = 162, NR_settimeofday = 170, NR_adjtimex = 171,
  NR_add_key = 217, NR_request_key = 218, NR_keyctl = 219, NR_swapon = 224, NR_swapoff = 225, NR_perf_event_open = 241, NR_fanotify_init = 262,
  NR_name_to_handle_at = 264, NR_open_by_handle_at = 265, NR_clock_adjtime = 266, NR_setns = 268, NR_finit_module = 273, NR_seccomp = 277,
  NR_bpf = 280, NR_userfaultfd = 282, NR_pkey_mprotect = 288, NR_pkey_alloc = 289, NR_pkey_free = 290, NR_kexec_file_load = 294,
  NR_open_tree = 428, NR_move_mount = 429, NR_fsopen = 430, NR_get_mempolicy = 236, NR_set_mempolicy = 237,
  NR_mbind = 235, NR_inotify_init1 = 26, NR_io_setup = 0, NR_kcmp = 272, NR_remap_file_pages = 234, NR_process_vm_readv = 270,
};

int main(int argc, char **argv, char **envp) {
  sys(NR_setgid, 65534);
  sys(NR_setuid, 65534);
  static u64 buf[64];
  static char page[8192] __attribute__((aligned(4096)));
  static struct timespec now = { 2000000000, 0 };
  show("chroot", sys(NR_chroot, "/dir"));
  show("mount", sys(NR_mount, "none", "/dir", "tmpfs", 0, 0));
  show("umount2", sys(NR_umount2, "/dir", 0));
  show("pivot_root", sys(NR_pivot_root, "/dir", "/dir"));
  show("unshare CLONE_NEWNS", sys(NR_unshare, 0x20000));
  show("setns of a bad descriptor", sys(NR_setns, 100, 0));
  show("syslog read all", sys(NR_syslog, 3, page, 16));
  show("ptrace attach to the first process", sys(NR_ptrace, 16, 1, 0, 0));
  show("swapon", sys(NR_swapon, "/dir/none", 0));
  show("swapoff", sys(NR_swapoff, "/dir/none"));
  show("reboot", sys(NR_reboot, 0xfee1dead, 672274793, 0x01234567, 0));
  show("init_module", sys(NR_init_module, buf, 8, ""));
  show("delete_module", sys(NR_delete_module, "none", 0));
  show("finit_module", sys(NR_finit_module, 100, "", 0));
  show("kexec_load", sys(NR_kexec_load, 0, 0, 0, 0));
  show("acct", sys(NR_acct, 0));
  show("sethostname", sys(NR_sethostname, "x", 1));
  show("setdomainname", sys(NR_setdomainname, "x", 1));
  show("settimeofday", sys(NR_settimeofday, &now, 0));
  show("clock_settime", sys(NR_clock_settime, 0, &now));
  show("vhangup", sys(NR_vhangup));
  show("lookup_dcookie", sys(NR_lookup_dcookie, 0, page, 16));
  
  show("userfaultfd", sys(NR_userfaultfd, 0));
  show("io_uring_setup", sys(NR_io_uring_setup, 4, buf));
  show("fanotify_init", sys(NR_fanotify_init, 0, 0));
  show("open_tree clone", sys(NR_open_tree, AT_FDCWD, "/dir", 1));
  show("move_mount", sys(NR_move_mount, AT_FDCWD, "/dir", AT_FDCWD, "/dir", 0));
  show("fsopen", sys(NR_fsopen, "tmpfs", 0));
  show("seccomp of an unknown operation", sys(NR_seccomp, 100, 0, 0));
  show("pkey_alloc", sys(NR_pkey_alloc, 0, 0));
  show("pkey_free", sys(NR_pkey_free, 1));
  show("pkey_mprotect with no key", sys(NR_pkey_mprotect, page, 4096, 3, -1));
  show("pkey_mprotect with a key", sys(NR_pkey_mprotect, page, 4096, 3, 1));
  show("remap_file_pages of anonymous memory", sys(NR_remap_file_pages, page, 4096, 0, 0, 0));
  return 0;
}
