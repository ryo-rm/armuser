/* armuser profile: a sampling profile of guest code, written as pprof's profile.proto (github.com/google/pprof, proto/profile.proto), which
   `go tool pprof`, Perfetto and other viewers open. It is in the library of the loaders (libarmuser_elf.a, and libarmuser_linux.a, which holds it):
   an embedder that runs the core with its own threads keeps one profile, adds a sample from its own run loop, and writes the file when it likes.

   The usual sampler. Give each guest thread a count of instructions left until its next sample, run its cpu with a budget of at most that count, and
   subtract armu_event.ran at every return of armu_cpu_run. When the count reaches 0, take armu_cpu_call_chain (cpu.h) and add one sample whose value
   is the period, then start the count again. pc and the registers are exact at every return, for the interpreter and for compiled code (jit.h), so
   the samples need no hook in the run, and they are spread by instructions, not by events. The Linux layer samples so (linux.h,
   armu_linux_config.profile_period). Without ARMU_RUN_EXACT a run may go past its budget to the end of the block it is in (cpu.h, armu_cpu_run):
   the weights stay exact when the count carries what a run ran past it, but the sample is where the run returned, after the last instruction of
   the block that crossed the count. For a block that ends in a return, that is the return address, in the caller: the last instructions of the
   callee are counted in its caller. ARMU_RUN_EXACT puts each sample at the instruction where the count reached 0.

   Contents. The caller declares the sample types (a name and a unit each, such as "instructions" and "count", or "cpu" and "nanoseconds"), before
   the first sample. Each sample has a call chain, one value per type, the thread (the numeric label "tid" and, when named, the label "thread") and
   at most one label of the caller's (a key and a text, such as "syscall" and "read"). Samples with the same chain, thread and label are one, whose
   values are the sums. Each address is a location of the file with no function: the viewer reads the names from the files of the mappings. The
   return addresses of a chain are written less 1, inside the call instruction, as profile.proto asks of a caller's frame.

   Address spaces. An address means something only in its address space: two processes, or one process before and after it runs another program,
   may hold different files at the same address. Each sample says the space of its chain (a number the caller chooses), and each mapping the space
   it is in: armu_profile_mapping gives one of space 0, for a caller with one space, and armu_profile_space_mapping one of any. A mapping holds its
   addresses from when it is given, and ends every mapping of its space that it overlaps, whole: a caller that maps inside a larger mapping gives
   the parts of the larger one that remain again. An address of a sample takes the mapping of its space that held it when the sample was added,
   so samples taken before and after a file replaced another at the same address name each its own file; an address that no mapping held then
   takes the one that holds it when the profile is written. The caller adds the mappings of the executable code (start, limit, the offset in the file, the
   file's name as the viewer will find it and, when known, the bytes of its build id, which the file gives as hexadecimal text). A viewer finds a
   file by its name and its build id: `go tool pprof` looks in each directory of $PPROF_BINARY_PATH for the build id, the base name and the whole
   name. Strings are written as UTF-8: a sequence of bytes that is not UTF-8 (a thread's name or a path a guest chose) is written as U+FFFD.

   Memory. The profile holds every distinct string, address, chain and sample once, from the calloc the core uses, and at most `limit` bytes of
   them. A sample that would pass the limit is dropped: armu_profile_add returns ARMU_ERR_NOMEM, armu_profile_dropped counts it, and the file says so
   in a comment. Its tables are hash tables in which a lookup looks at a bounded number of slots, so a caller whose addresses come from a guest that
   chooses them for their hashes spends a bounded time on each sample: a sample with an address, a chain or a string that finds no free slot is
   dropped in the same way, and the file counts these apart, in a comment of their own. The hashes have no seed, so a guest that knows this code can
   choose addresses that make its own samples drop, and those whose keys land in the same slots; the comment shows how many. A mapping that passes
   the limit or finds no free slot is dropped too (ARMU_ERR_NOMEM), and a third comment counts those: their addresses have no mapping. The tables
   of the mappings take at most a quarter of the limit (or 16 KiB, when that is more), so a caller that maps in a loop leaves the samples the
   rest: every distinct mapping (space, start, limit, offset, file and build id) is kept until the profile is cleared, at about 80 bytes plus any new strings,
   up to twice that while its tables grow, and a mapping given again that the profile holds takes no room.
   armu_profile_clear empties the profile, to take a long run in windows: write, then clear.
   Threads. One profile is used by one thread at a time.
   Versions. As cpu.h says: armu_profile_sample keeps its layout, and its reserved members are 0. */
#ifndef ARMUSER_PROFILE_H
#define ARMUSER_PROFILE_H
#include <stddef.h>
#include <stdint.h>
#include "armuser/cpu.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct armu_profile armu_profile;

/* At most 16 sample types and 1024 addresses in a chain. A string (a name, a unit, a file name, a label) is at most 4096 bytes before its NUL, and a
   build id at most 64 bytes. */
typedef struct {
  const uint64_t *chain;  /* chain[0] = pc, then the return addresses, innermost first (armu_cpu_call_chain) */
  size_t frames;          /* the addresses of chain, 0 to 1024 */
  const int64_t *values;  /* one per sample type, in the order they were declared */
  size_t value_count;     /* the number of sample types */
  int64_t tid;            /* the label "tid" */
  const char *thread;     /* NULL or "": no label "thread" */
  const char *key;        /* NULL, or a label of the caller's: key and text, both NUL-terminated and not empty */
  const char *label;      /* NULL exactly when key is */
  uint64_t space;         /* the address space of chain ("Address spaces"); 0 for a caller with one */
  uint64_t reserved[1];   /* 0 */
} armu_profile_sample;

/* A profile that holds at most limit bytes of tables. *out is NULL after a failure. Returns ARMU_OK; ARMU_ERR_ARG for a NULL out; ARMU_ERR_NOMEM. */
int32_t armu_profile_new(size_t limit, armu_profile **out);
void armu_profile_free(armu_profile *p);
/* Declares the next sample type: a name that is not empty and a unit, which may be. Returns ARMU_OK; ARMU_ERR_ARG for a NULL p, kind or unit, an empty
   or overlong string, a 17th type; ARMU_ERR_STATE after the first sample; ARMU_ERR_NOMEM. */
int32_t armu_profile_sample_type(armu_profile *p, const char *kind, const char *unit);
/* The period (the events between two samples) and the sample type it counts, by its index from 0. Returns ARMU_OK; ARMU_ERR_ARG for a NULL p, a type not
   declared or a period below 0. */
int32_t armu_profile_period(armu_profile *p, uint32_t kind, int64_t period);
/* A mapping of guest addresses [start, limit) of the address space 0 at offset of file (NULL or "" for none); build_id may be NULL with
   build_id_size 0. It ends the mappings of its space that it overlaps ("Address spaces"). The same mapping given again is kept once. Returns
   ARMU_OK; ARMU_ERR_ARG for a NULL p, start not below limit, a NULL build_id with a size, a size above 64, an overlong file name; ARMU_ERR_NOMEM. */
int32_t armu_profile_mapping(armu_profile *p, uint64_t start, uint64_t limit, uint64_t offset, const char *file, const void *build_id, size_t build_id_size);
/* armu_profile_mapping in the address space `space`. */
int32_t armu_profile_space_mapping(armu_profile *p, uint64_t space, uint64_t start, uint64_t limit, uint64_t offset, const char *file, const void *build_id,
                                   size_t build_id_size);
/* Adds a sample. Returns ARMU_OK; ARMU_ERR_ARG for a NULL p or s, no sample type declared, value_count other than their number, a NULL chain with
   frames or more than 1024 of them, a NULL values with a count, a key without a label or a label without a key, an empty or overlong string, a
   reserved member that is not 0; ARMU_ERR_NOMEM when the limit leaves no room for it, and the sample is dropped. */
int32_t armu_profile_add(armu_profile *p, const armu_profile_sample *s);
/* Empties the profile of its samples, mappings and strings, and sets the count of dropped samples to 0; the sample types and the period stay.
   Returns ARMU_OK; ARMU_ERR_ARG for a NULL p; ARMU_ERR_NOMEM, with the profile as it was. */
int32_t armu_profile_clear(armu_profile *p);
/* The samples dropped so far, for either reason of "Memory"; the mappings dropped are counted in the file only. 0 for a NULL p. */
uint64_t armu_profile_dropped(const armu_profile *p);
/* Writes the profile as profile.proto bytes, not compressed (a viewer takes them so, or gzipped): sink takes the next n bytes and returns ARMU_OK,
   or a negative code that ends the call with it. The size is stored to *size, unless it is NULL, on ARMU_OK. The profile stays as it was, and may
   take more samples and be written again. Returns ARMU_OK; ARMU_ERR_ARG for a NULL p or sink; the code of sink. */
typedef int32_t (*armu_profile_sink_fn)(void *user, const void *bytes, size_t n);
int32_t armu_profile_write(armu_profile *p, armu_profile_sink_fn sink, void *user, uint64_t *size);

#ifdef __cplusplus
}
#endif
#endif
