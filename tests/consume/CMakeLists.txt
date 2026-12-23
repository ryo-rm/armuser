# A project that takes armuser as a dependency, in the ways a C project does. MODE selects how it finds the libraries:
#   find_package   the install tree (-DCMAKE_PREFIX_PATH=PREFIX): find_package(armuser CONFIG)
#   pkg_config     the same tree through its pkg-config files (PKG_CONFIG_PATH=PREFIX/LIBDIR/pkgconfig)
#   fetch_content  FetchContent with the checkout as the source of the declared repository (-DFETCHCONTENT_SOURCE_DIR_ARMUSER=SOURCE)
#   shared         add_subdirectory of SOURCE with pthreads, also with compiled code in shared_jit
#   workers        add_subdirectory with Wasm Workers, relaxed SIMD and a program allocator
#   archive        FetchContent of the prebuilt archive (-DARCHIVE=FILE), which needs no Rust
# COMPONENTS names the components that find_package asks of the package. REFUSED names one the package must refuse (the run then ends in an error that says so). Under Emscripten's toolchain (-DCMAKE_TOOLCHAIN_FILE=...) find_package looks for the
# install tree in CMAKE_FIND_ROOT_PATH, and the tests skip pkg_config and archive.
# The shared memory tests create an engine. The other tests check the version of each library against VERSION.
cmake_minimum_required(VERSION 3.20)
project(armuser_consume C)

set(MODE "" CACHE STRING "find_package, pkg_config, fetch_content, shared, shared_jit, workers or archive")
set(REPOSITORY "" CACHE STRING "the URL of the repository that FetchContent clones in the mode fetch_content")
set(libraries core elf linux unicorn_compat)
set(COMPONENTS ${libraries} CACHE STRING "the components asked of find_package")
set(REFUSED "" CACHE STRING "a component that find_package asks of the package and the package must refuse")

if(MODE STREQUAL workers)
  set(ARMUSER_SHARED_MEMORY ON)
  set(ARMUSER_WASM_WORKERS ON)
  set(ARMUSER_CODE_ALLOCATOR ON)
  set(ARMUSER_WASM_RELAXED_SIMD ON)
  set(ARMUSER_JIT_WORKERS 3)
  add_subdirectory("${SOURCE}" armuser)
  add_executable(consume_workers workers.c)
  target_compile_definitions(consume_workers PRIVATE EXPECTED_WORKERS=${ARMUSER_JIT_WORKERS})
  target_compile_options(consume_workers PRIVATE -sWASM_WORKERS)
  file(GENERATE OUTPUT "${CMAKE_CURRENT_BINARY_DIR}/workers.js" CONTENT [=[
// Refuse the number so the run decodes its instruction with the program's allocator.
addToLibrary({
  armu_jit_worker: (first, count, numbers, workers, take) => {
    if (take) Module["workerCount"] = workers;
    return -1;
  },
});
]=])
  target_link_options(consume_workers PRIVATE -sWASM_WORKERS "SHELL:--js-library ${SOURCE}/crates/core/armuser_jit.js"
    "SHELL:--js-library ${CMAKE_CURRENT_BINARY_DIR}/workers.js" -sALLOW_TABLE_GROWTH)
  target_link_libraries(consume_workers PRIVATE armuser::core)
  enable_testing()
  add_test(NAME consume_workers COMMAND consume_workers)
  return()
elseif(MODE STREQUAL shared OR MODE STREQUAL shared_jit)
  set(ARMUSER_SHARED_MEMORY ON)
  add_subdirectory("${SOURCE}" armuser)
  add_executable(consume_shared shared.c)
  target_compile_options(consume_shared PRIVATE -pthread)
  target_link_options(consume_shared PRIVATE -pthread)
  target_link_libraries(consume_shared PRIVATE armuser::core)
  if(MODE STREQUAL shared_jit)
    target_link_options(consume_shared PRIVATE "SHELL:--js-library ${SOURCE}/crates/core/armuser_jit.js" -sALLOW_TABLE_GROWTH)
  endif()
  enable_testing()
  add_test(NAME consume_shared COMMAND consume_shared)
  return()
elseif(MODE STREQUAL find_package)
  if(REFUSED)
    # The package sets the variable of each component it has before it answers: the refusal is of this component and of no other cause (a failed
    # find_dependency leaves the variables of the known components unset).
    find_package(armuser ${VERSION} CONFIG QUIET COMPONENTS ${COMPONENTS} ${REFUSED})
    if(armuser_FOUND OR NOT armuser_core_FOUND OR armuser_${REFUSED}_FOUND)
      message(FATAL_ERROR "the package did not refuse the component ${REFUSED} on its own")
    endif()
    message(FATAL_ERROR "armuser refused the component ${REFUSED}")
  endif()
  find_package(armuser ${VERSION} CONFIG REQUIRED COMPONENTS ${COMPONENTS})
  if(NOT EXISTS ${armuser_DIR}/armuserTargets.cmake)
    message(FATAL_ERROR "${armuser_DIR} has no armuserTargets.cmake: the package is not an install(EXPORT)")
  endif()
elseif(MODE STREQUAL pkg_config)
  find_package(PkgConfig REQUIRED)
  # No --static: the libraries are static only, so the system libraries of the Rust runtime are on Libs.
  foreach(lib IN LISTS libraries)
    string(REPLACE "_" "-" name armuser-${lib})
    pkg_check_modules(armuser_${lib} REQUIRED IMPORTED_TARGET ${name})
  endforeach()
elseif(MODE STREQUAL fetch_content)
  # The parent's install layout is independent of a dependency used only in the build tree.
  set(CMAKE_INSTALL_LIBDIR "${CMAKE_CURRENT_BINARY_DIR}/parent/lib")
  set(CMAKE_INSTALL_INCLUDEDIR "${CMAKE_CURRENT_BINARY_DIR}/parent/include")
  include(FetchContent)
  FetchContent_Declare(armuser GIT_REPOSITORY ${REPOSITORY} GIT_TAG v${VERSION})
  get_property(cache_before DIRECTORY PROPERTY CACHE_VARIABLES)
  FetchContent_MakeAvailable(armuser)
  foreach(lib IN LISTS libraries)
    get_target_property(aliased armuser::${lib} ALIASED_TARGET)
    if(NOT aliased STREQUAL "armuser_${lib}")
      message(FATAL_ERROR "armuser::${lib} is the alias of ${aliased}, not of armuser_${lib}")
    endif()
  endforeach()
  # Of the cache entries that the subproject adds, those of its own names (ARMU*: the CMake modules and project() add CMAKE_* and armuser_* ones) are its options and the
  # paths of the programs of its cargo build, and no other.
  get_property(cache_after DIRECTORY PROPERTY CACHE_VARIABLES)
  list(REMOVE_ITEM cache_after ${cache_before})
  list(FILTER cache_after INCLUDE REGEX "^ARMU")
  set(cache_allowed ARMUSER_INSTALL ARMUSER_SHARED_MEMORY ARMUSER_WASM_FLOAT ARMUSER_WASM_RELAXED_SIMD ARMUSER_CODE_ALLOCATOR ARMUSER_WASM_WORKERS ARMUSER_JIT ARMUSER_AOT ARMU_CARGO ARMU_CARGO_DIR ARMU_RUSTC)
  list(REMOVE_ITEM cache_after ${cache_allowed})
  if(cache_after)
    message(FATAL_ERROR "a subproject defines the cache entries ${cache_after}")
  endif()
  if(TARGET armuser_unit)
    message(FATAL_ERROR "a subproject builds the tests of armuser")
  endif()
elseif(MODE STREQUAL archive)
  # The archive is for a machine with no Rust: if cargo were on the PATH, the test would not show that it is not needed.
  find_program(cargo_in_path cargo)
  if(cargo_in_path)
    message(FATAL_ERROR "the archive test must run without cargo, found ${cargo_in_path}")
  endif()
  # A consumer writes the hash that the release publishes; this test packed the archive itself.
  file(SHA256 ${ARCHIVE} archive_sha256)
  include(FetchContent)
  FetchContent_Declare(armuser URL ${ARCHIVE} URL_HASH SHA256=${archive_sha256})
  FetchContent_MakeAvailable(armuser)
  find_package(armuser ${VERSION} CONFIG REQUIRED COMPONENTS ${COMPONENTS} PATHS ${armuser_SOURCE_DIR} NO_DEFAULT_PATH)
  if(NOT EXISTS ${armuser_DIR}/armuserTargets.cmake)
    message(FATAL_ERROR "${armuser_DIR} has no armuserTargets.cmake: the package is not an install(EXPORT)")
  endif()
else()
  message(FATAL_ERROR "MODE is ${MODE}: find_package, pkg_config, fetch_content, shared, shared_jit, workers or archive")
endif()

enable_testing()
foreach(lib IN LISTS libraries)
  add_executable(consume_${lib} main.c)
  if(MODE STREQUAL pkg_config)
    target_link_libraries(consume_${lib} PRIVATE PkgConfig::armuser_${lib})
  else()
    target_link_libraries(consume_${lib} PRIVATE armuser::${lib})
  endif()
  add_test(NAME consume_${lib} COMMAND consume_${lib} ${VERSION})
endforeach()
