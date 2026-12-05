#include "cx.h"
#include "so.h"

void cx_throw(int x) { throw Err{x}; }

namespace {
struct Noisy {
  Noisy() { so_note(40); }
};
Noisy noisy;
}
