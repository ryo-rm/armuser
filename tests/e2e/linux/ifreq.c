#include "sys.h"

int main(int argc, char **argv, char **envp) {
  int fd = sys(NR_socket, 2, 2);
  struct { char name[16]; u64 data[3]; } req = { "lo", { 0 } };
  show("index", sys(NR_ioctl, fd, 0x8933, &req));
  memset(req.name, 'x', 16);
  show("name", sys(NR_ioctl, fd, 0x8910, &req));
  show("padding", req.name[14]);
  show("last", req.name[15]);
  u32 ts[11] = { 0x41 };
  req.data[0] = (u64)ts;
  show("timestamps", sys(NR_ioctl, fd, 0x8946, &req));
  for (int i = 1; i < 11; ++i) show("field", ts[i]);
  memcpy(req.name, "missing", 8);
  show("set flags", sys(NR_ioctl, fd, 0x8914, &req));
  return 0;
}
