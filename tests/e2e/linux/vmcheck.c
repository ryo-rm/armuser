#include "sys.h"

enum { NR_process_vm_readv = 270, NR_process_vm_writev = 271 };
struct vector { void *base; u64 len; };

int main(int argc, char **argv, char **envp) {
  char c;
  struct vector zero = { 0 }, one = { &c, 1 };
  for (int n = NR_process_vm_readv; n <= NR_process_vm_writev; ++n) {
    show("flags", sys(n, 0, 0, 0, 0, 0, 1));
    show("empty local", sys(n, -1, &zero, 1, 1, 1025, 0));
    show("bad local", sys(n, -1, 1, 1, 0, 0, 0));
    show("empty remote", sys(n, -1, &one, 1, &zero, 1, 0));
    show("bad remote", sys(n, -1, &one, 1, 1, 1, 0));
    show("remote count", sys(n, -1, &one, 1, &one, 1025, 0));
    show("no process", sys(n, 0x7fffffff, &one, 1, &one, 1, 0));
  }
  return 0;
}
