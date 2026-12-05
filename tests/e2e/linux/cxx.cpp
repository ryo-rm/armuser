// C++ on musl and libstdc++, linked at run time by the guest's own dynamic linker: static constructors and destructors, exceptions that unwind through
// destructors and cross a shared library, run-time type information, thread-local storage in the program, in a thread and in a library, the standard
// containers, and dlopen. Everything it prints is the same on every run.
#include <dlfcn.h>
#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <exception>
#include <functional>
#include <map>
#include <memory>
#include <mutex>
#include <stdexcept>
#include <string>
#include <thread>
#include <typeinfo>
#include <vector>

struct Noisy {
  const char *name;
  explicit Noisy(const char *n) : name(n) { std::printf("construct %s\n", name); }
  ~Noisy() { std::printf("destroy %s\n", name); }
};

Noisy first("static 1");
Noisy second("static 2");
__attribute__((constructor)) static void early() { std::puts("a constructor attribute runs before main"); }
thread_local int counter = 100;
thread_local Noisy local("thread_local");
static void at_exit_first() { std::puts("atexit registered first"); }
static void at_exit_second() { std::puts("atexit registered second"); }

struct Shape {
  virtual ~Shape() {}
  virtual const char *name() const { return "Shape"; }
};
struct Circle : Shape {
  const char *name() const override { return "Circle"; }
};

static int deep(int n) {
  Noisy frame("frame");
  if (n == 0) throw std::out_of_range("the bottom");
  return deep(n - 1) + 1;
}

static void exceptions() {
  try {
    deep(2);
  } catch (const std::logic_error &e) {
    std::printf("caught as logic_error: %s\n", e.what());
  }
  try {
    try {
      throw std::runtime_error("inner");
    } catch (...) {
      std::puts("rethrowing");
      throw;
    }
  } catch (const std::exception &e) {
    std::printf("caught the rethrown: %s\n", e.what());
  }
  std::exception_ptr saved;
  try {
    throw 7;
  } catch (...) {
    saved = std::current_exception();
  }
  try {
    std::rethrow_exception(saved);
  } catch (int v) {
    std::printf("caught the saved exception: %d\n", v);
  }
  try {
    std::vector<int> v;
    (void) v.at(3);
  } catch (const std::out_of_range &) {
    std::puts("vector::at threw out_of_range");
  }
  try {
    std::string s("abc");
    (void) s.substr(10);
  } catch (const std::out_of_range &) {
    std::puts("string::substr threw out_of_range");
  }
  try {
    throw Circle();
  } catch (const Shape &s) {
    std::printf("caught a %s as a Shape\n", s.name());
  }
}

static void types() {
  Circle circle;
  Shape *shape = &circle;
  std::printf("%s, dynamic_cast to Circle %s\n", shape->name(), dynamic_cast<Circle *>(shape) ? "works" : "fails");
  std::printf("typeid: %s\n", typeid(*shape).name());
  std::printf("typeid of int: %s\n", typeid(int).name());
}

static void containers() {
  std::vector<int> v;
  unsigned x = 12345;
  for (int i = 0; i < 2000; i++) {
    x = x * 1103515245u + 12345u;
    v.push_back((int) (x >> 16) % 1000);
  }
  std::sort(v.begin(), v.end());
  std::printf("sorted: first %d last %d median %d\n", v.front(), v.back(), v[v.size() / 2]);
  std::map<std::string, int> m;
  for (int n : v) m["k" + std::to_string(n % 7)] += n;
  for (const auto &kv : m) std::printf("%s=%d\n", kv.first.c_str(), kv.second);
  std::function<int(int)> twice = [](int n) { return 2 * n; };
  auto shared = std::make_shared<std::string>("shared");
  std::printf("%d %s %ld\n", twice(21), shared->c_str(), shared.use_count());
  char buf[64];
  std::snprintf(buf, sizeof buf, "%.6f %e %g", 22.0 / 7.0, 1e300, 0.1);
  std::puts(buf);
}

static void threads() {
  counter += 1;
  std::mutex mu;
  int total = 0;
  std::thread t([&] {
    counter += 5;   // its own copy
    std::printf("thread_local object %s\n", local.name);   // made here, destroyed when the thread ends
    std::lock_guard<std::mutex> lock(mu);
    total += counter;
    std::printf("thread sees counter %d\n", counter);
  });
  t.join();
  std::printf("main sees counter %d, thread added %d\n", counter, total);
}

static void library() {
  void *none = dlopen("/lib/nonexistent.so", RTLD_NOW);
  std::printf("dlopen of a missing library: %s\n", none ? "opened" : "fails");
  void *h = dlopen("/lib/libcxxplug.so", RTLD_NOW);
  std::printf("dlopen of the library: %s\n", h ? "opened" : dlerror());
  if (!h) return;
  auto add = (int (*)(int, int)) dlsym(h, "plug_add");
  auto calls = (int (*)()) dlsym(h, "plug_calls");
  auto thrower = (void (*)(const char *)) dlsym(h, "plug_throw");
  auto catcher = (int (*)()) dlsym(h, "plug_catch");
  std::printf("dlsym of a missing symbol: %s\n", dlsym(h, "nonexistent") ? "found" : "not found");
  std::printf("plug_add(40, 2) = %d\n", add(40, 2));
  std::printf("plug_calls twice: %d %d\n", calls(), calls());
  std::thread([&] { std::printf("plug_calls in a thread: %d\n", calls()); }).join();
  std::printf("plug_catch = %d\n", catcher());
  try {
    thrower("a std::runtime_error");
  } catch (const std::runtime_error &e) {
    std::printf("caught across the library: %s\n", e.what());
  }
  dlclose(h);
}

int main() {
  std::atexit(at_exit_first);
  std::atexit(at_exit_second);
  std::puts("main");
  std::printf("thread_local in main: %d, object %s\n", counter, local.name);
  exceptions();
  types();
  containers();
  threads();
  library();
  std::puts("main returns");
  return 0;
}
