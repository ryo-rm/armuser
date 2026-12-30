cmake_minimum_required(VERSION 3.25)
# A CTest pass expression alone would ignore a nonzero Cargo exit.
execute_process(COMMAND ${cargo} -- --ignored --exact ${entry} --show-output
  OUTPUT_VARIABLE output ECHO_OUTPUT_VARIABLE COMMAND_ERROR_IS_FATAL ANY)
if(NOT output MATCHES "(^|\n)test ${entry} [.][.][.] ok\n" OR
   NOT output MATCHES "(^|\n)test result: ok[.] 1 passed; 0 failed;")
  message(FATAL_ERROR "Expected one passing ${entry} test")
endif()
