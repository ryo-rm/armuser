# The debugger test of core files: write_core runs the guest crash.c until SIGSEGV kills it and writes its core, and lldb, as installed, opens the core
# with the guest's executable in batch mode. The test passes when lldb shows the registers the guest set, the words it wrote to its stack and to a
# page it mapped, the signal and the chain of calls by name. Without lldb it fails.
# Arguments: -DWRITE=<write_core> -DGUEST=<the guest> -DCORE=<the core file to write>
find_program(LLDB lldb PATHS /usr/bin NO_CACHE)
if(NOT LLDB)
  message(FATAL_ERROR "lldb is not installed: this test needs it")
endif()
execute_process(COMMAND ${WRITE} ${GUEST} ${CORE} RESULT_VARIABLE rc OUTPUT_VARIABLE out ERROR_VARIABLE err)
if(NOT rc EQUAL 0)
  message(FATAL_ERROR "write_core failed: ${out}${err}")
endif()
execute_process(COMMAND ${LLDB} --batch --no-lldbinit
    -o "target create ${GUEST} --core ${CORE}"
    -o "register read x20 x21 x22"
    -o "memory read --size 8 --format x --count 1 $x21"
    -o "frame variable local"
    -o "thread backtrace"
    -o "thread list"
  RESULT_VARIABLE rc OUTPUT_VARIABLE out ERROR_VARIABLE err)
message("${out}${err}")
if(NOT rc EQUAL 0)
  message(FATAL_ERROR "lldb failed")
endif()
foreach(expected
    "x20 = 0x0123456789abcdef"
    "x21 = 0x[0-9a-f]+"
    "x22 = 0x[0-9a-f]+"
    "0x[0-9a-f]+: 0xfeedfacecafebeef"
    "local = 6556890168739938526"
    "frame #0: 0x[0-9a-f]+ crash`crash_here"
    "frame #1: 0x[0-9a-f]+ crash`outer"
    "frame #2: 0x[0-9a-f]+ crash`_start"
    "stop reason = SIGSEGV: address not mapped to object \\(fault address=0x8\\)")
  if(NOT "${out}" MATCHES "${expected}")
    message(FATAL_ERROR "lldb did not show ${expected}")
  endif()
endforeach()
