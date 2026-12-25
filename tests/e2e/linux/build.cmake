# Builds the system-call test programs of this directory for AArch64 Linux with the clang and lld that come with Emscripten. The CTest entries of the native
# preset and `node tests/e2e/linux/oracle.mjs` (the JavaScript test and the recording) both run this script, so the flags that the recorded output depends on live here.
# Arguments: -DLLVM_BIN=<directory of clang and lld> -DEXT=<directory of the pinned downloads> -DSRC=<this directory> -DOUT=<output directory> -DNAMES=<program,...>
# A name is a C file of this directory, cxx (C++, linked against the shared libstdc++ and musl, with the library cxxplug it loads), pshared (C, linked
# against the shared musl) or auxv_dyn (auxv, as a position-independent file with the interpreter of musl).
function(run)
  execute_process(COMMAND ${ARGV} RESULT_VARIABLE rc OUTPUT_VARIABLE out ERROR_VARIABLE err)
  if(NOT rc EQUAL 0)
    message(FATAL_ERROR "${ARGV}\n${out}${err}")
  endif()
endfunction()

file(MAKE_DIRECTORY ${OUT})

# cxx.cpp is built against the Alpine packages of musl, libgcc and libstdc++, which are unpacked into a root of their own (--sysroot). The packages hold no GCC
# installation (no crtbegin.o, no libgcc.a), so clang does not find the libstdc++ headers or the start files by itself: the headers are named with -isystem, and
# the link is lld -flavor gnu with the start files and the shared libraries named. No C++ toolchain runs under the layer or on the machine.
function(build_cxx)
  set(SYSROOT ${OUT}/sysroot)
  file(REMOVE_RECURSE ${SYSROOT})
  file(MAKE_DIRECTORY ${SYSROOT})
  foreach(p alpine-musl-1.2.6-r3.apk alpine-musl-dev-1.2.6-r3.apk alpine-libgcc-15.2.0-r5.apk alpine-libstdcxx-15.2.0-r5.apk alpine-libstdcxx-dev-15.2.0-r5.apk)
    run(tar -xzf ${EXT}/${p} -C ${SYSROOT} --exclude ".*")
  endforeach()
  file(GLOB STD LIST_DIRECTORIES true ${SYSROOT}/usr/include/c++/*)
  list(LENGTH STD count)
  if(NOT count EQUAL 1)
    message(FATAL_ERROR "expected one libstdc++ version directory in ${SYSROOT}/usr/include/c++, found: ${STD}")
  endif()
  set(LIB ${SYSROOT}/usr/lib)
  set(LIBS -L${LIB} -L${SYSROOT}/lib -l:libstdc++.so.6 -l:libgcc_s.so.1 -l:libc.musl-aarch64.so.1)
  set(COMPILE ${LLVM_BIN}/clang --target=aarch64-linux-musl --sysroot=${SYSROOT} -isystem ${STD} -isystem ${STD}/aarch64-alpine-linux-musl -std=c++20 -O1 -Wall -Wextra -Werror)
  # --eh-frame-hdr: the unwinder finds the handlers of a file through its PT_GNU_EH_FRAME header, which lld makes only when asked.
  set(LINK ${LLVM_BIN}/lld -flavor gnu --eh-frame-hdr --build-id=none)
  run(${COMPILE} -fPIC -x c++ -c ${SRC}/cxxplug.cpp -o ${OUT}/cxxplug.o)
  run(${COMPILE} -fPIE -x c++ -c ${SRC}/cxx.cpp -o ${OUT}/cxx.o)
  run(${LINK} -shared -soname libcxxplug.so -o ${OUT}/libcxxplug.so ${OUT}/cxxplug.o ${LIBS})
  run(${LINK} -pie --dynamic-linker /lib/ld-musl-aarch64.so.1 -o ${OUT}/cxx ${LIB}/Scrt1.o ${LIB}/crti.o ${OUT}/cxx.o ${LIBS} ${LIB}/crtn.o)
endfunction()

# pshared.c uses the threads of the C library.
function(build_musl name)
  set(SYSROOT ${OUT}/sysroot-${name})
  file(REMOVE_RECURSE ${SYSROOT})
  file(MAKE_DIRECTORY ${SYSROOT})
  foreach(p alpine-musl-1.2.6-r3.apk alpine-musl-dev-1.2.6-r3.apk)
    run(tar -xzf ${EXT}/${p} -C ${SYSROOT} --exclude ".*")
  endforeach()
  set(LIB ${SYSROOT}/usr/lib)
  run(${LLVM_BIN}/clang --target=aarch64-linux-musl --sysroot=${SYSROOT} -std=gnu11 -O1 -fPIE -mno-outline-atomics -Wall -Wextra -Werror
    -c ${SRC}/${name}.c -o ${OUT}/${name}.o)
  run(${LLVM_BIN}/lld -flavor gnu --build-id=none -pie --dynamic-linker /lib/ld-musl-aarch64.so.1 -o ${OUT}/${name} ${LIB}/Scrt1.o ${LIB}/crti.o
    ${OUT}/${name}.o -L${SYSROOT}/lib -l:libc.musl-aarch64.so.1 ${LIB}/crtn.o)
endfunction()

string(REPLACE "," ";" NAMES "${NAMES}")
foreach(name IN LISTS NAMES)
  if(name STREQUAL "cxx")
    build_cxx()
    continue()
  endif()
  if(name STREQUAL "pshared")
    build_musl(pshared)
    continue()
  endif()
  set(source ${name})
  set(pic -fno-pic)
  set(link -static)
  if(name STREQUAL "auxv_dyn")
    # The source of auxv as a position-independent file with an interpreter, which the kernel (or the layer) loads before it runs the program. The
    # interpreter is the one of the pinned musl package: root.cmake puts it in the root.
    set(source auxv)
    set(pic -fPIE)
    set(link -pie --dynamic-linker /lib/ld-musl-aarch64.so.1)
  endif()
  run(${LLVM_BIN}/clang --target=aarch64-linux-gnu -O1 -ffreestanding -fno-stack-protector ${pic} -Wall -Wextra -Werror -Wno-unused-function -Wno-unused-parameter
    -c ${SRC}/${source}.c -o ${OUT}/${name}.o)
  run(${LLVM_BIN}/lld -flavor gnu ${link} --build-id=none -o ${OUT}/${name} ${OUT}/${name}.o)
endforeach()
