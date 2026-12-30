#include "sys.h"

enum { NOREPLACE = 1, EXCHANGE = 2 };

static long move(const char *from, const char *to, u64 flags) {
  return sys(NR_renameat2, AT_FDCWD, from, AT_FDCWD, to, flags);
}

int main(int argc, char **argv, char **envp) {
  show("target with slash", move("/file.txt", "/dir/", NOREPLACE));
  show("target link", move("/file.txt", "/loop", NOREPLACE));
  show("missing source", move("/absent", "/dir/", NOREPLACE));
  show("missing exchange source", move("/absent", "/dir", EXCHANGE));
  show("missing exchange target", move("/dir", "/absent", EXCHANGE));
  show("exchange same name", move("/dir", "/dir", EXCHANGE));
  show("upper flag bits", move("/file.txt", "/work/new", (1ul << 32) | NOREPLACE));
  show("no replacement", move("/dir", "/work/new", NOREPLACE));
  return 0;
}
