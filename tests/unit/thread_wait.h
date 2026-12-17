#pragma once
#include <chrono>
#include <condition_variable>
#include <mutex>

inline bool skipped_for_cores = false;

inline int thread_test_result(int result) {
#ifdef ARMU_SKIP_RETURN_CODE
  if (result == 0 && skipped_for_cores) return ARMU_SKIP_RETURN_CODE;
#endif
  return result;
}

// Block instead of spinning on Emscripten's yield, which calls the JavaScript clock on every worker.
class Progress {
  std::mutex mutex;
  std::condition_variable changed;
  int value;

public:
  explicit Progress(int initial = 0) : value(initial) {}

  int load() {
    std::lock_guard lock(mutex);
    return value;
  }
  void set(int next) {
    std::lock_guard lock(mutex);
    value = next;
    changed.notify_all();
  }
  void advance() {
    std::lock_guard lock(mutex);
    ++value;
    changed.notify_all();
  }
  void wait_until(int target, std::chrono::steady_clock::time_point deadline) {
    std::unique_lock lock(mutex);
    changed.wait_until(lock, deadline, [&] { return value >= target; });
  }
  void wait(int target) {
    std::unique_lock lock(mutex);
    changed.wait(lock, [&] { return value >= target; });
  }
};

template<class Pending>
void wait_while(Pending pending) {
  std::mutex mutex;
  std::condition_variable changed;
  std::unique_lock lock(mutex);
  while (pending()) changed.wait_for(lock, std::chrono::milliseconds(1));
}
