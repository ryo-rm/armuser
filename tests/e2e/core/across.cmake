# One CTest entry of tests/e2e/core/across.mjs: makes the root of the program, hands its run from the native build to the plain 32-bit module and back,
# and removes the root and the core files.
# Arguments: -DRUN=<run_linux> -DNAME=<program> -DEXPECTED=<recorded file> -DCUT=<instructions> -DMODULE=<armuser_linux.wasm> -DDIR=<directory for the cores>
# and those of root.cmake (ROOT, BUILD, EXT, PROGRAMS).
include(${CMAKE_CURRENT_LIST_DIR}/../linux/root.cmake)
file(MAKE_DIRECTORY ${DIR})
execute_process(COMMAND node ${CMAKE_CURRENT_LIST_DIR}/across.mjs ${RUN} ${ROOT} ${NAME} ${EXPECTED} ${CUT} ${DIR} ${MODULE} RESULT_VARIABLE rc)
file(REMOVE_RECURSE ${ROOT} ${DIR})
if(NOT rc EQUAL 0)
  message(FATAL_ERROR "${NAME}: the run handed between the builds does not answer as the recorded kernel did (${rc})")
endif()
