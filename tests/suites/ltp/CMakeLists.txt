include(ExternalProject)
FetchContent_MakeAvailable(ltp)
find_program(make make REQUIRED)
# LTP compares these paths with the physical working directory.
file(REAL_PATH ${ltp_SOURCE_DIR} src)
file(REAL_PATH ${CMAKE_CURRENT_BINARY_DIR} here)
set(build ${here}/build)
set(tops top_srcdir=${src} top_builddir=${build})
set(compile ${make} -f ${src}/Makefile ${tops} lib-all)
foreach(dir lib kernel/syscalls kernel/ipc/msgstress kernel/ipc/pipeio kernel/security/prot_hsymlinks kernel/security/dirtyc0w kernel/security/dirtyc0w_shmem kernel/security/dirtypipe)
  set(at testcases/${dir})
  file(MAKE_DIRECTORY ${build}/${at})
  set(command ${make} -f ${src}/${at}/Makefile -C ${build}/${at} ${tops})
  list(APPEND compile COMMAND ${command} COMMAND ${command} DESTDIR=${root} install)
endforeach()
ExternalProject_Add(ltp_build SOURCE_DIR ${src} BINARY_DIR ${build} DOWNLOAD_COMMAND ""
  CONFIGURE_COMMAND ${CMAKE_COMMAND} -E env PKG_CONFIG_PATH= PKG_CONFIG_LIBDIR=<BINARY_DIR>
    <SOURCE_DIR>/configure --host=aarch64-linux-gnu --prefix=/opt/ltp
    "CC=${CMAKE_C_COMPILER} ${CMAKE_C_FLAGS_INIT}" AR=${tools}/llvm-ar RANLIB=${tools}/llvm-ranlib STRIP=${tools}/llvm-strip
    CFLAGS=-O1 "LDFLAGS=--ld-path=${tools}/ld.lld --rtlib=libgcc --unwindlib=libgcc -static -s"
  BUILD_COMMAND ${compile} BUILD_JOB_SERVER_AWARE TRUE
  INSTALL_COMMAND find ${root}/opt/ltp/testcases/bin -type f -exec chmod 555 {} +)

set(env PATH=/opt/ltp/testcases/bin:/bin:/sbin:/usr/bin:/usr/sbin HOME=/root LANG=C TERM=dumb LTPROOT=/opt/ltp TMPDIR=/tmp
  KCONFIG_SKIP_CHECK=1 LTP_COLORIZE_OUTPUT=n LTP_RUNTIME_MUL=0.1 LTP_TIMEOUT_MUL=10)
foreach(word IN LISTS env)
  list(APPEND launch --env ${word})
endforeach()
# test_ioctl uses the functions of test.sh, which requires an identifier and case count.
# It enumerates numbered terminals. Give it a pseudo-terminal when there is no virtual console.
string(CONCAT script
  [=[if [ "$0" = test_ioctl ]; then ]=]
  [=[[ -c /dev/tty0 ] || ln -s /dev/ptmx /dev/tty0 || exit 1; ]=]
  [=[TCID=ioctl02; TST_TOTAL=1; . test.sh; . "$0"; else "$0" "$@"; fi; exit $?]=])
set(cases ${here}/cases)
file(STRINGS ${src}/runtest/syscalls entries REGEX "^[^#]")
list(JOIN entries "\n" commands)
file(CONFIGURE OUTPUT ${cases} CONTENT "${commands}\n" @ONLY)
add_custom_target(record_ltp
  COMMAND ${node} ${CMAKE_SOURCE_DIR}/record.ts ${here}/record ${root} ${ltp_revision} ltp ${cases} "${script}" ${env}
  DEPENDS ltp_build VERBATIM)

if(NOT BUILD_TESTING)
  return()
endif()
set(record ${CMAKE_CURRENT_SOURCE_DIR}/kernel.txt)
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS ${record} ${src}/runtest/syscalls)
file(STRINGS ${record} lines)
list(POP_FRONT lines header)
if(NOT header MATCHES "^# ${ltp_revision} on Linux [^ ]+ aarch64$")
  message(FATAL_ERROR "Wrong LTP kernel record: ${header}")
endif()
foreach(line IN LISTS lines)
  if(NOT line MATCHES "^([a-zA-Z0-9_]+) (pass|skip|fail)$")
    message(FATAL_ERROR "Invalid kernel verdict: ${line}")
  endif()
  if(DEFINED verdict_${CMAKE_MATCH_1})
    message(FATAL_ERROR "Duplicate kernel verdict: ${line}")
  endif()
  set(verdict_${CMAKE_MATCH_1} ${CMAKE_MATCH_2})
endforeach()

# A result starts with file:line: or a test name and number. Concurrent writers can share a line.
set(prefix "([^ \t\r\n:]+:[0-9]+:[ \t]+|(^|\n)[^ \t\r\n]+[ \t]+[0-9]+[ \t]+|[^ \t\r\n]+[ \t]+[0-9]+[ \t][ \t]+)")
set(ok "${prefix}TPASS[ \t]*:.*case[.]ts: exit 0\n$")
set(failure "${prefix}(TFAIL|TBROK|TWARN|TCONF)[ \t]*:")
# LTP combines TFAIL, TBROK, TWARN and TCONF bits. A partial skip can exit zero.
set(bad "${failure}.*case[.]ts: exit ([0-7]|3[2-9])\n$")
set(invalid "armuser: |Test timeouted|Test killed")
add_test(NAME list:ltp COMMAND ${CMAKE_COMMAND} -Drecord=${record} -Druntest=${src}/runtest/syscalls -P ${CMAKE_SOURCE_DIR}/check.cmake)
set_tests_properties(list:ltp PROPERTIES LABELS "ltp;listing")
# Older programs end on a specific TINFO line and use the exit status for success.
set(completion ${CMAKE_CURRENT_SOURCE_DIR}/completion.txt)
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS ${completion})
file(STRINGS ${completion} markers)
foreach(marker IN LISTS markers)
  if(NOT marker MATCHES "^([a-z0-9]+) (.+)$")
    message(FATAL_ERROR "Invalid completion marker: ${marker}")
  endif()
  if(NOT verdict_${CMAKE_MATCH_1} STREQUAL "pass" OR DEFINED last_${CMAKE_MATCH_1})
    message(FATAL_ERROR "Unknown, disabled or duplicate program: ${marker}")
  endif()
  set(last_${CMAKE_MATCH_1} "${CMAKE_MATCH_2}")
endforeach()
foreach(entry IN LISTS entries)
  separate_arguments(words UNIX_COMMAND "${entry}")
  list(POP_FRONT words case)
  if(NOT DEFINED verdict_${case} OR NOT words)
    message(FATAL_ERROR "Invalid or unrecorded LTP case: ${entry}")
  endif()
  set(name ltp:${case})
  add_test(NAME ${name} COMMAND ${launch} --cwd /tmp --argv0 /bin/sh -- @ROOT@/bin/busybox -c "${script}" ${words})
  string(REGEX REPLACE "_64$" "" program "${case}")
  set(required "${ok}")
  if(DEFINED last_${program})
    set(required "(^|\n)${program}[ \t]+0[ \t]+TINFO[ \t]*:[ \t]+${last_${program}}\ncase[.]ts: exit 0\n$")
  endif()
  set_tests_properties(${name} PROPERTIES TIMEOUT 1800 LABELS ltp
    PASS_REGULAR_EXPRESSION "${required}" FAIL_REGULAR_EXPRESSION "${invalid}|${failure}")
  if(NOT verdict_${case} STREQUAL "pass")
    set_tests_properties(${name} PROPERTIES DISABLED TRUE)
  endif()
endforeach()
list(LENGTH entries num_cases)
list(LENGTH lines num_verdicts)
if(NOT num_cases EQUAL num_verdicts)
  message(FATAL_ERROR "LTP kernel record has ${num_verdicts} verdicts for ${num_cases} cases")
endif()
expect(ltp)
