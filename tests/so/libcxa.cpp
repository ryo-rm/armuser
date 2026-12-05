#include "cx.h"
#include "so.h"

int cx_catch(int x) {
  try {
    cx_throw(x);
  } catch (const Err &e) {
    return e.code + 1;
  }
  return 0;
}

namespace {
struct Noisy {
  Noisy() { so_note(30); }
};
Noisy noisy;
}
