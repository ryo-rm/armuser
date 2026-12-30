#include "sys.h"

int main(int argc, char **argv, char **envp) {
  show("create missing", sys(NR_openat, AT_FDCWD, "/work/new", O_CREAT | O_DIRECTORY, 0600));
  show("missing parent", sys(NR_openat, AT_FDCWD, "/absent/new", O_CREAT | O_DIRECTORY, 0600));
  show("create existing", sys(NR_openat, AT_FDCWD, "/dir", O_CREAT | O_DIRECTORY, 0600));
  show("trailing slash", sys(NR_openat, AT_FDCWD, "/dir/", O_CREAT | O_DIRECTORY, 0600));
  show("invalid dirfd", sys(NR_openat, -1, "new", O_CREAT | O_DIRECTORY, 0600));
  show("nofollow directory link", sys(NR_openat, AT_FDCWD, "/dirlink", O_NOFOLLOW | O_DIRECTORY));
  show("nofollow file link", sys(NR_openat, AT_FDCWD, "/link", O_NOFOLLOW | O_DIRECTORY));
  show("nofollow alone", sys(NR_openat, AT_FDCWD, "/link", O_NOFOLLOW));
  return 0;
}
