# The debugger test of core files: write_core runs the guest crash.c until SIGSEGV kills it and writes its core, and lldb, as installed, opens the core
# with the guest's executable in batch mode. The test passes when lldb shows the registers the guest set, the words it wrote to its stack and to a
# page it mapped, the signal, its code and the chain of calls by name. Without lldb it fails.
# Two wordings of lldb are accepted. Older ones (18, the package of Ubuntu 24.04) print "stop reason = signal SIGSEGV: address not mapped to object"
# and no fault address; newer ones (the Apple lldb) print "stop reason = SIGSEGV: address not mapped to object (fault address=0x8)". The signal and
# the code are checked in both. The fault address is checked wherever lldb shows it: in the stop reason, and in the siginfo of "thread siginfo".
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
    -o "thread siginfo"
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
    "stop reason = (signal )?SIGSEGV: address not mapped to object")
  if(NOT "${out}" MATCHES "${expected}")
    message(FATAL_ERROR "lldb did not show ${expected}")
  endif()
endforeach()
# The fault address, where this lldb shows it, must be 0x8, the address the guest touched.
if("${out}" MATCHES "fault address=")
  if(NOT "${out}" MATCHES "fault address=0x8[^0-9a-fx]")
    message(FATAL_ERROR "lldb did not show the fault address 0x8 in the stop reason")
  endif()
endif()
# The siginfo of the thread: signal 11 (SIGSEGV), code 1 (SEGV_MAPERR) and the address. An lldb without siginfo of core files prints no si_signo.
if("${out}" MATCHES "si_signo = ")
  foreach(expected "si_signo = 11[^0-9]" "si_code = 1[^0-9]" "si_addr = 0x0*8[^0-9a-fx]")
    if(NOT "${out}" MATCHES "${expected}")
      message(FATAL_ERROR "lldb did not show ${expected} in the siginfo")
    endif()
  endforeach()
endif()
