/* armuser elf: loads one AArch64 ELF file into guest memory, and writes the state of a guest as a core file.

   The loader copies the PT_LOAD segments through armu_mem_write and reports where the image is. It knows nothing of the operating system the image expects:
   the caller builds the stack and the registers. It applies no relocations. A static-pie image (ET_DYN without PT_INTERP) relocates itself in its start code, and the interpreter
   of a dynamic image (PT_INTERP) does the linking: the caller loads the interpreter with a second call.
   Threads. The loader keeps no state: a thread may call it wherever it may call armu_mem_write (mem.h).
   Versions. As cpu.h says: a release may add and removes or changes nothing. armu_elf_image is the record of one image and keeps its layout, and so do
   the records of a core file; armu_elf_core grows at its end. */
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

/* Core files. armu_elf_core_write writes the state of a guest as an ELF core file (ET_CORE, EM_AARCH64, little endian) that a debugger opens with the
   guest's executable: the registers of each thread in the notes and layouts of Linux on arm64, and each memory range as a PT_LOAD segment. It knows no
   operating system: the caller gives the threads, the ranges and any further notes (the Linux layer adds its own: diagnostics.h, "Core file").
   Notes. Each thread has NT_PRSTATUS (name "CORE": the ids and the signal of armu_elf_core_thread, x0 to x30, sp, pc and pstate), NT_FPREGSET ("CORE":
   v0 to v31, fpsr, fpcr) and NT_ARM_TLS ("LINUX": tpidr_el0), in the order of the array. The caller's notes follow the NT_PRSTATUS of the first
   thread, in their order, as Linux places its process notes; a name of the caller's own keeps other tools off a note they do not know.
   Memory. A range is page aligned, not empty, and the ranges are in increasing address order without overlap; prot gives p_flags (ARMU_PROT_* of mem.h). The
   contents of a range come page by page from read, or from armu_mem_read of the engine when read is NULL: read writes the 4096 bytes at addr to
   page and returns ARMU_OK, returns ARMU_ELF_CORE_ZERO for a page that reads as zeros, or a negative code that ends the call with it. A page of zeros
   is a hole of the file: the sink gets no bytes for it, and a reader of the file finds zeros there. A range with ARMU_ELF_CORE_EMPTY has no
   contents at all (p_filesz 0), as a kernel writes a mapping nothing has touched: a debugger knows the range and reads nothing from it.
   Output. The writer holds one page and one note at a time, and nothing of the file is kept: sink takes the n bytes at offset of the file and
   returns ARMU_OK, or a negative code that ends the call with it. Offsets increase from 0; the bytes between two pieces are zeros, which a sink
   that writes a file can leave as a hole by seeking; the last call has n = 0 and gives the size of the file at offset. The size is also stored to
   *size, unless it is NULL, on ARMU_OK.
   With 65535 program headers or more the file uses extended numbering (elf(5), PN_XNUM).
   Returns ARMU_OK; ARMU_ERR_ARG for a NULL core or sink, no thread, a NULL state, a range out of order, overlapping, not aligned or empty, a prot or
   flags bit that is not defined, a note with a NULL or empty name or one longer than 64 bytes, a NULL desc with size, a reserved word
   that is not 0, and for a NULL engine without read; ARMU_ERR_SIZE as armu_so_config (so.h) for the size of armu_elf_core; the code of read, of
   armu_mem_read or of sink. After an error the sink may have had part of the file. */
#define ARMU_ELF_CORE_EMPTY 1   /* armu_elf_core_range.flags */
#define ARMU_ELF_CORE_ZERO 1    /* what armu_elf_core_read_fn returns for a page of zeros */
typedef int32_t (*armu_elf_core_read_fn)(void *user, uint64_t addr, void *page);
typedef int32_t (*armu_elf_core_sink_fn)(void *user, uint64_t offset, const void *bytes, size_t n);
typedef struct {
  const armu_cpu_state *state;   /* the registers */
  int32_t tid, ppid, pgrp, sid;  /* pr_pid (the thread), pr_ppid, pr_pgrp, pr_sid */
  int32_t signal, code;          /* pr_cursig and si_signo, si_code; 0 for none */
  uint64_t pending, blocked;     /* pr_sigpend, pr_sighold */
  uint64_t reserved[4];          /* 0 */
} armu_elf_core_thread;
typedef struct {
  uint64_t start, size;          /* multiples of 4096 */
  uint32_t prot;                 /* ARMU_PROT_* */
  uint32_t flags;                /* ARMU_ELF_CORE_EMPTY or 0 */
} armu_elf_core_range;
typedef struct {
  const char *name;              /* NUL-terminated, 1 to 64 bytes */
  const void *desc;
  size_t size;                   /* the bytes of desc */
  uint32_t type;                 /* n_type */
  uint32_t reserved;             /* 0 */
} armu_elf_core_note;
/* What a core holds. Set size to sizeof(armu_elf_core) as the caller compiled it: the structure grows at its end, and is read as armu_so_config is. */
typedef struct {
  uint32_t size;
  uint32_t reserved;             /* 0 */
  const armu_elf_core_thread *threads;
  size_t thread_count;           /* at least 1 */
  const armu_elf_core_range *ranges;
  size_t range_count;
  const armu_elf_core_note *notes;
  size_t note_count;
  armu_elf_core_read_fn read;    /* NULL: armu_mem_read of the engine */
  void *read_user;
} armu_elf_core;
/* e is the engine whose memory read NULL reads, and may be NULL with a read function. Threads: as armu_elf_load, with the engine's cpus stopped. */
int32_t armu_elf_core_write(armu_engine *e, const armu_elf_core *core, armu_elf_core_sink_fn sink, void *user, uint64_t *size);

#ifdef __cplusplus
}
#endif
#endif
