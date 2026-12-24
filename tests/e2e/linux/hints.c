// The flags and advice of memory calls that are hints: a kernel takes them and the mapping is as without them.
#include "sys.h"

enum { NR_mlock = 228, NR_munlock = 229, NR_msync_ = 227 };

static void mapping(const char *what, long flags, long prot) {
  long r = sys(NR_mmap, 0, 65536, prot, flags, -1, 0);
  label(what);
  if (r < 0 && r > -4096) result(r); else say("mapped");
  end();
}

int main(int argc, char **argv, char **envp) {
  mapping("MAP_POPULATE", 0x22 | 0x8000, 3);
  mapping("MAP_LOCKED", 0x22 | 0x2000, 3);
  mapping("MAP_NONBLOCK", 0x22 | 0x10000, 3);
  mapping("MAP_STACK", 0x22 | 0x20000, 3);
  mapping("MAP_GROWSDOWN", 0x22 | 0x100, 3);
  mapping("MAP_SYNC of a private mapping", 0x22 | 0x80000, 3);
  mapping("an unknown flag", 0x22 | 0x200000, 3);
  mapping("an unknown flag with MAP_SHARED_VALIDATE", 0x23 | 0x200000, 3);
  mapping("an unknown protection bit", 0x22, 3 | 0x400);
  mapping("PROT_BTI", 0x22, 3 | 0x10);
  show("mmap fixed above the address space", sys(NR_mmap, 1ul << 48, 4096, 3, 0x32, -1, 0));
  long at = sys(NR_mmap, 0, 65536, 3, 0x22, -1, 0);
  show("mprotect of an unknown bit", sys(NR_mprotect, at, 4096, 0x400));
  show("mprotect PROT_GROWSDOWN of an ordinary mapping", sys(NR_mprotect, at, 4096, 0x01000001));
  static const int advice[] = { 0, 1, 2, 3, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 20, 21, 1000 };
  for (u64 i = 0; i < sizeof advice / sizeof advice[0]; i++) {
    label("madvise");
    num(advice[i]);
    say(" ");
    result(sys(NR_madvise, at, 4096, advice[i]));
    end();
  }
  show("msync MS_INVALIDATE", sys(227, at, 4096, 2));
  show("mremap MREMAP_DONTUNMAP without MREMAP_MAYMOVE", sys(NR_mremap, at, 4096, 4096, 4));
  show("mlock", sys(NR_mlock, at, 4096));
  show("munlock", sys(NR_munlock, at, 4096));
  return 0;
}
