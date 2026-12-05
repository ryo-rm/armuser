/* The helper macros the upstream Unicorn unit tests use, written for this harness (the upstream helper header is not fetched).
   OK(call): the call returns UC_ERR_OK. uc_assert_err(expect, call): the call returns expect. LEINT64(x): x read as little-endian. */
#ifndef ARMUSER_UNICORN_TEST_H
#define ARMUSER_UNICORN_TEST_H
#include <inttypes.h>
#include <stdlib.h>
#include <string.h>
#include "acutest.h"
#include "unicorn/unicorn.h"

#define uc_assert_err(expect, call)                                                                    \
  do {                                                                                                 \
    uc_err err_ = (call);                                                                              \
    if (!TEST_CHECK(err_ == (expect))) TEST_MSG("%s: %s, want %s", #call, uc_strerror(err_), uc_strerror(expect)); \
  } while (0)
#define OK(call) uc_assert_err(UC_ERR_OK, call)

#if !defined(__BYTE_ORDER__) || __BYTE_ORDER__ != __ORDER_LITTLE_ENDIAN__
#error "the harness runs on little-endian hosts"
#endif
#define LEINT32(x) (x)
#define LEINT64(x) (x)
#endif
