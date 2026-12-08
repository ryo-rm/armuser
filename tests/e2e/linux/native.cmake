# One CTest entry of the system-call programs on the native Linux layer: makes the root of the program, runs tests/e2e/run_linux.c on it and removes the root.
# Arguments: -DRUN=<the runner> -DNAME=<program> -DEXPECTED=<recorded file> -DVIRTUAL=<empty or --virtual-time> and those of root.cmake (ROOT, BUILD, EXT, PROGRAMS).
# With -DCUT=<instructions> the run is cut that often and goes on from its core file (run_linux.c, --core-every).
include(${CMAKE_CURRENT_LIST_DIR}/root.cmake)
set(cut_args "")
if(CUT)
  set(cut_args --core-every ${CUT})
endif()
execute_process(COMMAND ${RUN} ${ROOT} ${NAME} ${EXPECTED} ${VIRTUAL} ${cut_args} RESULT_VARIABLE rc)
file(REMOVE_RECURSE ${ROOT})
if(NOT rc EQUAL 0)
  message(FATAL_ERROR "${NAME}: the layer does not answer as the recorded kernel did (${rc})")
endif()
