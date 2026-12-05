# Read by CPack when it packs (CPACK_PROJECT_CONFIG_FILE of cmake/install.cmake). The archive generator takes the time of every entry from SOURCE_DATE_EPOCH
# when it is set, and the times of the files otherwise; with 0 as the default, two packs of the same tree give the same bytes.
if("$ENV{SOURCE_DATE_EPOCH}" STREQUAL "")
  set(ENV{SOURCE_DATE_EPOCH} 0)
endif()
