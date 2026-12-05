// The library the C++ test program (cxx.cpp) loads with dlopen: a constructor and a destructor, a thread-local counter, and a function that throws.
#include <cstdio>
#include <stdexcept>
#include <string>

namespace {
struct Init {
  Init() { std::puts("plug: constructor"); }
  ~Init() { std::puts("plug: destructor"); }
} init;
thread_local int calls = 10;
}  // namespace

extern "C" int plug_add(int a, int b) { return a + b; }
extern "C" int plug_calls() { return ++calls; }
extern "C" void plug_throw(const char *what) { throw std::runtime_error(std::string("from the library: ") + what); }
// Catches inside the library what it throws itself.
extern "C" int plug_catch() {
  try {
    throw 42;
  } catch (int v) {
    return v;
  }
}
