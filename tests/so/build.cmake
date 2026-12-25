# Builds the shared objects and the program of this directory for AArch64 Linux, with the clang and lld that come with Emscripten (the ones the e2e tests use)
# against the pinned Alpine packages of musl, libgcc and libstdc++, and puts beside them the libraries the program needs at run time.
# Arguments: -DLLVM_BIN=<directory of clang and lld> -DEXT=<directory of the pinned downloads> -DSRC=<this directory> -DEXAMPLE=<examples/core-c> -DOUT=<output directory>.
set(PACKAGES alpine-musl-1.2.6-r3.apk alpine-musl-dev-1.2.6-r3.apk alpine-libgcc-15.2.0-r5.apk alpine-libstdcxx-15.2.0-r5.apk alpine-libstdcxx-dev-15.2.0-r5.apk)
set(SYSROOT ${OUT}/sysroot)
function(run)
  execute_process(COMMAND ${ARGV} RESULT_VARIABLE rc OUTPUT_VARIABLE out ERROR_VARIABLE err)
  if(NOT rc EQUAL 0)
    message(FATAL_ERROR "${ARGV}\n${out}${err}")
  endif()
  set(RUN_OUTPUT "${out}" PARENT_SCOPE)
endfunction()

file(REMOVE_RECURSE ${SYSROOT})
file(MAKE_DIRECTORY ${SYSROOT})
foreach(p IN LISTS PACKAGES)
  run(tar -xzf ${EXT}/${p} -C ${SYSROOT} --exclude ".*")
endforeach()
# The libstdc++ headers are under the version directory of the package, which the one glob finds.
file(GLOB STD LIST_DIRECTORIES true ${SYSROOT}/usr/include/c++/*)
list(LENGTH STD std_count)
if(NOT std_count EQUAL 1)
  message(FATAL_ERROR "expected one libstdc++ version directory in ${SYSROOT}/usr/include/c++, found: ${STD}")
endif()
set(LIB ${SYSROOT}/usr/lib)
set(TARGET --target=aarch64-linux-musl --sysroot=${SYSROOT} -O1 -Wall -Wextra -Werror)
set(CXX -nostdinc++ -isystem ${STD} -isystem ${STD}/aarch64-alpine-linux-musl -std=c++20)
# --eh-frame-hdr: the unwinder finds the handlers of a file through its PT_GNU_EH_FRAME header, which lld makes only when asked.
set(LINK ${LLVM_BIN}/lld -flavor gnu --eh-frame-hdr --build-id=none -L${OUT})
set(SYSTEM -L${LIB} -L${SYSROOT}/lib -l:libstdc++.so.6 -l:libgcc_s.so.1 -l:libc.musl-aarch64.so.1)

# name, language flags, and what the object is linked against. The link options vary so that the loader meets each form a linker gives a table:
# packed relative relocations (RELR), the GNU and the System V hash table alone, and Android's packed relocations.
function(object name source)
  run(${LLVM_BIN}/clang ${TARGET} -fPIC ${ARGN} -c ${SRC}/${source} -o ${OUT}/${name}.o)
endfunction()
object(b libb.c)
object(a liba.c)
object(cxb libcxb.cpp ${CXX})
object(cxa libcxa.cpp ${CXX})
run(${LINK} -shared -soname libb.so --hash-style=gnu -z pack-relative-relocs -o ${OUT}/libb.so ${OUT}/b.o)
run(${LINK} -shared -soname liba.so --hash-style=sysv -o ${OUT}/liba.so ${OUT}/a.o -lb)
run(${LINK} -shared -soname libcxb.so --hash-style=both -o ${OUT}/libcxb.so ${OUT}/cxb.o -lb ${SYSTEM})
run(${LINK} -shared -soname libcxa.so --hash-style=both -z pack-relative-relocs -o ${OUT}/libcxa.so ${OUT}/cxa.o -lcxb -lb ${SYSTEM})
# The same objects with Android's packed relocation tables, and with the tags DT_RELR had on Android before the gABI took it, which the C library
# of the program does not read: the loader runs the same tests on them as on the files above.
run(${LINK} -shared -soname liba.so --hash-style=sysv --pack-dyn-relocs=android -o ${OUT}/liba-android.so ${OUT}/a.o -lb)
run(${LINK} -shared -soname libcxa.so --hash-style=both --pack-dyn-relocs=android+relr --use-android-relr-tags -o ${OUT}/libcxa-android.so ${OUT}/cxa.o -lcxb -lb ${SYSTEM})

run(${LLVM_BIN}/clang ${TARGET} -fPIE -c ${SRC}/main.c -o ${OUT}/main.o)
run(${LINK} -pie --dynamic-linker /lib/ld-musl-aarch64.so.1 -o ${OUT}/main ${LIB}/Scrt1.o ${LIB}/crti.o ${OUT}/main.o -la -lb -lcxa -lcxb ${SYSTEM} ${LIB}/crtn.o)

# No C library: an indirect function, which the C library above does not support, a function that asks for a load, and the library of
# examples/core-c/load_so.c.
set(BARE --target=aarch64-linux-gnu -O1 -ffreestanding -fno-stack-protector -fPIC -Wall -Wextra -Werror)
run(${LLVM_BIN}/clang ${BARE} -c ${SRC}/libifunc.c -o ${OUT}/ifunc.o)
run(${LINK} -shared -soname libifunc.so -o ${OUT}/libifunc.so ${OUT}/ifunc.o)
run(${LLVM_BIN}/clang ${BARE} -c ${SRC}/libload.c -o ${OUT}/load.o)
run(${LINK} -shared -soname libload.so -o ${OUT}/libload.so ${OUT}/load.o)
run(${LLVM_BIN}/clang ${BARE} -c ${EXAMPLE}/load_so_guest.c -o ${OUT}/load_so_guest.o)
run(${LINK} -shared -soname libguest.so -o ${OUT}/libguest.so ${OUT}/load_so_guest.o)

# -fsemantic-interposition: the calls and reads inside an object go through relocations, as another object of the set may preempt them.
foreach(id 1 2)
  run(${LLVM_BIN}/clang ${BARE} -fsemantic-interposition -DDUP_ID=${id} -c ${SRC}/libdup.c -o ${OUT}/dup${id}.o)
endforeach()
run(${LINK} -shared -soname libdup1.so -o ${OUT}/libdup1.so ${OUT}/dup1.o)
run(${LINK} -shared -soname libdup2.so -z now -o ${OUT}/libdup2.so ${OUT}/dup2.o)
run(${LLVM_BIN}/clang ${BARE} -c ${SRC}/libuse.c -o ${OUT}/use.o)
run(${LINK} -shared -soname libuse.so -o ${OUT}/libuse.so ${OUT}/use.o)

foreach(id 1 2)
  run(${LLVM_BIN}/clang ${BARE} -fsemantic-interposition -DRT_ID=${id} -c ${SRC}/librt.c -o ${OUT}/rt${id}.o)
endforeach()
run(${LLVM_BIN}/clang ${BARE} -c ${SRC}/libuser.c -o ${OUT}/user.o)
run(${LINK} -shared -soname librt.so -o ${OUT}/librt.so ${OUT}/rt2.o)
run(${LINK} -shared -soname libstatic.so -o ${OUT}/libstatic.so ${OUT}/user.o ${OUT}/rt1.o)
run(${LINK} -shared -soname libuser.so -o ${OUT}/libuser.so ${OUT}/user.o -lrt)

# What the program's dynamic linker opens, under the names it asks for.
configure_file(${SYSROOT}/lib/ld-musl-aarch64.so.1 ${OUT}/libc.so COPYONLY)
configure_file(${LIB}/libgcc_s.so.1 ${OUT}/libgcc_s.so.1 COPYONLY)
file(GLOB stdcxx ${LIB}/libstdc++.so.6.*)
list(GET stdcxx 0 stdcxx)
configure_file(${stdcxx} ${OUT}/libstdc++.so.6 COPYONLY)
