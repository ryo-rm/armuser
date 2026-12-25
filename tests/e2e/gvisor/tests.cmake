# passing.txt and passing-<host platform>.txt name the cases that pass, one "binary Suite.Case" a line: a case of them that does not
# pass fails the test, and so does a case outside them that passes. unstable.txt names the cases whose outcome differs between runs, which are not held.
armu_fetch(gvisor_fetched gvisor-804a321515750e96.tar.gz https://github.com/gvisor/gvisor/archive/804a321515750e9662378e9983af1a0fd41adf1a.tar.gz
  1f17a287053af6429e9c4ed098ccba4ccc556ff5b8c8348947a71de4ff167f20)  # Apache-2.0
armu_fetch(gvisor_fetched abseil-cpp-20260817.0.tar.gz https://github.com/abseil/abseil-cpp/releases/download/20260817.0/abseil-cpp-20260817.0.tar.gz
  f7e05179df39c45434cad433f5783840bb3788ef322976f9138bc6b72b3a107d)  # Apache-2.0
armu_fetch(gvisor_fetched googletest-1.18.0.tar.gz https://github.com/google/googletest/releases/download/v1.18.0/googletest-1.18.0.tar.gz
  6e3191c1455468b3fc35a417fb565c1c5071aee1b7e7f85e30cf48a98d37d8b5)  # BSD-3-Clause
armu_fetch(gvisor_fetched benchmark-1.10.0.tar.gz https://github.com/google/benchmark/archive/refs/tags/v1.10.0.tar.gz
  acc5c7c0fbed855c4aaa2d7c3c36fb82b0c15c28f4e151e3f679c2fc0aa404af)  # Apache-2.0
armu_fetch(gvisor_fetched rules_cc-0.2.25.tar.gz https://github.com/bazelbuild/rules_cc/releases/download/0.2.25/rules_cc-0.2.25.tar.gz
  bd7124a844d0403b4b353bcea34d6c8b2ba88dc26881c26c9ee668da89b71846)  # Apache-2.0
armu_fetch(gvisor_fetched bazel-9.3.3-runfiles.h https://raw.githubusercontent.com/bazelbuild/bazel/9.3.3/tools/cpp/runfiles/runfiles.h
  80cbdbdb3662b12de206f854bb35184396de328620ea3d6a4c1578bde5836900)  # Apache-2.0
# Test inputs only (glibc LGPL-2.1-or-later, libgcc and libstdc++ GPL-3.0-or-later with the
# runtime exception, the kernel headers GPL-2.0-only with the system call note), and bash (GPL-3.0-or-later), which a script of the tests names.
set(debian https://snapshot.debian.org/archive/debian/20261201T023649Z/pool/main)
armu_fetch(gvisor_fetched libc6-dev_2.41-12+deb13u5_arm64.deb ${debian}/g/glibc/libc6-dev_2.41-12+deb13u5_arm64.deb
  ff13ef61799ef4a9526a9e9568a8b91311f25f4211ea2ab1dd63028c000b0451)
armu_fetch(gvisor_fetched libgcc-14-dev_14.2.0-19_arm64.deb ${debian}/g/gcc-14/libgcc-14-dev_14.2.0-19_arm64.deb
  64b8ebc7182a69aa9525df6eab5e7eb849b947e350d821549f8a8a3e9b19e5ba)
armu_fetch(gvisor_fetched libstdc++-14-dev_14.2.0-19_arm64.deb ${debian}/g/gcc-14/libstdc++-14-dev_14.2.0-19_arm64.deb
  8760122d044cd8eb8c69426311d6b5ce7bb8f0f76e9cda1944d153ae878138f8)
armu_fetch(gvisor_fetched linux-libc-dev_6.12.117-1_all.deb ${debian}/l/linux/linux-libc-dev_6.12.117-1_all.deb
  8b4848725a2705e5b1612f2135c44300716690ba762368ab87df127e9a5ed416)
armu_fetch(gvisor_fetched bash-static_5.2.37-2+b11_arm64.deb ${debian}/b/bash/bash-static_5.2.37-2%2Bb11_arm64.deb
  00f613f38a23124918b11781697ecc2b0c1e2cf3d461493dcc7b54ee11f6e138)

if(NOT ARMU_LLVM_BIN OR NOT EXISTS ${ARMU_LLVM_BIN}/clang)
  message(FATAL_ERROR "ARMUSER_GVISOR_SYSCALLS needs the clang and lld of Emscripten on the PATH")
endif()
set(ARMU_GVISOR_DIR ${PROJECT_BINARY_DIR}/gvisor)
add_test(NAME gvisor_build COMMAND ${CMAKE_COMMAND} -DLLVM_BIN=${ARMU_LLVM_BIN} -DTOOLS_BIN=${ARMU_SDK_LLVM_BIN} -DEXT=${ARMU_EXT} -DBUSYBOX=${ARMU_BUSYBOX}
  -DOUT=${ARMU_GVISOR_DIR} -DGENERATOR=${CMAKE_GENERATOR} -P ${CMAKE_CURRENT_LIST_DIR}/build.cmake)
set_tests_properties(gvisor_build PROPERTIES LABELS gvisor-syscalls FIXTURES_REQUIRED "gvisor_fetched;busybox_fetched" FIXTURES_SETUP gvisor_built
  TIMEOUT 3600 PROCESSORS 4)

set(ARMU_GVISOR_CASES "15627 fdfd9b1bc0f0347fc0318ed5fe15458755e04ddc1f6acad039ee78bcfb250ec6")
function(armu_gvisor_test name file fixtures)
  add_test(NAME ${name} COMMAND ${ARMU_PNPM} exec vitest run --project integration test/integration/${file} --reporter=verbose
    WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/linux)
  set_tests_properties(${name} PROPERTIES LABELS "gvisor-syscalls;javascript" FIXTURES_REQUIRED "${fixtures}" TIMEOUT 14400
    ENVIRONMENT "ARMUSER_GVISOR_DIR=${ARMU_GVISOR_DIR};ARMUSER_GVISOR_CASES=${ARMU_GVISOR_CASES};${ARGN}")
endfunction()
armu_gvisor_test(gvisor_discovery gvisor_discovery.test.mjs "built;gvisor_built" "ARMUSER_GVISOR_SHARD=1/1")
set_property(TEST gvisor_discovery PROPERTY FIXTURES_SETUP gvisor_listed)
set(shards 16)
foreach(shard RANGE 1 ${shards})
  armu_gvisor_test(gvisor_syscalls_${shard} gvisor_syscalls.test.mjs "built;gvisor_listed" "ARMUSER_GVISOR_SHARD=${shard}/${shards}")
endforeach()
