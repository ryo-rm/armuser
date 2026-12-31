if(TARGET armuser_linux_unit)
  set(ARMUSER_A32_SYSCALL_GUESTS "" CACHE PATH "Directory containing the seven ARM EABI syscall recordings")
  if(ARMUSER_A32_SYSCALL_GUESTS STREQUAL "")
    message(STATUS "ARM EABI syscall recordings not registered: ARMUSER_A32_SYSCALL_GUESTS is empty")
  else()
    add_test(NAME arm_eabi_syscall_digests COMMAND ${CMAKE_COMMAND}
      "-DGUESTS=${ARMUSER_A32_SYSCALL_GUESTS}" -DPIN=syscalls
      -P "${PROJECT_SOURCE_DIR}/tests/unit/linux/verify-arm-recordings.cmake")
    set_tests_properties(arm_eabi_syscall_digests PROPERTIES FIXTURES_SETUP arm_eabi_syscalls)
    add_test(NAME arm_eabi_syscall_recordings COMMAND armuser_linux_unit -tc=arm_eabi_probes)
    set_tests_properties(arm_eabi_syscall_recordings PROPERTIES FIXTURES_REQUIRED "built;arm_eabi_syscalls"
      ENVIRONMENT "ARMUSER_A32_SYSCALL_GUESTS=${ARMUSER_A32_SYSCALL_GUESTS}")
  endif()
  set(ARMUSER_A32_OUTSIDE_GUESTS "" CACHE PATH "Directory containing the kernel recording of the signals that ARM and Thumb programs take from outside")
  if(ARMUSER_A32_OUTSIDE_GUESTS STREQUAL "")
    message(STATUS "ARM EABI outside-signal recording not registered: ARMUSER_A32_OUTSIDE_GUESTS is empty")
  else()
    add_test(NAME arm_eabi_outside_digests COMMAND ${CMAKE_COMMAND}
      "-DGUESTS=${ARMUSER_A32_OUTSIDE_GUESTS}" -DPIN=outside
      -P "${PROJECT_SOURCE_DIR}/tests/unit/linux/verify-arm-recordings.cmake")
    set_tests_properties(arm_eabi_outside_digests PROPERTIES FIXTURES_SETUP arm_eabi_outside)
  endif()
  set(a32_dir "${PROJECT_BINARY_DIR}/a32-guests")
  # The SDK on macOS only builds AArch64 guests. The system clang also assembles ARM and Thumb.
  find_program(ARMU_HOST_CLANG clang)
  foreach(compiler "${ARMU_LLVM_BIN}/clang" "${ARMU_HOST_CLANG}")
    execute_process(COMMAND "${compiler}" --print-targets OUTPUT_VARIABLE targets)
    if(targets MATCHES " arm +-")
      set(ARMU_ARM_CLANG "${compiler}")
      break()
    endif()
  endforeach()
  if(NOT ARMU_ARM_CLANG)
    message(FATAL_ERROR "AArch32 tests need clang with the ARM target")
  endif()
  find_program(ARMU_HOST_LLD NAMES ld.lld lld)
  foreach(linker "${ARMU_LLVM_BIN}/lld" "${ARMU_HOST_LLD}")
    if(EXISTS "${linker}")
      set(ARMU_ARM_LLD "${linker}")
      break()
    endif()
  endforeach()
  if(NOT ARMU_ARM_LLD)
    message(FATAL_ERROR "AArch32 tests need lld from the Emscripten SDK or on PATH")
  endif()
  set(arm_programs "")
  foreach(name hello thumb-hello thumb-preload hostcall linux-abi unknown-call memory thread signals limits system)
    list(APPEND arm_programs "${a32_dir}/${name}")
    add_custom_command(OUTPUT "${a32_dir}/${name}"
      COMMAND ${CMAKE_COMMAND} -E make_directory "${a32_dir}"
      COMMAND "${ARMU_ARM_CLANG}" --target=arm-linux-gnueabi -march=armv7-a -c "${PROJECT_SOURCE_DIR}/tests/e2e/a32/${name}.S" -o "${a32_dir}/${name}.o"
      COMMAND "${ARMU_ARM_LLD}" -flavor gnu -m armelf_linux_eabi -T "${PROJECT_SOURCE_DIR}/tests/e2e/a32/hello.ld" "${a32_dir}/${name}.o" -o "${a32_dir}/${name}"
      DEPENDS "tests/e2e/a32/${name}.S" "tests/e2e/a32/hello.ld" VERBATIM)
  endforeach()
  # The lowest page a kernel with vm.mmap_min_addr of 4096 maps.
  list(APPEND arm_programs "${a32_dir}/hello-low")
  add_custom_command(OUTPUT "${a32_dir}/hello-low"
    COMMAND ${CMAKE_COMMAND} -E make_directory "${a32_dir}"
    COMMAND "${ARMU_ARM_CLANG}" --target=arm-linux-gnueabi -march=armv7-a -c "${PROJECT_SOURCE_DIR}/tests/e2e/a32/hello.S" -o "${a32_dir}/hello-low.o"
    COMMAND "${ARMU_ARM_LLD}" -flavor gnu -m armelf_linux_eabi --section-start=.text=0x1000 -T "${PROJECT_SOURCE_DIR}/tests/e2e/a32/hello.ld" "${a32_dir}/hello-low.o" -o "${a32_dir}/hello-low"
    DEPENDS "tests/e2e/a32/hello.S" "tests/e2e/a32/hello.ld" VERBATIM)
  # Two segments with a gap between them.
  list(APPEND arm_programs "${a32_dir}/hint-gap")
  add_custom_command(OUTPUT "${a32_dir}/hint-gap"
    COMMAND ${CMAKE_COMMAND} -E make_directory "${a32_dir}"
    COMMAND "${ARMU_ARM_CLANG}" --target=arm-linux-gnueabi -march=armv7-a -c "${PROJECT_SOURCE_DIR}/tests/e2e/a32/hint-gap.S" -o "${a32_dir}/hint-gap.o"
    COMMAND "${ARMU_ARM_LLD}" -flavor gnu -m armelf_linux_eabi -T "${PROJECT_SOURCE_DIR}/tests/e2e/a32/hint-gap.ld" "${a32_dir}/hint-gap.o" -o "${a32_dir}/hint-gap"
    DEPENDS "tests/e2e/a32/hint-gap.S" "tests/e2e/a32/hint-gap.ld" VERBATIM)
  set(probes "${PROJECT_SOURCE_DIR}/tests/e2e/a32/syscalls")
  foreach(name files signals polling time sockets process ipc passing messages)
    set(binary "${a32_dir}/probe-${name}")
    list(APPEND arm_programs "${binary}")
    add_custom_command(OUTPUT "${binary}"
      COMMAND ${CMAKE_COMMAND} -E make_directory "${a32_dir}"
      COMMAND "${ARMU_ARM_CLANG}" --target=arm-linux-gnueabihf -march=armv7-a -mfpu=vfpv3-d16 -marm
        -O2 -ffreestanding -fno-pic -fomit-frame-pointer -Wall -Wextra -Werror -c "${probes}/${name}.c" -o "${binary}.o"
      COMMAND "${ARMU_ARM_LLD}" -flavor gnu -m armelf_linux_eabi -static "${binary}.o" -o "${binary}"
      DEPENDS "${probes}/${name}.c" "${probes}/guest.h" VERBATIM)
  endforeach()
  foreach(state arm thumb)
    set(binary "${a32_dir}/outside-${state}")
    list(APPEND arm_programs "${binary}")
    add_custom_command(OUTPUT "${binary}"
      COMMAND ${CMAKE_COMMAND} -E make_directory "${a32_dir}"
      COMMAND "${ARMU_ARM_CLANG}" --target=arm-linux-gnueabihf -march=armv7-a -mfpu=vfpv3-d16 -m${state}
        -O2 -ffreestanding -fno-pic -fomit-frame-pointer -Wall -Wextra -Werror -c "${PROJECT_SOURCE_DIR}/tests/e2e/a32/outside/outside.c" -o "${binary}.o"
      COMMAND "${ARMU_ARM_LLD}" -flavor gnu -m armelf_linux_eabi -static "${binary}.o" -o "${binary}"
      DEPENDS "tests/e2e/a32/outside/outside.c" VERBATIM)
  endforeach()
  foreach(name loader pie dynamic-exec)
    if(name STREQUAL "loader")
      set(source loader)
      set(link_options -shared -e _start -z max-page-size=65536)
    else()
      set(source hello)
      set(link_options --dynamic-linker=/ld)
      if(name STREQUAL "pie")
        list(APPEND link_options -pie)
      endif()
    endif()
    list(APPEND arm_programs "${a32_dir}/${name}")
    add_custom_command(OUTPUT "${a32_dir}/${name}"
      COMMAND ${CMAKE_COMMAND} -E make_directory "${a32_dir}"
      COMMAND "${ARMU_ARM_CLANG}" --target=arm-linux-gnueabi -march=armv7-a -c "${PROJECT_SOURCE_DIR}/tests/e2e/a32/${source}.S" -o "${a32_dir}/${name}.o"
      COMMAND "${ARMU_ARM_LLD}" -flavor gnu -m armelf_linux_eabi ${link_options} -o "${a32_dir}/${name}" "${a32_dir}/${name}.o"
      DEPENDS "tests/e2e/a32/${source}.S" VERBATIM)
  endforeach()
  add_custom_target(arm_linux_guests DEPENDS ${arm_programs})
  add_dependencies(armuser_linux_unit arm_linux_guests)
  target_compile_definitions(armuser_linux_unit PRIVATE ARMUSER_A32_ASSEMBLY="${a32_dir}")
  file(APPEND ${PROJECT_BINARY_DIR}/linux_unit_properties.cmake
    "list(FIND linux_unit_TESTS linux_unit.arm_eabi_dynamic_recordings dynamic_test)
if(dynamic_test GREATER_EQUAL 0 AND NOT \"${ARMUSER_A32_DYN_GUESTS}\" STREQUAL \"\")
  set_tests_properties(linux_unit.arm_eabi_dynamic_recordings PROPERTIES FIXTURES_REQUIRED \"built;arm_eabi_dynamic\" ENVIRONMENT \"ARMUSER_A32_DYN_GUESTS=${ARMUSER_A32_DYN_GUESTS}\")
elseif(dynamic_test GREATER_EQUAL 0)
  set_tests_properties(linux_unit.arm_eabi_dynamic_recordings PROPERTIES SKIP_REGULAR_EXPRESSION \"SKIP ARM EABI dynamic recordings\")
endif()
list(FIND linux_unit_TESTS linux_unit.arm_eabi_signals_from_outside_match_the_recording outside_test)
if(outside_test GREATER_EQUAL 0)
  set_tests_properties(linux_unit.arm_eabi_signals_from_outside_match_the_recording PROPERTIES ENVIRONMENT \"ARMUSER_A32_OUTSIDE_GUESTS=${ARMUSER_A32_OUTSIDE_GUESTS}\")
endif()
if(outside_test GREATER_EQUAL 0 AND NOT \"${ARMUSER_A32_OUTSIDE_GUESTS}\" STREQUAL \"\")
  set_tests_properties(linux_unit.arm_eabi_signals_from_outside_match_the_recording PROPERTIES FIXTURES_REQUIRED \"built;arm_eabi_outside\")
elseif(outside_test GREATER_EQUAL 0)
  set_tests_properties(linux_unit.arm_eabi_signals_from_outside_match_the_recording PROPERTIES SKIP_REGULAR_EXPRESSION \"SKIP ARM EABI outside recording\")
endif()
list(FIND linux_unit_TESTS linux_unit.arm_eabi_pi_recordings recordings_test)
if(recordings_test GREATER_EQUAL 0)
  set_tests_properties(linux_unit.arm_eabi_pi_recordings PROPERTIES ENVIRONMENT \"ARMUSER_A32_GUESTS=${ARMUSER_A32_GUESTS}\")
endif()
if(recordings_test GREATER_EQUAL 0 AND NOT \"${ARMUSER_A32_GUESTS}\" STREQUAL \"\")
  set_tests_properties(linux_unit.arm_eabi_pi_recordings PROPERTIES FIXTURES_REQUIRED \"built;arm_eabi_recordings\")
elseif(recordings_test GREATER_EQUAL 0)
  set_tests_properties(linux_unit.arm_eabi_pi_recordings PROPERTIES SKIP_REGULAR_EXPRESSION \"SKIP ARM EABI recordings\")
endif()
")
endif()

foreach(crate core elf linux)
  add_test(NAME a32_${crate} COMMAND ${ARMU_RUST_TEST} test -p armuser-${crate} --lib --features aarch32 ${ARMU_RUST_TEST_ARGS} a32::
    WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
  set_tests_properties(a32_${crate} PROPERTIES RESOURCE_LOCK rust_tests FAIL_REGULAR_EXPRESSION "test result: ok[.] 0 passed")
endforeach()
if(TARGET armuser_linux_unit)
  set_tests_properties(a32_linux PROPERTIES ENVIRONMENT "ARMUSER_A32_ASSEMBLY=${a32_dir}" FIXTURES_REQUIRED built)
  if(NOT ARMUSER_A32_DYN_GUESTS STREQUAL "")
    set_property(TEST a32_linux APPEND PROPERTY ENVIRONMENT "ARMUSER_A32_DYN_GUESTS=${ARMUSER_A32_DYN_GUESTS}")
    set_property(TEST a32_linux APPEND PROPERTY FIXTURES_REQUIRED arm_eabi_dynamic)
  endif()
endif()
add_test(NAME a32_linux_guests COMMAND ${ARMU_RUST_TEST} test -p armuser-linux --features aarch32 --test a32 ${ARMU_RUST_TEST_ARGS}
  WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
set_tests_properties(a32_linux_guests PROPERTIES RESOURCE_LOCK rust_tests FAIL_REGULAR_EXPRESSION "test result: ok[.] 0 passed")
add_test(NAME a32_replay_coverage COMMAND ${ARMU_RUST_TEST} test -p armuser-core --features aarch32 --test a32_replay ${ARMU_RUST_TEST_ARGS}
  WORKING_DIRECTORY ${PROJECT_SOURCE_DIR})
set_tests_properties(a32_replay_coverage PROPERTIES RESOURCE_LOCK rust_tests FAIL_REGULAR_EXPRESSION "test result: ok[.] 0 passed")

option(ARMUSER_A32_REPLAY "Run the Pi recording comparison in native CTest" OFF)
set(ARMUSER_A32_RECORDING "$ENV{ARMUSER_A32_RECORDING}" CACHE PATH "Directory of the Pi recording")
set(ARMUSER_A32_LEGACY_RECORDING "" CACHE PATH "Directory of an optional integer-only v4 recording")

set(pi "${PROJECT_SOURCE_DIR}/tests/difftest/a32")
set(wasi test --offline --locked --release -p armuser-core --test a32_replay --features jit
  --target wasm32-wasip1 --target-dir "${PROJECT_BINARY_DIR}/rust-tests")
set(runner "CARGO_TARGET_WASM32_WASIP1_RUNNER=node ${PROJECT_SOURCE_DIR}/tests/support/a32_wasi.ts")
set(exports "-Clink-arg=--export-table -Clink-arg=--growable-table -Clink-arg=--export=armu_jit_step -Clink-arg=--export=armu_jit_slots")
add_test(NAME a32_compiled_stops COMMAND ${ARMU_RUST_TEST} ${wasi} -- --nocapture differential::
  WORKING_DIRECTORY "${PROJECT_SOURCE_DIR}")
set_tests_properties(a32_compiled_stops PROPERTIES ENVIRONMENT "${runner};RUSTFLAGS=${exports}"
  LABELS a32-replay RESOURCE_LOCK rust_tests FAIL_REGULAR_EXPRESSION "test result: ok[.] 0 passed")
add_test(NAME a32_vfp COMMAND ${ARMU_PNPM} exec vitest run --project unit test/vfp.test.ts --typecheck.enabled=false
  WORKING_DIRECTORY "${PROJECT_SOURCE_DIR}/packages/core")
set_tests_properties(a32_replay_coverage a32_vfp PROPERTIES LABELS a32-replay)

function(armu_replay_test name entry)
  add_test(NAME ${name} COMMAND ${CMAKE_COMMAND} "-Dentry=${entry}" "-Dcargo=${ARMU_RUST_TEST};${ARGN}"
    -P "${pi}/one.cmake" WORKING_DIRECTORY "${PROJECT_SOURCE_DIR}")
endfunction()

function(armu_replay name version recording)
  set(corpus "${PROJECT_BINARY_DIR}/${name}")
  add_test(NAME ${name}_verify COMMAND ${CMAKE_COMMAND} "-DRECORDING=${recording}" "-DCORPUS=${corpus}"
    -DVERSION=${version} -P "${pi}/verify.cmake")
  set_tests_properties(${name}_verify PROPERTIES FIXTURES_SETUP ${name} LABELS a32-replay)
  armu_replay_test(${name} pi_vectors test -p armuser-core --features aarch32 --test a32_replay ${ARMU_RUST_TEST_ARGS} --locked)
  armu_replay_test(${name}_hello pi_hello test -p armuser-elf --features aarch32 --test a32_hello ${ARMU_RUST_TEST_ARGS} --locked)
  armu_replay_test(${name}_compiled pi_vectors ${wasi})
  set_tests_properties(${name} ${name}_hello ${name}_compiled PROPERTIES FIXTURES_REQUIRED ${name} LABELS a32-replay
    RESOURCE_LOCK rust_tests
    ENVIRONMENT "ARMUSER_A32_RECORDING=${recording};ARMUSER_A32_CORPUS=${corpus};ARMUSER_A32_FORMAT=v${version}")
  set_property(TEST ${name}_compiled APPEND PROPERTY ENVIRONMENT "${runner}" "RUSTFLAGS=${exports} --cfg armuser_a32_replay")
endfunction()

set(has_vfp_recording FALSE)
set(recording "${ARMUSER_A32_RECORDING}")
set(legacy "${ARMUSER_A32_LEGACY_RECORDING}")
if(NOT legacy AND EXISTS "${PROJECT_SOURCE_DIR}/build/a32-recording/recording.sha256")
  set(legacy "${PROJECT_SOURCE_DIR}/build/a32-recording")
endif()
foreach(v RANGE 16 4 -1)
  set(dir "${PROJECT_SOURCE_DIR}/build/a32-recording-v${v}")
  if(v GREATER_EQUAL 11)
    set(ARMUSER_A32_V${v}_RECORDING "" CACHE PATH "AArch32 v${v} Pi recording")
    if(ARMUSER_A32_V${v}_RECORDING)
      set(dir "${ARMUSER_A32_V${v}_RECORDING}")
    endif()
  endif()
  if(EXISTS "${dir}/recording.sha256" OR ARMUSER_A32_V${v}_RECORDING)
    armu_replay(a32_pi_v${v} ${v} "${dir}")
    if(v GREATER 4)
      set(has_vfp_recording TRUE)
    endif()
  endif()
  if(recording AND EXISTS "${recording}/recording.sha256")
    file(STRINGS "${recording}/recording.sha256" recorded LIMIT_COUNT 1)
    file(STRINGS "${pi}/inputs-v${v}.sha256" pin LIMIT_COUNT 1)
    if(recorded STREQUAL pin)
      if(v EQUAL 4)
        if(NOT ARMUSER_A32_LEGACY_RECORDING)
          set(legacy "${recording}")
        endif()
      else()
        if(NOT recording STREQUAL dir)
          armu_replay(a32_pi_vfp ${v} "${recording}")
        endif()
        set(has_vfp_recording TRUE)
      endif()
      set(recording "")
    endif()
  endif()
endforeach()
if(legacy)
  armu_replay(a32_pi_legacy 4 "${legacy}")
endif()
if(recording OR (ARMUSER_A32_REPLAY AND NOT has_vfp_recording))
  message(FATAL_ERROR "Missing or unrecognized ARMUSER_A32_RECORDING: ${recording}")
endif()
