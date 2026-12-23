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
set(ARMU_JIT_EXPORTS_aot armu_jit_step armu_jit_slots armu_jit_forget_slots armu_private_jit_bound armu_linux_aot_install armu_linux_aot_clear armu_linux_aot_header armu_linux_jit_stats __indirect_function_table)
set(ARMU_JIT_EXPORTS_jit ${ARMU_JIT_EXPORTS_aot} armu_linux_jit_enable armu_linux_jit_disable armu_linux_jit_record)
# With the default inlining limit, wasm-opt folds both architectures' run loops into armu_cpu_run.
# Keep large functions separate so that a runtime with lazy compilation can skip the unused loops and emitter paths.
set(ARMU_JIT_OPT -O3 --inline-max-combined-binary-size 65536)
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
    COMMAND ${ARMU_WASM_OPT} ${ARMU_JIT_OPT} ${core_linked} -o ${core_out})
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
    COMMAND ${ARMU_WASM_OPT} ${ARMU_JIT_OPT} ${ARMU_JIT_DIR}/armuser_linux_trimmed_${kind}.wasm -o ${plain_out})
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
    COMMAND ${ARMU_WASM_OPT} ${ARMU_JIT_OPT} ${other_dir}/wasm32-unknown-unknown/release/armuser_core.wasm -o ${ARMU_JIT_OTHER})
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

foreach(pkg IN ITEMS core linux)
  foreach(float IN ITEMS "" _float)
    set(env "ARMUSER_JIT_DIR=${ARMU_JIT_DIR}")
    if(float)
      list(APPEND env ARMUSER_JIT_FLOAT=1)
    else()
      list(APPEND env "ARMUSER_JIT_OTHER=${ARMU_JIT_OTHER}")
    endif()
    add_test(NAME jit_${pkg}${float} COMMAND ${ARMU_PNPM} exec vitest run --project jit WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/${pkg})
    set_tests_properties(jit_${pkg}${float} PROPERTIES LABELS "jit;javascript" TIMEOUT 1200 PROCESSORS 2 FIXTURES_REQUIRED built ENVIRONMENT "${env}")
  endforeach()
endforeach()
add_test(NAME jit_core_relaxed COMMAND ${ARMU_PNPM} exec vitest run --project jit WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/core)
set_tests_properties(jit_core_relaxed PROPERTIES LABELS "jit;javascript" TIMEOUT 1200 PROCESSORS 2 FIXTURES_REQUIRED built
  ENVIRONMENT "ARMUSER_JIT_DIR=${ARMU_JIT_DIR};ARMUSER_JIT_FLOAT=1;ARMUSER_JIT_RELAXED=1")

foreach(pkg core linux)
  add_test(NAME jit_${pkg}_workerd COMMAND ${ARMU_PNPM} exec vitest run --project workerd WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/${pkg})
  set_tests_properties(jit_${pkg}_workerd PROPERTIES LABELS "jit;javascript" TIMEOUT 1200 FIXTURES_REQUIRED built ENVIRONMENT "ARMUSER_JIT_DIR=${ARMU_JIT_DIR}")
endforeach()
add_test(NAME jit_core_workerd_relaxed COMMAND ${ARMU_PNPM} exec vitest run --project workerd WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/core)
set_tests_properties(jit_core_workerd_relaxed PROPERTIES LABELS "jit;javascript" TIMEOUT 1200 FIXTURES_REQUIRED built
  ENVIRONMENT "ARMUSER_JIT_DIR=${ARMU_JIT_DIR};ARMUSER_JIT_RELAXED=1")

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
target_compile_options(armuser_threads_jit PRIVATE -fexceptions ${ARMU_UNIT_THREADS})
target_link_options(armuser_threads_jit PRIVATE -fexceptions ${ARMU_UNIT_THREADS} -sINITIAL_MEMORY=67108864 -sEXIT_RUNTIME=1 -sPTHREAD_POOL_SIZE=12 -sALLOW_TABLE_GROWTH
  "SHELL:--js-library ${PROJECT_SOURCE_DIR}/crates/core/armuser_jit.js" "SHELL:--js-library ${PROJECT_SOURCE_DIR}/tests/unit/jit_release.js" "-sDEFAULT_LIBRARY_FUNCS_TO_INCLUDE=$stringToUTF8,$lengthBytesUTF8,$UTF8ToString")
set_property(TARGET armuser_threads_jit APPEND PROPERTY LINK_DEPENDS ${PROJECT_SOURCE_DIR}/crates/core/armuser_jit.js ${PROJECT_SOURCE_DIR}/tests/unit/jit_release.js)
set(ARMU_THREADS_BUNDLES ${PROJECT_BINARY_DIR}/threads_bundles)
add_test(NAME threads_jit_bundles COMMAND ${ARMU_PNPM} exec vitest run --project integration test/integration/threads_bundles.test.ts
  WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/core)
set_tests_properties(threads_jit_bundles PROPERTIES
  ENVIRONMENT "ARMUSER_THREADS_PROGRAM=$<TARGET_FILE:armuser_threads_jit>;ARMUSER_THREADS_BUNDLES=${ARMU_THREADS_BUNDLES};ARMUSER_JIT_DIR=${ARMU_JIT_DIR}"
  TIMEOUT 120 FIXTURES_REQUIRED built FIXTURES_SETUP threads_bundles)
set_property(TEST threads_jit_bundles PROPERTY LABELS threads jit)
# Wasm Workers link without pthread keys. Build the shared core for that host.
set(ARMU_WORKERS_JIT_DIR ${PROJECT_BINARY_DIR}/cargo-wasm-workers-jit)
set(ARMU_WORKERS_JIT_CORE ${ARMU_WORKERS_JIT_DIR}/${ARMU_EM_TARGET}/release/libarmuser_core.a)
add_custom_target(armuser_core_wasm_workers_jit
  COMMAND ${ARMU_CARGO_RUN} ${ARMU_ATOMICS_ENV} ${ARMU_CARGO} rustc -p armuser-core --features jit --crate-type staticlib --release
    --target-dir ${ARMU_WORKERS_JIT_DIR} --target ${ARMU_EM_TARGET} ${ARMU_BUILD_STD} ${ARMU_FREESTANDING} --cfg=armuser_wasm_workers
  COMMAND ${ARMU_DROP_MEM} ${ARMU_WORKERS_JIT_CORE}
  BYPRODUCTS ${ARMU_WORKERS_JIT_CORE} WORKING_DIRECTORY ${PROJECT_SOURCE_DIR} COMMENT "cargo: the core for Wasm Workers with jit" VERBATIM)
add_executable(armuser_wasm_workers_jit tests/unit/test_wasm_workers.c)
add_dependencies(armuser_wasm_workers_jit armuser_core_wasm_workers_jit)
target_compile_definitions(armuser_wasm_workers_jit PRIVATE ARMU_TEST_JIT_WORKERS=${ARMUSER_JIT_WORKERS})
target_include_directories(armuser_wasm_workers_jit PRIVATE ${ARMU_INCLUDE_DIRS})
target_link_libraries(armuser_wasm_workers_jit PRIVATE ${ARMU_WORKERS_JIT_CORE})
target_compile_options(armuser_wasm_workers_jit PRIVATE -sWASM_WORKERS)
target_link_options(armuser_wasm_workers_jit PRIVATE -sWASM_WORKERS -sINITIAL_MEMORY=67108864 -sEXIT_RUNTIME=1 -sALLOW_TABLE_GROWTH
  "SHELL:--js-library ${PROJECT_SOURCE_DIR}/crates/core/armuser_jit.js")
set_property(TARGET armuser_wasm_workers_jit APPEND PROPERTY LINK_DEPENDS ${PROJECT_SOURCE_DIR}/crates/core/armuser_jit.js)
add_test(NAME wasm_workers_jit COMMAND node $<TARGET_FILE:armuser_wasm_workers_jit>)
set_tests_properties(wasm_workers_jit PROPERTIES LABELS "threads;jit" TIMEOUT 120 FIXTURES_REQUIRED built)
configure_file(tests/support/jit_loader.ts jit_loader.mts COPYONLY)
add_test(NAME threads_jit_loader_faults COMMAND node $<TARGET_FILE:armuser_threads_jit> --no-colors --no-skip --test-case=test_loader_faults)
set_tests_properties(threads_jit_loader_faults PROPERTIES LABELS "threads;jit" TIMEOUT 120 FIXTURES_REQUIRED built FAIL_REGULAR_EXPRESSION "${ARMU_SINGLE_CASE}")
armu_unit_tests(threads_jit armuser_threads_jit TIMEOUT 900 LABELS "threads;jit" FIXTURES threads_bundles)
armu_unit_tests(threads_jit_chunked armuser_threads_jit TIMEOUT 900 LABELS "threads;jit" FIXTURES threads_bundles ARGS 32)
set_tests_properties(threads_jit threads_jit_chunked PROPERTIES ENVIRONMENT ARMUSER_THREADS_BUNDLES=${ARMU_THREADS_BUNDLES})
# Its tests of a restore again, each in a process of its own, where every worker asks for its number for the first time.
foreach(case no_two_workers_share_a_number_after_it a_token_that_shares_a_word_is_not_the_workers numbers_the_workers_again
    a_thread_that_only_frees_compiled_code_takes_no_number a_slot_freed_for_an_idle_worker_serves_the_others)
  add_test(NAME threads_jit_restore_${case} COMMAND node $<TARGET_FILE:armuser_threads_jit> --no-colors --test-case=test_restore_${case})
  set_tests_properties(threads_jit_restore_${case} PROPERTIES LABELS "threads;jit" TIMEOUT 120 FIXTURES_REQUIRED built FAIL_REGULAR_EXPRESSION "${ARMU_EMPTY_RUN}")
endforeach()
# Its test of numbers given back, in a process of its own too, where each round runs on the workers of the pool and no others.
add_test(NAME threads_jit_numbers_given_back COMMAND node $<TARGET_FILE:armuser_threads_jit> --no-colors
  --test-case=test_workers_that_end_give_their_numbers_to_the_workers_after_them)
set_tests_properties(threads_jit_numbers_given_back PROPERTIES LABELS "threads;jit" TIMEOUT 120 FIXTURES_REQUIRED built FAIL_REGULAR_EXPRESSION "${ARMU_EMPTY_RUN}")
add_test(NAME threads_jit_numbers_given_back_without_polling COMMAND node --import ${PROJECT_SOURCE_DIR}/tests/unit/worker_clock.mjs
  $<TARGET_FILE:armuser_threads_jit> --no-colors --test-case=test_workers_that_end_give_their_numbers_to_the_workers_after_them)
set_tests_properties(threads_jit_numbers_given_back_without_polling PROPERTIES LABELS "threads;jit" TIMEOUT 120 FIXTURES_REQUIRED built FAIL_REGULAR_EXPRESSION "${ARMU_EMPTY_RUN}")
add_test(NAME threads_jit_key_exhaustion COMMAND node $<TARGET_FILE:armuser_threads_jit> --no-colors --no-skip --test-case=test_worker_cache_recovers_from_key_exhaustion)
set_tests_properties(threads_jit_key_exhaustion PROPERTIES LABELS "threads;jit" TIMEOUT 120 FIXTURES_REQUIRED built FAIL_REGULAR_EXPRESSION "${ARMU_SINGLE_CASE}")
function(armu_worker_variant workers)
  set(ARMU_VARIANT_JIT_DIR ${PROJECT_BINARY_DIR}/cargo-shared-jit-w${workers})
  set(ARMU_VARIANT_JIT_CORE ${ARMU_VARIANT_JIT_DIR}/${ARMU_EM_TARGET}/release/libarmuser_core.a)
  set(ARMU_VARIANT_ENV ${ARMU_ATOMICS_ENV})
  list(TRANSFORM ARMU_VARIANT_ENV REPLACE "^ARMU_JIT_WORKERS=.*" "ARMU_JIT_WORKERS=${workers}")
  add_custom_target(armuser_core_shared_jit_w${workers}
    COMMAND ${ARMU_CARGO_RUN} ${ARMU_VARIANT_ENV} ${ARMU_CARGO} rustc -p armuser-core --features jit --crate-type staticlib --release
      --target-dir ${ARMU_VARIANT_JIT_DIR} --target ${ARMU_EM_TARGET} ${ARMU_BUILD_STD} ${ARMU_FREESTANDING} ${ARMU_TEST_ENTRIES}
    COMMAND ${ARMU_DROP_MEM} ${ARMU_VARIANT_JIT_CORE}
    BYPRODUCTS ${ARMU_VARIANT_JIT_CORE} WORKING_DIRECTORY ${PROJECT_SOURCE_DIR} COMMENT "cargo: the core with atomics and jit for ${workers} workers" VERBATIM)
  add_dependencies(armuser_core_shared_jit_w${workers} armuser_core_shared_jit)
  add_executable(armuser_threads_jit_w${workers} tests/unit/test_threads.cpp)
  add_dependencies(armuser_threads_jit_w${workers} armuser_core_shared_jit_w${workers})
  target_compile_definitions(armuser_threads_jit_w${workers} PRIVATE ARMU_HAS_JIT ARMU_HAS_AOT ARMU_TEST_JIT_WORKERS=${workers})
  target_include_directories(armuser_threads_jit_w${workers} PRIVATE tests/include ${ARMU_INCLUDE_DIRS})
  target_link_libraries(armuser_threads_jit_w${workers} PRIVATE doctest::doctest ${ARMU_VARIANT_JIT_CORE})
  target_compile_options(armuser_threads_jit_w${workers} PRIVATE -fexceptions ${ARMU_UNIT_THREADS})
  target_link_options(armuser_threads_jit_w${workers} PRIVATE -fexceptions ${ARMU_UNIT_THREADS} -sINITIAL_MEMORY=67108864 -sEXIT_RUNTIME=1 -sPTHREAD_POOL_SIZE=12 -sALLOW_TABLE_GROWTH
    "SHELL:--js-library ${PROJECT_SOURCE_DIR}/crates/core/armuser_jit.js" "SHELL:--js-library ${PROJECT_SOURCE_DIR}/tests/unit/jit_release.js" "-sDEFAULT_LIBRARY_FUNCS_TO_INCLUDE=$stringToUTF8,$lengthBytesUTF8,$UTF8ToString")
  set_property(TARGET armuser_threads_jit_w${workers} APPEND PROPERTY LINK_DEPENDS ${PROJECT_SOURCE_DIR}/crates/core/armuser_jit.js ${PROJECT_SOURCE_DIR}/tests/unit/jit_release.js)
endfunction()
if(NOT ARMU_MEMORY64)
  if(ARMUSER_JIT_WORKERS EQUAL 1)
    set(one_worker armuser_threads_jit)
  else()
    armu_worker_variant(1)
    set(one_worker armuser_threads_jit_w1)
  endif()
  foreach(case grouped_slots_retire_on_each_worker a_cpu_that_moves_between_two_workers_runs_the_code_of_each)
    add_test(NAME threads_jit_w1_${case} COMMAND node $<TARGET_FILE:${one_worker}> --no-colors --test-case=test_${case})
    set_tests_properties(threads_jit_w1_${case} PROPERTIES LABELS "threads;jit" TIMEOUT 120 FIXTURES_REQUIRED built FAIL_REGULAR_EXPRESSION "${ARMU_EMPTY_RUN}")
  endforeach()
endif()
if(NOT ARMU_MEMORY64 AND ARMUSER_JIT_WORKERS LESS_EQUAL 32)
  armu_worker_variant(40)
  # Its bundles of its own: a bundle holds the layout of the build that recorded it, which the number of workers changes.
  set(ARMU_W40_BUNDLES ${PROJECT_BINARY_DIR}/threads_bundles_w40)
  add_test(NAME threads_jit_w40_bundles COMMAND ${ARMU_PNPM} exec vitest run --project integration test/integration/threads_bundles.test.ts
    WORKING_DIRECTORY ${PROJECT_SOURCE_DIR}/packages/core)
  set_tests_properties(threads_jit_w40_bundles PROPERTIES
    ENVIRONMENT "ARMUSER_THREADS_PROGRAM=$<TARGET_FILE:armuser_threads_jit_w40>;ARMUSER_THREADS_BUNDLES=${ARMU_W40_BUNDLES};ARMUSER_THREADS_OTHER_BUNDLES=${ARMU_THREADS_BUNDLES};ARMUSER_JIT_DIR=${ARMU_JIT_DIR}"
    LABELS "threads;jit" TIMEOUT 120 FIXTURES_REQUIRED "built;threads_bundles" FIXTURES_SETUP threads_bundles_w40)
  foreach(case a_worker_numbered_32_looks_a_page_up_for_itself workers_that_end_give_their_numbers_to_the_workers_after_them)
    add_test(NAME threads_jit_w40_${case} COMMAND node $<TARGET_FILE:armuser_threads_jit_w40> --no-colors --test-case=test_${case})
    set_tests_properties(threads_jit_w40_${case} PROPERTIES LABELS "threads;jit" TIMEOUT 120 FIXTURES_REQUIRED "built;threads_bundles_w40"
      ENVIRONMENT ARMUSER_THREADS_BUNDLES=${ARMU_W40_BUNDLES} FAIL_REGULAR_EXPRESSION "${ARMU_SINGLE_CASE}")
  endforeach()
endif()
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
  target_compile_options(armuser_threads_jit_trace PRIVATE -fexceptions ${ARMU_UNIT_THREADS})
  target_link_options(armuser_threads_jit_trace PRIVATE -fexceptions ${ARMU_UNIT_THREADS} -sINITIAL_MEMORY=134217728 -sEXIT_RUNTIME=1 -sPTHREAD_POOL_SIZE=12 -sALLOW_TABLE_GROWTH
    "SHELL:--js-library ${PROJECT_SOURCE_DIR}/crates/core/armuser_jit.js" "SHELL:--js-library ${PROJECT_SOURCE_DIR}/tests/unit/jit_release.js" "-sDEFAULT_LIBRARY_FUNCS_TO_INCLUDE=$stringToUTF8,$lengthBytesUTF8,$UTF8ToString")
  set_property(TARGET armuser_threads_jit_trace APPEND PROPERTY LINK_DEPENDS ${PROJECT_SOURCE_DIR}/crates/core/armuser_jit.js ${PROJECT_SOURCE_DIR}/tests/unit/jit_release.js)
  armu_fetch(tla2tools tla2tools.jar https://github.com/tlaplus/tlaplus/releases/download/v1.7.4/tla2tools.jar
    936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88)
  find_package(Java 11 REQUIRED COMPONENTS Runtime)
  function(armu_jit_trace case test_case limit)
    set(name proofs_core_jit_trace_${case})
    set(dir ${PROJECT_BINARY_DIR}/jit-trace/${case})
    set(model ${PROJECT_SOURCE_DIR}/proofs/core)
    file(MAKE_DIRECTORY ${dir}/tmp)
    foreach(module CoreJit CoreJitTraceData CoreJitTraceBounds CoreJitTrace)
      configure_file(${model}/${module}.tla ${dir}/${module}.tla COPYONLY)
    endforeach()
    configure_file(${model}/CoreJitTrace.cfg.in ${dir}/CoreJitTrace.cfg @ONLY)

    add_test(NAME ${name}_clear COMMAND ${CMAKE_COMMAND} -E rm -f ${dir}/JitLog.tla)
    set_tests_properties(${name}_clear PROPERTIES FIXTURES_SETUP ${name}_fresh)
    add_test(NAME ${name}_record COMMAND node $<TARGET_FILE:armuser_threads_jit_trace> --no-colors --test-case=${test_case})
    set_tests_properties(${name}_record PROPERTIES FIXTURES_REQUIRED "built;threads_bundles;${name}_fresh" FIXTURES_SETUP ${name}_data
      ENVIRONMENT "ARMUSER_JIT_TRACE=${dir}/JitLog.tla;ARMUSER_THREADS_BUNDLES=${ARMU_THREADS_BUNDLES}"
      FAIL_REGULAR_EXPRESSION "${ARMU_SINGLE_CASE}")
    add_test(NAME ${name} COMMAND ${Java_JAVA_EXECUTABLE} -Xmx8g -Xss4m -XX:+UseParallelGC -Djava.io.tmpdir=${dir}/tmp -cp ${ARMU_EXT}/tla2tools.jar
      tlc2.TLC -workers 1 -difftrace -cleanup -metadir ${dir}/meta -config CoreJitTrace.cfg CoreJitTrace.tla WORKING_DIRECTORY ${dir})
    set_tests_properties(${name} PROPERTIES FIXTURES_REQUIRED "tla2tools;${name}_data" PROCESSORS 2
      PASS_REGULAR_EXPRESSION "Error: Invariant TraceNotDone is violated[.]")
    set_tests_properties(${name}_clear ${name}_record ${name} PROPERTIES LABELS "jit;threads;proofs;proofs-core;jit-trace" TIMEOUT 1200)
    set_property(TEST ${name} APPEND PROPERTY LABELS tlc)
  endfunction()

  armu_jit_trace(arithmetic test_cpus_on_workers_run_compiled_code_of_their_own_with_the_results_of_the_interpreter 6000)
  armu_jit_trace(groups test_a_guest_store_retires_a_group_member_on_a_running_worker 100000)
  armu_jit_trace(store test_a_guest_store_over_an_instruction_reaches_the_cpus_that_execute_it_at_their_next_check_point 6000)
  armu_jit_trace(unmap test_no_cpu_executes_a_page_after_the_unmap_of_it_returns 6000)
  armu_jit_trace(restore test_restore_numbers_the_workers_again 6000)
  armu_jit_trace(numbers test_restore_no_two_workers_share_a_number_after_it 6000)
  armu_jit_trace(forget test_a_run_that_starts_while_the_engine_forgets_its_compiled_code_is_refused_or_runs_right 100000)
  armu_jit_trace(install test_a_worker_that_ran_before_it_installed_runs_the_bundle_after 100000)
  armu_jit_trace(reinstall test_reinstall_with_the_same_index_replaces_the_loaded_dispatcher 6000)
  armu_jit_trace(bundles test_workers_run_a_bundle_each_installs_and_refuse_one_of_a_core_without_shared_memory 6000)
  armu_jit_trace(reuse test_a_worker_runs_no_module_it_installed_for_a_freed_engine_at_the_same_address 100000)
  armu_jit_trace(install_race test_a_run_that_starts_while_a_bundle_is_installed_or_cleared_is_refused_or_runs_right 100000)

  include(${PROJECT_SOURCE_DIR}/proofs/trace_controls.cmake)
  armu_trace_control(core store collect accept "1,2,3,4,5,6,7,8,9")
  armu_trace_control(core store owed_free reject "1,2,3,4,5,9,6,7,8")
  armu_trace_control(core store missing_free reject "1,2,3,4,5,6,7,8")
  armu_trace_control(core restore sweep accept "1,2,3,25,26,27,28,29,13,14,30,8,31")
  armu_trace_control(core restore missing_forget reject "1,2,3,25,26,27,28,13,14,30,8,31")
  armu_trace_control(core store two_pages accept "1,2,3,32,4,5,6,7,8,9")
  armu_trace_control(core store wrong_page reject "1,2,3,32,4,5,6,7,8,33")
  set(pair "34,12,8,13,35,1,2,3,16,17,18,19,24,23,36,37,38,39,32,40,18,41,24,42,43,44")
  armu_trace_control(core promote pair accept "${pair},45,46,47,48,49,50")
  armu_trace_control(core promote wrong_account reject "${pair},45,46,47,48,51,50")
  armu_trace_control(core promote wrong_charge reject "${pair},52,46,47,48,49,50")
  set(lookup "10,11,12,8,13,14,15,1,2,3,16,17,18,19")
  armu_trace_control(core lookup found accept "${lookup},20,21,22")
  armu_trace_control(core lookup wrong_count reject "${lookup},20,21,23")
  armu_trace_control(core lookup false_miss reject "${lookup},24")
  armu_trace_control(core lookup out_of_order reject "${lookup},20,22,21")
endif()
