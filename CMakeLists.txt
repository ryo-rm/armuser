cmake_minimum_required(VERSION 3.25)   # CMakePresets.json is version 6

find_program(ARMU_CARGO NAMES cargo)
if(NOT ARMU_CARGO)
  message(FATAL_ERROR "armuser is built by cargo, and cargo is not on the PATH: install Rust with rustup (the toolchain of rust-toolchain.toml is installed by its first use)")
endif()
# CMake takes the version and the repository URL from [workspace.package] of Cargo.toml, as cargo reports them for the crate armuser-core.
execute_process(COMMAND ${ARMU_CARGO} metadata --no-deps --format-version 1 --offline WORKING_DIRECTORY ${CMAKE_CURRENT_LIST_DIR}
  OUTPUT_VARIABLE ARMU_METADATA RESULT_VARIABLE ARMU_METADATA_RC ERROR_VARIABLE ARMU_METADATA_ERR)
if(NOT ARMU_METADATA_RC EQUAL 0)
  message(FATAL_ERROR "cargo metadata failed (${ARMU_METADATA_RC}):\n${ARMU_METADATA_ERR}")
endif()
string(JSON ARMU_PACKAGE_COUNT LENGTH "${ARMU_METADATA}" packages)
set(ARMU_PACKAGE_VERSION "")
math(EXPR ARMU_PACKAGE_LAST "${ARMU_PACKAGE_COUNT} - 1")
foreach(i RANGE ${ARMU_PACKAGE_LAST})
  string(JSON name GET "${ARMU_METADATA}" packages ${i} name)
  if(name STREQUAL armuser-core)
    string(JSON ARMU_PACKAGE_VERSION GET "${ARMU_METADATA}" packages ${i} version)
    string(JSON ARMU_REPOSITORY_URL GET "${ARMU_METADATA}" packages ${i} repository)
  endif()
endforeach()
if(NOT ARMU_PACKAGE_VERSION MATCHES "^[0-9]+\\.[0-9]+\\.[0-9]+$" OR NOT ARMU_REPOSITORY_URL)
  message(FATAL_ERROR "cargo metadata has no armuser-core with a version of the form MAJOR.MINOR.PATCH and a repository")
endif()
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS ${CMAKE_CURRENT_LIST_DIR}/Cargo.toml ${CMAKE_CURRENT_LIST_DIR}/include/armuser/version.h)

# Used as a subproject (FetchContent, add_subdirectory, a submodule) the project builds the libraries and nothing else: the C++ compiler, the tests, the
# examples, the proofs and the WebAssembly modules are those of this repository, not of its users.
project(armuser VERSION ${ARMU_PACKAGE_VERSION} LANGUAGES C)
file(READ "${PROJECT_SOURCE_DIR}/include/armuser/version.h" ARMU_VERSION_HEADER)
foreach(part IN ITEMS MAJOR MINOR PATCH)
  if(NOT ARMU_VERSION_HEADER MATCHES "(^|\n)#[ \t]*define[ \t]+ARMU_VERSION_${part}[ \t]+${PROJECT_VERSION_${part}}[ \t]*(\n|$)")
    message(FATAL_ERROR "include/armuser/version.h must match the Cargo version ${PROJECT_VERSION} (ARMU_VERSION_${part})")
  endif()
endforeach()
option(ARMUSER_INSTALL "Add the install rules: headers, libraries, the CMake package and the pkg-config files" ${PROJECT_IS_TOP_LEVEL})
set(ARMU_BUILD_TESTS OFF)
if(PROJECT_IS_TOP_LEVEL)
  include(CTest)
  option(ARMUSER_WASI_TESTS "Build only the single-threaded wasm32 WASI interpreter tests" OFF)
  option(ARMUSER_BUILD_PROOFS "Add the machine-checked models of proofs/ to the tests (needs BUILD_TESTING and Java)" OFF)
  option(ARMUSER_COMPILED_MODULES "wasm32 or wasm64 with tests: also build the WebAssembly modules with compiled code (features jit and aot of the core and of the Linux layer), which the wasm32 build also writes into the npm packages, and add their tests (label jit)" OFF)
  # The workers that get compiled code in the cores built with shared memory for the tests (jit.h, Workers): every decoded page holds a cell for
  # each. The core reads it from ARMU_JIT_WORKERS when it is compiled (crates/core/src/engine/slots.rs), which ARMU_ATOMICS_ENV below sets. The
  # libraries are built without shared memory, so a project that uses this one as a subproject has no such entry.
  set(ARMUSER_JIT_WORKERS 8 CACHE STRING "With shared memory, the workers that get compiled code, from 1 to 64; a thread past them runs interpreted until one is given back (include/armuser/jit.h, Workers, and armu_jit_counters.worker_refusals)")
  if(NOT ARMUSER_JIT_WORKERS MATCHES "^[1-9][0-9]?$" OR ARMUSER_JIT_WORKERS GREATER 64)
    message(FATAL_ERROR "ARMUSER_JIT_WORKERS is ${ARMUSER_JIT_WORKERS}, not a number from 1 to 64")
  endif()
  set(ARMU_BUILD_TESTS ${BUILD_TESTING})
  if(ARMUSER_BUILD_PROOFS AND NOT BUILD_TESTING)
    message(FATAL_ERROR "ARMUSER_BUILD_PROOFS needs BUILD_TESTING")
  endif()
endif()

# wasm64 (memory64) is built with the nightly that ARMU_NIGHTLY names (cacheVariables of the hidden preset emscripten, the one place that holds the date) and a standard library built from its
# source: the stable toolchain has no standard library for it. native and wasm32 stay on the toolchain of rust-toolchain.toml, but for the plain module over a shared memory (below).
option(ARMUSER_WASM_FLOAT "On WebAssembly, compute the common case of single-precision arithmetic with WebAssembly's floating-point instructions (feature wasm-float of the core)" OFF)
# Compiled code (include/armuser/jit.h) in the libraries: a configuration of its own, whose libraries keep their names and define for their users
# what they hold (ARMU_COMPILED_DEFINITIONS below). ARMUSER_JIT builds the compiler with the installer of code compiled ahead of time (feature jit), ARMUSER_AOT the installer alone (feature aot).
option(ARMUSER_JIT "On WebAssembly, build the libraries with the compiler to WebAssembly (feature jit of the core and of the Linux layer, include/armuser/jit.h)" OFF)
option(ARMUSER_AOT "On WebAssembly, build the libraries with the installer of code compiled ahead of time alone (feature aot, include/armuser/jit.h)" OFF)
# memory64 is the pointer size of the C compiler: the preset wasm64 passes -sMEMORY64=1 in the flags of C, C++ and the link.
set(ARMU_MEMORY64 OFF)
if(EMSCRIPTEN AND CMAKE_SIZEOF_VOID_P EQUAL 8)
  set(ARMU_MEMORY64 ON)
endif()

if(ARMUSER_WASI_TESTS AND (NOT EMSCRIPTEN OR ARMU_MEMORY64 OR NOT ARMU_BUILD_TESTS))
  message(FATAL_ERROR "ARMUSER_WASI_TESTS needs wasm32 Emscripten and BUILD_TESTING (use the wasi32 preset)")
endif()

set(ARMU_TOOLCHAIN "")
set(ARMU_BUILD_STD "")
set(ARMU_BUILD_STD_CORE "")
set(ARMU_STANDALONE_LINK "")
set(ARMU_EM_TARGET wasm32-unknown-emscripten)
set(ARMU_STANDALONE_TARGET wasm32-unknown-unknown)
if(ARMU_MEMORY64)
  if(NOT ARMU_NIGHTLY MATCHES "^nightly-[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]$")
    message(FATAL_ERROR "a memory64 build needs -DARMU_NIGHTLY=nightly-YYYY-MM-DD (the preset wasm64 sets it)")
  endif()
  set(ARMU_TOOLCHAIN +${ARMU_NIGHTLY})
  # One code generation unit per function in compiler_builtins, as in the prebuilt library: tools/drop_builtin_mem.sh can then remove memcpy and the like alone.
  set(ARMU_CB_UNITS --config profile.release.package.compiler_builtins.codegen-units=10000)
  set(ARMU_BUILD_STD -Zbuild-std=core,alloc,std,panic_abort ${ARMU_CB_UNITS})
  set(ARMU_BUILD_STD_CORE -Zbuild-std=core ${ARMU_CB_UNITS})
  set(ARMU_EM_TARGET wasm64-unknown-emscripten)
  set(ARMU_STANDALONE_TARGET wasm64-unknown-unknown)
  # The nightly linker does not turn the core's calls to calloc and free into imports on its own.
  set(ARMU_STANDALONE_LINK -Clink-arg=--allow-undefined)
endif()
set(ARMU_CARGO ${ARMU_CARGO} ${ARMU_TOOLCHAIN})
# Where cargo builds: CARGO_TARGET_DIR of the environment at the first configure (cargo's own variable), kept from then on as CC is.
if(NOT ARMU_CARGO_DIR)
  set(dir ${PROJECT_BINARY_DIR}/cargo)
  if(NOT "$ENV{CARGO_TARGET_DIR}" STREQUAL "")
    set(dir "$ENV{CARGO_TARGET_DIR}")
    cmake_path(ABSOLUTE_PATH dir BASE_DIRECTORY ${PROJECT_SOURCE_DIR} NORMALIZE)
  endif()
  set(ARMU_CARGO_DIR ${dir} CACHE INTERNAL "where cargo builds")
endif()
set(ARMU_FEATURES "")
if(ARMUSER_WASM_FLOAT)
  set(ARMU_FEATURES --features armuser-core/wasm-float)
endif()
# The libraries with compiled code are built in a directory of their own under the target directory, so that they never replace the others there.
set(ARMU_LIB_CARGO_DIR ${ARMU_CARGO_DIR})
set(ARMU_LINUX_FEATURES "")
set(ARMU_COMPILED "")
set(ARMU_COMPILED_DEFINITIONS "")
if(ARMUSER_JIT)
  set(ARMU_COMPILED jit)
elseif(ARMUSER_AOT)
  set(ARMU_COMPILED aot)
endif()
if(ARMU_COMPILED)
  if(NOT EMSCRIPTEN)
    message(FATAL_ERROR "ARMUSER_JIT and ARMUSER_AOT are for WebAssembly: configure under Emscripten's toolchain (emcmake)")
  endif()
  if(ARMU_BUILD_TESTS)
    message(FATAL_ERROR "the tests link the libraries without compiled code: configure ARMUSER_JIT or ARMUSER_AOT with -DBUILD_TESTING=OFF")
  endif()
  set(ARMU_LIB_CARGO_DIR ${ARMU_CARGO_DIR}/${ARMU_COMPILED})
  list(APPEND ARMU_FEATURES --features armuser-core/${ARMU_COMPILED})
  set(ARMU_LINUX_FEATURES --features armuser-linux/${ARMU_COMPILED})
  # The macros of jit.h, which every library defines for the programs that link it: its target (and so the installed package) and its pkg-config file.
  set(ARMU_COMPILED_DEFINITIONS ARMU_HAS_AOT)
  if(ARMUSER_JIT)
    list(APPEND ARMU_COMPILED_DEFINITIONS ARMU_HAS_JIT)
  endif()
endif()
set(ARMU_CARGO_ARGS --release --target-dir ${ARMU_LIB_CARGO_DIR} ${ARMU_FEATURES})
# The proofs preset: the models of proofs/ run as tests (they need Java; the other presets never do), and the core and the Linux layer are built
# with their debug assertions, which state invariants of the models in the code.
if(ARMUSER_BUILD_PROOFS)
  list(APPEND ARMU_CARGO_ARGS --config profile.release.package.armuser-core.debug-assertions=true --config profile.release.package.armuser-linux.debug-assertions=true)
endif()
# CARGO_BUILD_JOBS (set by the presets) bounds the compilers; the jobserver of an outer make is not passed on to it.
set(ARMU_CARGO_RUN ${CMAKE_COMMAND} -E env --unset=MAKEFLAGS --unset=MFLAGS)
# The crate at the top of a static library, or of the standalone module, supplies the panic handler: a cfg of that crate alone (crates/core/Cargo.toml).
set(ARMU_FREESTANDING -- --cfg=armuser_freestanding)
set(ARMU_INCLUDE_DIRS ${PROJECT_SOURCE_DIR}/include)
if(EMSCRIPTEN)
  set(ARMU_RUST_TARGET ${ARMU_EM_TARGET})
  list(APPEND ARMU_CARGO_ARGS --target ${ARMU_EM_TARGET} ${ARMU_BUILD_STD})
  set(ARMU_LIB_DIR ${ARMU_LIB_CARGO_DIR}/${ARMU_EM_TARGET}/release)
  # The libraries are built without atomics, so a program links them without a shared memory. The core unit tests start a thread: cmake/tests.cmake
  # builds the core for them again with atomics (ARMU_ATOMICS_ENV), in target directories of their own, and with cfg(armuser_shared_memory), which says so
  # to the core (crates/core/Cargo.toml).
  set(ARMU_CORE_LIB ${ARMU_LIB_DIR}/libarmuser_core.a)
  set(ARMU_CORE_ARGS ${ARMU_CARGO_ARGS})
  set(ARMU_ATOMICS_ENV "RUSTFLAGS=-Ctarget-feature=+atomics,+bulk-memory --cfg=armuser_shared_memory" ARMU_JIT_WORKERS=${ARMUSER_JIT_WORKERS})
  # The plain module serves the blocks of decoded code itself (crates/wasm/src/plain.rs): the cfg reaches the core, a dependency, only through RUSTFLAGS.
  set(ARMU_CODE_ALLOCATOR_ENV RUSTFLAGS=--cfg=armuser_code_allocator)
  # The Rust libraries carry compiler_builtins' weak memcpy, memmove, memset, memcmp and bcmp, which would win over the C library of the embedder's link and are slower.
  execute_process(COMMAND em-config LLVM_ROOT OUTPUT_VARIABLE ARMU_SDK_LLVM_BIN OUTPUT_STRIP_TRAILING_WHITESPACE RESULT_VARIABLE ARMU_EM_CONFIG_RESULT ERROR_QUIET)
  if(NOT ARMU_EM_CONFIG_RESULT EQUAL 0 OR ARMU_SDK_LLVM_BIN STREQUAL "")
    message(FATAL_ERROR "em-config LLVM_ROOT failed: Emscripten 7.0.3 must be on the PATH (tools/drop_builtin_mem.sh needs its llvm-nm)")
  endif()
  set(ARMU_DROP_MEM ${PROJECT_SOURCE_DIR}/tools/drop_builtin_mem.sh ${ARMU_SDK_LLVM_BIN})
  if(ARMUSER_WASI_TESTS)
    include(cmake/tests.cmake)
    return()
  endif()
  set(ARMU_DROP_CORE COMMAND ${ARMU_DROP_MEM} ${ARMU_CORE_LIB})
  set(ARMU_DROP_ELF COMMAND ${ARMU_DROP_MEM} ${ARMU_LIB_DIR}/libarmuser_elf.a)
  set(ARMU_DROP_LINUX COMMAND ${ARMU_DROP_MEM} ${ARMU_LIB_DIR}/libarmuser_linux.a)
  set(ARMU_DROP_UNICORN COMMAND ${ARMU_DROP_MEM} ${ARMU_LIB_DIR}/libarmuser_unicorn_compat.a)
  if(ARMU_BUILD_TESTS)
    # The standalone module of the core: a WebAssembly module with no JavaScript glue, the allocator imported, optimized by wasm-opt.
    execute_process(COMMAND em-config BINARYEN_ROOT OUTPUT_VARIABLE ARMU_BINARYEN OUTPUT_STRIP_TRAILING_WHITESPACE ERROR_QUIET)
    find_program(ARMU_WASM_OPT NAMES wasm-opt HINTS ${ARMU_BINARYEN}/bin REQUIRED)
    set(ARMU_STANDALONE_LINKED ${ARMU_CARGO_DIR}/${ARMU_STANDALONE_TARGET}/release/armuser_core.wasm)
    set(ARMU_STANDALONE ${PROJECT_BINARY_DIR}/armuser_core.wasm)
    # The plain module of the Linux layer: the wasm crate as a WebAssembly module with no JavaScript glue and no imports but the host table, the page source and the place to write pages to (crates/wasm/src/lib.rs). It takes its own
    # allocator (crates/wasm/src/plain.rs), and wasm-metadce drops every export that crates/wasm/exports.txt does not list, with what only they reach.
    find_program(ARMU_WASM_METADCE NAMES wasm-metadce HINTS ${ARMU_BINARYEN}/bin REQUIRED)
    file(STRINGS ${PROJECT_SOURCE_DIR}/crates/wasm/exports.txt ARMU_WASM_EXPORTS)
    # exports_plain.txt lists what only the plain module has: the entry points of the compact snapshot, the page source and swap, which only the plain module's snapshot has.
    file(STRINGS ${PROJECT_SOURCE_DIR}/crates/wasm/exports_plain.txt ARMU_WASM_EXPORTS_PLAIN)
    list(APPEND ARMU_WASM_EXPORTS ${ARMU_WASM_EXPORTS_PLAIN})
    set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS ${PROJECT_SOURCE_DIR}/crates/wasm/exports.txt ${PROJECT_SOURCE_DIR}/crates/wasm/exports_plain.txt)
    set(ARMU_PLAIN_KEEP memory calloc free armu_version)
    foreach(e IN LISTS ARMU_WASM_EXPORTS)
      if(e MATCHES "^_armu_wasm_")
        string(SUBSTRING ${e} 1 -1 e)
        list(APPEND ARMU_PLAIN_KEEP ${e})
      endif()
    endforeach()
    set(ARMU_PLAIN_REACHES "")
    set(ARMU_PLAIN_NODES "")
    foreach(e IN LISTS ARMU_PLAIN_KEEP)
      list(APPEND ARMU_PLAIN_REACHES "\"export_${e}\"")
      list(APPEND ARMU_PLAIN_NODES "{\"name\":\"export_${e}\",\"export\":\"${e}\"}")
    endforeach()
    list(JOIN ARMU_PLAIN_REACHES "," ARMU_PLAIN_REACHES)
    list(JOIN ARMU_PLAIN_NODES "," ARMU_PLAIN_NODES)
    set(ARMU_PLAIN_GRAPH ${PROJECT_BINARY_DIR}/armuser_linux_exports.json)
    file(WRITE ${ARMU_PLAIN_GRAPH} "[{\"name\":\"root\",\"root\":true,\"reaches\":[${ARMU_PLAIN_REACHES}]},${ARMU_PLAIN_NODES}]\n")
    set(ARMU_PLAIN_LINKED ${ARMU_CARGO_DIR}/${ARMU_STANDALONE_TARGET}/release/armuser_wasm.wasm)
    set(ARMU_PLAIN_TRIMMED ${PROJECT_BINARY_DIR}/armuser_linux_trimmed.wasm)
    set(ARMU_PLAIN ${PROJECT_BINARY_DIR}/armuser_linux.wasm)
    set(ARMU_EMSCRIPTEN_STEPS
      COMMAND ${ARMU_CARGO_RUN} ${ARMU_CARGO} build -p armuser-wasm ${ARMU_CARGO_ARGS}
      COMMAND ${ARMU_DROP_MEM} ${ARMU_LIB_DIR}/libarmuser_wasm.a
      COMMAND ${ARMU_CARGO_RUN} ${ARMU_CARGO} rustc -p armuser-core --crate-type cdylib --release --target-dir ${ARMU_CARGO_DIR} --target ${ARMU_STANDALONE_TARGET} ${ARMU_BUILD_STD_CORE} ${ARMU_FEATURES} ${ARMU_FREESTANDING} ${ARMU_STANDALONE_LINK}
      COMMAND ${ARMU_WASM_OPT} -O3 ${ARMU_STANDALONE_LINKED} -o ${ARMU_STANDALONE}
      COMMAND ${ARMU_CARGO_RUN} ${ARMU_CODE_ALLOCATOR_ENV} ${ARMU_CARGO} rustc -p armuser-wasm --crate-type cdylib --release --target-dir ${ARMU_CARGO_DIR} --target ${ARMU_STANDALONE_TARGET} ${ARMU_BUILD_STD} ${ARMU_FEATURES}
      COMMAND ${ARMU_WASM_METADCE} -q ${ARMU_PLAIN_LINKED} --graph-file ${ARMU_PLAIN_GRAPH} -o ${ARMU_PLAIN_TRIMMED}
      COMMAND ${ARMU_WASM_OPT} -O3 ${ARMU_PLAIN_TRIMMED} -o ${ARMU_PLAIN})
    set(ARMU_EMSCRIPTEN_OUTPUTS ${ARMU_LIB_DIR}/libarmuser_wasm.a ${ARMU_STANDALONE_LINKED} ${ARMU_STANDALONE} ${ARMU_PLAIN_LINKED} ${ARMU_PLAIN_TRIMMED} ${ARMU_PLAIN})
    # The plain module over a shared memory (armuser_linux_threads.wasm), which @armuser/linux ships beside the plain one: one instance steps, and one on each
    # worker runs guest threads (armu_linux_worker_run). Its standard library is built with atomics, so that its locks wait on the memory, which the stable
    # toolchain's prebuilt one cannot: hence the nightly of ARMU_NIGHTLY, in a target directory of its own. The memory is imported and declares the largest
    # maximum of wasm32, 4 GiB: a shared memory needs a maximum, and the loader may create a smaller one, which the import accepts. A worker's instance sets
    # its stack and its thread-local block through the exports of the linker (crates/wasm/src/lib.rs). Like the plain module it is shipped from wasm32 only.
    set(ARMU_PLAIN_THREADS "")
    if(NOT ARMU_MEMORY64)
      if(NOT ARMU_NIGHTLY MATCHES "^nightly-[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]$")
        message(FATAL_ERROR "the plain module over a shared memory needs -DARMU_NIGHTLY=nightly-YYYY-MM-DD (the preset wasm32 sets it)")
      endif()
      file(STRINGS ${PROJECT_SOURCE_DIR}/crates/wasm/exports_threads.txt ARMU_WASM_EXPORTS_THREADS)
      set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS ${PROJECT_SOURCE_DIR}/crates/wasm/exports_threads.txt)
      set(ARMU_THREADS_TLS __stack_pointer __wasm_init_tls __tls_size __tls_align __tls_base)
      # What the plain module keeps, but the memory, which this one imports, and with the worker's entries and the linker's exports.
      set(keep ${ARMU_PLAIN_KEEP})
      list(REMOVE_ITEM keep memory)
      foreach(e IN LISTS ARMU_WASM_EXPORTS_THREADS)
        string(SUBSTRING ${e} 1 -1 e)
        list(APPEND keep ${e})
      endforeach()
      list(APPEND keep ${ARMU_THREADS_TLS})
      set(reaches "")
      set(nodes "")
      foreach(e IN LISTS keep)
        list(APPEND reaches "\"export_${e}\"")
        list(APPEND nodes "{\"name\":\"export_${e}\",\"export\":\"${e}\"}")
      endforeach()
      list(JOIN reaches "," reaches)
      list(JOIN nodes "," nodes)
      set(ARMU_THREADS_GRAPH ${PROJECT_BINARY_DIR}/armuser_linux_threads_exports.json)
      file(WRITE ${ARMU_THREADS_GRAPH} "[{\"name\":\"root\",\"root\":true,\"reaches\":[${reaches}]},${nodes}]\n")
      set(ARMU_THREADS_LINK -Clink-arg=--shared-memory -Clink-arg=--import-memory -Clink-arg=--max-memory=4294967296)
      foreach(e IN LISTS ARMU_THREADS_TLS)
        list(APPEND ARMU_THREADS_LINK -Clink-arg=--export=${e})
      endforeach()
      set(ARMU_THREADS_CARGO_DIR ${ARMU_CARGO_DIR}/threads)
      set(ARMU_THREADS_LINKED ${ARMU_THREADS_CARGO_DIR}/wasm32-unknown-unknown/release/armuser_wasm.wasm)
      set(ARMU_THREADS_TRIMMED ${PROJECT_BINARY_DIR}/armuser_linux_threads_trimmed.wasm)
      set(ARMU_PLAIN_THREADS ${PROJECT_BINARY_DIR}/armuser_linux_threads.wasm)
      list(APPEND ARMU_EMSCRIPTEN_STEPS
        COMMAND ${ARMU_CARGO_RUN} "RUSTFLAGS=-Ctarget-feature=+atomics,+bulk-memory --cfg=armuser_shared_memory --cfg=armuser_code_allocator"
          ARMU_JIT_WORKERS=${ARMUSER_JIT_WORKERS} ${ARMU_CARGO} +${ARMU_NIGHTLY} rustc -p armuser-wasm --crate-type cdylib --release --target-dir ${ARMU_THREADS_CARGO_DIR}
          --target wasm32-unknown-unknown -Zbuild-std=core,alloc,std,panic_abort ${ARMU_FEATURES} -- ${ARMU_THREADS_LINK}
        COMMAND ${ARMU_WASM_METADCE} -q --enable-threads ${ARMU_THREADS_LINKED} --graph-file ${ARMU_THREADS_GRAPH} -o ${ARMU_THREADS_TRIMMED}
        COMMAND ${ARMU_WASM_OPT} -O3 --enable-threads ${ARMU_THREADS_TRIMMED} -o ${ARMU_PLAIN_THREADS})
      list(APPEND ARMU_EMSCRIPTEN_OUTPUTS ${ARMU_THREADS_LINKED} ${ARMU_THREADS_TRIMMED} ${ARMU_PLAIN_THREADS})
    endif()
  else()
    set(ARMU_EMSCRIPTEN_STEPS "")
    set(ARMU_EMSCRIPTEN_OUTPUTS "")
  endif()
else()
  set(ARMU_LIB_DIR ${ARMU_CARGO_DIR}/release)
  set(ARMU_CORE_LIB ${ARMU_LIB_DIR}/libarmuser_core.a)
  set(ARMU_CORE_ARGS ${ARMU_CARGO_ARGS})
  set(ARMU_EMSCRIPTEN_STEPS "")
  set(ARMU_DROP_CORE "")
  set(ARMU_DROP_ELF "")
  set(ARMU_DROP_LINUX "")
  set(ARMU_DROP_UNICORN "")
  set(ARMU_EMSCRIPTEN_OUTPUTS "")
endif()
# The libraries, each by its short name NAME: the file libarmuser_NAME.a, the target armuser_NAME and the component NAME of the package.
set(ARMU_LIBRARIES core elf linux unicorn_compat)
set(ARMU_LIBRARY_FILES ${ARMU_LIBRARIES})
list(TRANSFORM ARMU_LIBRARY_FILES PREPEND ${ARMU_LIB_DIR}/libarmuser_)
list(TRANSFORM ARMU_LIBRARY_FILES APPEND .a)
# One target runs the cargo steps one after the other (cargo decides what is stale), so that no more than two compilers run at a time.
add_custom_target(armuser_rust ALL
  COMMAND ${ARMU_CARGO_RUN} ${ARMU_CARGO} rustc -p armuser-core --crate-type staticlib ${ARMU_CORE_ARGS} ${ARMU_FREESTANDING}
  ${ARMU_DROP_CORE}
  COMMAND ${ARMU_CARGO_RUN} ${ARMU_CARGO} rustc -p armuser-elf --crate-type staticlib ${ARMU_CARGO_ARGS} ${ARMU_FREESTANDING}
  ${ARMU_DROP_ELF}
  COMMAND ${ARMU_CARGO_RUN} ${ARMU_CARGO} rustc -p armuser-linux --crate-type staticlib ${ARMU_CARGO_ARGS} ${ARMU_LINUX_FEATURES}
  ${ARMU_DROP_LINUX}
  COMMAND ${ARMU_CARGO_RUN} ${ARMU_CARGO} rustc -p armuser-unicorn-compat --crate-type staticlib ${ARMU_CARGO_ARGS}
  ${ARMU_DROP_UNICORN}
  ${ARMU_EMSCRIPTEN_STEPS}
  BYPRODUCTS ${ARMU_LIBRARY_FILES} ${ARMU_EMSCRIPTEN_OUTPUTS}
  WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}
  COMMENT "cargo: the armuser libraries"
  VERBATIM)

# armuser::core (target armuser_core): the core alone. armuser::elf (armuser_elf): the loaders (include/armuser/elf.h and so.h) with the core in one library.
# armuser::linux (armuser_linux): the Linux layer with the loaders and the core in one library. armuser::unicorn_compat (armuser_unicorn_compat): the
# Unicorn-compatible API (include/armuser/compat/unicorn.h) with the core in one library. Every library is complete, so a program links exactly one of them:
# the headers of the layers below are in the include directory of each.
include(GNUInstallDirs)
if(ARMUSER_INSTALL AND (IS_ABSOLUTE "${CMAKE_INSTALL_LIBDIR}" OR IS_ABSOLUTE "${CMAKE_INSTALL_INCLUDEDIR}"))
  message(FATAL_ERROR "armuser installs a tree that can be moved: CMAKE_INSTALL_LIBDIR and CMAKE_INSTALL_INCLUDEDIR must be relative")
endif()
foreach(short IN LISTS ARMU_LIBRARIES)
  set(file ${ARMU_LIB_DIR}/libarmuser_${short}.a)
  add_library(armuser_${short} INTERFACE)
  add_library(armuser::${short} ALIAS armuser_${short})
  set_target_properties(armuser_${short} PROPERTIES EXPORT_NAME ${short})
  add_dependencies(armuser_${short} armuser_rust)
  target_include_directories(armuser_${short} INTERFACE "$<BUILD_INTERFACE:${PROJECT_SOURCE_DIR}/include>" "$<INSTALL_INTERFACE:${CMAKE_INSTALL_INCLUDEDIR}>")
  target_link_libraries(armuser_${short} INTERFACE "$<BUILD_INTERFACE:${file}>" "$<INSTALL_INTERFACE:$<INSTALL_PREFIX>/${CMAKE_INSTALL_LIBDIR}/libarmuser_${short}.a>")
  target_compile_definitions(armuser_${short} INTERFACE ${ARMU_COMPILED_DEFINITIONS})
endforeach()
if(NOT EMSCRIPTEN)
  find_package(Threads REQUIRED)
  # The system libraries a Rust static library needs are what rustc says, not a guess: it prints them when it links a static library that uses std.
  get_filename_component(ARMU_CARGO_BIN ${ARMU_CARGO} DIRECTORY)
  find_program(ARMU_RUSTC NAMES rustc HINTS ${ARMU_CARGO_BIN})
  if(NOT ARMU_RUSTC)
    message(FATAL_ERROR "armuser is built by cargo, and rustc is not next to it or on the PATH")
  endif()
  execute_process(COMMAND ${ARMU_RUSTC} --print host-tuple OUTPUT_VARIABLE ARMU_RUST_TARGET OUTPUT_STRIP_TRAILING_WHITESPACE RESULT_VARIABLE ARMU_HOST_TUPLE_RC WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
  if(NOT ARMU_HOST_TUPLE_RC EQUAL 0 OR ARMU_RUST_TARGET STREQUAL "")
    message(FATAL_ERROR "rustc --print host-tuple names no host")
  endif()
  file(WRITE ${PROJECT_BINARY_DIR}/native_static_libs.rs "pub extern \"C\" fn armu_probe() { println!(\"probe\"); }\n")
  execute_process(COMMAND ${ARMU_RUSTC} --crate-type staticlib --crate-name armu_probe --print native-static-libs -o ${PROJECT_BINARY_DIR}/native_static_libs.a
    ${PROJECT_BINARY_DIR}/native_static_libs.rs WORKING_DIRECTORY ${PROJECT_SOURCE_DIR} RESULT_VARIABLE ARMU_PROBE_RC ERROR_VARIABLE ARMU_PROBE_TEXT OUTPUT_QUIET)
  if(NOT ARMU_PROBE_RC EQUAL 0 OR NOT ARMU_PROBE_TEXT MATCHES "native-static-libs: ([^\n]*)\n")
    message(FATAL_ERROR "rustc did not report the native static libraries (${ARMU_PROBE_RC}):\n${ARMU_PROBE_TEXT}")
  endif()
  string(REGEX REPLACE "[ \t\r]+$" "" ARMU_NATIVE_LIBS "${CMAKE_MATCH_1}")
  separate_arguments(ARMU_NATIVE_LIBS UNIX_COMMAND "${ARMU_NATIVE_LIBS}")
  foreach(l IN LISTS ARMU_NATIVE_LIBS)
    if(NOT l MATCHES "^-l[A-Za-z0-9_+.-]+$")
      message(FATAL_ERROR "rustc asks for a native static library in a form this build does not handle: ${l}")
    endif()
  endforeach()
  list(REMOVE_DUPLICATES ARMU_NATIVE_LIBS)
  # macOS: the compiler driver links libSystem by itself, and a second -lSystem is a warning at every link.
  if(APPLE)
    list(REMOVE_ITEM ARMU_NATIVE_LIBS -lSystem)
  endif()
  foreach(short IN LISTS ARMU_LIBRARIES)
    target_link_libraries(armuser_${short} INTERFACE Threads::Threads ${ARMU_NATIVE_LIBS})
  endforeach()
endif()
if(ARMUSER_INSTALL)
  if(EMSCRIPTEN)
    set(ARMU_FIND_DEPENDENCIES "")
    set(ARMU_NATIVE_LIBS "")
  else()
    set(ARMU_FIND_DEPENDENCIES "find_dependency(Threads)")
  endif()
  include(cmake/install.cmake)
endif()

if(ARMU_BUILD_TESTS)
  include(cmake/tests.cmake)
endif()
