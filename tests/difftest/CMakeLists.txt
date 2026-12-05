# The hardware differential smoke (label difftest-smoke, native preset): the CPU of the host is the oracle, so it is added on an AArch64 host under macOS
# or Linux only. difftest runs smoke.tsv (18 corpus lines: integer, load, FP NaN, FP under the FPCR values, exclusive, ctl, branch, vector, and a store aimed
# at the memory of the harness, which the oracle must not run) on the CPU and on the core and records the oracle vectors; replay replays them through the
# core natively and as wasm32 under node. The smoke uses base AArch64 integer, FP and SIMD instructions. The full gate (run.sh) also checks optional
# instructions against its baseline; a host missing a required feature can replay vectors recorded on a capable host.
if(EMSCRIPTEN OR NOT CMAKE_HOST_SYSTEM_PROCESSOR MATCHES "^(arm64|aarch64)$" OR NOT CMAKE_HOST_SYSTEM_NAME MATCHES "^(Darwin|Linux)$")
  return()
endif()
find_package(Threads REQUIRED)
find_program(ARMU_NODE NAMES node REQUIRED)
foreach(prog difftest replay)
  add_executable(armuser_${prog} ${prog}.cpp)
  target_include_directories(armuser_${prog} PRIVATE ${PROJECT_SOURCE_DIR}/tests/include ${CMAKE_CURRENT_SOURCE_DIR})
  # The core of the test build: the harness calls the decoder entry of tests/include/core/decode.h.
  add_dependencies(armuser_${prog} armuser_core_tests)
  target_include_directories(armuser_${prog} PRIVATE ${ARMU_INCLUDE_DIRS})
  target_link_libraries(armuser_${prog} PRIVATE ${ARMU_TEST_CORE} Threads::Threads ${ARMU_NATIVE_LIBS})
endforeach()

# The replay as wasm32: the core again for wasm32 with atomics (the link has a shared memory under -pthread), without the weak mem functions of its
# compiler_builtins, which would win over the C library of the link.
find_program(ARMU_EMXX NAMES em++)
if(NOT ARMU_EMXX OR NOT ARMU_SDK_LLVM_BIN OR NOT ARMU_NODE)
  add_test(NAME difftest_replay_wasm COMMAND sh -c "echo 'the wasm32 replay needs em++, em-config LLVM_ROOT and node on the PATH' >&2; exit 1")
else()
  set(dir ${PROJECT_BINARY_DIR}/cargo-difftest-wasm)
  set(lib ${dir}/wasm32-unknown-emscripten/release/libarmuser_core.a)
  add_custom_target(armuser_difftest_core_wasm
    COMMAND ${ARMU_CARGO_RUN} RUSTFLAGS=-Ctarget-feature=+atomics,+bulk-memory ${ARMU_CARGO} rustc --release -p armuser-core
      --crate-type staticlib --target wasm32-unknown-emscripten --target-dir ${dir} ${ARMU_FREESTANDING} ${ARMU_TEST_ENTRIES}
    COMMAND ${PROJECT_SOURCE_DIR}/tools/drop_builtin_mem.sh ${ARMU_SDK_LLVM_BIN} ${lib}
    BYPRODUCTS ${lib} WORKING_DIRECTORY ${PROJECT_SOURCE_DIR} COMMENT "cargo: the core for the wasm32 replay" VERBATIM)
  # .cjs: the package.json of the repository makes a .js file below it an ES module.
  set(js ${CMAKE_CURRENT_BINARY_DIR}/replay_wasm.cjs)
  add_custom_command(OUTPUT ${js}
    COMMAND ${CMAKE_COMMAND} -E env EMCC_CORES=2 ${ARMU_EMXX} -std=c++20 -O3 -pthread -fno-strict-aliasing -Wall -Wextra -I ${PROJECT_SOURCE_DIR}/include -I ${PROJECT_BINARY_DIR}/include
      -I ${PROJECT_SOURCE_DIR}/tests/include -I ${CMAKE_CURRENT_SOURCE_DIR} ${CMAKE_CURRENT_SOURCE_DIR}/replay.cpp ${lib} -o ${js}
      -sINITIAL_MEMORY=384MB -sSTACK_SIZE=1MB -sENVIRONMENT=node -sNODERAWFS=1 -sEXIT_RUNTIME=1 -sALLOW_MEMORY_GROWTH=0
    DEPENDS ${CMAKE_CURRENT_SOURCE_DIR}/replay.cpp ${CMAKE_CURRENT_SOURCE_DIR}/harness.h ${CMAKE_CURRENT_SOURCE_DIR}/trial.h ${lib} VERBATIM)
  add_custom_target(armuser_replay_wasm ALL DEPENDS ${js})
  add_dependencies(armuser_replay_wasm armuser_difftest_core_wasm)
  add_test(NAME difftest_replay_wasm COMMAND ${ARMU_NODE} ${js} vectors.bin forms_wasm.tsv WORKING_DIRECTORY ${CMAKE_CURRENT_BINARY_DIR})
endif()

add_test(NAME difftest_smoke COMMAND armuser_difftest ${CMAKE_CURRENT_SOURCE_DIR}/smoke.tsv results.tsv fail.txt 60 200 1 vectors.bin 12
  WORKING_DIRECTORY ${CMAKE_CURRENT_BINARY_DIR})
add_test(NAME difftest_smoke_report COMMAND ${ARMU_NODE} ${CMAKE_CURRENT_SOURCE_DIR}/report.ts results.tsv smoke none WORKING_DIRECTORY ${CMAKE_CURRENT_BINARY_DIR})
add_test(NAME difftest_replay_native COMMAND armuser_replay vectors.bin forms_native.tsv WORKING_DIRECTORY ${CMAKE_CURRENT_BINARY_DIR})
# The refusals the gate depends on: a form with a rejected case among four is not a pass, and a vector file that lost its last 16 bytes (the end record)
# or its last record is not replayed as a pass.
add_test(NAME difftest_refuses_partial COMMAND ${ARMU_NODE} ${CMAKE_CURRENT_SOURCE_DIR}/report.ts ${CMAKE_CURRENT_SOURCE_DIR}/partial.tsv partial none
  WORKING_DIRECTORY ${CMAKE_CURRENT_BINARY_DIR})
set(tests difftest_smoke difftest_smoke_report difftest_replay_native difftest_replay_wasm difftest_refuses_partial)
# The line each cut must refuse with: without its last 16 bytes the file has lost the end record, without its last 48 a record is cut short.
set(refusal_16 "RED: the vector file has no end record")
set(refusal_48 "RED: truncated vector file")
foreach(cut 16 48)
  add_test(NAME difftest_cut_${cut} COMMAND sh -c "head -c $(( $(wc -c < vectors.bin) - ${cut} )) vectors.bin > cut${cut}.bin" WORKING_DIRECTORY ${CMAKE_CURRENT_BINARY_DIR})
  add_test(NAME difftest_refuses_cut_${cut} COMMAND armuser_replay cut${cut}.bin cut${cut}_forms.tsv WORKING_DIRECTORY ${CMAKE_CURRENT_BINARY_DIR})
  set_tests_properties(difftest_cut_${cut} PROPERTIES FIXTURES_REQUIRED difftest_vectors FIXTURES_SETUP difftest_cut_${cut})
  set_tests_properties(difftest_refuses_cut_${cut} PROPERTIES FIXTURES_REQUIRED difftest_cut_${cut}
    PASS_REGULAR_EXPRESSION "${refusal_${cut}}")
  list(APPEND tests difftest_cut_${cut} difftest_refuses_cut_${cut})
endforeach()
# A refusal passes on its own line only: any non-zero exit would also pass a traceback or a run that failed for another reason.
set_tests_properties(difftest_refuses_partial PROPERTIES PASS_REGULAR_EXPRESSION "forms PARTIAL")
set_tests_properties(difftest_smoke PROPERTIES FIXTURES_REQUIRED built FIXTURES_SETUP difftest_vectors)
set_tests_properties(difftest_smoke_report difftest_replay_native difftest_replay_wasm PROPERTIES FIXTURES_REQUIRED difftest_vectors)
set_tests_properties(${tests} PROPERTIES LABELS "difftest;difftest-smoke" TIMEOUT 1800)
