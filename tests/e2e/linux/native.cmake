# One CTest entry of the system-call programs on the native Linux layer: makes the root of the program, runs tests/e2e/run_linux.c on it and removes the root.
# Arguments: -DRUN=<the runner> -DNAME=<program> -DEXPECTED=<recorded file> -DVIRTUAL=<empty or --virtual-time> and those of root.cmake (ROOT, BUILD, EXT, PROGRAMS).
include(${CMAKE_CURRENT_LIST_DIR}/root.cmake)
execute_process(COMMAND ${RUN} ${ROOT} ${NAME} ${EXPECTED} ${VIRTUAL} RESULT_VARIABLE rc)
file(REMOVE_RECURSE ${ROOT})
if(NOT rc EQUAL 0)
  message(FATAL_ERROR "${NAME}: the layer does not answer as the recorded kernel did (${rc})")
endif()
