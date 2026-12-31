# The tests, the examples and the WebAssembly modules, included by CMakeLists.txt for the top-level project when BUILD_TESTING is on.
# CMake builds the tests. The libraries they link are the Rust crates in crates/, built by cargo with the toolchain of rust-toolchain.toml.
enable_language(CXX)
set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

include(${PROJECT_SOURCE_DIR}/cmake/fetch.cmake)
if(EMSCRIPTEN AND (NOT ARMUSER_WASI_TESTS OR NOT CMAKE_CROSSCOMPILING_EMULATOR))
  include(${PROJECT_SOURCE_DIR}/cmake/wasmtime.cmake)
endif()

# The tests need the libraries built: `ctest` builds everything first, so that it also runs cargo.
# One job under Emscripten: two emcc processes that build the same system library at once can fail on the lock of a cold cache. The presets say the same (jobs).
set(ARMU_BUILD_JOBS 2)
if(EMSCRIPTEN)
  set(ARMU_BUILD_JOBS 1)
endif()
add_test(NAME build COMMAND ${CMAKE_COMMAND} --build ${PROJECT_BINARY_DIR} --parallel ${ARMU_BUILD_JOBS})
set_tests_properties(build PROPERTIES FIXTURES_SETUP built TIMEOUT 3000 PROCESSORS 2)

# -O3 is a compile option and not CMAKE_BUILD_TYPE: Emscripten gives that flag set to every link too, which would turn the runtime assertions of the tests off.
add_compile_options(-O3 -fno-strict-aliasing -Wall -Wextra)

set(ARMU_TEST_ENTRIES --cfg=armuser_test_entries)
if(NOT EMSCRIPTEN)
  set(ARMU_TEST_DIR ${PROJECT_BINARY_DIR}/cargo-tests)
  set(ARMU_TEST_CORE_ARGS ${ARMU_CORE_ARGS})
  list(FIND ARMU_TEST_CORE_ARGS --target-dir ARMU_TEST_DIR_AT)
  math(EXPR ARMU_TEST_DIR_VALUE "${ARMU_TEST_DIR_AT} + 1")
  list(REMOVE_AT ARMU_TEST_CORE_ARGS ${ARMU_TEST_DIR_AT} ${ARMU_TEST_DIR_VALUE})
  set(ARMU_TEST_CORE ${ARMU_TEST_DIR}/release/libarmuser_core.a)
  add_custom_target(armuser_core_tests
    COMMAND ${ARMU_CARGO_RUN} ${ARMU_CARGO} rustc -p armuser-core --crate-type staticlib ${ARMU_TEST_CORE_ARGS} --target-dir ${ARMU_TEST_DIR} ${ARMU_FREESTANDING} ${ARMU_TEST_ENTRIES}
    BYPRODUCTS ${ARMU_TEST_CORE} WORKING_DIRECTORY ${PROJECT_SOURCE_DIR} COMMENT "cargo: the core with the test entries" VERBATIM)
  add_dependencies(armuser_core_tests armuser_rust)
endif()

option(ARMUSER_DIFFTEST_NATIVE_ONLY "Configure only native hardware tests and native replay" OFF)
option(ARMUSER_DIFFTEST_REQUIRE_ALL "Fail the hardware gate on uncovered forms" OFF)
if(ARMUSER_DIFFTEST_NATIVE_ONLY)
  if(ARMUSER_DIFFTEST_REQUIRE_ALL)
    message(FATAL_ERROR "ARMUSER_DIFFTEST_REQUIRE_ALL needs both replays. Set ARMUSER_DIFFTEST_NATIVE_ONLY=OFF.")
  endif()
  if(EMSCRIPTEN OR NOT CMAKE_HOST_SYSTEM_PROCESSOR MATCHES "^(arm64|aarch64)$" OR NOT CMAKE_HOST_SYSTEM_NAME MATCHES "^(Darwin|Linux)$")
    message(FATAL_ERROR "Native hardware tests require macOS or Linux on AArch64")
  endif()
  include(${PROJECT_SOURCE_DIR}/cmake/generated.cmake)
  add_subdirectory(tests/difftest)
  return()
endif()

if(ARMUSER_WASI_TESTS)
  set(CMAKE_EXECUTABLE_SUFFIX ".wasm")
  add_link_options(-O2 -sPURE_WASI)
  if(NOT CMAKE_CROSSCOMPILING_EMULATOR)
    set(CMAKE_CROSSCOMPILING_EMULATOR "${ARMU_WASMTIME};run")
  endif()
else()
  set(ARMU_UNIT_THREADS -pthread)
  set(ARMU_UNIT_LINK_OPTIONS -sEXIT_RUNTIME=1 -sPTHREAD_POOL_SIZE=2)
  set(ARMU_UNIT_ENV ${ARMU_ATOMICS_ENV})
endif()

include(FetchContent)
set(DOCTEST_NO_INSTALL ON)
set(DOCTEST_WITH_MAIN_IN_STATIC_LIB OFF)
FetchContent_Declare(doctest
  URL https://github.com/doctest/doctest/releases/download/v2.5.3/doctest-v2.5.3.tar.gz
  URL_HASH SHA256=eb4a39729d091e43d4d593888bf4d145ee9a0f0e13f7404484b6f2fb60d5d50f)
FetchContent_MakeAvailable(doctest)
include(${doctest_SOURCE_DIR}/scripts/cmake/doctest.cmake)
# armu_unit_tests(NAME TARGET [TIMEOUT SECONDS] [ARGS ...] [FIXTURES ...] [LABELS ...]): the CTest entries of a unit test program, which takes ARGS
# after the options of doctest and needs the fixture built and FIXTURES. The properties of the discovered entries are set by a file that CTest reads
# after the list of discovery (TEST_LIST), because the PROPERTIES of doctest_discover_tests flatten a list value. CTest reads that list before its
# entry build rebuilds the programs. Fail stale filters and empty runs using doctest's summary.
set(ARMU_EMPTY_RUN "(test cases|assertions): +0 [|]")
set(ARMU_SINGLE_CASE "test cases: +([02-9]|[1-9][0-9]+) [|];assertions: +0 [|]")
function(armu_unit_tests name target)
  cmake_parse_arguments(PARSE_ARGV 2 arg "" "TIMEOUT" "ARGS;FIXTURES;LABELS")
  set(fixtures built ${arg_FIXTURES})
  set(skip "")
  if(name MATCHES "^threads" OR name STREQUAL "linux_unit" OR name STREQUAL "linux_workers")
    target_compile_definitions(${target} PRIVATE ARMU_SKIP_RETURN_CODE=77)
    set(skip SKIP_RETURN_CODE 77)
  endif()
  if(EMSCRIPTEN)
    if(NOT ARMUSER_WASI_TESTS)
      set_property(TARGET ${target} PROPERTY CROSSCOMPILING_EMULATOR node)
    elseif(TEST wasmtime_unpack)
      list(APPEND fixtures wasmtime_ready)
    endif()
    add_test(NAME ${name} COMMAND ${target} --no-colors ${arg_ARGS})
    set_tests_properties(${name} PROPERTIES FIXTURES_REQUIRED "${fixtures}" ${skip} FAIL_REGULAR_EXPRESSION "${ARMU_EMPTY_RUN}")
    if("--reporters=xml" IN_LIST arg_ARGS)
      set_tests_properties(${name} PROPERTIES FAIL_REGULAR_EXPRESSION [=[<OverallResults(Asserts|TestCases) successes="0"]=])
    endif()
    if(arg_TIMEOUT)
      set_tests_properties(${name} PROPERTIES TIMEOUT ${arg_TIMEOUT})
    endif()
    if(arg_LABELS)
      set_tests_properties(${name} PROPERTIES LABELS "${arg_LABELS}")
    endif()
  else()
    doctest_discover_tests(${target} TEST_PREFIX ${name}. TEST_LIST ${name}_TESTS EXTRA_ARGS ${arg_ARGS})
    string(JOIN " " skip ${skip})
    set(properties "${skip} FAIL_REGULAR_EXPRESSION \"${ARMU_EMPTY_RUN}\" FIXTURES_REQUIRED \"${fixtures}\"")
    if(arg_TIMEOUT)
      string(APPEND properties " TIMEOUT ${arg_TIMEOUT}")
    endif()
    if(arg_LABELS)
      string(APPEND properties " LABELS \"${arg_LABELS}\"")
    endif()
    file(WRITE ${CMAKE_CURRENT_BINARY_DIR}/${name}_properties.cmake "if(${name}_TESTS)\n  set_tests_properties(\${${name}_TESTS} PROPERTIES ${properties})\nendif()\n")
    set_property(DIRECTORY APPEND PROPERTY TEST_INCLUDE_FILES ${CMAKE_CURRENT_BINARY_DIR}/${name}_properties.cmake)
  endif()
endfunction()

# Each instruction class brings its tests as one file in tests/unit/classes/.
file(GLOB ARMU_CLASS_TESTS CONFIGURE_DEPENDS ${PROJECT_SOURCE_DIR}/tests/unit/classes/*.cpp)
add_executable(armuser_unit tests/unit/test_core.cpp tests/unit/test_signals.cpp ${ARMU_CLASS_TESTS})
target_link_libraries(armuser_unit PRIVATE doctest::doctest)
# core/decode.h: the decoder entry and the word of each feature that the feature tests run (what only the tests read of the core). The two C entries are in the
# core of the test build alone, with cfg(armuser_test_entries) (crates/core/Cargo.toml; cmake/compiled_modules.cmake sets it for the relaxed kinds, which add two more): the libraries that cmake installs do not export them.
target_include_directories(armuser_unit PRIVATE tests/include)
if(EMSCRIPTEN)
  function(armu_wasm_test_core target dir archive)
    armu_wasm_test_archive(${target} ${archive}
      COMMAND ${ARMU_CARGO_RUN} ${ARMU_UNIT_ENV} ${ARMU_CARGO} rustc -p armuser-core --crate-type staticlib --release
        --target-dir ${dir} --target ${ARMU_EM_TARGET} ${ARMU_BUILD_STD} ${ARGN} ${ARMU_FREESTANDING} ${ARMU_TEST_ENTRIES})
    set(${archive} ${${archive}} PARENT_SCOPE)
  endfunction()
  if(ARMUSER_WASI_TESTS)
    set(ARMU_TEST_CORE_TARGET armuser_core_tests)
    set(ARMU_TEST_DIR ${PROJECT_BINARY_DIR}/cargo-tests)
  else()
    set(ARMU_TEST_CORE_TARGET armuser_core_shared)
    set(ARMU_TEST_DIR ${PROJECT_BINARY_DIR}/cargo-shared)
  endif()
  set(ARMU_TEST_CORE ${ARMU_TEST_DIR}/${ARMU_EM_TARGET}/release/libarmuser_core.a)
  armu_wasm_test_core(${ARMU_TEST_CORE_TARGET} ${ARMU_TEST_DIR} ARMU_TEST_CORE ${ARMU_FEATURES})
  if(NOT ARMUSER_WASI_TESTS)
    add_dependencies(${ARMU_TEST_CORE_TARGET}_cargo armuser_rust)
  endif()
  add_dependencies(armuser_unit ${ARMU_TEST_CORE_TARGET})
  target_link_libraries(armuser_unit PRIVATE ${ARMU_TEST_CORE})
  target_include_directories(armuser_unit PRIVATE ${ARMU_INCLUDE_DIRS})
else()
  add_dependencies(armuser_unit armuser_core_tests)
  target_link_libraries(armuser_unit PRIVATE ${ARMU_TEST_CORE} Threads::Threads ${ARMU_NATIVE_LIBS})
  target_include_directories(armuser_unit PRIVATE ${ARMU_INCLUDE_DIRS})
endif()
target_compile_options(armuser_unit PRIVATE ${ARMU_UNIT_THREADS})
target_link_options(armuser_unit PRIVATE ${ARMU_UNIT_THREADS})
if(EMSCRIPTEN)
  # Fixed memory: growing a shared memory under -pthread is slow and warns. The pool holds the one thread a test creates at a time.
  target_link_options(armuser_unit PRIVATE -sINITIAL_MEMORY=67108864 ${ARMU_UNIT_LINK_OPTIONS})
endif()
# Every test once on whole pages and once on chunks of 32 instructions (armu_config.code_chunk_insns). A worker that aborts leaves the main thread
# waiting: the timeout fails the test instead of hanging ctest.
if(ARMUSER_BUILD_PROOFS)
  set(ARMU_UNIT_LABELS LABELS proofs proofs-core)
  set(ARMU_LINUX_UNIT_LABELS LABELS proofs proofs-sched)
endif()
if(EMSCRIPTEN AND NOT ARMUSER_WASI_TESTS)
  # Each of these entries runs the whole program. Record the current case even if its worker stalls.
  set(ARMU_CORE_REPORT --reporters=xml --duration)
endif()
armu_unit_tests(unit armuser_unit TIMEOUT 300 ${ARMU_UNIT_LABELS} ARGS ${ARMU_CORE_REPORT})
armu_unit_tests(unit_chunked armuser_unit TIMEOUT 300 ARGS ${ARMU_CORE_REPORT} 32)

if(EMSCRIPTEN)
  set(ARMU_FLOAT_DIR ${PROJECT_BINARY_DIR}/cargo-float)
  set(ARMU_FLOAT_CORE ${ARMU_FLOAT_DIR}/${ARMU_EM_TARGET}/release/libarmuser_core.a)
  armu_wasm_test_core(armuser_core_float ${ARMU_FLOAT_DIR} ARMU_FLOAT_CORE --features wasm-float)
  add_dependencies(armuser_core_float_cargo ${ARMU_TEST_CORE_TARGET})
  add_executable(armuser_unit_wasm_float tests/unit/test_core.cpp ${ARMU_CLASS_TESTS})
  add_dependencies(armuser_unit_wasm_float armuser_core_float)
  target_link_libraries(armuser_unit_wasm_float PRIVATE ${ARMU_FLOAT_CORE} doctest::doctest)
  target_include_directories(armuser_unit_wasm_float PRIVATE ${ARMU_INCLUDE_DIRS} tests/include)
  target_compile_definitions(armuser_unit_wasm_float PRIVATE ARMU_FLOAT_TUPLES=10000000)
  target_compile_options(armuser_unit_wasm_float PRIVATE ${ARMU_UNIT_THREADS})
  target_link_options(armuser_unit_wasm_float PRIVATE ${ARMU_UNIT_THREADS} -sINITIAL_MEMORY=67108864 ${ARMU_UNIT_LINK_OPTIONS})
  armu_unit_tests(unit_wasm_float armuser_unit_wasm_float TIMEOUT 1500)
endif()

if(ARMUSER_WASI_TESTS)
  return()
endif()
include(${PROJECT_SOURCE_DIR}/cmake/generated.cmake)
set(ARMU_WASM_SOURCE ${PROJECT_BINARY_DIR}/empty.c)
file(WRITE ${ARMU_WASM_SOURCE} "")
set(ARMU_WASM_DIR ${PROJECT_SOURCE_DIR}/crates/wasm)

# Several cpus of one engine on several threads at once (tests/unit/test_threads.cpp): under Emscripten, workers of a shared memory running the core
# built with atomics, as the unit tests link it. The pool holds every thread of a test: 8 cpus, two probes and the thread that changes the map.
add_executable(armuser_threads tests/unit/test_threads.cpp)
target_link_libraries(armuser_threads PRIVATE doctest::doctest)
target_include_directories(armuser_threads PRIVATE tests/include ${ARMU_INCLUDE_DIRS})
target_compile_options(armuser_threads PRIVATE ${ARMU_UNIT_THREADS})
target_link_options(armuser_threads PRIVATE ${ARMU_UNIT_THREADS})
if(EMSCRIPTEN)
  add_dependencies(armuser_threads armuser_core_shared)
  target_link_libraries(armuser_threads PRIVATE ${ARMU_TEST_CORE})
  # doctest catches fatal assertions after the test bed unwinds.
  target_compile_options(armuser_threads PRIVATE -fexceptions)
  target_link_options(armuser_threads PRIVATE -fexceptions -sINITIAL_MEMORY=67108864 -sEXIT_RUNTIME=1 -sPTHREAD_POOL_SIZE=12)
else()
  add_dependencies(armuser_threads armuser_core_tests)
  target_link_libraries(armuser_threads PRIVATE ${ARMU_TEST_CORE} Threads::Threads ${ARMU_NATIVE_LIBS})
endif()
# The 200 page-map rounds can take several minutes on a busy host.
armu_unit_tests(threads armuser_threads TIMEOUT 900 LABELS threads)
armu_unit_tests(threads_chunked armuser_threads TIMEOUT 900 LABELS threads ARGS 32)

# The Linux layer on its own: hand-assembled guests against an in-memory host table, one file of tests per group of system calls in tests/unit/linux/.
file(GLOB ARMU_LINUX_TESTS CONFIGURE_DEPENDS ${PROJECT_SOURCE_DIR}/tests/unit/linux/*.cpp)
add_executable(armuser_linux_unit tests/unit/test_linux.cpp ${ARMU_LINUX_TESTS})
target_link_libraries(armuser_linux_unit PRIVATE armuser_linux doctest::doctest)
# linux/process.h and the table of system-call numbers: what only the tests read of the layer.
target_include_directories(armuser_linux_unit PRIVATE tests/include)
if(EMSCRIPTEN)
  # The memory grows to 512 MiB: a test of core_hostile.cpp starts a run of 256 MiB, whose block the linear memory holds besides the test's own.
  target_link_options(armuser_linux_unit PRIVATE -sINITIAL_MEMORY=268435456 -sALLOW_MEMORY_GROWTH=1 -sMAXIMUM_MEMORY=536870912 -sEXIT_RUNTIME=1)
endif()
armu_unit_tests(linux_unit armuser_linux_unit ${ARMU_LINUX_UNIT_LABELS})

# The Unicorn-compatible API: our own tests of what the upstream tests do not reach.
add_executable(armuser_unicorn_unit tests/unit/test_unicorn_compat.cpp)
target_link_libraries(armuser_unicorn_unit PRIVATE armuser_unicorn_compat doctest::doctest)
if(EMSCRIPTEN)
  target_link_options(armuser_unicorn_unit PRIVATE -sINITIAL_MEMORY=67108864 -sEXIT_RUNTIME=1)
endif()
armu_unit_tests(unicorn_compat armuser_unicorn_unit)
set(ARMU_TESTS "")

# The tests of the label javascript run `node` of the PATH, so that CI can run them on another Node (the job node-floor of ci.yml): every test that starts Node has the label.
find_program(ARMU_NODE NAMES node)
if(ARMU_NODE)
  # The JavaScript and the declarations of the npm packages, which the compiler of the workspace (pnpm-lock.yaml: `pnpm install --frozen-lockfile`) writes
  # from packages/NAME/src into packages/NAME/dist: the `build` script of each package (tools/build_js.ts), which turbo runs in the order of their
  # dependencies (turbo.json, `pnpm build:js`). The tests below import the packages by name.
  # The step runs at every build and writes only what changed. Not in the proofs preset, whose tests start no Node: its jobs install no packages.
  # turbo is the devDependency of the workspace and starts the scripts with pnpm; it reports nothing about its runs to its vendor from here.
  if(NOT ARMUSER_BUILD_PROOFS)
    find_program(ARMU_PNPM NAMES pnpm REQUIRED)
    set(ARMU_TURBO ${CMAKE_COMMAND} -E env TURBO_TELEMETRY_DISABLED=1 ${ARMU_PNPM} exec turbo run)
    add_custom_target(armuser_js ALL COMMAND ${ARMU_TURBO} build --filter=./packages/* WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}
      COMMENT "packages/*/dist: the JavaScript and the declarations of the npm packages" VERBATIM)
  endif()
endif()

# The static busybox of Alpine (GPL-2.0-only: a test input), for example_run_static, the e2e tests and the workerd tests.
set(ARMU_BUSYBOX busybox-static-1.37.0-r35.apk)
armu_fetch(busybox_fetched ${ARMU_BUSYBOX} https://dl-cdn.alpinelinux.org/alpine/v3.24/main/aarch64/${ARMU_BUSYBOX}
  dccb891593802ade9f50584c5f88f1e7f3899e34bb13b4c5d9c56ee37441b0f8)

# The loader of shared objects is tested on libraries built for AArch64 Linux by tests/e2e/linux/CMakeLists.txt against Alpine's musl, libgcc and libstdc++.
# A native build without Emscripten has no such tests (the test `so` then fails). The libraries are built when the tests run, after the packages are fetched.
if(NOT EMSCRIPTEN)
  find_program(ARMU_EM_CONFIG NAMES em-config)
  if(ARMU_EM_CONFIG)
    execute_process(COMMAND ${ARMU_EM_CONFIG} LLVM_ROOT OUTPUT_VARIABLE ARMU_SDK_LLVM_BIN OUTPUT_STRIP_TRAILING_WHITESPACE ERROR_QUIET)
  endif()
endif()
set(ARMU_LLVM_BIN "${ARMU_SDK_LLVM_BIN}")
# Emscripten 7.0.3 for x86-64 Linux has no AArch64 backend in clang. Only the guest compiler changes: lld and the object tools of the SDK handle AArch64 ELF.
if(ARMU_SDK_LLVM_BIN AND CMAKE_HOST_SYSTEM_NAME STREQUAL "Linux" AND CMAKE_HOST_SYSTEM_PROCESSOR MATCHES "^(x86_64|amd64|AMD64)$")
  execute_process(COMMAND mise which clang-23 WORKING_DIRECTORY "${PROJECT_SOURCE_DIR}/cmake/guest-clang"
    OUTPUT_VARIABLE ARMU_GUEST_CLANG OUTPUT_STRIP_TRAILING_WHITESPACE COMMAND_ERROR_IS_FATAL ANY)
  set(ARMU_LLVM_BIN "${PROJECT_BINARY_DIR}/aarch64-llvm")
  file(MAKE_DIRECTORY "${ARMU_LLVM_BIN}")
  file(CREATE_LINK "${ARMU_GUEST_CLANG}" "${ARMU_LLVM_BIN}/clang" SYMBOLIC)
  foreach(tool IN ITEMS lld llvm-nm llvm-objcopy)
    file(CREATE_LINK "${ARMU_SDK_LLVM_BIN}/${tool}" "${ARMU_LLVM_BIN}/${tool}" SYMBOLIC)
  endforeach()
endif()
# The loader and C++ tests use Alpine's musl package. @armuser/node-api ships its dynamic linker with COPYRIGHT from the matching musl source release.
# packages/node-api/README.md describes the compiler runtime linked into that binary.
set(alpine https://dl-cdn.alpinelinux.org/alpine/v3.24/main/aarch64)
armu_fetch(so_fetched alpine-musl-1.2.6-r5.apk ${alpine}/musl-1.2.6-r5.apk 04912da3d3c9e625407deda74692705f3d714eb9ff9bf0d3a051fe3dede515ac)
armu_fetch(musl_source_fetched musl-1.2.6.tar.gz https://musl.libc.org/releases/musl-1.2.6.tar.gz d585fd3b613c66151fc3249e8ed44f77020cb5e6c1e635a616d3f9f82460512a)
if(ARMU_LLVM_BIN AND EXISTS ${ARMU_LLVM_BIN}/clang AND EXISTS ${ARMU_LLVM_BIN}/lld)
  set(ARMU_SO_DIR ${PROJECT_BINARY_DIR}/so)
  # Also the C++ runtime of the C++ program of the e2e tests. libgcc and libstdc++ are GPL-2.0-or-later AND LGPL-2.1-or-later: test inputs.
  # Static thread attributes test (LGPL-2.1-or-later and GPL-3.0-or-later with the runtime exception).
  set(debian https://snapshot.debian.org/archive/debian/20261201T023649Z/pool/main)
  armu_fetch(so_fetched libc6-dev_2.41-12+deb13u5_arm64.deb ${debian}/g/glibc/libc6-dev_2.41-12+deb13u5_arm64.deb
    ff13ef61799ef4a9526a9e9568a8b91311f25f4211ea2ab1dd63028c000b0451)
  armu_fetch(so_fetched libgcc-14-dev_14.2.0-19_arm64.deb ${debian}/g/gcc-14/libgcc-14-dev_14.2.0-19_arm64.deb
    64b8ebc7182a69aa9525df6eab5e7eb849b947e350d821549f8a8a3e9b19e5ba)
  armu_fetch(so_fetched linux-libc-dev_6.12.117-1_all.deb ${debian}/l/linux/linux-libc-dev_6.12.117-1_all.deb
    8b4848725a2705e5b1612f2135c44300716690ba762368ab87df127e9a5ed416)
  armu_fetch(so_fetched alpine-musl-dev-1.2.6-r5.apk ${alpine}/musl-dev-1.2.6-r5.apk f80612338c6661ed2f5fb7c0f15734950c23e50dfd3f3340958bc96c24b59a34)
  armu_fetch(so_fetched alpine-libgcc-15.2.0-r5.apk ${alpine}/libgcc-15.2.0-r5.apk 369aaa6e9d099a737bad6dd3e6c2fe7bb1547ca26d22b94ee0411228f709b403)
  armu_fetch(so_fetched alpine-libstdcxx-15.2.0-r5.apk ${alpine}/libstdc++-15.2.0-r5.apk 2302e766d4e4926038ec166ecb85837ee884576115236ddb565e3a5fca4a11d7)
  armu_fetch(so_fetched alpine-libstdcxx-dev-15.2.0-r5.apk ${alpine}/libstdc++-dev-15.2.0-r5.apk 8385c811d93b64ee1877005a5473cde8ebabe82d346301f2b153ff8cb6a71510)
  set(guest_build ${CMAKE_CTEST_COMMAND} --build-and-test ${PROJECT_SOURCE_DIR}/tests/e2e/linux)
  set(guest_options --build-generator "Unix Makefiles" --build-options -DLLVM_BIN=${ARMU_LLVM_BIN} -DEXT=${ARMU_EXT})
  add_test(NAME so_build COMMAND ${guest_build} ${ARMU_SO_DIR} ${guest_options} -DSHARED_OBJECTS=ON)
  set_tests_properties(so_build PROPERTIES FIXTURES_REQUIRED so_fetched FIXTURES_SETUP so_built TIMEOUT 300)
  add_executable(armuser_so_unit tests/unit/test_so.cpp)
  target_link_libraries(armuser_so_unit PRIVATE armuser_linux doctest::doctest)
  target_include_directories(armuser_so_unit PRIVATE tests/include)
  if(EMSCRIPTEN)
    # NODERAWFS: the test reads the libraries from the build tree.
    target_link_options(armuser_so_unit PRIVATE -sINITIAL_MEMORY=268435456 -sALLOW_MEMORY_GROWTH=1 -sEXIT_RUNTIME=1 -sNODERAWFS=1)
  endif()
  armu_unit_tests(so armuser_so_unit TIMEOUT 600 ARGS ${ARMU_SO_DIR} FIXTURES so_built)
  if(NOT EMSCRIPTEN)
    # The guest of the threads on host threads (tests/unit/linux/workers.cpp): tests/e2e/guest/threads.c, which the WebAssembly builds also build for the e2e tests.
    set(ARMU_NATIVE_GUEST ${PROJECT_BINARY_DIR}/e2e-guests/threads)
    add_custom_command(OUTPUT ${ARMU_NATIVE_GUEST}
      COMMAND ${CMAKE_COMMAND} -E make_directory ${PROJECT_BINARY_DIR}/e2e-guests
      COMMAND ${ARMU_LLVM_BIN}/clang --target=aarch64-linux-gnu -march=armv8-a -O2 -ffreestanding -fno-builtin -fno-stack-protector -mno-outline-atomics -nostdlib
        -Wall -Wextra -Werror -c ${PROJECT_SOURCE_DIR}/tests/e2e/guest/threads.c -o ${ARMU_NATIVE_GUEST}.o
      COMMAND ${ARMU_LLVM_BIN}/lld -flavor gnu -static -o ${ARMU_NATIVE_GUEST} ${ARMU_NATIVE_GUEST}.o
      DEPENDS ${PROJECT_SOURCE_DIR}/tests/e2e/guest/threads.c
      VERBATIM)
    add_custom_target(armuser_native_guest ALL DEPENDS ${ARMU_NATIVE_GUEST})
    add_dependencies(armuser_linux_unit armuser_native_guest)
    target_compile_definitions(armuser_linux_unit PRIVATE ARMU_THREADS_GUEST="${ARMU_NATIVE_GUEST}")
    if(ARMUSER_BUILD_PROOFS)
      set(ARMU_SCHED_TRACE_DIR ${PROJECT_BINARY_DIR}/cargo-sched-trace)
      set(ARMU_SCHED_TRACE_ARGS ${ARMU_CARGO_ARGS})
      list(FIND ARMU_SCHED_TRACE_ARGS --target-dir ARMU_SCHED_TRACE_AT)
      math(EXPR ARMU_SCHED_TRACE_VALUE "${ARMU_SCHED_TRACE_AT} + 1")
      list(REMOVE_AT ARMU_SCHED_TRACE_ARGS ${ARMU_SCHED_TRACE_AT} ${ARMU_SCHED_TRACE_VALUE})
      set(ARMU_SCHED_TRACE_LINUX ${ARMU_SCHED_TRACE_DIR}/release/libarmuser_linux.a)
      add_custom_target(armuser_linux_sched_trace
        COMMAND ${ARMU_CARGO_RUN} ${ARMU_CARGO} rustc -p armuser-linux --crate-type staticlib ${ARMU_SCHED_TRACE_ARGS} --target-dir ${ARMU_SCHED_TRACE_DIR}
          ${ARMU_LINUX_FEATURES} -- --cfg=armuser_sched_trace
        BYPRODUCTS ${ARMU_SCHED_TRACE_LINUX} WORKING_DIRECTORY ${PROJECT_SOURCE_DIR} COMMENT "cargo: the Linux layer with the records of its scheduling and of its shared memory" VERBATIM)
      add_dependencies(armuser_linux_sched_trace armuser_rust)
      add_executable(armuser_linux_unit_trace tests/unit/test_linux.cpp tests/unit/linux/workers.cpp tests/unit/linux/shared.cpp tests/unit/linux/shared_file.cpp
        tests/unit/linux/futex_shared.cpp tests/unit/linux/memfd.cpp)
      add_dependencies(armuser_linux_unit_trace armuser_linux_sched_trace armuser_native_guest)
      target_include_directories(armuser_linux_unit_trace PRIVATE tests/include ${ARMU_INCLUDE_DIRS})
      target_compile_definitions(armuser_linux_unit_trace PRIVATE ARMU_THREADS_GUEST="${ARMU_NATIVE_GUEST}" ${ARMU_COMPILED_DEFINITIONS})
      target_link_libraries(armuser_linux_unit_trace PRIVATE ${ARMU_SCHED_TRACE_LINUX} doctest::doctest Threads::Threads ${ARMU_NATIVE_LIBS})
    endif()
  endif()
else()
  # The loader's tests need Emscripten's clang and lld to build their libraries: without them the run fails instead of passing without the tests.
  add_test(NAME so COMMAND sh -c "echo 'the shared-object loader tests need the clang and lld of Emscripten (em-config LLVM_ROOT): not found' >&2; exit 1")
  if(NOT EMSCRIPTEN)
    # So do the tests of the threads on host threads, which need the same compiler for their guest.
    add_test(NAME linux_workers_guest COMMAND sh -c "echo 'the tests of tests/unit/linux/workers.cpp need the clang and lld of Emscripten (em-config LLVM_ROOT) for their guest: not found' >&2; exit 1")
  endif()
endif()
if(NOT EMSCRIPTEN)
  # The upstream Unicorn arm64 unit tests against the compatible API. Their source and the upstream headers are not part of the build: the test
  # fixture unicorn_fetched fetches them into build/ext or checks the hashes of the copies there, and unicorn_arm64_build compiles them,
  # so that a missing or changed file fails these tests and nothing else.
  set(ARMU_UC_GEN ${PROJECT_BINARY_DIR}/unicorn_upstream)
  # constants.cpp compares every UC_* constant of our header with the upstream headers. The compiler names them: the object-like macros come from `-E -dM` and
  # the enumerators from the AST dump of the declarations whose name holds UC_ (Clang), not from the text of the header, where a comment can name an
  # identifier the header does not define. Both headers declare the same C functions with their own types, so the upstream declarations are renamed while that
  # header is read, and every macro and name of ours is removed from the upstream header's scope.
  set(ARMU_UC_HEADER ${PROJECT_SOURCE_DIR}/include/armuser/compat/unicorn.h)
  set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS ${ARMU_UC_HEADER})
  if(CMAKE_C_COMPILER_ID MATCHES "Clang")
    set(ARMU_UC_CLANG ${CMAKE_C_COMPILER})
  elseif(ARMU_LLVM_BIN AND EXISTS ${ARMU_LLVM_BIN}/clang)
    set(ARMU_UC_CLANG ${ARMU_LLVM_BIN}/clang)
  else()
    set(ARMU_UC_CLANG "")
    add_test(NAME unicorn_arm64_names COMMAND sh -c "echo 'the names of the Unicorn constants come from Clang: the C compiler is not Clang and em-config LLVM_ROOT has none' >&2; exit 1")
  endif()
  set(ARMU_UC_NAMES "")
  set(ARMU_UC_FUNCTIONS "")
  set(ARMU_UC_MACROS "")
  if(ARMU_UC_CLANG)
    # The SDK clang has no default target. Read the declarations for the host that builds the native tests.
    set(ARMU_UC_CLANG_COMMAND ${ARMU_UC_CLANG} --target=${ARMU_RUST_TARGET} -x c -I${PROJECT_SOURCE_DIR}/include)
    execute_process(COMMAND ${ARMU_UC_CLANG_COMMAND} -E -dM ${ARMU_UC_HEADER} OUTPUT_VARIABLE ARMU_UC_DEFINES RESULT_VARIABLE ARMU_UC_RC ERROR_VARIABLE ARMU_UC_ERR)
    if(NOT ARMU_UC_RC EQUAL 0)
      message(FATAL_ERROR "${ARMU_UC_CLANG} -E -dM ${ARMU_UC_HEADER} failed:\n${ARMU_UC_ERR}")
    endif()
    # The macros of the header: those with a name of its families (the compiler's own and the system headers' macros are not).
    string(REGEX MATCHALL "(^|\n)#define (UC_|uc_|ARMUSER_)[A-Za-z0-9_]*" ARMU_UC_DEFINED "${ARMU_UC_DEFINES}")
    string(REGEX MATCHALL "(^|\n)#define UC_[A-Za-z0-9_]*[ \n]" ARMU_UC_OBJECT_LIKE "${ARMU_UC_DEFINES}")
    foreach(m IN LISTS ARMU_UC_DEFINED)
      string(REGEX REPLACE "^\n?#define " "" m "${m}")
      list(APPEND ARMU_UC_MACROS ${m})
    endforeach()
    foreach(m IN LISTS ARMU_UC_OBJECT_LIKE)
      string(REGEX REPLACE "^\n?#define ([A-Za-z0-9_]+).*$" "\\1" m "${m}")
      list(APPEND ARMU_UC_NAMES ${m})
    endforeach()
    # The declarations whose name holds UC_ or uc_: the enumerators and the functions are the ones that the dump names in its first line.
    foreach(family UC_ uc_)
      execute_process(COMMAND ${ARMU_UC_CLANG_COMMAND} -fsyntax-only -Xclang -ast-dump -Xclang -ast-dump-filter -Xclang ${family} ${ARMU_UC_HEADER}
        OUTPUT_VARIABLE ARMU_UC_AST_${family} RESULT_VARIABLE ARMU_UC_RC ERROR_VARIABLE ARMU_UC_ERR)
      if(NOT ARMU_UC_RC EQUAL 0)
        message(FATAL_ERROR "${ARMU_UC_CLANG} -ast-dump of ${ARMU_UC_HEADER} failed:\n${ARMU_UC_ERR}")
      endif()
    endforeach()
    string(REGEX MATCHALL "(^|\n)Dumping UC_[A-Za-z0-9_]+:\nEnumConstantDecl" ARMU_UC_ENUMERATORS "${ARMU_UC_AST_UC_}")
    string(REGEX MATCHALL "(^|\n)Dumping uc_[A-Za-z0-9_]+:\nFunctionDecl" ARMU_UC_DECLARED "${ARMU_UC_AST_uc_}")
    foreach(m IN LISTS ARMU_UC_ENUMERATORS)
      string(REGEX REPLACE "^\n?Dumping ([A-Za-z0-9_]+):.*$" "\\1" m "${m}")
      list(APPEND ARMU_UC_NAMES ${m})
    endforeach()
    foreach(m IN LISTS ARMU_UC_DECLARED)
      string(REGEX REPLACE "^\n?Dumping ([A-Za-z0-9_]+):.*$" "\\1" m "${m}")
      list(APPEND ARMU_UC_FUNCTIONS ${m})
    endforeach()
    list(REMOVE_DUPLICATES ARMU_UC_NAMES)
    list(REMOVE_DUPLICATES ARMU_UC_FUNCTIONS)
    list(REMOVE_DUPLICATES ARMU_UC_MACROS)
  endif()
  set(ARMU_UC_RENAMES "")
  foreach(f IN LISTS ARMU_UC_FUNCTIONS)
    string(APPEND ARMU_UC_RENAMES "#define ${f} upstream_${f}\n")
  endforeach()
  set(ARMU_UC_UNDEFS "")
  foreach(m IN LISTS ARMU_UC_MACROS ARMU_UC_NAMES ARMU_UC_FUNCTIONS)
    string(APPEND ARMU_UC_UNDEFS "#undef ${m}\n")
  endforeach()
  list(LENGTH ARMU_UC_NAMES ARMU_UC_COUNT)
  if(ARMU_UC_CLANG AND ARMU_UC_COUNT LESS 100)
    message(FATAL_ERROR "found only ${ARMU_UC_COUNT} constants in ${ARMU_UC_HEADER}")
  endif()
  list(TRANSFORM ARMU_UC_NAMES PREPEND "ARMU_UC_CONST(")
  list(TRANSFORM ARMU_UC_NAMES APPEND ")")
  list(JOIN ARMU_UC_NAMES "\n" ARMU_UC_CONSTS)
  file(CONFIGURE OUTPUT ${ARMU_UC_GEN}/armu_uc_constants.inc CONTENT "${ARMU_UC_CONSTS}\n" @ONLY)
  file(CONFIGURE OUTPUT ${ARMU_UC_GEN}/armu_uc_undefs.inc CONTENT "${ARMU_UC_UNDEFS}" @ONLY)
  file(CONFIGURE OUTPUT ${ARMU_UC_GEN}/armu_uc_renames.inc CONTENT "${ARMU_UC_RENAMES}" @ONLY)
  # The upstream header includes the headers of its platform layer and of every architecture by these names; only the arm64 one is fetched and needed.
  file(CONFIGURE OUTPUT ${ARMU_UC_GEN}/platform.h CONTENT "#include <stdbool.h>\n#include <stddef.h>\n#include <stdint.h>\n" @ONLY)
  file(CONFIGURE OUTPUT ${ARMU_UC_GEN}/arm64.h CONTENT "#include \"unicorn-arm64.h\"\n" @ONLY)
  foreach(arch m68k x86 arm mips sparc ppc riscv s390x tricore)
    file(CONFIGURE OUTPUT ${ARMU_UC_GEN}/${arch}.h CONTENT "" @ONLY)
  endforeach()
  add_executable(armuser_unicorn_upstream EXCLUDE_FROM_ALL tests/unicorn/upstream_arm64.c tests/unicorn/constants.cpp)
  target_include_directories(armuser_unicorn_upstream PRIVATE tests/unicorn/shim ${ARMU_EXT} ${ARMU_UC_GEN})
  target_link_libraries(armuser_unicorn_upstream PRIVATE armuser_unicorn_compat)
  # The warnings of the fetched test source are not ours to fix.
  set_source_files_properties(tests/unicorn/upstream_arm64.c PROPERTIES COMPILE_OPTIONS "-Wno-unused-parameter;-Wno-unused-variable;-Wno-sign-compare")
  # The test is GPL-2.0 and the headers LGPL-2.0 (test inputs, compiled here only); acutest.h is MIT.
  set(unicorn https://raw.githubusercontent.com/unicorn-engine/unicorn/7c5db94191defc1e04a4f66f4eb1220903cba837)
  armu_fetch(unicorn_fetched unicorn-test_arm64.c ${unicorn}/tests/unit/test_arm64.c 7d7f2385d400b20efa3b50e80db8874aa857255f3f91bc965b14ed64055a53ac)
  armu_fetch(unicorn_fetched unicorn-acutest.h ${unicorn}/tests/unit/acutest.h 6fe479b23908f7f333975f1954b6e76801bb7c5bdcbd095be35181d08076d0b2)
  armu_fetch(unicorn_fetched unicorn-unicorn.h ${unicorn}/include/unicorn/unicorn.h 66fdf8f39df34e507a163eb550549669cec3399c2103b8dc84bc4131f600e55a)
  armu_fetch(unicorn_fetched unicorn-arm64.h ${unicorn}/include/unicorn/arm64.h 7fc1a00cfe6234ea8859026e4e27cb625e4cecedbc95a06bec9c694137831981)
  add_test(NAME unicorn_arm64_build COMMAND ${CMAKE_COMMAND} --build ${PROJECT_BINARY_DIR} --target armuser_unicorn_upstream)
  set_tests_properties(unicorn_arm64_build PROPERTIES FIXTURES_REQUIRED "built;unicorn_fetched" FIXTURES_SETUP unicorn_upstream TIMEOUT 600)
  add_test(NAME unicorn_arm64 COMMAND armuser_unicorn_upstream)
  set_tests_properties(unicorn_arm64 PROPERTIES FIXTURES_REQUIRED unicorn_upstream TIMEOUT 300)
endif()

if(ARMU_MEMORY64)
  # Host buffers above 4 GiB of the linear memory: the memory grows on demand up to 16 GiB, the limit of a 64-bit memory in V8.
  add_executable(armuser_memory64 tests/unit/test_memory64.cpp)
  target_link_libraries(armuser_memory64 PRIVATE armuser_linux doctest::doctest)
  target_link_options(armuser_memory64 PRIVATE -sINITIAL_MEMORY=67108864 -sALLOW_MEMORY_GROWTH=1 -sMAXIMUM_MEMORY=16gb -sEXIT_RUNTIME=1)
  armu_unit_tests(memory64 armuser_memory64)
endif()

if(NOT EMSCRIPTEN OR ARMUSER_COMPILED_MODULES)
  set(ARMUSER_A32_DYN_GUESTS "" CACHE PATH "Directory containing dynamic ARM EABI guests, runtime libraries and recordings")
  if(ARMUSER_A32_DYN_GUESTS STREQUAL "")
    message(STATUS "ARM EABI dynamic recordings not registered: ARMUSER_A32_DYN_GUESTS is empty")
  else()
    add_test(NAME arm_eabi_dynamic_digests COMMAND ${CMAKE_COMMAND}
      "-DGUESTS=${ARMUSER_A32_DYN_GUESTS}" -P "${PROJECT_SOURCE_DIR}/tests/unit/linux/check-dynamic.cmake")
    set_tests_properties(arm_eabi_dynamic_digests PROPERTIES FIXTURES_SETUP arm_eabi_dynamic)
  endif()
  set(ARMUSER_A32_GUESTS "" CACHE PATH "Directory containing the four static ARM EABI programs and their recorded stdout")
  if(ARMUSER_A32_GUESTS STREQUAL "")
    message(STATUS "ARM EABI Pi recordings not registered: ARMUSER_A32_GUESTS is empty")
  else()
    add_test(NAME arm_eabi_recording_digests COMMAND ${CMAKE_COMMAND}
      "-DGUESTS=${ARMUSER_A32_GUESTS}" -DPIN=recordings
      -P "${PROJECT_SOURCE_DIR}/tests/unit/linux/verify-arm-recordings.cmake")
    set_tests_properties(arm_eabi_recording_digests PROPERTIES FIXTURES_SETUP arm_eabi_recordings)
  endif()
endif()

if(EMSCRIPTEN)
  # The root package.json says "type": "module" for the .d.ts files; Emscripten's .js test drivers in the build tree are CommonJS, so the build tree is a scope of its own.
  file(WRITE ${PROJECT_BINARY_DIR}/package.json "{\"type\": \"commonjs\"}\n")
  # armuser_linux_emscripten.mjs: the Linux layer as an ES module for a JavaScript host. Guest files come only from the host table, so Emscripten's file system is off.
  # The memory holds the guest memory of every process (64 MiB each unless the host asks for more) and their engines, so it grows as processes fork.
  add_executable(armuser_linux_emscripten ${ARMU_WASM_SOURCE})
  # The Rust library holds the entry points, the Linux layer, the loader and the core. -O3 at the link makes Emscripten run wasm-opt on the module.
  add_dependencies(armuser_linux_emscripten armuser_rust)
  target_link_libraries(armuser_linux_emscripten PRIVATE ${ARMU_WASM_LIB})
  target_link_options(armuser_linux_emscripten PRIVATE -O3)
  add_test(NAME core_standalone COMMAND ${ARMU_PNPM} exec vitest run --project integration test/integration/standalone.test.ts
    WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/core)
  set_tests_properties(core_standalone PROPERTIES ENVIRONMENT
    "ARMUSER_CORE_LINKED=${ARMU_STANDALONE_LINKED};ARMUSER_CORE_MODULE=${ARMU_STANDALONE};ARMUSER_MEMORY64=$<BOOL:${ARMU_MEMORY64}>")
  list(APPEND ARMU_TESTS core_standalone)

  if(ARMU_MEMORY64)
    set(ARMU_WASMTIME_FEATURES -Wmemory64=y)
  endif()
  if(ARMU_WASMTIME_MISSING)
    add_test(NAME core_standalone_wasmtime COMMAND ${CMAKE_COMMAND} "-DARMU_WASMTIME_MISSING=${ARMU_WASMTIME_MISSING}" -P ${PROJECT_SOURCE_DIR}/cmake/wasmtime.cmake)
  else()
    add_test(NAME core_standalone_wasmtime COMMAND ${ARMU_WASMTIME} compile ${ARMU_WASMTIME_FEATURES} ${ARMU_STANDALONE} -o ${PROJECT_BINARY_DIR}/armuser_core.cwasm)
    set_tests_properties(core_standalone_wasmtime PROPERTIES FIXTURES_REQUIRED built)
    if(TEST wasmtime_unpack)
      set_property(TEST core_standalone_wasmtime APPEND PROPERTY FIXTURES_REQUIRED wasmtime_ready)
    endif()
  endif()

  target_link_options(armuser_linux_emscripten PRIVATE -sINITIAL_MEMORY=268435456 -sALLOW_MEMORY_GROWTH=1 -sMAXIMUM_MEMORY=$<IF:$<BOOL:${ARMU_MEMORY64}>,16gb,4294967296> -sMODULARIZE=1 -sEXPORT_ES6=1 -sFILESYSTEM=0
    -sEXPORTED_FUNCTIONS=@${ARMU_WASM_DIR}/exports.txt -sEXPORTED_RUNTIME_METHODS=HEAPU8,UTF8ToString
    --js-library ${ARMU_WASM_DIR}/host_imports.js)
  set_target_properties(armuser_linux_emscripten PROPERTIES SUFFIX ".mjs" LINK_DEPENDS "${ARMU_WASM_DIR}/exports.txt;${ARMU_WASM_DIR}/host_imports.js")
  # The npm packages are the directories packages/NAME: their sources are tracked in packages/NAME/src, and armuser_js compiles them into packages/NAME/dist.
  # @armuser/linux ships the plain 32-bit module, the plain module over a shared memory (armuser_linux_threads.wasm), their fingerprints and the stand-in program of its ffi entry, @armuser/core the core alone, @armuser/node-api the
  # library that stands for the node executable in the guest. The memory64 builds are not shipped: they need a runtime with memory64, and a snapshot is
  # tied to one build, so a second width would double what an install carries; they stay a build option. With ARMUSER_COMPILED_MODULES, @armuser/core and
  # @armuser/linux also ship their modules with compiled code (cmake/compiled_modules.cmake); without it, none is left in dist from an earlier build.
  if(NOT ARMU_MEMORY64)
    set(ARMU_PACKAGES ${PROJECT_SOURCE_DIR}/packages)
    set(ARMU_PACKAGE_DOCS ${PROJECT_SOURCE_DIR}/LICENSE ${PROJECT_SOURCE_DIR}/THIRD-PARTY-NOTICES)
    set(ARMU_PACKAGE_STALE "")
    if(NOT ARMUSER_COMPILED_MODULES)
      set(ARMU_PACKAGE_STALE COMMAND ${CMAKE_COMMAND} -E rm -f ${ARMU_PACKAGES}/core/dist/armuser_core_jit.wasm ${ARMU_PACKAGES}/core/dist/armuser_core_aot.wasm
        ${ARMU_PACKAGES}/linux/dist/armuser_linux_jit.wasm ${ARMU_PACKAGES}/linux/dist/armuser_linux_aot.wasm)
    endif()
    add_custom_target(armuser_package ALL
      ${ARMU_PACKAGE_STALE}
      COMMAND ${CMAKE_COMMAND} -E make_directory ${ARMU_PACKAGES}/core/dist ${ARMU_PACKAGES}/linux/dist ${ARMU_PACKAGES}/node-api/dist
      COMMAND ${CMAKE_COMMAND} -E copy_if_different ${ARMU_STANDALONE} ${ARMU_PACKAGES}/core/dist
      COMMAND ${CMAKE_COMMAND} -E copy_if_different ${ARMU_PLAIN} ${ARMU_PLAIN_THREADS} ${PROJECT_BINARY_DIR}/ffi/armuser_ffi_musl.elf ${ARMU_PACKAGES}/linux/dist
      COMMAND ${CMAKE_COMMAND} -E copy_if_different ${PROJECT_BINARY_DIR}/node-api/libnode_api.so ${ARMU_PACKAGES}/node-api/dist
      COMMAND ${CMAKE_COMMAND} -DMODULE=${ARMU_PLAIN} -DOUT=${ARMU_PACKAGES}/linux/dist/fingerprint.js -P ${PROJECT_SOURCE_DIR}/cmake/fingerprint.cmake
      COMMAND ${CMAKE_COMMAND} -E copy_if_different ${ARMU_PACKAGE_DOCS} ${ARMU_PACKAGES}/core
      COMMAND ${CMAKE_COMMAND} -E copy_if_different ${ARMU_PACKAGE_DOCS} ${ARMU_PACKAGES}/linux
      COMMAND ${CMAKE_COMMAND} -E copy_if_different ${ARMU_PACKAGE_DOCS} ${ARMU_PACKAGES}/node-api
      COMMENT "packages/*/dist: the built files of the npm packages")
    # loadAddon uses Alpine's dynamic linker and C library, with musl's COPYRIGHT and the compiler runtime notice in packages/node-api/README.md.
    # The .bin copies of libnode_api.so and the stand-in let worker bundlers import them as bytes. This target can build separately from the modules.
    # The inputs are fetched here by the same script as the tests.
    set(ARMU_MUSL_DIR ${PROJECT_BINARY_DIR}/musl)
    file(MAKE_DIRECTORY ${ARMU_MUSL_DIR})   # the working directory of the target must exist
    set(ARMU_MUSL_COMMANDS)
    foreach(input alpine-musl-1.2.6-r5.apk musl-1.2.6.tar.gz)
      get_property(fetched GLOBAL PROPERTY ARMU_FETCH_${input})
      list(GET fetched 0 url)
      list(GET fetched 1 sha256)
      list(APPEND ARMU_MUSL_COMMANDS COMMAND ${CMAKE_COMMAND} -DFILE=${ARMU_EXT}/${input} -DURL=${url} -DSHA256=${sha256} -P ${PROJECT_SOURCE_DIR}/cmake/fetch.cmake)
    endforeach()
    add_custom_target(armuser_node_api_assets ALL
      ${ARMU_MUSL_COMMANDS}
      COMMAND ${CMAKE_COMMAND} -E make_directory ${ARMU_PACKAGES}/node-api/dist
      COMMAND ${CMAKE_COMMAND} -E tar xzf ${ARMU_EXT}/alpine-musl-1.2.6-r5.apk lib/ld-musl-aarch64.so.1
      COMMAND ${CMAKE_COMMAND} -E tar xzf ${ARMU_EXT}/musl-1.2.6.tar.gz musl-1.2.6/COPYRIGHT
      COMMAND ${CMAKE_COMMAND} -E copy_if_different ${ARMU_MUSL_DIR}/lib/ld-musl-aarch64.so.1 ${ARMU_PACKAGES}/node-api/dist/ld-musl-aarch64.so.1.bin
      COMMAND ${CMAKE_COMMAND} -E copy_if_different ${ARMU_MUSL_DIR}/musl-1.2.6/COPYRIGHT ${ARMU_PACKAGES}/node-api/dist/ld-musl-aarch64.so.1.COPYRIGHT
      COMMAND ${CMAKE_COMMAND} -E copy_if_different ${PROJECT_BINARY_DIR}/node-api/libnode_api.so ${ARMU_PACKAGES}/node-api/dist/libnode_api.so.bin
      COMMAND ${CMAKE_COMMAND} -E copy_if_different ${PROJECT_BINARY_DIR}/ffi/armuser_ffi_musl.elf ${ARMU_PACKAGES}/node-api/dist/armuser_ffi_musl.elf.bin
      WORKING_DIRECTORY ${ARMU_MUSL_DIR} COMMENT "packages/node-api/dist: musl and the copies that a worker imports" VERBATIM)
    add_dependencies(armuser_node_api_assets armuser_guests)
    add_dependencies(armuser_package armuser_rust armuser_guests armuser_js armuser_node_api_assets)
  endif()
  # The guest programs of tests/e2e/guest: C against raw system calls, with no C library, built by the AArch64 guest compiler and linker.
  set(ARMU_GUEST_DIR ${PROJECT_BINARY_DIR}/e2e-guests)
  foreach(guest IN ITEMS threads streams)
    add_custom_command(OUTPUT ${ARMU_GUEST_DIR}/${guest}
      COMMAND ${CMAKE_COMMAND} -E make_directory ${ARMU_GUEST_DIR}
      COMMAND ${ARMU_LLVM_BIN}/clang --target=aarch64-linux-gnu -march=armv8-a -O2 -ffreestanding -fno-builtin -fno-stack-protector -mno-outline-atomics -nostdlib
        -Wall -Wextra -Werror -Wno-unused-function -Wno-unused-parameter -c ${PROJECT_SOURCE_DIR}/tests/e2e/guest/${guest}.c -o ${ARMU_GUEST_DIR}/${guest}.o
      COMMAND ${ARMU_LLVM_BIN}/lld -flavor gnu -static -o ${ARMU_GUEST_DIR}/${guest} ${ARMU_GUEST_DIR}/${guest}.o
      DEPENDS ${PROJECT_SOURCE_DIR}/tests/e2e/guest/${guest}.c ${PROJECT_SOURCE_DIR}/tests/e2e/linux/sys.h
      VERBATIM)
  endforeach()
  # touch is built with frame pointers (clang omits them from a leaf function unless told not to): the call chains of its first touches are read from them.
  add_custom_command(OUTPUT ${ARMU_GUEST_DIR}/touch
    COMMAND ${CMAKE_COMMAND} -E make_directory ${ARMU_GUEST_DIR}
    COMMAND ${ARMU_LLVM_BIN}/clang --target=aarch64-linux-gnu -march=armv8-a -O0 -fno-omit-frame-pointer -mno-omit-leaf-frame-pointer -fno-optimize-sibling-calls -ffreestanding -fno-builtin
      -fno-stack-protector -mno-outline-atomics -nostdlib -Wall -Wextra -Werror -Wno-unused-function -Wno-unused-parameter -c ${PROJECT_SOURCE_DIR}/tests/e2e/guest/touch.c -o ${ARMU_GUEST_DIR}/touch.o
    COMMAND ${ARMU_LLVM_BIN}/lld -flavor gnu -static --build-id -o ${ARMU_GUEST_DIR}/touch ${ARMU_GUEST_DIR}/touch.o
    DEPENDS ${PROJECT_SOURCE_DIR}/tests/e2e/guest/touch.c ${PROJECT_SOURCE_DIR}/tests/e2e/linux/sys.h
    VERBATIM)
  # In both shipped ELF files, discard .comment because LLD records its own host-specific build path there.
  set(ARMU_FFI_FLAGS --target=aarch64-linux-musl -march=armv8-a -O2 -ffreestanding -fno-builtin -fno-stack-protector -mno-outline-atomics -nostdlib -Wall -Wextra -Werror)
  set(ARMU_FFI_DIR ${PROJECT_BINARY_DIR}/ffi)
  set(ARMU_FFI_ELF ${ARMU_FFI_DIR}/armuser_ffi_musl.elf)
  add_custom_command(OUTPUT ${ARMU_FFI_ELF}
    COMMAND ${CMAKE_COMMAND} -E make_directory ${ARMU_FFI_DIR}
    COMMAND ${ARMU_LLVM_BIN}/clang ${ARMU_FFI_FLAGS} -fPIC -c ${PROJECT_SOURCE_DIR}/packages/linux/src/ffi/libc_stub.c -o ${ARMU_FFI_DIR}/libc_stub.o
    COMMAND ${ARMU_LLVM_BIN}/lld -flavor gnu -shared --build-id=none -soname libc.musl-aarch64.so.1 -o ${ARMU_FFI_DIR}/libc.musl-aarch64.so.1 ${ARMU_FFI_DIR}/libc_stub.o
    COMMAND ${ARMU_LLVM_BIN}/clang ${ARMU_FFI_FLAGS} -fPIE -c ${PROJECT_SOURCE_DIR}/packages/linux/src/ffi/stand_in.c -o ${ARMU_FFI_DIR}/stand_in.o
    COMMAND ${ARMU_LLVM_BIN}/lld -flavor gnu -pie --build-id=none --hash-style=both -z now -z relro --dynamic-linker /lib/ld-musl-aarch64.so.1 -e _start
      -o ${ARMU_FFI_ELF}.linked ${ARMU_FFI_DIR}/stand_in.o ${ARMU_FFI_DIR}/libc.musl-aarch64.so.1
    COMMAND ${ARMU_LLVM_BIN}/llvm-objcopy --remove-section=.comment ${ARMU_FFI_ELF}.linked ${ARMU_FFI_ELF}
    BYPRODUCTS ${ARMU_FFI_ELF}.linked
    DEPENDS ${PROJECT_SOURCE_DIR}/packages/linux/src/ffi/stand_in.c ${PROJECT_SOURCE_DIR}/packages/linux/src/ffi/libc_stub.c ${CMAKE_CURRENT_LIST_FILE}
    VERBATIM)
  set(ARMU_NODE_API_DIR ${PROJECT_BINARY_DIR}/node-api)
  set(ARMU_NODE_API_LIB ${ARMU_NODE_API_DIR}/libnode_api.so)
  add_custom_command(OUTPUT ${ARMU_NODE_API_LIB}
    COMMAND ${CMAKE_COMMAND} -E make_directory ${ARMU_NODE_API_DIR}
    COMMAND ${ARMU_LLVM_BIN}/clang --target=aarch64-linux-musl -march=armv8-a -c ${PROJECT_SOURCE_DIR}/packages/node-api/src/node-api/node_api.S -o ${ARMU_NODE_API_DIR}/node_api.o
    COMMAND ${ARMU_LLVM_BIN}/lld -flavor gnu -shared --build-id=none --hash-style=both -soname libnode_api.so -o ${ARMU_NODE_API_LIB}.linked ${ARMU_NODE_API_DIR}/node_api.o
    COMMAND ${ARMU_LLVM_BIN}/llvm-objcopy --remove-section=.comment ${ARMU_NODE_API_LIB}.linked ${ARMU_NODE_API_LIB}
    BYPRODUCTS ${ARMU_NODE_API_LIB}.linked
    DEPENDS ${PROJECT_SOURCE_DIR}/packages/node-api/src/node-api/node_api.S ${CMAKE_CURRENT_LIST_FILE}
    VERBATIM)
  # The libraries that packages/linux/test/ffi_*.test.ts load through it: they include nothing either, and the guest's dynamic linker resolves what they take from its C library.
  add_custom_command(OUTPUT ${ARMU_GUEST_DIR}/libffi_lib.so ${ARMU_GUEST_DIR}/libffi_dep.so
    COMMAND ${CMAKE_COMMAND} -E make_directory ${ARMU_GUEST_DIR}
    COMMAND ${ARMU_LLVM_BIN}/clang ${ARMU_FFI_FLAGS} -fPIC -c ${PROJECT_SOURCE_DIR}/tests/e2e/guest/ffi_dep.c -o ${ARMU_GUEST_DIR}/ffi_dep.o
    COMMAND ${ARMU_LLVM_BIN}/lld -flavor gnu -shared --build-id=none -soname libffi_dep.so -o ${ARMU_GUEST_DIR}/libffi_dep.so ${ARMU_GUEST_DIR}/ffi_dep.o
    COMMAND ${ARMU_LLVM_BIN}/clang ${ARMU_FFI_FLAGS} -fPIC -c ${PROJECT_SOURCE_DIR}/tests/e2e/guest/ffi_lib.c -o ${ARMU_GUEST_DIR}/ffi_lib.o
    COMMAND ${ARMU_LLVM_BIN}/lld -flavor gnu -shared --build-id=none -soname libffi_lib.so -o ${ARMU_GUEST_DIR}/libffi_lib.so ${ARMU_GUEST_DIR}/ffi_lib.o ${ARMU_GUEST_DIR}/libffi_dep.so
    DEPENDS ${PROJECT_SOURCE_DIR}/tests/e2e/guest/ffi_lib.c ${PROJECT_SOURCE_DIR}/tests/e2e/guest/ffi_dep.c
    VERBATIM)
  add_custom_target(armuser_guests ALL DEPENDS ${ARMU_GUEST_DIR}/threads ${ARMU_GUEST_DIR}/streams ${ARMU_GUEST_DIR}/touch ${ARMU_GUEST_DIR}/libffi_lib.so ${ARMU_FFI_ELF} ${ARMU_NODE_API_LIB})
  # The tests of the threads on host threads (tests/unit/linux/workers.cpp) on pthreads of a shared memory: the Linux layer built again with atomics and
  # cfg(armuser_shared_memory), as the core is for the unit tests, which gives it workers. The guest above is read from the build tree (NODERAWFS).
  # Its standard library is built with atomics too, so that std's own atomics and locks are those of a shared memory: on wasm64 as every module is
  # (ARMU_BUILD_STD), and on wasm32 with the nightly of ARMU_NIGHTLY, as for armuser_linux_threads.wasm, in a target directory of its own.
  if(ARMU_MEMORY64)
    set(ARMU_SHARED_LINUX_DIR ${ARMU_TEST_DIR})
  else()
    set(ARMU_SHARED_LINUX_DIR ${PROJECT_BINARY_DIR}/cargo-shared-linux)
  endif()
  set(ARMU_SHARED_LINUX ${ARMU_SHARED_LINUX_DIR}/${ARMU_EM_TARGET}/release/libarmuser_linux.a)
  armu_wasm_test_archive(armuser_linux_shared ARMU_SHARED_LINUX
    COMMAND ${ARMU_SHARED_RUSTC} ${ARMU_BUILD_STD} -p armuser-linux --crate-type staticlib --release
      --target-dir ${ARMU_SHARED_LINUX_DIR} --target ${ARMU_EM_TARGET} ${ARMU_FEATURES} ${ARMU_LINUX_FEATURES} COMMENT "cargo: the Linux layer and its standard library with atomics")
  add_dependencies(armuser_linux_shared_cargo armuser_core_shared)
  add_executable(armuser_linux_workers tests/unit/test_linux.cpp tests/unit/linux/workers.cpp)
  add_dependencies(armuser_linux_workers armuser_linux_shared armuser_guests)
  target_include_directories(armuser_linux_workers PRIVATE tests/include ${ARMU_INCLUDE_DIRS})
  target_compile_definitions(armuser_linux_workers PRIVATE ARMU_THREADS_GUEST="${ARMU_GUEST_DIR}/threads")
  target_link_libraries(armuser_linux_workers PRIVATE ${ARMU_SHARED_LINUX} doctest::doctest)
  target_compile_options(armuser_linux_workers PRIVATE ${ARMU_UNIT_THREADS})
  # Fixed memory, as for the unit tests. The pool holds the 4 workers a test attaches at most.
  target_link_options(armuser_linux_workers PRIVATE ${ARMU_UNIT_THREADS} -sINITIAL_MEMORY=268435456 -sEXIT_RUNTIME=1 -sPTHREAD_POOL_SIZE=4 -sNODERAWFS=1)
  armu_unit_tests(linux_workers armuser_linux_workers TIMEOUT 300 LABELS threads ARGS --source-file=*workers.cpp)
  if(NOT ARMU_MEMORY64)
    set(ARMU_BUILT_DIR ${PROJECT_SOURCE_DIR}/build/guests)
    set(bench ${PROJECT_SOURCE_DIR}/bench/jit)
    set(binaries "")
    foreach(name a_int b_mem c_fib calls_veneers calls_direct calls_local)
      set(output ${PROJECT_BINARY_DIR}/bench/${name})
      if(name MATCHES "^calls_(.*)")
        string(TOUPPER "${CMAKE_MATCH_1}" variant)
        set(source ${bench}/calls.S)
        set(flags -D${variant})
        set(link ${ARMU_LLVM_BIN}/llvm-objcopy -O binary -j .text ${output}.o ${output}.bin)
      else()
        set(source ${bench}/${name}.c)
        set(flags -O1 -ffreestanding -fno-stack-protector -fno-pic -Wall -Wextra -Werror)
        set(link ${ARMU_LLVM_BIN}/lld -flavor gnu -static --build-id=none --image-base=0x10000 -Ttext=0x10000 -e _start --oformat=binary -o ${output}.bin ${output}.o)
      endif()
      add_custom_command(OUTPUT ${output}.bin
        COMMAND ${CMAKE_COMMAND} -E make_directory ${PROJECT_BINARY_DIR}/bench
        COMMAND ${ARMU_LLVM_BIN}/clang --target=aarch64-linux-gnu ${flags} -c ${source} -o ${output}.o
        COMMAND ${link} DEPENDS ${source} ${bench}/start.h VERBATIM)
      list(APPEND binaries ${output}.bin)
    endforeach()
    add_custom_target(bench_guests DEPENDS ${binaries})
    add_custom_command(TARGET armuser_guests POST_BUILD
      COMMAND ${CMAKE_COMMAND} -E make_directory ${ARMU_BUILT_DIR}
      COMMAND ${CMAKE_COMMAND} -E copy_if_different ${ARMU_GUEST_DIR}/threads ${ARMU_GUEST_DIR}/streams ${ARMU_GUEST_DIR}/touch ${ARMU_GUEST_DIR}/libffi_lib.so ${ARMU_GUEST_DIR}/libffi_dep.so
        ${ARMU_FFI_ELF} ${ARMU_NODE_API_LIB} ${ARMU_BUILT_DIR}
      COMMAND ${ARMU_LLVM_BIN}/llvm-objcopy --strip-all ${ARMU_GUEST_DIR}/threads ${ARMU_BUILT_DIR}/threads-stripped
      COMMAND ${CMAKE_COMMAND} -E create_symlink ${ARMU_LLVM_BIN} ${ARMU_BUILT_DIR}/llvm-bin
      COMMENT "build/guests: the guests and the tools that the tests find" VERBATIM)
  endif()
  foreach(browser IN ITEMS chromium firefox webkit)
    add_test(NAME linux_browser_${browser} COMMAND ${ARMU_PNPM} exec vitest run --project "browser (${browser})" --reporter=verbose
      WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/linux)
    set_tests_properties(linux_browser_${browser} PROPERTIES LABELS "javascript;browser" FIXTURES_REQUIRED built TIMEOUT 1800 RUN_SERIAL TRUE
      ENVIRONMENT "ARMUSER_BROWSER_DIR=${PROJECT_BINARY_DIR};ARMUSER_MEMORY64=$<BOOL:${ARMU_MEMORY64}>;ARMUSER_COMPILED_MODULES=$<IF:$<BOOL:${ARMUSER_COMPILED_MODULES}>,ON,OFF>")
    if(ARMUSER_COMPILED_MODULES)
      set_property(TEST linux_browser_${browser} APPEND PROPERTY LABELS jit)
    endif()
  endforeach()
  if(ARMUSER_COMPILED_MODULES)
    include(${PROJECT_SOURCE_DIR}/cmake/compiled_modules.cmake)
  endif()
  function(armu_a32_package name pkg core linux jit)
    add_test(NAME ${name} COMMAND ${ARMU_PNPM} exec vitest run --project integration test/integration/aarch32.test.ts
      WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/${pkg})
    set_tests_properties(${name} PROPERTIES LABELS javascript FIXTURES_REQUIRED built ENVIRONMENT
      "ARMUSER_CORE_MODULE=${core};ARMUSER_MODULE=${linux};ARMUSER_JIT=${jit}")
    if(jit)
      set_property(TEST ${name} APPEND PROPERTY LABELS jit)
    endif()
  endfunction()
  foreach(pkg core linux)
    armu_a32_package(a32_${pkg}_package ${pkg} ${ARMU_STANDALONE} ${ARMU_PLAIN} 0)
    if(ARMUSER_COMPILED_MODULES)
      armu_a32_package(a32_${pkg}_package_jit ${pkg} ${ARMU_JIT_DIR}/armuser_core_jit_float.wasm
        ${ARMU_JIT_DIR}/armuser_linux_jit_float.wasm 1)
    endif()
  endforeach()
  if(ARMUSER_COMPILED_MODULES)
    # Cargo passes the selected test executable to its runner before the arguments following --.
    set(wasi_dir "${PROJECT_BINARY_DIR}/rust-aot")
    set(wasi_flags "-Clink-arg=--export-table -Clink-arg=--growable-table")
    foreach(symbol armu_jit_step armu_jit_slots armu_aot_header calloc free)
      string(APPEND wasi_flags " -Clink-arg=--export=${symbol}")
    endforeach()
    set(wasi_test ${ARMU_CARGO_RUN} "RUSTFLAGS=${wasi_flags}" "CARGO_TARGET_WASM32_WASIP1_RUNNER=cmake -E copy"
      cargo test --offline --locked --release --target wasm32-wasip1 --target-dir "${wasi_dir}" --lib)
    add_custom_target(a32_wasi_modules
      COMMAND ${wasi_test} -p armuser-core --features jit -- "${wasi_dir}/producer.wasm"
      COMMAND ${wasi_test} -p armuser-core --features aot -- "${wasi_dir}/consumer.wasm"
      COMMAND ${wasi_test} -p armuser-linux --features jit -- "${wasi_dir}/linux.wasm"
      WORKING_DIRECTORY ${PROJECT_SOURCE_DIR} VERBATIM)
    add_test(NAME a32_wasi_build COMMAND ${CMAKE_COMMAND} --build ${PROJECT_BINARY_DIR} --target a32_wasi_modules)
    set_tests_properties(a32_wasi_build PROPERTIES LABELS jit TIMEOUT 1800 FIXTURES_SETUP a32_wasi)
    add_test(NAME a32_aot_pages COMMAND ${ARMU_PNPM} exec vitest run --project integration test/integration/a32_aot.test.ts
      WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/core)
    add_test(NAME a32_linux_wasi COMMAND ${ARMU_PNPM} exec vitest run --project integration test/integration/a32_wasi.test.ts
      WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/linux)
    set_tests_properties(a32_aot_pages a32_linux_wasi PROPERTIES LABELS jit FIXTURES_REQUIRED "built;a32_wasi"
      ENVIRONMENT ARMUSER_A32_WASI=${wasi_dir})
  endif()
  # The packages the e2e tests unpack beyond those of busybox_fetched and so_fetched, and Arm's feature description: tests/e2e/inputs.cmake.
  include(${PROJECT_SOURCE_DIR}/tests/e2e/inputs.cmake)
  if(NOT ARMU_MEMORY64)
    get_property(packages DIRECTORY PROPERTY TESTS)
    list(FILTER packages INCLUDE REGEX "^fetch_(alpine-.*[.]apk|debian-.*[.]deb)$")
    list(FILTER packages EXCLUDE REGEX "-dev-[0-9]")
    list(TRANSFORM packages REPLACE "^fetch_" "")
    file(GENERATE OUTPUT "${ARMU_BUILT_DIR}/packages.txt" CONTENT "$<JOIN:${packages},\n>\n")
  endif()
  function(armu_linux_e2e name module host)
    add_test(NAME ${name} COMMAND ${ARMU_PNPM} exec vitest run --project integration test/integration/linux.test.ts
      WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/linux)
    set_tests_properties(${name} PROPERTIES TIMEOUT 900 LABELS javascript FIXTURES_REQUIRED "built;e2e_fetched;so_fetched;busybox_fetched"
      ENVIRONMENT "ARMUSER_LLVM_BIN=${ARMU_LLVM_BIN};ARMUSER_E2E_DIR=${PROJECT_BINARY_DIR}/${name};ARMUSER_MODULE=${module};ARMUSER_HOST=${host}")
  endfunction()
  armu_linux_e2e(e2e $<TARGET_FILE:armuser_linux_emscripten> node)
  set_tests_properties(e2e PROPERTIES TIMEOUT 600)
  armu_linux_e2e(e2e_plain ${ARMU_PLAIN} node)
  armu_linux_e2e(e2e_memory ${ARMU_PLAIN} memory)
  if(ARMU_PLAIN_THREADS)
    armu_linux_e2e(e2e_workers ${ARMU_PLAIN_THREADS} node)
    set_property(TEST e2e_workers APPEND PROPERTY ENVIRONMENT "ARMUSER_WORKERS=1,4")
  endif()
  if(ARMUSER_COMPILED_MODULES)
    armu_linux_e2e(e2e_jit ${ARMU_JIT_DIR}/armuser_linux_jit.wasm node)
    set_property(TEST e2e_jit APPEND PROPERTY LABELS jit)
  endif()
  if(NOT ARMU_MEMORY64)
    # The tests that live with what they test: packages/NAME/test of each npm package and the test of each example that is a member of the workspace,
    # written for vitest. turbo runs the `test` script of each after the `build` scripts it needs (turbo.json), all in this one entry; a test takes the
    # modules from the packages' exports, which armuser_package filled, and a pinned download from build/ext (tests/support/pinned.ts).
    if(ARMUSER_COMPILED_MODULES)
      set(ARMU_COMPILED_STATE ON)
    else()
      set(ARMU_COMPILED_STATE OFF)
    endif()
    # --force: the entry runs the tests each time and takes no result from turbo's record of an earlier run, which does not know the Node that ran it.
    add_test(NAME turbo_test COMMAND ${ARMU_TURBO} test --force WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
    set_tests_properties(turbo_test PROPERTIES LABELS javascript TIMEOUT 3600 PROCESSORS 4 FIXTURES_REQUIRED "built;e2e_fetched;busybox_fetched;so_fetched;node_api_fetched;musl_source_fetched;node_api_tests_built" ENVIRONMENT "ARMUSER_WASM_FLOAT=$<BOOL:${ARMUSER_WASM_FLOAT}>;ARMUSER_COMPILED_MODULES=${ARMU_COMPILED_STATE};ARMUSER_JIT_DIR=${ARMU_JIT_DIR}")
    # The add-ons of Node's own Node-API tests (packages/node-api/test/node_tests.test.ts), built for AArch64 musl from the pinned release into build/guests/node-api-tests
    # by the AArch64 guest compiler and linker, before turbo_test runs.
    add_test(NAME node_api_tests_build COMMAND node ${PROJECT_SOURCE_DIR}/packages/node-api/test/guests/build_node_tests.ts ${ARMU_BUILT_DIR}/node-api-tests ${ARMU_LLVM_BIN}
      WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
    set_tests_properties(node_api_tests_build PROPERTIES FIXTURES_REQUIRED "so_fetched;node_api_fetched;built" FIXTURES_SETUP node_api_tests_built TIMEOUT 1800)
    set_property(TEST node_api_tests_build APPEND PROPERTY LABELS javascript)
    if(ARMUSER_COMPILED_MODULES)
      add_test(NAME turbo_lint COMMAND ${ARMU_TURBO} lint --force WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
      set_tests_properties(turbo_lint PROPERTIES LABELS "package;javascript;release" TIMEOUT 600 FIXTURES_REQUIRED built)
    endif()
  endif()
  set_property(TEST core_standalone APPEND PROPERTY LABELS javascript)
endif()
# The examples of examples/: each is built here and run by a test that compares its output with the .expected file beside it, so that none can rot.
# The Rust one is a workspace crate built after the libraries (one cargo at a time), and runs on the native build only.
set(ARMU_EXAMPLES "")
function(armu_example_test name source)
  string(JOIN "\n" command ${ARGN})
  add_test(NAME example_${name} COMMAND pnpm exec vitest run --project integration test/integration/example.test.ts
    WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/core)
  set_tests_properties(example_${name} PROPERTIES
    ENVIRONMENT "ARMUSER_EXAMPLE=${command};ARMUSER_EXPECTED=${PROJECT_SOURCE_DIR}/examples/${source}.expected")
endfunction()
# Arguments after the library are the arguments of the example; one that takes any reads files, which a WebAssembly build does through Node (NODERAWFS).
function(armu_example name source library)
  add_executable(example_${name} examples/${source}.c)
  target_link_libraries(example_${name} PRIVATE ${library})
  if(EMSCRIPTEN)
    target_link_options(example_${name} PRIVATE -sINITIAL_MEMORY=67108864 -sEXIT_RUNTIME=1)
    if(ARGN)
      target_link_options(example_${name} PRIVATE -sNODERAWFS=1 -sALLOW_MEMORY_GROWTH=1)
    endif()
  endif()
  # Under Emscripten the `node` of the PATH runs the program; a native build runs it directly.
  set(runner "")
  if(EMSCRIPTEN)
    set(runner node)
  endif()
  armu_example_test(${name} ${source} ${runner} $<TARGET_FILE:example_${name}> ${ARGN})
  list(APPEND ARMU_EXAMPLES example_${name})
  set(ARMU_EXAMPLES ${ARMU_EXAMPLES} PARENT_SCOPE)
endfunction()
armu_example(call_function core-c/call_function armuser_core)
armu_example(trace core-c/trace armuser_core)
armu_example(unicorn_port unicorn-c/port armuser_unicorn_compat)
if(ARMU_SO_DIR)
  # A shared object with no guest C library, loaded by the core with the loader; the object is built with the libraries of the loader's tests.
  armu_example(load_so core-c/load_so armuser_elf ${ARMU_SO_DIR}/libguest.so)
endif()
# The Linux layer from C: the static busybox of the pinned Alpine package, with the files of examples/linux-c/root.
set(ARMU_LINUX_EXAMPLE_DIR ${PROJECT_BINARY_DIR}/example-linux)
file(MAKE_DIRECTORY ${ARMU_LINUX_EXAMPLE_DIR})
add_test(NAME example_linux_unpack COMMAND ${CMAKE_COMMAND} -E tar xzf ${ARMU_EXT}/${ARMU_BUSYBOX} bin/busybox.static WORKING_DIRECTORY ${ARMU_LINUX_EXAMPLE_DIR})
set_tests_properties(example_linux_unpack PROPERTIES FIXTURES_REQUIRED busybox_fetched FIXTURES_SETUP busybox_unpacked)
armu_example(run_static linux-c/run_static armuser_linux ${PROJECT_SOURCE_DIR}/examples/linux-c/root ${ARMU_LINUX_EXAMPLE_DIR}/bin/busybox.static cat /hello.txt)
if(NOT EMSCRIPTEN)
  add_custom_target(armuser_example_rust ALL
    COMMAND ${ARMU_CARGO_RUN} ${ARMU_CARGO} build -p armuser-example-core-rust ${ARMU_CARGO_ARGS}
    BYPRODUCTS ${ARMU_LIB_DIR}/call_function
    WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}
    COMMENT "cargo: the Rust example"
    VERBATIM)
  add_dependencies(armuser_example_rust armuser_rust)
  armu_example_test(core_rust core-c/call_function ${ARMU_LIB_DIR}/call_function)
  list(APPEND ARMU_EXAMPLES example_core_rust)
endif()
set_tests_properties(${ARMU_EXAMPLES} PROPERTIES LABELS examples FIXTURES_REQUIRED built TIMEOUT 120)
set_tests_properties(example_run_static PROPERTIES FIXTURES_REQUIRED "built;busybox_unpacked")
if(TEST example_load_so)
  set_tests_properties(example_load_so PROPERTIES FIXTURES_REQUIRED "built;so_built")
endif()

# The system-call programs of tests/e2e/linux on the Linux layer, run from C (tests/e2e/run_linux.c): each worker count must print what AArch64 Linux
# printed (tests/e2e/linux/expected) and exit with the same status. The programs are built by tests/e2e/linux/CMakeLists.txt with the compiler and the packages of the loader's
# tests, the same project that tests/e2e/linux/oracle.ts runs for the JavaScript test and for the recording. optsweep supplies the Rust option matrix. JavaScript runs
# datagram (its peer is another process outside the run: packages/linux/test/resolve.test.ts), sigoutside (its sender is outside the run: packages/linux/test/send_signal.test.ts), and dev (the six
# devices of /dev are the overlay of packages/linux/src/devices.ts in both JavaScript hosts, which tests/e2e/run_linux.c would have to repeat).
if(ARMU_SO_DIR AND NOT EMSCRIPTEN)
  set(ARMU_LINUX_PROGRAM_DIR ${PROJECT_SOURCE_DIR}/tests/e2e/linux)
  file(GLOB ARMU_LINUX_PROGRAMS CONFIGURE_DEPENDS RELATIVE ${ARMU_LINUX_PROGRAM_DIR} ${ARMU_LINUX_PROGRAM_DIR}/*.c ${ARMU_LINUX_PROGRAM_DIR}/*.cpp)
  list(TRANSFORM ARMU_LINUX_PROGRAMS REPLACE "\\.(c|cpp)$" "")
  list(REMOVE_ITEM ARMU_LINUX_PROGRAMS cxxplug datagram sigoutside dev optsweep)
  list(APPEND ARMU_LINUX_PROGRAMS auxv_dyn mainattr_static)
  list(SORT ARMU_LINUX_PROGRAMS)
  # The programs whose answers depend on how late a timer is: they run under virtual time (tests/e2e/run_linux.c).
  set(ARMU_LINUX_VIRTUAL_TIME timers)
  string(JOIN "," ARMU_LINUX_PROGRAM_LIST ${ARMU_LINUX_PROGRAMS})
  set(ARMU_LINUX_BUILD_DIR ${PROJECT_BINARY_DIR}/linux-programs)
  add_executable(run_linux tests/e2e/run_linux.c)
  target_link_libraries(run_linux PRIVATE armuser_linux Threads::Threads)
  add_test(NAME linux_programs_build COMMAND ${guest_build} ${ARMU_LINUX_BUILD_DIR} ${guest_options} -DNAMES=${ARMU_LINUX_PROGRAM_LIST})
  set_tests_properties(linux_programs_build PROPERTIES FIXTURES_REQUIRED so_fetched FIXTURES_SETUP linux_programs_built TIMEOUT 600)
  function(armu_linux_oracle test name)
    set(root ${ARMU_LINUX_BUILD_DIR}/root-${test})
    set(fixtures linux_programs_built so_fetched)
    if(name STREQUAL "jobshell")
      list(APPEND fixtures busybox_fetched)
    endif()
    add_test(NAME ${test}_setup COMMAND ${CMAKE_COMMAND} -DROOT=${root} -DBUILD=${ARMU_LINUX_BUILD_DIR} -DPROGRAM=${name}
      -DEXT=${ARMU_EXT} -DPROGRAMS=${ARMU_LINUX_PROGRAM_LIST} -P ${ARMU_LINUX_PROGRAM_DIR}/root.cmake)
    set_tests_properties(${test}_setup PROPERTIES FIXTURES_REQUIRED "${fixtures}" FIXTURES_SETUP ${test})
    add_test(NAME ${test} COMMAND run_linux ${root} ${name} ${ARMU_LINUX_PROGRAM_DIR}/expected/${name}.txt ${ARGN})
    set_tests_properties(${test} PROPERTIES LABELS linux_oracle FIXTURES_REQUIRED "built;${test}" TIMEOUT 300)
    add_test(NAME ${test}_cleanup COMMAND ${CMAKE_COMMAND} -E rm -rf ${root})
    set_tests_properties(${test}_cleanup PROPERTIES FIXTURES_CLEANUP ${test})
  endfunction()
  set(matrix ${ARMU_LINUX_PROGRAM_DIR}/matrix.txt)
  set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS ${matrix})
  file(STRINGS ${matrix} entries)
  foreach(entry IN LISTS entries)
    if(NOT entry MATCHES "^(red-workers|interleaved)\t([^\t]+)\t[^\t]+$")
      message(FATAL_ERROR "Invalid Linux matrix entry: ${entry}")
    endif()
    list(APPEND ${CMAKE_MATCH_1} ${CMAKE_MATCH_2})
  endforeach()
  foreach(name IN LISTS ARMU_LINUX_PROGRAMS)
    set(virtual "")
    if(name IN_LIST ARMU_LINUX_VIRTUAL_TIME)
      set(virtual --virtual-time)
    endif()
    armu_linux_oracle(linux_oracle_${name} ${name} ${virtual})
    if(NOT name IN_LIST interleaved)
      foreach(workers 1 4)
        set(test linux_oracle_${name}_w${workers})
        armu_linux_oracle(${test} ${name} ${virtual} --workers ${workers})
        if(name IN_LIST red-workers)
          set_tests_properties(${test} PROPERTIES WILL_FAIL TRUE)
        endif()
      endforeach()
    endif()
  endforeach()
  # The same programs cut every N instructions: at each cut the core file of the program is written and a new run started from it goes on, so the
  # output must still be the recorded one (diagnostics.h, "Starting from a core file"). The programs are those that have no child process, no
  # POSIX timer, no file of a kind a core does not carry and no file they unlink while it is open, which a run started from a core cannot open
  # again by its path.
  set(ARMU_LINUX_CORE_CUTS auxv:20000 cxx:200000 file:20000 filemap:20000 files:20000 idreg:20000 mem:20000 sigpipe:20000)
  foreach(cut IN LISTS ARMU_LINUX_CORE_CUTS)
    string(REPLACE ":" ";" cut ${cut})
    list(GET cut 0 name)
    list(GET cut 1 every)
    armu_linux_oracle(linux_core_cut_${name} ${name} --core-every ${every})
  endforeach()
  if(ARMU_PNPM)
    add_test(NAME linux_core_across COMMAND ${ARMU_PNPM} exec vitest run --project integration test/integration/core_across.test.ts --reporter=tap-flat
      WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/linux)
    set_tests_properties(linux_core_across PROPERTIES LABELS "across_builds;javascript" FIXTURES_REQUIRED "built;linux_programs_built;so_fetched" TIMEOUT 300
      FAIL_REGULAR_EXPRESSION "# (SKIP|TODO)"
      ENVIRONMENT "ARMUSER_RUN_LINUX=$<TARGET_FILE:run_linux>;ARMUSER_LINUX_BUILD=${ARMU_LINUX_BUILD_DIR};ARMUSER_EXT=${ARMU_EXT};ARMUSER_LINUX_PROGRAMS=${ARMU_LINUX_PROGRAM_LIST}")
  endif()
endif()

# Core files (include/armuser/diagnostics.h, "Core file") opened by an unmodified lldb (tests/e2e/core): a guest built with debug information dies of
# SIGSEGV on the layer, tests/e2e/core/write_core.c writes its core, and lldb.cmake checks what lldb shows. The test needs lldb and fails without it,
# so it has the label lldb, which the test preset native leaves out and the test preset lldb runs: ctest --preset lldb, on a machine that has lldb.
if(ARMU_LLVM_BIN AND NOT EMSCRIPTEN)
  set(ARMU_CORE_DIR ${PROJECT_BINARY_DIR}/core-files)
  add_custom_command(OUTPUT ${ARMU_CORE_DIR}/crash
    COMMAND ${CMAKE_COMMAND} -E make_directory ${ARMU_CORE_DIR}
    COMMAND ${ARMU_LLVM_BIN}/clang --target=aarch64-linux-gnu -march=armv8-a -O0 -g -fno-omit-frame-pointer -mno-omit-leaf-frame-pointer -fno-optimize-sibling-calls
      -ffreestanding -fno-builtin -fno-stack-protector -mno-outline-atomics -nostdlib -Wall -Wextra -Werror -c ${PROJECT_SOURCE_DIR}/tests/e2e/core/crash.c -o ${ARMU_CORE_DIR}/crash.o
    COMMAND ${ARMU_LLVM_BIN}/lld -flavor gnu -static -o ${ARMU_CORE_DIR}/crash ${ARMU_CORE_DIR}/crash.o
    DEPENDS ${PROJECT_SOURCE_DIR}/tests/e2e/core/crash.c
    VERBATIM)
  add_custom_target(armuser_core_guest ALL DEPENDS ${ARMU_CORE_DIR}/crash)
  add_executable(write_core tests/e2e/core/write_core.c)
  target_link_libraries(write_core PRIVATE armuser_linux)
  add_test(NAME core_lldb COMMAND ${CMAKE_COMMAND} -DWRITE=$<TARGET_FILE:write_core> -DGUEST=${ARMU_CORE_DIR}/crash -DCORE=${ARMU_CORE_DIR}/crash.core
    -P ${PROJECT_SOURCE_DIR}/tests/e2e/core/lldb.cmake)
  set_tests_properties(core_lldb PROPERTIES LABELS lldb FIXTURES_REQUIRED built TIMEOUT 300)
endif()

if(ARMU_TESTS)
  set_tests_properties(${ARMU_TESTS} PROPERTIES FIXTURES_REQUIRED built)
endif()

# Code outside the core, under forbid(unsafe_code), must not reach what the core keeps closed (tests/compile_fail/): one test per file, which fails if the file
# compiles or fails with another error. Most probes check on the host.
list(GET ARMU_CARGO 0 ARMU_CARGO_PROGRAM)
function(armu_compile_fail expect)
  foreach(name IN LISTS ARGN)
    add_test(NAME compile_fail_${name} COMMAND ${CMAKE_COMMAND} -DCARGO=${ARMU_CARGO_PROGRAM} -DDIR=${PROJECT_SOURCE_DIR}/tests/compile_fail
      -DTARGET_DIR=${PROJECT_BINARY_DIR}/compile-fail -DBIN=${name} -Dexpect=${expect} -P ${PROJECT_SOURCE_DIR}/tests/compile_fail/run.cmake)
    set_tests_properties(compile_fail_${name} PROPERTIES TIMEOUT 600)
  endforeach()
endfunction()
armu_compile_fail(E0133 frames_from_raw span_from_raw vol_from_raw)
armu_compile_fail(E0502 chunk_past_checkpoint frame_removed_under_engine page_past_checkpoint)
armu_compile_fail(E0505 cpu_outlives_engine frame_table_outlived page_past_run stop_handle_outlives_cpu)
armu_compile_fail(E0603 fetch_slow internal_module page_install)
armu_compile_fail(E0616 attn_cleared attn_cleared_under_lock extent_host hook_copied layout_dhost raw_nlive)
armu_compile_fail(E0624 cpu_parts cursor_enter engine_page pages_put pin_kept slot_get slot_set span_held)
armu_compile_fail(E0716 layout_outlives_guard)
# The A32 handle checks need a target that exposes the A64 JIT and AOT APIs.
if(EMSCRIPTEN)
  armu_compile_fail(E0599 a32_constructor a32_header a32_record a32_vacant)
endif()
add_test(NAME compile_fail_ok COMMAND ${ARMU_CARGO_RUN} ${ARMU_CARGO_PROGRAM} check --offline --target-dir ${PROJECT_BINARY_DIR}/compile-fail --bin ok
  WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/tests/compile_fail)
set_tests_properties(compile_fail_ok PROPERTIES TIMEOUT 600)
file(GLOB compile_fail_sources CONFIGURE_DEPENDS "${PROJECT_SOURCE_DIR}/tests/compile_fail/src/bin/*.rs")
foreach(source IN LISTS compile_fail_sources)
  get_filename_component(name "${source}" NAME_WE)
  if(name MATCHES "^a32_" AND NOT EMSCRIPTEN)
    continue()
  endif()
  if(NOT TEST compile_fail_${name})
    message(FATAL_ERROR "Missing compile_fail test for ${source}")
  endif()
endforeach()

# The Rust surface of the three crates a Rust user depends on by git tag, as a user of the crates builds it (a native build only): the tests of the core through its safe API
# (crates/core/tests/safe_api.rs, which the rust-proofs job of CI also runs under Miri), the host function of the layer that notifies the run it is called from
# (crates/linux/tests/notify.rs, under Miri there too), the work of a record lock counted in records (crates/linux/src/lock.rs), the board of the workers (crates/linux/src/board.rs), the example in the documentation of each crate, and the documentation itself, which must build
# without a warning (a link to a name that is gone is one).
if(NOT EMSCRIPTEN)
  set(ARMU_RUST_TEST ${ARMU_CARGO_RUN} ${ARMU_CARGO})
  set(ARMU_RUST_TEST_ARGS --offline --target-dir ${PROJECT_BINARY_DIR}/rust-tests)
  include(${CMAKE_CURRENT_LIST_DIR}/tests-a32.cmake)
  add_test(NAME rust_safe_api COMMAND ${ARMU_RUST_TEST} test -p armuser-core --test safe_api ${ARMU_RUST_TEST_ARGS} WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
  add_test(NAME rust_linux_logic COMMAND ${ARMU_RUST_TEST} test -p armuser-linux-logic --lib ${ARMU_RUST_TEST_ARGS} WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
  add_test(NAME rust_linux_notify COMMAND ${ARMU_RUST_TEST} test -p armuser-linux --test notify ${ARMU_RUST_TEST_ARGS} WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
  add_test(NAME rust_linux_lib COMMAND ${ARMU_RUST_TEST} test -p armuser-linux --lib ${ARMU_RUST_TEST_ARGS} WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
  set(rust_lib_tests rust_linux_lib rust_linux_logic)
  set(groups core_epoch elf_profile elf_loader)
  set(filters epoch_tests profile loader_tests)
  foreach(group filter IN ZIP_LISTS groups filters)
    string(REGEX REPLACE "_.*" "" crate "${group}")
    add_test(NAME rust_${group} COMMAND ${ARMU_RUST_TEST} test -p armuser-${crate} --lib ${filter}:: ${ARMU_RUST_TEST_ARGS}
      WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
    list(APPEND rust_lib_tests rust_${group})
  endforeach()
  # The areas of the plain module's allocator on memory of this process (crates/wasm/tests/areas.rs), of its large path (crates/wasm/tests/large.rs) and its lock
  # under threads (crates/wasm/tests/lock.rs).
  add_test(NAME rust_wasm_areas COMMAND ${ARMU_RUST_TEST} test -p armuser-wasm --test areas --test large --test lock ${ARMU_RUST_TEST_ARGS} WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
  add_test(NAME rust_doctests COMMAND ${ARMU_RUST_TEST} test --doc -p armuser-core -p armuser-elf -p armuser-linux ${ARMU_RUST_TEST_ARGS} WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
  add_test(NAME rust_doc COMMAND ${ARMU_CARGO_RUN} RUSTDOCFLAGS=-Dwarnings ${ARMU_CARGO} doc --no-deps -p armuser-core -p armuser-elf -p armuser-linux
    ${ARMU_RUST_TEST_ARGS} WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
  set(ARMU_EMPTY_CARGO "(^|\n)test result: ok[.] 0 passed")
  set_tests_properties(${rust_lib_tests}
    PROPERTIES FAIL_REGULAR_EXPRESSION "${ARMU_EMPTY_CARGO}")
  set_tests_properties(${rust_lib_tests} rust_safe_api rust_linux_notify rust_wasm_areas rust_doctests rust_doc PROPERTIES TIMEOUT 900 RESOURCE_LOCK rust_tests PROCESSORS 2)
endif()

if(ARMUSER_BUILD_PROOFS AND NOT EMSCRIPTEN)
  add_test(NAME rust_core_loom COMMAND ${ARMU_CARGO_RUN} "RUSTFLAGS=--cfg loom --cfg armuser_shared_memory" ARMU_JIT_WORKERS=${ARMUSER_JIT_WORKERS} ${ARMU_CARGO} test --manifest-path tests/loom/Cargo.toml --lib --release --locked
    --target-dir ${PROJECT_BINARY_DIR}/rust-loom -- --nocapture loom_ WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
  set_tests_properties(rust_core_loom PROPERTIES LABELS "proofs;proofs-core;loom" TIMEOUT 1800 PROCESSORS 2
    FAIL_REGULAR_EXPRESSION "${ARMU_EMPTY_CARGO}")
  # Loom on the board of the Linux layer's workers (tests/loom/board.rs, crates/linux/src/board.rs): an assignment, a post, a stop request and the
  # stop of the workers beside the thread that waits for them. In the same target directory, so the core is built once.
  add_test(NAME rust_linux_board_loom COMMAND ${ARMU_CARGO_RUN} "RUSTFLAGS=--cfg loom --cfg armuser_shared_memory" ${ARMU_CARGO} test --manifest-path tests/loom/Cargo.toml --test board
    --release --locked --target-dir ${PROJECT_BINARY_DIR}/rust-loom -- --nocapture loom_ WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
  set_tests_properties(rust_linux_board_loom PROPERTIES LABELS "proofs;proofs-sched;loom" TIMEOUT 900 PROCESSORS 2 RESOURCE_LOCK rust_loom
    FAIL_REGULAR_EXPRESSION "${ARMU_EMPTY_CARGO}")
  set_tests_properties(rust_core_loom PROPERTIES RESOURCE_LOCK rust_loom)
endif()

# The public headers also work directly from a source checkout or archive. Use only its include directory.
add_test(NAME consume_source_headers_c COMMAND ${CMAKE_C_COMPILER} -I${PROJECT_SOURCE_DIR}/include -fsyntax-only ${PROJECT_SOURCE_DIR}/tests/consume/main.c)
add_test(NAME consume_source_headers_cxx COMMAND ${CMAKE_CXX_COMPILER} -x c++ -I${PROJECT_SOURCE_DIR}/include -fsyntax-only ${PROJECT_SOURCE_DIR}/tests/consume/main.c)
set_tests_properties(consume_source_headers_c consume_source_headers_cxx PROPERTIES LABELS consume)

# A project that takes the libraries as a dependency (tests/consume/), the ways it can: the install tree through find_package and through
# pkg-config, FetchContent of this repository, and the packed archive of the install tree (target package), which needs no Rust.
# ctest --build-and-test configures, builds and runs its tests once per way, in a directory that consume_clean empties first, so that nothing an
# earlier install left there is found. Under Emscripten's toolchain the project is built with the same toolchain and flags, and only the ways that need
# no pkg-config and no archive run: find_package finds the install tree through CMAKE_FIND_ROOT_PATH.
if(ARMUSER_INSTALL)
  set(ARMU_CONSUME_DIR ${PROJECT_BINARY_DIR}/consume)
  set(ARMU_CONSUME_ARCHIVE armuser-${PROJECT_VERSION}-${ARMU_RUST_TARGET}.tar.gz)
  add_test(NAME consume_clean COMMAND ${CMAKE_COMMAND} -E rm -rf ${ARMU_CONSUME_DIR})
  add_test(NAME consume_prefix COMMAND ${CMAKE_COMMAND} --install ${PROJECT_BINARY_DIR} --prefix ${ARMU_CONSUME_DIR}/prefix)
  set(ARMU_CONSUME_MODES find_package fetch_content)
  # The consumer states the libraries itself; the repository is this project's.
  set(ARMU_CONSUME_BUILD_OPTIONS -DREPOSITORY=${ARMU_REPOSITORY_URL}.git)
  set(ARMU_CONSUME_OPTIONS_find_package -DCMAKE_PREFIX_PATH=${ARMU_CONSUME_DIR}/prefix)
  if(EMSCRIPTEN)
    list(APPEND ARMU_CONSUME_BUILD_OPTIONS -DCMAKE_TOOLCHAIN_FILE=${CMAKE_TOOLCHAIN_FILE} -DCMAKE_CROSSCOMPILING_EMULATOR=${CMAKE_CROSSCOMPILING_EMULATOR}
      -DCMAKE_C_FLAGS=${CMAKE_C_FLAGS} -DCMAKE_EXE_LINKER_FLAGS=${CMAKE_EXE_LINKER_FLAGS})
    set(ARMU_CONSUME_OPTIONS_find_package -DCMAKE_FIND_ROOT_PATH=${ARMU_CONSUME_DIR}/prefix)
    list(APPEND ARMU_CONSUME_MODES shared)
    set(ARMU_CONSUME_OPTIONS_shared -DSOURCE=${PROJECT_SOURCE_DIR})
    set(ARMU_SOURCE_CONSUMERS consume_shared)
    set(ARMU_CONSUME_TESTS consume_clean consume_prefix consume_find_package consume_unknown_component consume_fetch_content consume_shared)
    if(ARMUSER_COMPILED_MODULES)
      list(APPEND ARMU_CONSUME_MODES shared_jit workers)
      list(APPEND ARMU_CONSUME_TESTS consume_shared_jit consume_workers)
      list(APPEND ARMU_SOURCE_CONSUMERS consume_shared_jit consume_workers)
      set(ARMU_CONSUME_OPTIONS_shared_jit ${ARMU_CONSUME_OPTIONS_shared} -DARMUSER_JIT=ON)
      set(ARMU_CONSUME_OPTIONS_workers ${ARMU_CONSUME_OPTIONS_shared_jit})
    endif()
  else()
    add_test(NAME consume_pack COMMAND ${CMAKE_COMMAND} --build ${PROJECT_BINARY_DIR} --target package)
    # Packing the same tree again gives the same bytes: a release publishes the hash of the archive.
    add_test(NAME consume_repack COMMAND ${CMAKE_CPACK_COMMAND} --config ${PROJECT_BINARY_DIR}/CPackConfig.cmake -B ${ARMU_CONSUME_DIR}/again)
    add_test(NAME consume_same_bytes COMMAND ${CMAKE_COMMAND} -E compare_files ${PROJECT_BINARY_DIR}/${ARMU_CONSUME_ARCHIVE} ${ARMU_CONSUME_DIR}/again/${ARMU_CONSUME_ARCHIVE})
    set(ARMU_CONSUME_MODES find_package pkg_config fetch_content archive)
    set(ARMU_CONSUME_OPTIONS_pkg_config "")
    set(ARMU_CONSUME_OPTIONS_archive -DARCHIVE=${PROJECT_BINARY_DIR}/${ARMU_CONSUME_ARCHIVE})
    set(ARMU_CONSUME_TESTS consume_clean consume_prefix consume_pack consume_repack consume_same_bytes consume_find_package consume_unknown_component consume_pkg_config
      consume_fetch_content consume_archive)
  endif()
  # The checkout stands for the repository; cargo builds in the target directory of the build tree (CARGO_TARGET_DIR below), which is up to date.
  set(ARMU_CONSUME_OPTIONS_fetch_content -DFETCHCONTENT_SOURCE_DIR_ARMUSER=${PROJECT_SOURCE_DIR})
  foreach(mode ${ARMU_CONSUME_MODES})
    add_test(NAME consume_${mode} COMMAND ${CMAKE_CTEST_COMMAND} --build-and-test ${PROJECT_SOURCE_DIR}/tests/consume ${ARMU_CONSUME_DIR}/${mode}
      --build-generator ${CMAKE_GENERATOR} --build-makeprogram ${CMAKE_MAKE_PROGRAM} --build-options -DMODE=${mode} -DVERSION=${PROJECT_VERSION} ${ARMU_CONSUME_BUILD_OPTIONS} ${ARMU_CONSUME_OPTIONS_${mode}}
      --test-command ${CMAKE_CTEST_COMMAND} --output-on-failure --no-tests=error)
  endforeach()
  add_test(NAME consume_unknown_component COMMAND ${CMAKE_CTEST_COMMAND} --build-and-test ${PROJECT_SOURCE_DIR}/tests/consume ${ARMU_CONSUME_DIR}/unknown_component
    --build-generator ${CMAKE_GENERATOR} --build-makeprogram ${CMAKE_MAKE_PROGRAM} --build-options -DMODE=find_package -DVERSION=${PROJECT_VERSION} -DREFUSED=nonsense ${ARMU_CONSUME_BUILD_OPTIONS}
    ${ARMU_CONSUME_OPTIONS_find_package} --test-command ${CMAKE_CTEST_COMMAND} --output-on-failure --no-tests=error)
  set_tests_properties(${ARMU_CONSUME_TESTS} PROPERTIES LABELS consume TIMEOUT 900 FIXTURES_REQUIRED "built;consume_clean")
  set_tests_properties(consume_clean PROPERTIES FIXTURES_REQUIRED built FIXTURES_SETUP consume_clean)
  set_tests_properties(consume_prefix PROPERTIES FIXTURES_SETUP prefix)
  set_tests_properties(consume_find_package consume_unknown_component PROPERTIES FIXTURES_REQUIRED "built;consume_clean;prefix")
  set_tests_properties(consume_unknown_component PROPERTIES PASS_REGULAR_EXPRESSION "armuser refused the component nonsense")
  set_tests_properties(consume_fetch_content ${ARMU_SOURCE_CONSUMERS} PROPERTIES ENVIRONMENT CARGO_TARGET_DIR=${ARMU_CARGO_DIR})
  if(TEST consume_shared_jit)
    set_tests_properties(consume_shared_jit consume_workers PROPERTIES LABELS "consume;jit" RESOURCE_LOCK shared_jit_cargo)
  endif()
  if(NOT EMSCRIPTEN)
    # The preinstall target can relink the replay module while Node reads it.
    set_tests_properties(consume_pack consume_repack PROPERTIES RESOURCE_LOCK replay_wasm)
    set_tests_properties(consume_pack PROPERTIES FIXTURES_SETUP packed)
    set_tests_properties(consume_repack PROPERTIES FIXTURES_REQUIRED "built;consume_clean;packed" FIXTURES_SETUP repacked)
    set_tests_properties(consume_same_bytes PROPERTIES FIXTURES_REQUIRED "built;consume_clean;packed;repacked")
    set_tests_properties(consume_pkg_config PROPERTIES FIXTURES_REQUIRED "built;consume_clean;prefix" ENVIRONMENT PKG_CONFIG_PATH=${ARMU_CONSUME_DIR}/prefix/${CMAKE_INSTALL_LIBDIR}/pkgconfig)
    # No Rust, and no tool of this machine's search path but the system's: the archive is for a machine without them.
    set_tests_properties(consume_archive PROPERTIES FIXTURES_REQUIRED "built;consume_clean;packed" ENVIRONMENT PATH=/usr/bin:/bin)
  endif()
endif()

add_subdirectory(tests/difftest)

if(ARMUSER_BUILD_PROOFS)
  # ctest --preset proofs runs the tests of the label proofs: the models, and the unit tests with the debug assertions on (ARMU_UNIT_LABELS above).
  add_subdirectory(proofs)
endif()
