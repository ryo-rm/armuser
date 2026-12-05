// What the tests of linux/files.cpp define and the tests of other groups use.
#pragma once
#include "../linux_fixture.h"

// The memory of a process whose guest loops until the budget of host memory runs out, and the bss its guest keeps its words in.
constexpr uint64_t kSmallMemory = 5ull << 20, kBss = 0x401000;
