// Kernel option matrix, including options outside the run. Each row gives the family, type, level and option,
// then set/get results for empty, byte and full values. A final result compares a readable setting after accept
// with the listener (0 equal, 1 changed, negative errno on failure). No option contents leave the process.
#include "sys.h"

int main(int argc, char **argv, char **envp) {
  int levels[] = { 0, 1, 6, 17, 41 };
  int families[] = { 1, 2, 10 }, types[] = { 1, 2, 5 };
  for (int f = 0; f < 3; f++) {
    int family = families[f];
    for (int t = 0; t < (family == 1 ? 3 : 2); t++) {
      int type = types[t];
      for (int i = 0; i < 5; i++) {
        int level = levels[i];
        if (family == 1 && level != 1) continue;
        for (int opt = 0; opt <= 80; opt++) {
          num(family); say(" "); num(type); say(" "); num(level); say(" "); num(opt);
          for (int j = 0; j < 3; j++) {
            int fd = sys(NR_socket, family, type);
            int size = j == 2 ? 4 : j;
            int val[4] = { 1 };
            if (j == 2 && level == 1 && (opt == 20 || opt == 21 || opt == 66 || opt == 67)) size = 16;
            if (j == 2 && level == 1 && opt == 13) size = 8;
            if (level == 6 && opt == 2) val[0] = 1000;
            if (level == 6 && opt == 13) val[0] = 0x6f6e6572;
            if (level == 0 && opt == 1) val[0] = 16;
            int result = sys(NR_setsockopt, fd, level, opt, val, size);
            int before[8] = { 0 }, len = sizeof before;
            int get = sys(NR_getsockopt, fd, level, opt, before, &len);
            say(" "); num(result); say(" "); num(get);
            if (type != 2 && j == 2 && !result && !get) {
              u8 addr[28] = { family, 0, 0, 0, 127, 0, 0, 1, [23] = 1 };
              int n = family == 1 ? 8 : family == 2 ? 16 : 28, client = sys(NR_socket, family, type | 04000);
              int r = sys(200, fd, addr, n);
              if (!r) r = sys(201, fd, 1);
              if (!r) r = sys(NR_getsockname, fd, addr, &n);
              if (!r) sys(NR_connect, client, addr, n);
              sys(NR_fcntl, fd, F_SETFL, 04000);
              int peer = r ? r : sys(202, fd);
              int after[8] = { 0 }, m = sizeof after;
              int changed = peer < 0 ? peer : sys(NR_getsockopt, peer, level, opt, after, &m);
              if (!changed) {
                changed = m != len;
                for (int k = 0; k < 8; k++) changed |= after[k] != before[k];
              }
              say(" "); num(changed);
              sys(NR_close, peer);
              sys(NR_close, client);
            }
            sys(NR_close, fd);
          }
          end();
        }
      }
    }
  }
  return 0;
}
