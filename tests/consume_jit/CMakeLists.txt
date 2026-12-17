# A project that links the core with compiled code (include/armuser/jit.h) of an install tree built with ARMUSER_JIT, or with ARMUSER_AOT (KIND aot),
# into its own Emscripten module: find_package of the components core and jit or aot under Emscripten's toolchain, the tree in CMAKE_FIND_ROOT_PATH, and the link line of examples/core-c/README.md ("The core
# as a library"); or, with MODE pkg_config, the pkg-config file armuser-core of the tree (PKG_CONFIG_PATH=PREFIX/LIBDIR/pkgconfig). Either way the program
# takes ARMU_HAS_JIT and ARMU_HAS_AOT from the library alone (main.c). Its test runs the program with the core integration test, which imports @armuser/core of the checkout and reads the modules with compiled code in
# JIT_DIR (cmake/compiled_modules.cmake).
cmake_minimum_required(VERSION 3.20)
project(armuser_consume_jit C)

set(JIT_DIR "" CACHE PATH "the modules with compiled code, ARMUSER_JIT_DIR of the integration test")
set(KIND jit CACHE STRING "the component of compiled code the install tree has: jit or aot, ARMUSER_CONSUME_KIND of the integration test")
set(MODE find_package CACHE STRING "find_package or pkg_config")
if(MODE STREQUAL find_package)
  find_package(armuser 1.0 CONFIG REQUIRED COMPONENTS core ${KIND})
  set(core armuser::core)
elseif(MODE STREQUAL pkg_config)
  find_package(PkgConfig REQUIRED)
  pkg_check_modules(armuser_core REQUIRED IMPORTED_TARGET armuser-core)
  pkg_get_variable(armuser_JS_LIBRARY armuser-core jslibrary)
  if(NOT EXISTS "${armuser_JS_LIBRARY}")
    message(FATAL_ERROR "the variable jslibrary of armuser-core names no file: '${armuser_JS_LIBRARY}'")
  endif()
  set(core PkgConfig::armuser_core)
else()
  message(FATAL_ERROR "MODE is ${MODE}: find_package or pkg_config")
endif()

# The program as the toolchain's flags build it (no optimization, Emscripten's assertions on), optimized, whose JavaScript is minified, and with Closure.
find_program(PNPM NAMES pnpm REQUIRED)
enable_testing()
foreach(program IN ITEMS consume_jit consume_jit_o3 consume_jit_closure)
  add_executable(${program} main.c)
  target_link_libraries(${program} PRIVATE ${core})
  if(KIND STREQUAL jit)
    target_compile_definitions(${program} PRIVATE CONSUME_KIND_JIT)
  endif()
  target_link_options(${program} PRIVATE "SHELL:--js-library ${armuser_JS_LIBRARY}" -sALLOW_TABLE_GROWTH)
  # What the integration test needs of the program: a factory it calls once per run, main called by it, the function table it reads, and addFunction.
  set_target_properties(${program} PROPERTIES SUFFIX .mjs)
  target_link_options(${program} PRIVATE -sMODULARIZE -sEXPORT_ES6 -sINVOKE_RUN=0 "-sEXPORTED_RUNTIME_METHODS=callMain,wasmTable,addFunction")
  add_test(NAME ${program} COMMAND ${PNPM} exec vitest run --project integration test/integration/consume_jit.test.ts
    WORKING_DIRECTORY ${CMAKE_CURRENT_SOURCE_DIR}/../../packages/core)
  set_tests_properties(${program} PROPERTIES ENVIRONMENT "ARMUSER_CONSUMER=$<TARGET_FILE:${program}>;ARMUSER_JIT_DIR=${JIT_DIR};ARMUSER_CONSUME_KIND=${KIND}")
endforeach()
target_compile_options(consume_jit_o3 PRIVATE -O3)
target_link_options(consume_jit_o3 PRIVATE -O3)
# And with Closure Compiler's advanced optimizations, which rename the properties that the library does not quote.
target_compile_options(consume_jit_closure PRIVATE -O2)
target_link_options(consume_jit_closure PRIVATE -O2 --closure=1)
