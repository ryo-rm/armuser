cmake_minimum_required(VERSION 4.0)
set(CMAKE_SYSTEM_NAME Linux)
set(CMAKE_SYSTEM_PROCESSOR aarch64)
project(suites NONE)
include(FetchContent)
if(NOT EXISTS "${ARMUSER_LLVM_BIN}/clang")
  message(FATAL_ERROR "Set ARMUSER_LLVM_BIN to the directory of the SDK's clang and lld")
endif()

set(sysroot ${CMAKE_BINARY_DIR}/sysroot)
set(tools ${CMAKE_BINARY_DIR}/tools)
set(work ${CMAKE_BINARY_DIR}/work)
set(debian https://snapshot.debian.org/archive/debian/20261201T023649Z/pool/main)
FetchContent_Declare(libc6_dev URL ${debian}/g/glibc/libc6-dev_2.41-12+deb13u5_arm64.deb
  URL_HASH SHA256=ff13ef61799ef4a9526a9e9568a8b91311f25f4211ea2ab1dd63028c000b0451 DOWNLOAD_NO_EXTRACT TRUE DOWNLOAD_NAME package.deb)
FetchContent_Declare(libgcc_dev URL ${debian}/g/gcc-14/libgcc-14-dev_14.2.0-19_arm64.deb
  URL_HASH SHA256=64b8ebc7182a69aa9525df6eab5e7eb849b947e350d821549f8a8a3e9b19e5ba DOWNLOAD_NO_EXTRACT TRUE DOWNLOAD_NAME package.deb)
FetchContent_Declare(libstdcxx_dev URL ${debian}/g/gcc-14/libstdc++-14-dev_14.2.0-19_arm64.deb
  URL_HASH SHA256=8760122d044cd8eb8c69426311d6b5ce7bb8f0f76e9cda1944d153ae878138f8 DOWNLOAD_NO_EXTRACT TRUE DOWNLOAD_NAME package.deb)
FetchContent_Declare(linux_libc_dev URL ${debian}/l/linux/linux-libc-dev_6.12.117-1_all.deb
  URL_HASH SHA256=8b4848725a2705e5b1612f2135c44300716690ba762368ab87df127e9a5ed416 DOWNLOAD_NO_EXTRACT TRUE DOWNLOAD_NAME package.deb)
FetchContent_Declare(bash URL ${debian}/b/bash/bash-static_5.2.37-2%2Bb11_arm64.deb
  URL_HASH SHA256=00f613f38a23124918b11781697ecc2b0c1e2cf3d461493dcc7b54ee11f6e138 DOWNLOAD_NO_EXTRACT TRUE DOWNLOAD_NAME package.deb)
FetchContent_Declare(busybox URL https://dl-cdn.alpinelinux.org/alpine/v3.24/main/aarch64/busybox-static-1.37.0-r35.apk
  URL_HASH SHA256=dccb891593802ade9f50584c5f88f1e7f3899e34bb13b4c5d9c56ee37441b0f8 DOWNLOAD_NO_EXTRACT TRUE DOWNLOAD_NAME busybox.apk)
FetchContent_MakeAvailable(libc6_dev libgcc_dev libstdcxx_dev linux_libc_dev bash busybox)
foreach(pkg libc6_dev libgcc_dev libstdcxx_dev linux_libc_dev bash)
  file(ARCHIVE_EXTRACT INPUT ${${pkg}_SOURCE_DIR}/package.deb DESTINATION ${${pkg}_BINARY_DIR} PATTERNS data.tar.xz)
  file(ARCHIVE_EXTRACT INPUT ${${pkg}_BINARY_DIR}/data.tar.xz DESTINATION ${sysroot})
endforeach()

file(MAKE_DIRECTORY ${tools})
file(CREATE_LINK ${ARMUSER_LLVM_BIN}/clang ${tools}/clang++ SYMBOLIC)
file(CREATE_LINK ${ARMUSER_LLVM_BIN}/lld ${tools}/ld.lld SYMBOLIC)
foreach(tool llvm-ar llvm-ranlib llvm-strip)
  file(CREATE_LINK ${ARMUSER_LLVM_BIN}/${tool} ${tools}/${tool} SYMBOLIC)
endforeach()
set(CMAKE_C_COMPILER ${ARMUSER_LLVM_BIN}/clang)
set(CMAKE_ASM_COMPILER ${CMAKE_C_COMPILER})
set(CMAKE_CXX_COMPILER ${tools}/clang++)
set(CMAKE_AR ${tools}/llvm-ar)
set(CMAKE_RANLIB ${tools}/llvm-ranlib)
foreach(lang C CXX ASM)
  set(CMAKE_${lang}_FLAGS_INIT "--target=aarch64-linux-gnu --sysroot=${sysroot} --no-default-config")
endforeach()
string(APPEND CMAKE_CXX_FLAGS_INIT " -stdlib=libstdc++ -O1 -ffunction-sections -fdata-sections")
set(CMAKE_EXE_LINKER_FLAGS_INIT "--ld-path=${tools}/ld.lld --rtlib=libgcc --unwindlib=libgcc -static -s -Wl,--gc-sections,--threads=1")
enable_language(C CXX ASM)

# An apk contains concatenated gzip streams, which file(ARCHIVE_EXTRACT) stops in.
execute_process(COMMAND tar -xzf ${busybox_SOURCE_DIR}/busybox.apk -C ${busybox_BINARY_DIR} bin/busybox.static COMMAND_ERROR_IS_FATAL ANY)

# Make cannot represent colon-separated case names in test_prep targets.
set(CMAKE_SKIP_TEST_PREP_TARGETS ON)
option(BUILD_TESTING "Register the cases with their kernel verdicts" ON)
if(BUILD_TESTING)
  enable_testing()
endif()
find_program(node node REQUIRED)
set(ARMUSER_RUN "${CMAKE_SOURCE_DIR}/../../packages/linux/dist/host-node/run.js" CACHE FILEPATH "Linux command under test")
file(REMOVE_RECURSE ${work})
include(expect.cmake)

set(gvisor_revision 804a321515750e9662378e9983af1a0fd41adf1a)
FetchContent_Declare(gvisor URL https://github.com/gvisor/gvisor/archive/${gvisor_revision}.tar.gz
  URL_HASH SHA256=1f17a287053af6429e9c4ed098ccba4ccc556ff5b8c8348947a71de4ff167f20 EXCLUDE_FROM_ALL)  # Apache-2.0
FetchContent_Declare(abseil URL https://github.com/abseil/abseil-cpp/releases/download/20260817.0/abseil-cpp-20260817.0.tar.gz
  URL_HASH SHA256=f7e05179df39c45434cad433f5783840bb3788ef322976f9138bc6b72b3a107d EXCLUDE_FROM_ALL)  # Apache-2.0
FetchContent_Declare(googletest URL https://github.com/google/googletest/releases/download/v1.18.0/googletest-1.18.0.tar.gz
  URL_HASH SHA256=6e3191c1455468b3fc35a417fb565c1c5071aee1b7e7f85e30cf48a98d37d8b5 EXCLUDE_FROM_ALL)  # BSD-3-Clause
FetchContent_Declare(benchmark URL https://github.com/google/benchmark/archive/refs/tags/v1.10.0.tar.gz
  URL_HASH SHA256=acc5c7c0fbed855c4aaa2d7c3c36fb82b0c15c28f4e151e3f679c2fc0aa404af EXCLUDE_FROM_ALL)  # Apache-2.0
FetchContent_Declare(rules_cc URL https://github.com/bazelbuild/rules_cc/releases/download/0.2.25/rules_cc-0.2.25.tar.gz
  URL_HASH SHA256=bd7124a844d0403b4b353bcea34d6c8b2ba88dc26881c26c9ee668da89b71846 SOURCE_DIR ${FETCHCONTENT_BASE_DIR}/rules_cc)  # Apache-2.0
FetchContent_Declare(runfiles URL https://raw.githubusercontent.com/bazelbuild/bazel/9.3.3/tools/cpp/runfiles/runfiles.h
  URL_HASH SHA256=80cbdbdb3662b12de206f854bb35184396de328620ea3d6a4c1578bde5836900 DOWNLOAD_NO_EXTRACT TRUE)  # Apache-2.0
set(ltp_revision 20260930)
FetchContent_Declare(ltp URL https://github.com/linux-test-project/ltp/releases/download/${ltp_revision}/ltp-full-${ltp_revision}.tar.xz
  URL_HASH SHA256=b9837481134fa6eabce91c2fba57d96695f81360468f83e11e6982584ad4d29d)  # GPL-2.0: a test input

# Keep the other suite's programs out of each private copy and kernel RAM disk.
function(add_suite suite root)
  foreach(d bin sbin usr/bin usr/sbin etc tmp var/tmp root opt proc sys dev/shm)
    file(MAKE_DIRECTORY ${root}/${d})
  endforeach()
  execute_process(COMMAND chmod 1777 ${root}/tmp ${root}/var/tmp ${root}/dev/shm COMMAND_ERROR_IS_FATAL ANY)
  file(COPY_FILE ${busybox_BINARY_DIR}/bin/busybox.static ${root}/bin/busybox ONLY_IF_DIFFERENT)
  file(COPY_FILE ${sysroot}/usr/bin/bash-static ${root}/bin/bash ONLY_IF_DIFFERENT)
  foreach(applet IN ITEMS awk basename cat chmod chown cp cut date dd df dirname echo env expr false find grep head hostname id ip kill ln ls mkdir mke2fs
      mkfs.ext2 mknod mkswap mktemp mount mv od ps pwd readlink rm rmdir sed seq sh sleep sort stat sync tail tar tee test timeout touch tr true umount uname
      uniq wc which xargs)
    file(CREATE_LINK busybox ${root}/bin/${applet} SYMBOLIC)
  endforeach()
  file(WRITE ${root}/etc/passwd "root:x:0:0:root:/root:/bin/sh\nnobody:x:65534:65534:nobody:/nonexistent:/bin/false\nbin:x:1:1:bin:/bin:/bin/false\ndaemon:x:2:2:daemon:/usr/sbin:/bin/false\n")
  file(WRITE ${root}/etc/group "root:x:0:\nbin:x:1:\ndaemon:x:2:\nnogroup:x:65534:\nnobody:x:65533:\nusers:x:100:\n")
  file(WRITE ${root}/etc/nsswitch.conf "passwd: files\ngroup: files\nhosts: files\n")
  file(WRITE ${root}/etc/hosts "127.0.0.1 localhost\n::1 localhost\n")
  set(launch ${node} ${CMAKE_SOURCE_DIR}/case.ts ${root} ${work} ${node} ${ARMUSER_RUN} --root @ROOT@ --memory 1G)
  add_subdirectory(${suite})
endfunction()
add_suite(gvisor ${CMAKE_BINARY_DIR}/root)
add_suite(ltp ${CMAKE_BINARY_DIR}/ltp/root)
