# The inputs that no package manager carries (guest packages, specifications, test sources, the tools of the proofs) are downloaded by URL into build/ext (ARMU_EXT) and
# checked by SHA-256 there. The URL and the hash of an input are written once, where it is first named.
#
# armu_fetch(FIXTURE NAME URL SHA256) adds the test fetch_NAME, which sets up FIXTURE: an input is fetched when a test that needs it runs, never at configure
# time. armu_fetch(FIXTURE NAME) adds FIXTURE to the test of an input named before.
# As a script, for what is run by hand: cmake -DFILE=PATH -DURL=URL -DSHA256=HASH -P cmake/fetch.cmake
set(ARMU_EXT "${PROJECT_SOURCE_DIR}/build/ext" CACHE PATH "Directory for verified test inputs")
function(armu_fetch fixture name)
  # The URL and the hash of the input, as a list.
  get_property(input GLOBAL PROPERTY ARMU_FETCH_${name})
  if(ARGC EQUAL 2)
    if(NOT input)
      message(FATAL_ERROR "armu_fetch(${fixture} ${name}): no call named the URL and the SHA-256 of ${name} before")
    endif()
  elseif(ARGC EQUAL 4)
    set(input ${ARGV2} ${ARGV3})
    set_property(GLOBAL PROPERTY ARMU_FETCH_${name} "${input}")
  else()
    message(FATAL_ERROR "usage: armu_fetch(FIXTURE NAME [URL SHA256])")
  endif()
  list(GET input 0 url)
  list(GET input 1 sha256)
  if(NOT TEST fetch_${name})
    add_test(NAME fetch_${name} COMMAND ${CMAKE_COMMAND} -DFILE=${ARMU_EXT}/${name} -DURL=${url} -DSHA256=${sha256}
      -P ${CMAKE_CURRENT_FUNCTION_LIST_FILE})
    set_tests_properties(fetch_${name} PROPERTIES TIMEOUT 1800)
  endif()
  set_property(TEST fetch_${name} APPEND PROPERTY FIXTURES_SETUP ${fixture})
endfunction()

if(CMAKE_SCRIPT_MODE_FILE STREQUAL CMAKE_CURRENT_LIST_FILE)
  if(NOT FILE OR NOT URL OR NOT SHA256 MATCHES "^[0-9a-f]+$")
    message(FATAL_ERROR "usage: cmake -DFILE=PATH -DURL=URL -DSHA256=HASH -P ${CMAKE_CURRENT_LIST_FILE}")
  endif()
  file(LOCK ${FILE}.lock GUARD PROCESS TIMEOUT 1800)
  set(part ${FILE}.part)
  # The pin of a googlesource file covers the decoded bytes.
  if(URL MATCHES "[?]format=TEXT$")
    file(DOWNLOAD "${URL}" "${part}.base64" STATUS status)
    if(NOT status MATCHES "^0;")
      message(FATAL_ERROR "${URL}: ${status}")
    endif()
    execute_process(COMMAND base64 -d INPUT_FILE "${part}.base64" OUTPUT_FILE "${part}" COMMAND_ERROR_IS_FATAL ANY)
    file(REMOVE "${part}.base64")
    file(SHA256 "${part}" have)
    if(NOT have STREQUAL SHA256)
      message(FATAL_ERROR "${URL}: decoded SHA-256 ${have}, expected ${SHA256}")
    endif()
  else()
    file(DOWNLOAD "${URL}" "${part}" EXPECTED_HASH SHA256=${SHA256})
  endif()
  file(RENAME "${part}" "${FILE}")
endif()
