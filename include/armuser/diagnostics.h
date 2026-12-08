/* armuser linux: the memory report, the record of first touches and the core file of a run. linux.h has the run. */
#ifndef ARMUSER_DIAGNOSTICS_H
#define ARMUSER_DIAGNOSTICS_H
#include <stddef.h>
#include <stdint.h>
#include "armuser/elf.h"
#include "armuser/linux.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Memory report. What the memory of the run is made of, for an embedder that has to choose how much guest memory to configure, without a debugger and
   without changing the guest. The layer answers only the few files of /proc and /sys listed under "Files the layer answers", so this is an API of the embedder and not a file of the
   guest; the fields are those of /proc/PID/smaps, whose words a reader knows. Call these functions between two calls of armu_linux_step, as for a snapshot.
   A report is computed when it is asked for and costs nothing before: the layer keeps what the guest asked for each mapping (protection, offset, file)
   as it goes, and the held memory is counted from its page books. It holds no state of its own, so it is the same across a snapshot and a restore.
   Processes are the live processes of the run, by index, in the order the layer keeps them: the initial process first, and it stays after it exited, with
   the memory it had then; the other processes are gone with their exit. The mappings of a process are by index in address order.
   Mappings. The mappings the guest made with mmap and shmat, those of the program and of its interpreter as a kernel maps them (the part of a segment the file
   holds under the file's name, the zeros after it anonymous), the heap (the name [heap]) and the stack ([stack]); neighbours that a kernel holds as one
   mapping (anonymous, or of one file at the next offset, with the same protection) are one. The name is the path of a file mapping, the bracket name of the
   heap and the stack, and empty for anonymous memory. prot is what the guest asked for (ARMU_PROT_R, _W and _X of mem.h), though the layer does not
   enforce it. Offset is the offset in the file, 0 for anonymous memory. An mmap and an mprotect cut a mapping as they cut it in a kernel.
   rss_bytes is what the process holds for the mapping, the bytes whose pages have memory. The direct region (linux.h, "Memory") holds a mapping whole, so
   there it is the size, with one exception: a reservation, a private anonymous PROT_NONE mapping (not one of a memory file, which has the bytes of the
   file, and not one that is a lazy area), holds nothing and takes nothing from memory_bytes until mprotect
   opens it (mmap grants it whatever its size, and Rss is 0 as in a kernel); mprotect then takes the pages of the range that no mapping has taken, whole,
   and fails with ENOMEM, changing nothing, where fewer bytes are free. Pages once taken stay held when a protection takes the access away again, and
   MAP_NORESERVE changes nothing: a mapping of 1 MiB or more is a lazy area whose Rss is what was touched, a smaller one is taken whole. The stack counts whole from the start: eight times what a kernel shows for a stack that has just begun. The pages of a lazy area
   count once they were touched, as in a kernel. With first_touch_frames set, every page of every mapping counts once it was touched.
   private_dirty_bytes is what rss_bytes holds that no file has: the same number for anonymous memory (a page that holds something was written, or read
   once in a lazy area), and ARMU_MEMORY_UNKNOWN (all bits set) for a mapping of a file and for a shared one, since the layer does not read a file again
   to tell the pages still equal to it from the others.
   Where it cannot agree with a kernel: the stack and the direct region as above; a file mapping, whose pages the layer reads whole at the call of mmap and
   a kernel reads at the first access; dev and inode of the smaps lines, which the layer does not have (the JavaScript text gives 00:00 and 0).
   Totals. armu_linux_memory_run: processes and mappings count the live ones; memory_bytes is armu_linux_config.memory_bytes, the memory of each process;
   held_bytes and free_bytes are the sums over the live processes of the bytes they hold and of the bytes of their blocks that nothing holds;
   peak_bytes is the most that any one process held at a time (ru_maxrss of getrusage), and one of its children that was waited for counts; code_cache_bytes
   is the sum of armu_code_cache_bytes (mem.h) of their engines; wasm_memory_bytes is the size of the linear memory of a WebAssembly build, and 0 elsewhere.
   armu_linux_memory_process gives the same for one process: mapped_bytes is the sum of the sizes of its mappings and rss_bytes the sum of their rss_bytes.
   Both return ARMU_OK or ARMU_ERR_ARG for NULL, and for an index with no process. These four functions return ARMU_ERR_BUSY when called from a
   function of the host table or of the page source, while the run is in progress. */
#define ARMU_MEMORY_UNKNOWN UINT64_MAX
enum { ARMU_MEMORY_SHARED = 1 };  /* armu_memory_mapping.flags: MAP_SHARED */
typedef struct {
  uint64_t processes, mappings;
  uint64_t memory_bytes, held_bytes, peak_bytes, free_bytes;
  uint64_t code_cache_bytes, wasm_memory_bytes;
  uint64_t reserved[4];           /* 0: the place of a later counter */
} armu_memory_run;
#if defined(__cplusplus) && __cplusplus >= 201103L
static_assert(sizeof(armu_memory_run) == 96, "armu_memory_run is 96 bytes for good");
#elif !defined(__cplusplus) && defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(armu_memory_run) == 96, "armu_memory_run is 96 bytes for good");
#endif
typedef struct {
  int64_t pid;
  uint64_t mappings, mapped_bytes, rss_bytes;
  uint64_t memory_bytes, held_bytes, peak_bytes, free_bytes;
  uint64_t code_cache_bytes;
  uint64_t reserved[4];           /* 0: the place of a later counter */
} armu_memory_process;
#if defined(__cplusplus) && __cplusplus >= 201103L
static_assert(sizeof(armu_memory_process) == 104, "armu_memory_process is 104 bytes for good");
#elif !defined(__cplusplus) && defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(armu_memory_process) == 104, "armu_memory_process is 104 bytes for good");
#endif
typedef struct {
  uint64_t start, end;           /* [start, end) */
  uint64_t offset;               /* in the file */
  uint64_t size_bytes, rss_bytes, private_dirty_bytes;
  uint32_t prot;                 /* ARMU_PROT_* as the guest asked */
  uint32_t flags;                /* ARMU_MEMORY_* */
  uint32_t name_bytes;           /* the length of the name, which armu_linux_memory_mapping_name copies */
  uint32_t pad;                  /* 0 */
} armu_memory_mapping;
int32_t armu_linux_memory_run(const armu_linux *p, armu_memory_run *out);
int32_t armu_linux_memory_process(const armu_linux *p, size_t process, armu_memory_process *out);
/* Fills out[0 .. n) with the mappings of the process from the index `first` on, n being the smaller of cap and what is left, and stores the number of
   mappings of the process in *total, so that a caller that passes cap = 0 learns how many there are. Never writes past out[cap - 1]. */
int32_t armu_linux_memory_mappings(const armu_linux *p, size_t process, size_t first, armu_memory_mapping *out, size_t cap, size_t *total);
/* Copies at most n bytes of the name of the mapping of the process that starts at `start` to buf, without a NUL, and stores the length of the name,
   which may be larger than n (the answer of readlink), to *len. ARMU_OK; ARMU_ERR_ARG for NULL (also len) and for no such process or
   mapping; *len is written on ARMU_OK only. */
int32_t armu_linux_memory_mapping_name(const armu_linux *p, size_t process, uint64_t start, char *buf, size_t n, size_t *len);

/* First touch. With armu_linux_config.first_touch_frames set, every page of guest memory is handed out at its first touch: the layer does for every mapping,
   the stack and the program image included, what it does for a lazy area (linux.h, "Memory"), by taking the direct region off the page map of the core, so
   the run is slower. A page that no instruction and no system call has touched holds nothing and counts for nothing: rss_bytes, held_bytes and peak_bytes
   count touched pages. The block of a process is still reserved at the size of its mappings, so a mapping that the block has no room for is refused as
   before. A mapped page that was never touched and is not in a lazy area is not mapped to the guest: an access to an address that no mapping holds
   is SIGSEGV here (SEGV_MAPERR), and so is one to a reservation that mprotect has not opened (SEGV_ACCERR, as from a kernel), where the direct region
   otherwise lets both through.
   The run records, per distinct call chain, what the chain caused: the pages it touched first, and the bytes that its mmap, brk and mremap calls asked
   for. A chain is the program counter of the thread when the page was touched (the instruction that touched it, or the return address of the system call
   that touched it for the guest), followed by the return addresses of the frame records that x29 starts: x29 points at the pair (x29 of the caller,
   x30 of the call) that a function compiled with frame pointers saves, as -fno-omit-frame-pointer does. Every read of the chain goes through the checked
   accessor of the layer, so a broken chain ends the walk and never faults the guest or the layer; the walk also ends at a zero or unaligned pointer, a zero
   return address, a pointer not above the one before it, and after first_touch_frames addresses. A function with no frame record adds no frame, and so a
   guest built without frame pointers yields the program counter and, from the first frame record on, only the frames of its functions that have one: the
   caller of a function without one is missing. The program counter is the address of the instruction after the svc for a system call, so a reader looks
   up the address minus 1 for every frame but the first of a chain of ARMU_FIRST_TOUCH_INSN.
   Kinds: ARMU_FIRST_TOUCH_INSN pages first touched by an instruction (events = bytes / 4096); ARMU_FIRST_TOUCH_CALL pages first touched by a system call that
   wrote them, or by the loader, the construction of the first stack or the frame of a signal handler (an empty chain: no thread was running); ARMU_FIRST_TOUCH_MMAP, _BRK and _MREMAP the calls
   that succeeded (events = calls; bytes = the length asked for, the growth of the break, the growth of the mapping, each the most it could claim).
   The record has at most armu_first_touch_totals.chains_max distinct (kind, chain) pairs. What would make one more is counted in dropped_events and
   dropped_bytes, never silently; it is added to no chain. chains are numbered in the order they first appeared, so an index stays the same while the
   run goes on. The record belongs to the run, not to a process, and is in the snapshot like the rest of its state.
   armu_linux_first_touch_totals and armu_linux_first_touch_chain return ARMU_OK, or ARMU_ERR_ARG for NULL and for an index past the last chain; with
   first_touch_frames 0 there is nothing recorded, and ARMU_ERR_BUSY from a function of the host table or of the page source. The second copies the first `cap` addresses of the chain into `addresses` and tells its length in out->frames.
   pages counts every first touched page, those of the dropped chains too. */
enum { ARMU_FIRST_TOUCH_INSN = 0, ARMU_FIRST_TOUCH_CALL = 1, ARMU_FIRST_TOUCH_MMAP = 2, ARMU_FIRST_TOUCH_BRK = 3, ARMU_FIRST_TOUCH_MREMAP = 4 };
typedef struct {
  uint32_t frames;               /* armu_linux_config.first_touch_frames */
  uint32_t pad;                  /* 0 */
  uint64_t chains, chains_max;
  uint64_t dropped_events, dropped_bytes;
  uint64_t pages;
  uint64_t reserved[4];           /* 0: the place of a later counter */
} armu_first_touch_totals;
#if defined(__cplusplus) && __cplusplus >= 201103L
static_assert(sizeof(armu_first_touch_totals) == 80, "armu_first_touch_totals is 80 bytes for good");
#elif !defined(__cplusplus) && defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(armu_first_touch_totals) == 80, "armu_first_touch_totals is 80 bytes for good");
#endif
typedef struct {
  uint32_t kind;                 /* ARMU_FIRST_TOUCH_* */
  uint32_t frames;               /* the number of addresses of the chain */
  uint64_t events, bytes;
} armu_first_touch_chain;
int32_t armu_linux_first_touch_totals(const armu_linux *p, armu_first_touch_totals *out);
int32_t armu_linux_first_touch_chain(const armu_linux *p, size_t index, armu_first_touch_chain *out, uint64_t *addresses, size_t cap);

/* Core file. The state of a live process as an ELF core file that a debugger opens with the program (gdb, lldb): armu_elf_core_write of elf.h with
   the threads of the process, its mappings and the notes a kernel writes. pid is a live process; the initial process stays one after the run
   ended, so the core of a program killed by a signal is written after the step that returned ARMU_LINUX_SIGNAL, with its registers at the fault.
   Call it between two calls of armu_linux_step, as for a snapshot.
   Threads: each thread of the process, the one whose turn it was first: NT_PRSTATUS with its tid, the parent, group and session of the process, its
   blocked signals and those pending for it or the process, and for the first thread the signal that ended the process (0 for a process that lives).
   Notes of the process: NT_PRPSINFO (ids, user and group, the name of the thread with the pid, the first 79 bytes of the arguments), NT_SIGINFO
   (si_signo) when a signal ended it, NT_AUXV (the auxiliary vector its program started with) and NT_FILE (the mappings of files with their paths).
   Memory: one PT_LOAD segment for each mapping of the memory report (the program, the heap, the stack, mmap), with the protection the guest asked
   for. A mapping that holds no page (diagnostics.h, "Memory report": rss_bytes 0) has no contents in the file, and a page that reads as zeros is a
   hole. With a page source, a page in the source is asked of the source for the call and gets no frame: the core of a run adds nothing to what
   the run keeps resident. The hostcall region (linux.h) is not in it.
   Returns ARMU_OK; ARMU_ERR_ARG for NULL p or sink and a pid with no live process; ARMU_ERR_BUSY from a function of the host table or of the page
   source; ARMU_ERR_UNIMPL when the page source answers ARMU_HOST_FETCH_FIRST for a page and ARMU_ERR_HOST when it fails (the run goes on either
   way); the code of the sink. */
int32_t armu_linux_core_write(armu_linux *p, int64_t pid, armu_elf_core_sink_fn sink, void *user, uint64_t *size);

#ifdef __cplusplus
}
#endif
#endif
