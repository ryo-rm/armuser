/* armuser elf: loads one AArch64 ELF file into guest memory.

   The loader copies the PT_LOAD segments through armu_mem_write and reports where the image is. It knows nothing of the operating system the image expects:
   the caller builds the stack and the registers. It applies no relocations. A static-pie image (ET_DYN without PT_INTERP) relocates itself in its start code, and the interpreter
   of a dynamic image (PT_INTERP) does the linking: the caller loads the interpreter with a second call.
   Threads. The loader keeps no state: a thread may call it wherever it may call armu_mem_write (mem.h).
   Versions. As cpu.h says: a release may add and removes or changes nothing. armu_elf_image is the record of one image and keeps its layout. */
#ifndef ARMUSER_ELF_H
#define ARMUSER_ELF_H
#include <stddef.h>
#include <stdint.h>
#include "armuser/cpu.h"

#ifdef __cplusplus
extern "C" {
#endif

/* All addresses are guest addresses of the loaded image. For ET_EXEC they are the addresses in the file. For ET_DYN they are the file's addresses plus dyn_base. */
typedef struct {
  uint64_t entry;       /* e_entry */
  uint64_t phdr;        /* the program header table inside a PT_LOAD segment, 0 if no segment holds it */
  uint64_t lo, hi;      /* the 4 KiB aligned range [lo, hi) that covers every PT_LOAD segment */
  uint64_t base;        /* 0 for ET_EXEC, dyn_base for ET_DYN */
  uint16_t phent, phnum;
  uint8_t pie;          /* 1 for ET_DYN */
  uint8_t exec_stack;   /* 1 if PT_GNU_STACK is absent or has PF_X */
  uint8_t has_tls;      /* 1 if a PT_TLS segment exists. The guest's libc sets up the TLS of a static image from the program headers. */
  uint8_t has_interp;   /* 1 if a PT_INTERP header exists. The loader loads this file only: the caller finds and loads the interpreter. */
} armu_elf_image;

/* Load the n bytes at file. dyn_base is where an ET_DYN image goes. It must be a multiple of the largest p_align. ET_EXEC ignores it.
   The memory the image covers must be mapped. The loader writes the file bytes and zeroes every other byte of [lo, hi).
   Returns ARMU_OK; ARMU_ERR_FORMAT for a malformed file; ARMU_ERR_UNIMPL for an ELF file whose class, byte order, machine or type this
   loader does not load; ARMU_ERR_ARG for a NULL engine or out, a NULL file with n not 0 and a dyn_base that is not a multiple of the alignment;
   ARMU_ERR_UNMAPPED for a segment outside mapped memory. *out is written on success only. On an error, err (if it is not NULL and err_n is not 0) receives
   the reason, cut to err_n - 1 bytes and a NUL, and guest memory may hold part of the image. The text goes to the caller's buffer because threads share
   an engine; it is for people, and the code is the contract. */
int32_t armu_elf_load(armu_engine *e, const void *file, size_t n, uint64_t dyn_base, armu_elf_image *out, char *err, size_t err_n);

#ifdef __cplusplus
}
#endif
#endif
