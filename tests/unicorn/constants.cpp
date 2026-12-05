// Compares every constant of include/armuser/compat/unicorn.h with the upstream Unicorn headers (build/ext, fetched by the fixture unicorn_fetched) at compile time.
// CMake lists the names from our header. Both headers go into one translation unit, each in a namespace of its own: armu_uc_renames.inc renames the functions
// in the upstream header (one C function cannot have two types), armu_uc_constants.inc holds ARMU_UC_CONST(name) for each constant, and armu_uc_undefs.inc
// removes the upstream macros our header defines again.
#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

namespace upstream {
#include "armu_uc_renames.inc"
#include "unicorn-unicorn.h"
#define ARMU_UC_CONST(name) static const long long value_##name = (long long) (name);
#include "armu_uc_constants.inc"
#undef ARMU_UC_CONST
}  // namespace upstream
#include "armu_uc_undefs.inc"

namespace ours {
#include "armuser/compat/unicorn.h"
#define ARMU_UC_CONST(name) static_assert(upstream::value_##name == (long long) (name), #name " differs from upstream");
#include "armu_uc_constants.inc"
#undef ARMU_UC_CONST
}  // namespace ours

#define ARMU_UC_LAYOUT(type, field) \
  static_assert(sizeof(upstream::type) == sizeof(ours::type) && offsetof(upstream::type, field) == offsetof(ours::type, field), #type " differs from upstream")
ARMU_UC_LAYOUT(uc_mem_region, perms);
ARMU_UC_LAYOUT(uc_arm64_cp_reg, val);
ARMU_UC_LAYOUT(uc_arm64_cp_reg, op2);
static_assert(sizeof(upstream::uc_hook) == sizeof(ours::uc_hook), "uc_hook differs from upstream");
