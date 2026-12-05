# The TLA+ models: TLC on every configuration of core/ and sched/, two workers each. The Kani harnesses, the Miri runs and the exhaustive decoder test are
# cargo commands, run as steps of the rust-proofs job of .github/workflows/ci.yml.
#
# The tests run in parallel (ctest -j). A test says how many processors it keeps busy (PROCESSORS), and ctest starts tests while the sum is within its jobs:
# two for a TLC run (its two workers). Every TLC run has a state directory of its own under the build directory. The preset's jobs (CMakePresets.json)
# is 8: four runs of two workers; ctest -j N replaces it, N = the cores of the machine fits.
set(ARMU_PROOF_PROCESSORS 2)
armu_fetch(tla2tools tla2tools.jar https://github.com/tlaplus/tlaplus/releases/download/v1.7.4/tla2tools.jar
  936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88)

find_package(Java 11 REQUIRED COMPONENTS Runtime)

# Labels: tlc (every model run), proofs-core (the models of the core) runs when crates/core or crates/linux/src/guest.rs changes, proofs-sched (the models of the scheduler) when
# the scheduling of crates/linux changes.
# The test of CONFIG (a file of the directory of MODULE) passes only on the line by which TLC reports the outcome EXPECT names (the format is below, at the file glob): a parse error or a
# missing file prints no such line, so it fails. A pass that explored no state fails too. The optional fourth argument is the tag of a NoViolation state in viol. A run that hangs is stopped by TIMEOUT (about four times
# the longest run seen on a machine of 16 cores).
function(armu_tlc module config expect)
  get_filename_component(dir ${module} DIRECTORY)
  get_filename_component(spec ${module} NAME)
  if(dir STREQUAL "sched")
    set(label proofs-sched)
  else()
    set(label proofs-core)
  endif()
  set(empty "")
  if(expect STREQUAL "pass")
    set(outcome "Model checking completed. No error has been found.")
    set(empty "(^|\n)0 states generated")
  elseif(expect STREQUAL "Temporal")
    set(outcome "Error: Temporal properties were violated.")
  else()
    set(outcome "Error: Invariant ${expect} is violated.")
    if(ARGV3)
      # The fourth argument is the tag the violating state holds in viol: the trace ends with `viol = {"tag"}`.
      set(outcome "${outcome}.*viol = \\{\"${ARGV3}\"\\}")
    endif()
  endif()
  string(JOIN "_" name proofs ${dir} ${config})
  add_test(NAME ${name} COMMAND ${Java_JAVA_EXECUTABLE} -XX:+UseParallelGC -cp ${ARMU_EXT}/tla2tools.jar tlc2.TLC -workers 2 -cleanup
    -metadir ${PROJECT_BINARY_DIR}/tlc/${name} -config ${config}.cfg ${spec}.tla WORKING_DIRECTORY ${CMAKE_CURRENT_SOURCE_DIR}/${dir})
  set_tests_properties(${name} PROPERTIES LABELS "proofs;${label};tlc" FIXTURES_REQUIRED tla2tools TIMEOUT 3600 PROCESSORS ${ARMU_PROOF_PROCESSORS}
    PASS_REGULAR_EXPRESSION "${outcome}")
  if(empty)
    set_tests_properties(${name} PROPERTIES FAIL_REGULAR_EXPRESSION "${empty}")
  endif()
endfunction()

# Every proofs/DIR/NAME.cfg is a test, proofs_DIR_NAME: a new configuration is run without a line here. The first line of the file says what TLC must do with it:
# `\* expect: pass`, or `\* expect: INVARIANT` (Temporal for a temporal property) for a configuration with one change that must violate that invariant, which shows
# the property can fail with those constants (CoreMapMut*.cfg: the constants of another configuration and one mutation of the model; X_no_*.cfg: X without one reset or charge of
# the code; X_stuck.cfg and X_waits.cfg: the states that a property of X speaks of are reached); for NoViolation a second word is the tag its violating state holds in viol. The model is the .tla of the directory
# whose name begins the configuration's (the only one of sched/). A file with no such line, or with no model, fails the configure.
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
  file(GLOB models ${dir}/*.tla)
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
