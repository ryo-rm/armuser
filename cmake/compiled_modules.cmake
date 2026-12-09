# The WebAssembly modules with compiled code (crates/core/src/jit/), included by cmake/tests.cmake for the wasm32 and wasm64 presets when ARMUSER_COMPILED_MODULES
# is on. Four modules, each built in a target directory of its own so that the modules of the preset stay as they are: the core alone and the plain
# Linux module, each with the feature jit (the compiler and the installer of code compiled ahead of time) and with the feature aot
# (the installer alone); and the four again with the feature wasm-float (the kinds jit_float and aot_float), whose compiled code computes the
# common floating-point cases with WebAssembly's floating-point instructions (crates/core/src/jit/fp.rs). The others are built without it,
# whatever ARMUSER_WASM_FLOAT says. The core alone also with the feature wasm-relaxed-simd (the kinds jit_relaxed and aot_relaxed), whose compiled
# code computes FMLA and FMLS with relaxed SIMD where the engine fuses them (crates/core/src/jit/relaxed.rs), and with cfg(armuser_test_entries)
# for its test entry (packages/core/test/jit/relaxed.test.ts). The tests find them, and the guests of the Linux tests, in ARMU_JIT_DIR (ARMUSER_JIT_DIR, tests/support/jit.ts); the
# wasm32 preset also copies them to build/guests/jit. The wasm64 preset also builds the wasm32 core with the compiler, whose compiled pages the
# test of the other width records (packages/core/test/jit/width.test.ts). The wasm32 preset ships the four built with wasm-float in the npm packages (below).
set(ARMU_JIT_DIR ${PROJECT_BINARY_DIR}/jit)
set(ARMU_JIT_LINK -Clink-arg=--export-table -Clink-arg=--growable-table)
# What the plain module exports beyond crates/wasm/exports.txt: the helper of compiled code (jit.h), the functions of compiled code of the Linux
# layer (linux.h, crates/linux/src/jit.rs) and the function table, which compiled code is put into.
set(ARMU_JIT_EXPORTS_aot armu_jit_step armu_jit_slots armu_jit_forget_slots armu_linux_aot_install armu_linux_aot_clear armu_linux_aot_header armu_linux_jit_stats __indirect_function_table)
set(ARMU_JIT_EXPORTS_jit ${ARMU_JIT_EXPORTS_aot} armu_linux_jit_enable armu_linux_jit_disable armu_linux_jit_record)
set(ARMU_JIT_STEPS "")
set(ARMU_JIT_OUTPUTS "")
foreach(kind IN ITEMS jit aot jit_float aot_float jit_relaxed aot_relaxed)
  string(REGEX REPLACE "_(float|relaxed)$" "" base ${kind})
  set(float "")
  set(entries "")
  if(kind MATCHES "_float$")
    set(float --features armuser-core/wasm-float)
  elseif(kind MATCHES "_relaxed$")
    set(float --features armuser-core/wasm-relaxed-simd)
    set(entries ${ARMU_TEST_ENTRIES})
  endif()
  set(core_dir ${PROJECT_BINARY_DIR}/cargo-${kind})
  set(plain_dir ${PROJECT_BINARY_DIR}/cargo-${kind}-plain)
  set(core_linked ${core_dir}/${ARMU_STANDALONE_TARGET}/release/armuser_core.wasm)
  set(plain_linked ${plain_dir}/${ARMU_STANDALONE_TARGET}/release/armuser_wasm.wasm)
  set(core_out ${ARMU_JIT_DIR}/armuser_core_${kind}.wasm)
  set(plain_out ${ARMU_JIT_DIR}/armuser_linux_${kind}.wasm)
  list(APPEND ARMU_JIT_STEPS
    COMMAND ${ARMU_CARGO_RUN} ${ARMU_CARGO} rustc -p armuser-core --crate-type cdylib --release --target-dir ${core_dir} --target ${ARMU_STANDALONE_TARGET}
      ${ARMU_BUILD_STD_CORE} ${float} --features armuser-core/${base} ${ARMU_FREESTANDING} ${entries} ${ARMU_JIT_LINK} ${ARMU_STANDALONE_LINK}
    COMMAND ${ARMU_WASM_OPT} -O3 ${core_linked} -o ${core_out})
  list(APPEND ARMU_JIT_OUTPUTS ${core_linked} ${core_out})
  if(kind MATCHES "_relaxed$")
    continue()
  endif()
  set(reaches ${ARMU_PLAIN_REACHES})
  set(nodes ${ARMU_PLAIN_NODES})
  foreach(e IN LISTS ARMU_JIT_EXPORTS_${base})
    string(APPEND reaches ",\"export_${e}\"")
    string(APPEND nodes ",{\"name\":\"export_${e}\",\"export\":\"${e}\"}")
  endforeach()
  set(graph ${ARMU_JIT_DIR}/armuser_linux_exports_${kind}.json)
  file(WRITE ${graph} "[{\"name\":\"root\",\"root\":true,\"reaches\":[${reaches}]},${nodes}]\n")
  list(APPEND ARMU_JIT_STEPS
    COMMAND ${ARMU_CARGO_RUN} ${ARMU_CODE_ALLOCATOR_ENV} ${ARMU_CARGO} rustc -p armuser-wasm --crate-type cdylib --release --target-dir ${plain_dir} --target ${ARMU_STANDALONE_TARGET}
      ${ARMU_BUILD_STD} ${float} --features armuser-linux/${base} -- ${ARMU_JIT_LINK}
    COMMAND ${ARMU_WASM_METADCE} -q ${plain_linked} --graph-file ${graph} -o ${ARMU_JIT_DIR}/armuser_linux_trimmed_${kind}.wasm
    COMMAND ${ARMU_WASM_OPT} -O3 ${ARMU_JIT_DIR}/armuser_linux_trimmed_${kind}.wasm -o ${plain_out})
  list(APPEND ARMU_JIT_OUTPUTS ${plain_linked} ${plain_out} ${ARMU_JIT_DIR}/armuser_linux_trimmed_${kind}.wasm)
endforeach()
set(ARMU_JIT_COPY "")
set(ARMU_JIT_OTHER "")
if(ARMU_MEMORY64)
  # The wasm32 core with the compiler, as the wasm32 preset builds it: the stable toolchain of rust-toolchain.toml (the cargo of the cache, without the
  # nightly of this preset) and no standard library built from source.
  set(other_dir ${PROJECT_BINARY_DIR}/cargo-jit-wasm32)
  set(ARMU_JIT_OTHER ${ARMU_JIT_DIR}/armuser_core_jit_wasm32.wasm)
  list(APPEND ARMU_JIT_STEPS
    COMMAND ${ARMU_CARGO_RUN} $CACHE{ARMU_CARGO} rustc -p armuser-core --crate-type cdylib --release --target-dir ${other_dir} --target wasm32-unknown-unknown
      --features armuser-core/jit ${ARMU_FREESTANDING} ${ARMU_JIT_LINK}
    COMMAND ${ARMU_WASM_OPT} -O3 ${other_dir}/wasm32-unknown-unknown/release/armuser_core.wasm -o ${ARMU_JIT_OTHER})
  list(APPEND ARMU_JIT_OUTPUTS ${other_dir}/wasm32-unknown-unknown/release/armuser_core.wasm ${ARMU_JIT_OTHER})
else()
  set(ARMU_JIT_COPY
    COMMAND ${CMAKE_COMMAND} -E make_directory ${ARMU_BUILT_DIR}/jit
    COMMAND ${CMAKE_COMMAND} -E copy_if_different ${ARMU_JIT_DIR}/armuser_core_jit.wasm ${ARMU_JIT_DIR}/armuser_core_aot.wasm
      ${ARMU_JIT_DIR}/armuser_linux_jit.wasm ${ARMU_JIT_DIR}/armuser_linux_aot.wasm ${ARMU_JIT_DIR}/armuser_core_jit_float.wasm
      ${ARMU_JIT_DIR}/armuser_core_aot_float.wasm ${ARMU_JIT_DIR}/armuser_linux_jit_float.wasm ${ARMU_JIT_DIR}/armuser_linux_aot_float.wasm ${ARMU_BUILT_DIR}/jit)
endif()
# After armuser_rust: one cargo at a time.
add_custom_target(armuser_jit ALL
  ${ARMU_JIT_STEPS}
  ${ARMU_JIT_COPY}
  BYPRODUCTS ${ARMU_JIT_OUTPUTS}
  WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}
  COMMENT "cargo: the modules with compiled code"
  VERBATIM)
add_dependencies(armuser_jit armuser_rust)
# What the npm packages ship of them (cmake/tests.cmake, armuser_package): the four built with wasm-float, under the names of their feature alone,
# armuser_core_jit.wasm and armuser_core_aot.wasm in @armuser/core, armuser_linux_jit.wasm and armuser_linux_aot.wasm in @armuser/linux. The others
# are for the tests only.
if(NOT ARMU_MEMORY64)
  set(ARMU_SHIPPED_COPY "")
  foreach(pkg IN ITEMS core linux)
    foreach(base IN ITEMS jit aot)
      list(APPEND ARMU_SHIPPED_COPY COMMAND ${CMAKE_COMMAND} -E copy_if_different ${ARMU_JIT_DIR}/armuser_${pkg}_${base}_float.wasm
        ${ARMU_PACKAGES}/${pkg}/dist/armuser_${pkg}_${base}.wasm)
    endforeach()
  endforeach()
  # The fingerprints of the two Linux modules join that of the plain one in dist/fingerprint.js, for a worker that is given them compiled.
  list(APPEND ARMU_SHIPPED_COPY COMMAND ${CMAKE_COMMAND} -DMODULE=${ARMU_PLAIN} -DJIT=${ARMU_PACKAGES}/linux/dist/armuser_linux_jit.wasm
    -DAOT=${ARMU_PACKAGES}/linux/dist/armuser_linux_aot.wasm -DOUT=${ARMU_PACKAGES}/linux/dist/fingerprint.js -P ${PROJECT_SOURCE_DIR}/cmake/fingerprint.cmake)
  add_custom_target(armuser_package_compiled ALL ${ARMU_SHIPPED_COPY} COMMENT "packages/*/dist: the modules with compiled code" VERBATIM)
  add_dependencies(armuser_package_compiled armuser_jit armuser_package)
endif()

# The guests of the Linux tests: frames brought in after a restore, written by compiled code, evicted under a resident limit (jit_frames, jit_clean),
# a loop in the process, in a forked child or in a child that executes the program again (jit_spawn), and links between pages in a frame region (jit_link).
foreach(g IN ITEMS jit_frames jit_clean jit_spawn jit_link)
  add_custom_command(OUTPUT ${ARMU_GUEST_DIR}/${g}
    COMMAND ${CMAKE_COMMAND} -E make_directory ${ARMU_GUEST_DIR}
    COMMAND ${ARMU_LLVM_BIN}/clang --target=aarch64-linux-gnu -march=armv8-a -O2 -ffreestanding -fno-builtin -fno-stack-protector -mno-outline-atomics -nostdlib
      -Wall -Wextra -Werror -Wno-unused-function -c ${PROJECT_SOURCE_DIR}/tests/e2e/guest/${g}.c -o ${ARMU_GUEST_DIR}/${g}.o
    COMMAND ${ARMU_LLVM_BIN}/lld -flavor gnu -static -o ${ARMU_GUEST_DIR}/${g} ${ARMU_GUEST_DIR}/${g}.o
    DEPENDS ${PROJECT_SOURCE_DIR}/tests/e2e/guest/${g}.c ${PROJECT_SOURCE_DIR}/tests/e2e/linux/sys.h
    VERBATIM)
endforeach()
set(ARMU_JIT_GUEST_COPY "")
if(NOT ARMU_MEMORY64)
  set(ARMU_JIT_GUEST_COPY
    COMMAND ${CMAKE_COMMAND} -E make_directory ${ARMU_BUILT_DIR}
    COMMAND ${CMAKE_COMMAND} -E copy_if_different ${ARMU_GUEST_DIR}/jit_frames ${ARMU_GUEST_DIR}/jit_clean ${ARMU_GUEST_DIR}/jit_spawn ${ARMU_GUEST_DIR}/jit_link ${ARMU_BUILT_DIR})
endif()
add_custom_target(armuser_jit_guests ALL DEPENDS ${ARMU_GUEST_DIR}/jit_frames ${ARMU_GUEST_DIR}/jit_clean ${ARMU_GUEST_DIR}/jit_spawn ${ARMU_GUEST_DIR}/jit_link
  COMMAND ${CMAKE_COMMAND} -E make_directory ${ARMU_JIT_DIR}
  COMMAND ${CMAKE_COMMAND} -E copy_if_different ${ARMU_GUEST_DIR}/jit_frames ${ARMU_GUEST_DIR}/jit_clean ${ARMU_GUEST_DIR}/jit_spawn ${ARMU_GUEST_DIR}/jit_link ${ARMU_JIT_DIR}
  ${ARMU_JIT_GUEST_COPY}
  VERBATIM)

# The tests of compiled code (packages/core/test/jit and packages/linux/test/jit, vitest.jit.config.ts of each package): the interpreter against the
# compiler at thresholds 0 and 64 and against compiled pages recorded, packed (packAot of @armuser/core) and installed, and the options of a Linux session
# and of the command line (packages/linux/test/jit/session.test.ts). ARMUSER_JIT_SOAK multiplies
# the random cases. On wasm64, ARMUSER_JIT_OTHER names the wasm32 core, and the core's tests include the test of the other width. The tests
# named _float run the same on the modules of the kinds jit_float and aot_float (ARMUSER_JIT_FLOAT, tests/support/jit.ts), with the
# interpreter of the module built without wasm-float, the integer kernels, as the core's oracle.
foreach(pkg IN ITEMS core linux)
  foreach(float IN ITEMS "" _float)
    set(env "ARMUSER_JIT_DIR=${ARMU_JIT_DIR}")
    if(float)
      list(APPEND env ARMUSER_JIT_FLOAT=1)
    else()
      list(APPEND env "ARMUSER_JIT_OTHER=${ARMU_JIT_OTHER}")
    endif()
    add_test(NAME jit_${pkg}${float} COMMAND ${ARMU_PNPM} exec vitest run --config vitest.jit.config.ts WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/${pkg})
    set_tests_properties(jit_${pkg}${float} PROPERTIES LABELS "jit;javascript" TIMEOUT 1200 PROCESSORS 2 FIXTURES_REQUIRED built ENVIRONMENT "${env}")
  endforeach()
endforeach()
# The core's tests of the forms of fp.rs and of relaxed.rs on the modules of the kinds jit_relaxed and aot_relaxed (ARMUSER_JIT_RELAXED, vitest.jit.config.ts),
# with the same oracle.
add_test(NAME jit_core_relaxed COMMAND ${ARMU_PNPM} exec vitest run --config vitest.jit.config.ts WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/core)
set_tests_properties(jit_core_relaxed PROPERTIES LABELS "jit;javascript" TIMEOUT 1200 PROCESSORS 2 FIXTURES_REQUIRED built
  ENVIRONMENT "ARMUSER_JIT_DIR=${ARMU_JIT_DIR};ARMUSER_JIT_FLOAT=1;ARMUSER_JIT_RELAXED=1")

# A program of another project that links the core with compiled code into its own module (tests/consume_jit): this project configured again with
# ARMUSER_JIT, or with ARMUSER_AOT (the installer alone), and without tests, built and installed into consume-KIND/prefix (cargo in jit/ of the target
# directory, which keeps the other libraries), then the program built against that tree with find_package and run by its test, which also runs the
# same steps on @armuser/core over the modules above. The program is built twice: through find_package and through the pkg-config file armuser-core.
set(ARMU_CONSUME_JIT_OPTIONS -DCMAKE_TOOLCHAIN_FILE=${CMAKE_TOOLCHAIN_FILE} -DCMAKE_CROSSCOMPILING_EMULATOR=${CMAKE_CROSSCOMPILING_EMULATOR}
  -DCMAKE_C_FLAGS=${CMAKE_C_FLAGS} -DCMAKE_EXE_LINKER_FLAGS=${CMAKE_EXE_LINKER_FLAGS})
foreach(kind IN ITEMS jit aot)
  string(TOUPPER ${kind} upper)
  set(dir ${PROJECT_BINARY_DIR}/consume-${kind})
  set(tree -DARMUSER_${upper}=ON -DBUILD_TESTING=OFF -DCMAKE_INSTALL_PREFIX=${dir}/prefix)
  if(ARMU_MEMORY64)
    list(APPEND tree -DARMU_NIGHTLY=${ARMU_NIGHTLY})
  endif()
  add_test(NAME consume_${kind}_clean COMMAND ${CMAKE_COMMAND} -E rm -rf ${dir}/prefix ${dir}/program ${dir}/program-pkg_config)
  add_test(NAME consume_${kind}_prefix COMMAND ${CMAKE_CTEST_COMMAND} --build-and-test ${PROJECT_SOURCE_DIR} ${dir}/build
    --build-generator ${CMAKE_GENERATOR} --build-makeprogram ${CMAKE_MAKE_PROGRAM} --build-noclean --build-target install
    --build-options ${ARMU_CONSUME_JIT_OPTIONS} ${tree})
  foreach(mode IN ITEMS find_package pkg_config)
    set(test consume_${kind})
    set(program ${dir}/program)
    if(mode STREQUAL pkg_config)
      set(test consume_${kind}_pkg_config)
      set(program ${dir}/program-pkg_config)
    endif()
    add_test(NAME ${test} COMMAND ${CMAKE_CTEST_COMMAND} --build-and-test ${PROJECT_SOURCE_DIR}/tests/consume_jit ${program}
      --build-generator ${CMAKE_GENERATOR} --build-makeprogram ${CMAKE_MAKE_PROGRAM}
      --build-options ${ARMU_CONSUME_JIT_OPTIONS} -DCMAKE_FIND_ROOT_PATH=${dir}/prefix -DJIT_DIR=${ARMU_JIT_DIR} -DKIND=${kind} -DMODE=${mode}
      --test-command ${CMAKE_CTEST_COMMAND} --output-on-failure --no-tests=error)
  endforeach()
  set_tests_properties(consume_${kind}_clean PROPERTIES LABELS jit FIXTURES_REQUIRED built FIXTURES_SETUP consume_${kind}_clean)
  set_tests_properties(consume_${kind}_prefix PROPERTIES LABELS jit TIMEOUT 1200 FIXTURES_REQUIRED "built;consume_${kind}_clean" FIXTURES_SETUP consume_${kind}_prefix RESOURCE_LOCK consume_cargo
    ENVIRONMENT CARGO_TARGET_DIR=${ARMU_CARGO_DIR})
  set_tests_properties(consume_${kind} consume_${kind}_pkg_config PROPERTIES LABELS "jit;javascript" TIMEOUT 600 FIXTURES_REQUIRED "built;consume_${kind}_clean;consume_${kind}_prefix")
  set_tests_properties(consume_${kind}_pkg_config PROPERTIES ENVIRONMENT PKG_CONFIG_PATH=${dir}/prefix/${CMAKE_INSTALL_LIBDIR}/pkgconfig)
endforeach()

# The tests of several cpus on threads (tests/unit/test_threads.cpp) again with compiled code: the core built with atomics and the feature jit, linked
# with the JavaScript library of jit.h (crates/core/armuser_jit.js), so that each worker of the shared memory compiles into its own function table.
set(ARMU_SHARED_JIT_DIR ${PROJECT_BINARY_DIR}/cargo-shared-jit)
set(ARMU_SHARED_JIT_CORE ${ARMU_SHARED_JIT_DIR}/${ARMU_EM_TARGET}/release/libarmuser_core.a)
add_custom_target(armuser_core_shared_jit
  COMMAND ${ARMU_CARGO_RUN} ${ARMU_ATOMICS_ENV} ${ARMU_CARGO} rustc -p armuser-core --features jit --crate-type staticlib --release
    --target-dir ${ARMU_SHARED_JIT_DIR} --target ${ARMU_EM_TARGET} ${ARMU_BUILD_STD} ${ARMU_FREESTANDING} ${ARMU_TEST_ENTRIES}
  COMMAND ${ARMU_DROP_MEM} ${ARMU_SHARED_JIT_CORE}
  BYPRODUCTS ${ARMU_SHARED_JIT_CORE} WORKING_DIRECTORY ${PROJECT_SOURCE_DIR} COMMENT "cargo: the core with atomics and jit" VERBATIM)
add_dependencies(armuser_core_shared_jit armuser_rust)
add_executable(armuser_threads_jit tests/unit/test_threads.cpp)
add_dependencies(armuser_threads_jit armuser_core_shared_jit)
target_compile_definitions(armuser_threads_jit PRIVATE ARMU_HAS_JIT ARMU_HAS_AOT ARMU_TEST_JIT_WORKERS=${ARMUSER_JIT_WORKERS})
target_include_directories(armuser_threads_jit PRIVATE tests/include ${ARMU_INCLUDE_DIRS})
target_link_libraries(armuser_threads_jit PRIVATE doctest::doctest ${ARMU_SHARED_JIT_CORE})
target_compile_options(armuser_threads_jit PRIVATE ${ARMU_UNIT_THREADS})
target_link_options(armuser_threads_jit PRIVATE ${ARMU_UNIT_THREADS} -sINITIAL_MEMORY=67108864 -sEXIT_RUNTIME=1 -sPTHREAD_POOL_SIZE=12 -sALLOW_TABLE_GROWTH
  "SHELL:--js-library ${PROJECT_SOURCE_DIR}/crates/core/armuser_jit.js" "-sDEFAULT_LIBRARY_FUNCS_TO_INCLUDE=$stringToUTF8,$lengthBytesUTF8,$UTF8ToString")
set_property(TARGET armuser_threads_jit APPEND PROPERTY LINK_DEPENDS ${PROJECT_SOURCE_DIR}/crates/core/armuser_jit.js)
# Its test of code compiled ahead of time takes two bundles, which tests/unit/threads_bundles.mjs packs: of the pages the program records, and of those
# the core module without shared memory records (armuser_core_jit.wasm above).
set(ARMU_THREADS_BUNDLES ${PROJECT_BINARY_DIR}/threads_bundles)
add_test(NAME threads_jit_bundles COMMAND node ${PROJECT_SOURCE_DIR}/tests/unit/threads_bundles.mjs ${ARMU_THREADS_BUNDLES} $<TARGET_FILE:armuser_threads_jit>
  ${ARMU_JIT_DIR}/armuser_core_jit.wasm)
set_tests_properties(threads_jit_bundles PROPERTIES TIMEOUT 120 FIXTURES_REQUIRED built FIXTURES_SETUP threads_bundles)
set_property(TEST threads_jit_bundles PROPERTY LABELS threads jit)
armu_unit_tests(threads_jit armuser_threads_jit TIMEOUT 120 LABELS "threads;jit" FIXTURES threads_bundles)
armu_unit_tests(threads_jit_chunked armuser_threads_jit TIMEOUT 120 LABELS "threads;jit" FIXTURES threads_bundles ARGS 32)
set_tests_properties(threads_jit threads_jit_chunked PROPERTIES ENVIRONMENT ARMUSER_THREADS_BUNDLES=${ARMU_THREADS_BUNDLES})
# Its tests of a restore again, each in a process of its own, where every worker asks for its number for the first time.
foreach(case no_two_workers_share_a_number_after_it a_token_that_shares_a_word_is_not_the_workers numbers_the_workers_again
    a_thread_that_only_frees_compiled_code_takes_no_number a_slot_freed_for_an_idle_worker_serves_the_others)
  add_test(NAME threads_jit_restore_${case} COMMAND node $<TARGET_FILE:armuser_threads_jit> --no-colors --test-case=test_restore_${case})
  set_tests_properties(threads_jit_restore_${case} PROPERTIES LABELS "threads;jit" TIMEOUT 120 FIXTURES_REQUIRED built)
endforeach()
# Its test of numbers given back, in a process of its own too, where each round runs on the workers of the pool and no others.
add_test(NAME threads_jit_numbers_given_back COMMAND node $<TARGET_FILE:armuser_threads_jit> --no-colors
  --test-case=test_workers_that_end_give_their_numbers_to_the_workers_after_them)
set_tests_properties(threads_jit_numbers_given_back PROPERTIES LABELS "threads;jit" TIMEOUT 120 FIXTURES_REQUIRED built)
# On wasm32 with at most 32 workers, the same program over a core built for 40, which runs the tests of a limit past 32 (a worker numbered 32,
# numbers given back), each in a process of its own.
if(NOT ARMU_MEMORY64 AND ARMUSER_JIT_WORKERS LESS_EQUAL 32)
  set(ARMU_W40_JIT_DIR ${PROJECT_BINARY_DIR}/cargo-shared-jit-w40)
  set(ARMU_W40_JIT_CORE ${ARMU_W40_JIT_DIR}/${ARMU_EM_TARGET}/release/libarmuser_core.a)
  set(ARMU_W40_ENV ${ARMU_ATOMICS_ENV})
  list(TRANSFORM ARMU_W40_ENV REPLACE "^ARMU_JIT_WORKERS=.*" "ARMU_JIT_WORKERS=40")
  add_custom_target(armuser_core_shared_jit_w40
    COMMAND ${ARMU_CARGO_RUN} ${ARMU_W40_ENV} ${ARMU_CARGO} rustc -p armuser-core --features jit --crate-type staticlib --release
      --target-dir ${ARMU_W40_JIT_DIR} --target ${ARMU_EM_TARGET} ${ARMU_BUILD_STD} ${ARMU_FREESTANDING} ${ARMU_TEST_ENTRIES}
    COMMAND ${ARMU_DROP_MEM} ${ARMU_W40_JIT_CORE}
    BYPRODUCTS ${ARMU_W40_JIT_CORE} WORKING_DIRECTORY ${PROJECT_SOURCE_DIR} COMMENT "cargo: the core with atomics and jit for 40 workers" VERBATIM)
  add_dependencies(armuser_core_shared_jit_w40 armuser_core_shared_jit)
  add_executable(armuser_threads_jit_w40 tests/unit/test_threads.cpp)
  add_dependencies(armuser_threads_jit_w40 armuser_core_shared_jit_w40)
  target_compile_definitions(armuser_threads_jit_w40 PRIVATE ARMU_HAS_JIT ARMU_HAS_AOT ARMU_TEST_JIT_WORKERS=40)
  target_include_directories(armuser_threads_jit_w40 PRIVATE tests/include ${ARMU_INCLUDE_DIRS})
  target_link_libraries(armuser_threads_jit_w40 PRIVATE doctest::doctest ${ARMU_W40_JIT_CORE})
  target_compile_options(armuser_threads_jit_w40 PRIVATE ${ARMU_UNIT_THREADS})
  target_link_options(armuser_threads_jit_w40 PRIVATE ${ARMU_UNIT_THREADS} -sINITIAL_MEMORY=67108864 -sEXIT_RUNTIME=1 -sPTHREAD_POOL_SIZE=12 -sALLOW_TABLE_GROWTH
    "SHELL:--js-library ${PROJECT_SOURCE_DIR}/crates/core/armuser_jit.js" "-sDEFAULT_LIBRARY_FUNCS_TO_INCLUDE=$stringToUTF8,$lengthBytesUTF8,$UTF8ToString")
  set_property(TARGET armuser_threads_jit_w40 APPEND PROPERTY LINK_DEPENDS ${PROJECT_SOURCE_DIR}/crates/core/armuser_jit.js)
  # Its bundles of its own: a bundle holds the layout of the build that recorded it, which the number of workers changes.
  set(ARMU_W40_BUNDLES ${PROJECT_BINARY_DIR}/threads_bundles_w40)
  add_test(NAME threads_jit_w40_bundles COMMAND node ${PROJECT_SOURCE_DIR}/tests/unit/threads_bundles.mjs ${ARMU_W40_BUNDLES}
    $<TARGET_FILE:armuser_threads_jit_w40> ${ARMU_JIT_DIR}/armuser_core_jit.wasm)
  set_tests_properties(threads_jit_w40_bundles PROPERTIES LABELS "threads;jit" TIMEOUT 120 FIXTURES_REQUIRED built FIXTURES_SETUP threads_bundles_w40)
  foreach(case a_worker_numbered_32_looks_a_page_up_for_itself workers_that_end_give_their_numbers_to_the_workers_after_them)
    add_test(NAME threads_jit_w40_${case} COMMAND node $<TARGET_FILE:armuser_threads_jit_w40> --no-colors --test-case=test_${case})
    set_tests_properties(threads_jit_w40_${case} PROPERTIES LABELS "threads;jit" TIMEOUT 120 FIXTURES_REQUIRED "built;threads_bundles_w40"
      ENVIRONMENT ARMUSER_THREADS_BUNDLES=${ARMU_W40_BUNDLES} PASS_REGULAR_EXPRESSION "test cases: +1 \\| +1 passed \\| 0 failed")
  endforeach()
endif()
# On wasm32, the same program over the core built with cfg(armuser_jit_trace) (crates/core/src/engine/trace.rs), which records the steps of
# compiled code that proofs/core/CoreJit.tla has as actions, and the check of its runs against the model (tools/jit_trace.ts): each case in a
# process of its own, of workers compiling, a store over code, an unmap, restores, enable and disable racing runs, installs on every worker,
# and install and clear racing runs. A trace is cut at its first N steps (@N, else --max of the script). Not the
# restore test whose numbers armu_test_jit_take_numbers takes stay taken while workers run: the model has no step for that.
# proofs/CMakeLists.txt pins the same tla2tools.jar.
if(NOT ARMU_MEMORY64)
  set(ARMU_TRACE_JIT_DIR ${PROJECT_BINARY_DIR}/cargo-shared-jit-trace)
  set(ARMU_TRACE_JIT_CORE ${ARMU_TRACE_JIT_DIR}/${ARMU_EM_TARGET}/release/libarmuser_core.a)
  add_custom_target(armuser_core_shared_jit_trace
    COMMAND ${ARMU_CARGO_RUN} ${ARMU_ATOMICS_ENV} ${ARMU_CARGO} rustc -p armuser-core --features jit --crate-type staticlib --release
      --target-dir ${ARMU_TRACE_JIT_DIR} --target ${ARMU_EM_TARGET} ${ARMU_BUILD_STD} ${ARMU_FREESTANDING} ${ARMU_TEST_ENTRIES} --cfg=armuser_jit_trace
    COMMAND ${ARMU_DROP_MEM} ${ARMU_TRACE_JIT_CORE}
    BYPRODUCTS ${ARMU_TRACE_JIT_CORE} WORKING_DIRECTORY ${PROJECT_SOURCE_DIR} COMMENT "cargo: the core with atomics, jit and the record of its steps" VERBATIM)
  add_dependencies(armuser_core_shared_jit_trace armuser_core_shared_jit)
  add_executable(armuser_threads_jit_trace tests/unit/test_threads.cpp)
  add_dependencies(armuser_threads_jit_trace armuser_core_shared_jit_trace)
  target_compile_definitions(armuser_threads_jit_trace PRIVATE ARMU_HAS_JIT ARMU_HAS_AOT ARMU_JIT_TRACE ARMU_TEST_JIT_WORKERS=${ARMUSER_JIT_WORKERS})
  target_include_directories(armuser_threads_jit_trace PRIVATE tests/include ${ARMU_INCLUDE_DIRS})
  target_link_libraries(armuser_threads_jit_trace PRIVATE doctest::doctest ${ARMU_TRACE_JIT_CORE})
  target_compile_options(armuser_threads_jit_trace PRIVATE ${ARMU_UNIT_THREADS})
  target_link_options(armuser_threads_jit_trace PRIVATE ${ARMU_UNIT_THREADS} -sINITIAL_MEMORY=134217728 -sEXIT_RUNTIME=1 -sPTHREAD_POOL_SIZE=12 -sALLOW_TABLE_GROWTH
    "SHELL:--js-library ${PROJECT_SOURCE_DIR}/crates/core/armuser_jit.js" "-sDEFAULT_LIBRARY_FUNCS_TO_INCLUDE=$stringToUTF8,$lengthBytesUTF8,$UTF8ToString")
  set_property(TARGET armuser_threads_jit_trace APPEND PROPERTY LINK_DEPENDS ${PROJECT_SOURCE_DIR}/crates/core/armuser_jit.js)
  armu_fetch(tla2tools tla2tools.jar https://github.com/tlaplus/tlaplus/releases/download/v1.7.4/tla2tools.jar
    936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88)
  find_package(Java 11 REQUIRED COMPONENTS Runtime)
  set(ARMU_TRACE_CASES
    test_cpus_on_workers_run_compiled_code_of_their_own_with_the_results_of_the_interpreter
    test_a_guest_store_over_an_instruction_reaches_the_cpus_that_execute_it_at_their_next_check_point@6000
    test_no_cpu_executes_a_page_after_the_unmap_of_it_returns@6000
    test_restore_numbers_the_workers_again
    test_restore_no_two_workers_share_a_number_after_it
    test_a_run_that_starts_while_the_engine_forgets_its_compiled_code_is_refused_or_runs_right@100000
    test_a_worker_that_ran_before_it_installed_runs_the_bundle_after@100000
    test_workers_run_a_bundle_each_installs_and_refuse_one_of_a_core_without_shared_memory
    test_a_worker_runs_no_module_it_installed_for_a_freed_engine_at_the_same_address@100000
    test_a_run_that_starts_while_a_bundle_is_installed_or_cleared_is_refused_or_runs_right@100000)
  set(ARMU_TRACE_ARGS "")
  foreach(c IN LISTS ARMU_TRACE_CASES)
    list(APPEND ARMU_TRACE_ARGS --case ${c})
  endforeach()
  add_test(NAME proofs_core_jit_trace COMMAND node ${PROJECT_SOURCE_DIR}/tools/jit_trace.ts --java ${Java_JAVA_EXECUTABLE} --jar ${ARMU_EXT}/tla2tools.jar
    --model ${PROJECT_SOURCE_DIR}/proofs/core --out ${PROJECT_BINARY_DIR}/jit-trace --program $<TARGET_FILE:armuser_threads_jit_trace>
    --env ARMUSER_THREADS_BUNDLES=${ARMU_THREADS_BUNDLES} ${ARMU_TRACE_ARGS})
  set_tests_properties(proofs_core_jit_trace PROPERTIES LABELS "threads;jit;proofs-core;tlc" TIMEOUT 1200
    FIXTURES_REQUIRED "built;tla2tools;threads_bundles")
endif()
