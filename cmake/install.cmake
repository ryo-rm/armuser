# The install rules, included by CMakeLists.txt (native and Emscripten builds alike: a build installs the libraries it made). What an embedder takes: the public headers and the static libraries, with the CMake
# package (find_package(armuser CONFIG): the targets armuser::core, armuser::elf, armuser::linux and armuser::unicorn_compat) and one pkg-config file per
# library. A program links exactly one library: libarmuser_core.a for the core alone, libarmuser_elf.a for the core with the loaders, libarmuser_linux.a for
# the Linux layer (which holds both), libarmuser_unicorn_compat.a for the Unicorn-compatible API. Each holds all it needs of the others, so the files
# have no Requires of one another. The install tree has no path in it: it can be moved, and packed (the target package).
include(CMakePackageConfigHelpers)

# CMake 4.5 would make install_prep/ targets for these files and warn that the libraries come from the cargo build, not from a target.
set(CMAKE_SKIP_INSTALL_PREP_TARGETS ON)

install(DIRECTORY include/armuser DESTINATION ${CMAKE_INSTALL_INCLUDEDIR} FILES_MATCHING PATTERN "*.h")
install(FILES ${ARMU_LIBRARY_FILES} DESTINATION ${CMAKE_INSTALL_LIBDIR})
install(FILES LICENSE THIRD-PARTY-NOTICES DESTINATION ${CMAKE_INSTALL_DOCDIR})
# With compiled code (ARMUSER_JIT or ARMUSER_AOT): the Emscripten JavaScript library of the host functions of jit.h, beside the libraries. The package
# names it in armuser_JS_LIBRARY and has the component jit or aot; the pkg-config files in the variable jslibrary. The pkg-config files also define the macros
# of jit.h in Cflags, as the targets do (ARMU_COMPILED_DEFINITIONS).
set(ARMU_CONFIG_COMPILED "")
set(ARMU_PC_COMPILED "")
set(ARMU_PC_CFLAGS "")
foreach(definition IN LISTS ARMU_COMPILED_DEFINITIONS)
  string(APPEND ARMU_PC_CFLAGS " -D${definition}")
endforeach()
if(ARMU_COMPILED)
  install(FILES crates/core/armuser_jit.js DESTINATION ${CMAKE_INSTALL_LIBDIR})
  set(ARMU_CONFIG_COMPILED "\nset(armuser_JS_LIBRARY \"\${PACKAGE_PREFIX_DIR}/${CMAKE_INSTALL_LIBDIR}/armuser_jit.js\")\nset(armuser_aot_FOUND TRUE)")
  if(ARMUSER_JIT)
    string(APPEND ARMU_CONFIG_COMPILED "\nset(armuser_jit_FOUND TRUE)")
  endif()
  set(ARMU_PC_COMPILED "\njslibrary=\${libdir}/armuser_jit.js")
endif()
set(ARMU_LIBRARY_TARGETS ${ARMU_LIBRARIES})
list(TRANSFORM ARMU_LIBRARY_TARGETS PREPEND armuser_)
install(TARGETS ${ARMU_LIBRARY_TARGETS} EXPORT armuserTargets)
install(EXPORT armuserTargets NAMESPACE armuser:: DESTINATION ${CMAKE_INSTALL_LIBDIR}/cmake/armuser)
configure_package_config_file(cmake/armuserConfig.cmake.in ${PROJECT_BINARY_DIR}/cmake/armuserConfig.cmake INSTALL_DESTINATION ${CMAKE_INSTALL_LIBDIR}/cmake/armuser)
write_basic_package_version_file(${PROJECT_BINARY_DIR}/cmake/armuserConfigVersion.cmake VERSION ${PROJECT_VERSION} COMPATIBILITY SameMajorVersion)
install(FILES ${PROJECT_BINARY_DIR}/cmake/armuserConfig.cmake ${PROJECT_BINARY_DIR}/cmake/armuserConfigVersion.cmake DESTINATION ${CMAKE_INSTALL_LIBDIR}/cmake/armuser)

list(JOIN ARMU_NATIVE_LIBS " " ARMU_NATIVE_LIBS_FLAGS)
# The path from the directory of the pkg-config files to the prefix: the prefix is "." in the install tree, the directory of the files is LIBDIR/pkgconfig.
set(ARMU_PC_TO_PREFIX .)
cmake_path(RELATIVE_PATH ARMU_PC_TO_PREFIX BASE_DIRECTORY "${CMAKE_INSTALL_LIBDIR}/pkgconfig")
cmake_path(NORMAL_PATH ARMU_PC_TO_PREFIX)
set(ARMU_DESCRIPTION_core "AArch64 user-mode emulator core")
set(ARMU_DESCRIPTION_elf "AArch64 user-mode emulator core with the ELF and shared-object loaders")
set(ARMU_DESCRIPTION_linux "AArch64 user-mode emulator with the Linux user-mode layer")
set(ARMU_DESCRIPTION_unicorn_compat "AArch64 user-mode emulator core with a Unicorn-compatible API")
foreach(short IN LISTS ARMU_LIBRARIES)
  string(REPLACE "_" "-" ARMU_PC_NAME armuser-${short})
  set(ARMU_PC_LIBRARY armuser_${short})
  set(ARMU_PC_DESCRIPTION "${ARMU_DESCRIPTION_${short}}")
  configure_file(cmake/armuser.pc.in ${PROJECT_BINARY_DIR}/cmake/${ARMU_PC_NAME}.pc @ONLY)
  install(FILES ${PROJECT_BINARY_DIR}/cmake/${ARMU_PC_NAME}.pc DESTINATION ${CMAKE_INSTALL_LIBDIR}/pkgconfig)
endforeach()

# The install tree as one file for a machine with no Rust: armuser-VERSION-TRIPLE.tar.gz (TRIPLE: the Rust target), made by CPack (TGZ) from these install
# rules with the target package (cmake --build BUILD --target package), with the directory of that name at the top, so that
# FetchContent_Declare(armuser URL ... URL_HASH SHA256=...) unpacks it and find_package(armuser CONFIG PATHS ${armuser_SOURCE_DIR}) finds it. The entries are in
# name order and every time is SOURCE_DATE_EPOCH (0 when it is not set: cmake/cpack_epoch.cmake), so the same tree gives the same bytes. The owner ids are 0
# from CMake 4.3 on (CPACK_ARCHIVE_UID and CPACK_ARCHIVE_GID; an earlier CMake writes those of the user who packs), and the owner names are always those of
# the user who packs. A project that takes armuser with add_subdirectory keeps its own CPack configuration: there is no archive then.
if(PROJECT_IS_TOP_LEVEL)
  set(CPACK_VERBATIM_VARIABLES YES)
  set(CPACK_GENERATOR TGZ)
  set(CPACK_SYSTEM_NAME ${ARMU_RUST_TARGET})
  set(CPACK_ARCHIVE_UID 0)
  set(CPACK_ARCHIVE_GID 0)
  set(CPACK_PROJECT_CONFIG_FILE ${PROJECT_SOURCE_DIR}/cmake/cpack_epoch.cmake)
  include(CPack)
endif()
