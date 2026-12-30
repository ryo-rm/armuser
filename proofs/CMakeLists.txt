# The TLA+ models: TLC on every configuration of core/, mm/ and sched/, two workers each. The Kani harnesses, the Miri runs and the exhaustive decoder test are
# cargo commands, run as steps of the rust-proofs job of .github/workflows/ci.yml.
#
# The tests run in parallel (ctest -j). A test says how many processors it keeps busy (PROCESSORS), and ctest starts tests while the sum is within its jobs:
# two for a TLC run (its two workers). Every TLC run has a state directory of its own under the build directory. The preset's jobs (CMakePresets.json)
# is 8: four runs of two workers; ctest -j N replaces it, N = the cores of the machine fits.
set(ARMU_PROOF_PROCESSORS 2)
armu_fetch(tla2tools tla2tools.jar https://github.com/tlaplus/tlaplus/releases/download/v1.7.4/tla2tools.jar
  936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88)

find_package(Java 11 REQUIRED COMPONENTS Runtime)

# Labels: tlc (every model run), proofs-core (the models of the core) runs when crates/core or crates/linux/src/guest.rs changes, proofs-mm (the models of shared memory) when crates/linux/src/{shared,shared_file,mm}.rs or guest/shared.rs changes, proofs-sched (the models of the scheduler) when
# the scheduling of crates/linux changes.
# The test of CONFIG (a file of the directory of MODULE) passes only on the line by which TLC reports the outcome EXPECT names (the format is below, at the file glob): a parse error or a
# missing file prints no such line, so it fails. A pass that explored no state fails too. The optional fourth argument is the tag of a NoViolation state in viol. A run that hangs is stopped by TIMEOUT (about four times
# the longest run seen on a machine of 16 cores).
function(armu_tlc module config expect)
  get_filename_component(dir ${module} DIRECTORY)
  get_filename_component(spec ${module} NAME)
  if(dir STREQUAL "sched")
    set(label proofs-sched)
  elseif(dir STREQUAL "mm")
    set(label proofs-mm)
  else()
    set(label proofs-core)
  endif()
  set(empty "")
  if(expect STREQUAL "pass")
    set(outcome "Model checking completed. No error has been found.")
    set(empty "(^|\n)0 states generated")
  elseif(expect STREQUAL "Deadlock")
    set(outcome "Error: Deadlock reached[.]")
  elseif(expect STREQUAL "Temporal")
    # TLC does not name the temporal property it found violated: the configuration checks that one alone (see the file glob).
    set(outcome "Error: Temporal properties were violated.")
  else()
    set(outcome "Error: Invariant ${expect} is violated.")
    if(ARGV3)
      # The fourth argument is the tag the violating state holds in viol: the trace ends with `viol = {"tag"}`.
      set(outcome "${outcome}.*viol = \\{\"${ARGV3}\"\\}")
    endif()
  endif()
  string(JOIN "_" name proofs ${dir} ${config})
  # TLC writes the standard modules (Integers.tla and the like) into java.io.tmpdir as it parses: runs that share the directory read each
  # other's half-written files and fail to parse. Each run has a directory of its own.
  set(tmp ${PROJECT_BINARY_DIR}/tlc-tmp/${name})
  file(MAKE_DIRECTORY ${tmp})
  set(workdir ${CMAKE_CURRENT_SOURCE_DIR}/${dir})
  add_test(NAME ${name} COMMAND ${Java_JAVA_EXECUTABLE} -XX:+UseParallelGC -Djava.io.tmpdir=${tmp} -cp ${ARMU_EXT}/tla2tools.jar tlc2.TLC -workers 2 -cleanup
    -metadir ${PROJECT_BINARY_DIR}/tlc/${name} -config ${config}.cfg ${spec}.tla WORKING_DIRECTORY ${workdir})
  set_tests_properties(${name} PROPERTIES LABELS "proofs;${label};tlc" FIXTURES_REQUIRED tla2tools TIMEOUT 3600 PROCESSORS ${ARMU_PROOF_PROCESSORS}
    PASS_REGULAR_EXPRESSION "${outcome}")
  if(empty)
    set_tests_properties(${name} PROPERTIES FAIL_REGULAR_EXPRESSION "${empty}")
  endif()
endfunction()

# Every proofs/DIR/NAME.cfg is a test, proofs_DIR_NAME: a new configuration is run without a line here. The first line of the file says what TLC must do with it:
# `\* expect: pass`, or `\* expect: INVARIANT` for a configuration that must violate that invariant, which shows the property can fail with those constants
# (CoreMapMut*.cfg and CoreJitMut*.cfg: the constants of another configuration and one mutation of the model; X_no_*.cfg: X without one reset or charge of the code;
# X_stuck.cfg, X_waits.cfg and CoreJitReach*.cfg: the states that a property of X speaks of are reached),
# `\* expect: Deadlock` for a blocked loader, or `\* expect: Temporal PROPERTY` for one whose PROPERTIES line names that temporal property alone; for NoViolation a second word is the tag
# its violating state holds in viol. The model is the .tla of the directory whose name begins the configuration's (the only one of sched/). A file with no such line,
# with no model, or with a temporal expectation that does not name its one property, fails the configure.
file(GLOB ARMU_TLC_CONFIGS CONFIGURE_DEPENDS ${CMAKE_CURRENT_SOURCE_DIR}/*/*.cfg)
if(NOT ARMU_TLC_CONFIGS)
  message(FATAL_ERROR "no TLC configuration in ${CMAKE_CURRENT_SOURCE_DIR}")
endif()
foreach(cfg IN LISTS ARMU_TLC_CONFIGS)
  get_filename_component(dir ${cfg} DIRECTORY)
  get_filename_component(config ${cfg} NAME_WE)
  file(STRINGS ${cfg} first LIMIT_COUNT 1)
  if(NOT first MATCHES "^\\\\\\* expect: ([^ ]+)( [^ ]+)?$")
    message(FATAL_ERROR "${cfg} does not begin with `\\* expect: pass` or `\\* expect: INVARIANT [TAG]`")
  endif()
  set(expect ${CMAKE_MATCH_1})
  string(STRIP "${CMAKE_MATCH_2}" tag)
  if(expect STREQUAL "Temporal")
    file(STRINGS ${cfg} props REGEX "^PROPERT(Y|IES) ")
    if(tag STREQUAL "" OR NOT props MATCHES "^PROPERT(Y|IES) +${tag} *$")
      message(FATAL_ERROR "${cfg}: `\\* expect: Temporal PROPERTY` must name the one property of its PROPERTIES line")
    endif()
    set(tag "")
  endif()
  file(GLOB models ${dir}/*.tla)
  list(FILTER models EXCLUDE REGEX "Trace[^/]*\\.tla$")
  list(LENGTH models model_count)
  set(model "")
  foreach(m IN LISTS models)
    get_filename_component(model_name ${m} NAME_WE)
    if(model_count EQUAL 1 OR config MATCHES "^${model_name}")
      set(model ${model_name})
    endif()
  endforeach()
  if(NOT model)
    message(FATAL_ERROR "${cfg} has no model: no .tla of its directory begins its name")
  endif()
  get_filename_component(dir_name ${dir} NAME)
  armu_tlc(${dir_name}/${model} ${config} ${expect} ${tag})
endforeach()

# The fault of a user instruction, in the Ops of a trace check. The guest of the touch case has none but on the page of "touch", and a recorded
# fault names no address: with "fault" the model would take a death at that page for a fault of the guest.
function(armu_sched_trace_ops case)
  if(case STREQUAL "touch")
    set(fault_op "" PARENT_SCOPE)
  else()
    set(fault_op "\"fault\", " PARENT_SCOPE)
  endif()
  if(case STREQUAL "trampoline")
    set(handler_ops [=["sigaction", "kill", "sigreturn", ]=] PARENT_SCOPE)
    set(frames 1 PARENT_SCOPE)
    set(handler_signal 10 PARENT_SCOPE)
    set(disposition h PARENT_SCOPE)
  else()
    set(frames 0 PARENT_SCOPE)
    set(disposition dfl PARENT_SCOPE)
  endif()
endfunction()

function(armu_sched_trace case test_case allow_prefix)
  set(job_op "")
  if(case STREQUAL "job")
    set(job_op "\"sigwait\", ")
  endif()
  armu_sched_trace_ops(${case})
  set(name proofs_sched_trace_${case})
  set(dir ${PROJECT_BINARY_DIR}/sched-trace/${case})
  file(MAKE_DIRECTORY ${dir}/tmp)
  foreach(module ArmuserSched ArmuserSchedTraceData ArmuserSchedTraceBounds ArmuserSchedTrace)
    configure_file(sched/${module}.tla ${dir}/${module}.tla COPYONLY)
  endforeach()
  configure_file(sched/ArmuserSchedTrace.cfg.in ${dir}/ArmuserSchedTrace.cfg @ONLY)

  add_test(NAME ${name}_clear COMMAND ${CMAKE_COMMAND} -E rm -f ${dir}/SchedulerLog.tla)
  set_tests_properties(${name}_clear PROPERTIES FIXTURES_SETUP ${name}_fresh)
  add_test(NAME ${name}_record COMMAND armuser_linux_unit_trace --no-colors --test-case=${test_case})
  set_tests_properties(${name}_record PROPERTIES FIXTURES_REQUIRED "built;${name}_fresh" FIXTURES_SETUP ${name}_data
    ENVIRONMENT "ARMUSER_SCHED_TRACE=${dir}/SchedulerLog.tla" FAIL_REGULAR_EXPRESSION "${ARMU_SINGLE_CASE}")
  add_test(NAME ${name} COMMAND ${Java_JAVA_EXECUTABLE} -Xmx4g -Xss4m -XX:+UseParallelGC -Djava.io.tmpdir=${dir}/tmp -cp ${ARMU_EXT}/tla2tools.jar
    tlc2.TLC -workers 1 -difftrace -cleanup -metadir ${dir}/meta -config ArmuserSchedTrace.cfg ArmuserSchedTrace.tla WORKING_DIRECTORY ${dir})
  set_tests_properties(${name} PROPERTIES FIXTURES_REQUIRED "tla2tools;${name}_data" PROCESSORS ${ARMU_PROOF_PROCESSORS}
    PASS_REGULAR_EXPRESSION "Error: Invariant TraceNotDone is violated[.]")
  set_tests_properties(${name}_clear ${name}_record ${name} PROPERTIES LABELS "proofs;proofs-sched;sched-trace" TIMEOUT 1200)
  set_property(TEST ${name} APPEND PROPERTY LABELS tlc)
endfunction()

if(TARGET armuser_linux_unit_trace)
  armu_sched_trace(arithmetic test_four_threads_of_arithmetic_on_four_workers_compute_what_they_compute_alone FALSE)
  armu_sched_trace(mutex test_calls_handled_beside_workers_run_while_other_slices_run TRUE)
  armu_sched_trace(fault test_a_fault_in_a_thread_on_a_worker_ends_the_program_by_sigsegv FALSE)
  armu_sched_trace(futex test_threads_that_all_wait_with_workers_attached_stop_as_a_deadlock FALSE)
  armu_sched_trace(ppoll test_threads_stuck_in_a_call_that_runs_again_on_workers_stop_as_a_deadlock_in_a_step_without_a_budget FALSE)
  armu_sched_trace(trampoline test_a_worker_returns_through_the_signal_frame_trampoline FALSE)
  armu_sched_trace(job test_a_worker_job_stops_and_a_kill_wins_over_continue FALSE)
  armu_sched_trace(signal test_a_signal_from_outside_reaches_a_thread_that_ran_on_a_worker FALSE)
  armu_sched_trace(budget test_steps_of_one_instruction_on_workers_are_each_charged_one_slice_or_one_call FALSE)
  armu_sched_trace(shared test_a_shared_wake_reaches_the_waiter_that_a_private_one_does_not FALSE)
  armu_sched_trace(touch test_threads_on_workers_touch_a_page_without_memory FALSE)
endif()

# The record of the shared objects (crates/linux/src/share_log.rs) of one test case, checked against mm/LinuxShare.tla. required names the kinds
# of records the case has to make, and model the specification: LinuxShare for shared memory, LinuxShareFile for the mappings of files.
function(armu_share_trace model case test_case required)
  set(name proofs_mm_trace_${case})
  set(dir ${PROJECT_BINARY_DIR}/mm-trace/${case})
  file(MAKE_DIRECTORY ${dir}/tmp)
  foreach(module ${model} ${model}Trace)
    configure_file(mm/${module}.tla ${dir}/${module}.tla COPYONLY)
  endforeach()
  configure_file(mm/${model}Trace.cfg.in ${dir}/${model}Trace.cfg @ONLY)

  add_test(NAME ${name}_clear COMMAND ${CMAKE_COMMAND} -E rm -f ${dir}/LinuxShareLog.tla)
  set_tests_properties(${name}_clear PROPERTIES FIXTURES_SETUP ${name}_fresh)
  add_test(NAME ${name}_record COMMAND armuser_linux_unit_trace --no-colors --test-case=${test_case})
  set_tests_properties(${name}_record PROPERTIES FIXTURES_REQUIRED "built;${name}_fresh" FIXTURES_SETUP ${name}_data
    ENVIRONMENT "ARMUSER_SHARE_TRACE=${dir}/LinuxShareLog.tla" FAIL_REGULAR_EXPRESSION "${ARMU_SINGLE_CASE}")
  add_test(NAME ${name} COMMAND ${Java_JAVA_EXECUTABLE} -XX:+UseParallelGC -Djava.io.tmpdir=${dir}/tmp -cp ${ARMU_EXT}/tla2tools.jar
    tlc2.TLC -workers 1 -difftrace -cleanup -metadir ${dir}/meta -config ${model}Trace.cfg ${model}Trace.tla WORKING_DIRECTORY ${dir})
  set_tests_properties(${name} PROPERTIES FIXTURES_REQUIRED "tla2tools;${name}_data" PROCESSORS ${ARMU_PROOF_PROCESSORS}
    PASS_REGULAR_EXPRESSION "Error: Invariant TraceNotDone is violated[.]")
  set_tests_properties(${name}_clear ${name}_record ${name} PROPERTIES LABELS "proofs;proofs-mm;mm-trace" TIMEOUT 1200)
  set_property(TEST ${name} APPEND PROPERTY LABELS tlc)
endfunction()

if(TARGET armuser_linux_unit_trace)
  set(moves "\"map\", \"alloc\", \"show\", \"fork\", \"hide\", \"unmap\", \"move\", \"drop\", \"free\"")
  armu_share_trace(LinuxShare move test_a_child_moves_and_shrinks_a_shared_mapping_that_its_parent_still_reads "${moves}")
  armu_share_trace(LinuxShare unmapped test_a_child_keeps_a_shared_mapping_that_its_parent_unmapped "\"show\", \"fork\", \"unmap\", \"drop\", \"free\"")
  armu_share_trace(LinuxShare fork test_a_forked_child_and_its_parent_see_each_others_stores_in_a_shared_mapping "\"show\", \"fork\", \"free\"")
  armu_share_trace(LinuxShare memfd_truncate test_a_page_that_ftruncate_takes_from_a_mapped_memory_file_is_sigbus_and_comes_back_as_zeros
    "\"map\", \"size\", \"alloc\", \"show\", \"hide\", \"free\"")
  armu_share_trace(LinuxShare memfd_seal test_a_seal_against_writing_is_busy_while_a_mapping_of_a_child_can_be_written "\"map\", \"fork\", \"seal\", \"drop\"")
  set(stores "\"file_size\", \"file_load\", \"file_show\", \"file_mark\", \"file_protect\", \"file_write\", \"file_clean\"")
  armu_share_trace(LinuxShareFile file_fork test_a_forked_child_shares_a_mapping_of_a_file "${stores}, \"fork\", \"free\"")
  armu_share_trace(LinuxShareFile file_again test_a_store_after_msync_is_written_again "${stores}")
  armu_share_trace(LinuxShareFile file_write test_a_write_to_a_stored_page_keeps_both "${stores}, \"file_patch\"")
  armu_share_trace(LinuxShareFile file_truncate test_ftruncate_below_a_mapped_page_is_sigbus_there "\"file_size\", \"file_load\", \"hide\"")
endif()

include(trace_controls.cmake)
armu_trace_control(sched budget dispatch accept "1,2,3,4,5,6")
armu_trace_control(sched budget unassigned_post reject "1,5,2,3,4,6")
armu_trace_control(sched budget dropped_post reject "1,2,3,4,6")
armu_trace_control(sched budget send_unknown_pid reject "1,2,3,4,5,7,6")
armu_trace_control(sched budget send_known_pid accept "1,2,3,4,5,8,6")
armu_trace_control(sched touch touch_runs_again accept "9,2,3,10,17,11,10,12,13,14,10,2,3,10,15,16,10,17,18,19,10,20,21,10,15,16,10,12,21,10,23")
armu_trace_control(sched touch touch_kills reject "9,2,3,10,17,11,10,12,13,14,10,2,3,10,15,16,10,17,18,19,10,20,21,10,15,16,10,12,21,22,23")
armu_trace_control(mm share lifetime accept "1,2,3,4,5,6,7,8,9,10")
armu_trace_control(mm share free_before_hide NoFreeWhileShown "1,2,3,4,5,10")
armu_trace_control(mm share free_while_mapped NoFreeWhileShown "1,2,3,4,6,7,10")
armu_trace_control(mm share child_copy OneBacking "1,2,3,4,11")
armu_trace_control(mm share unmap_before_hide OneBacking "1,2,3,7")
armu_trace_control(mm share show_unmapped reject "2,3")
armu_trace_control(mm share shrink accept "1,2,3,6,12,10")
armu_trace_control(mm share shrink_before_hide NoViewPastEnd "1,2,3,12")
armu_trace_control(mm share seal accept "1,2,13")
armu_trace_control(mm share seal_with_writable_view SealHolds "14,13")
armu_trace_control(file share lifetime accept "1,2,3,4,5,6,7,8,9,10,11,12,13,14")
armu_trace_control(file share writable_unmarked FileAgree "1,2,3,15")
armu_trace_control(file share write_before_protect DirtyNotLost "1,2,3,4,5,9,10")
armu_trace_control(file share clean_unwritten FileAgree "1,2,3,4,5,7,10")
armu_trace_control(file share free_dirty DirtyNotLost "1,2,3,4,5,12,14")
armu_trace_control(file share load_past_the_end reject "16,2")
