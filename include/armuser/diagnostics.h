/* armuser linux: the memory report, the record of first touches and the core file of a run. linux.h has the run. */
#ifndef ARMUSER_DIAGNOSTICS_H
#define ARMUSER_DIAGNOSTICS_H
#include <stddef.h>
#include <stdint.h>
#include "armuser/elf.h"
#include "armuser/profile.h"
#include "armuser/linux.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Memory report. What the memory of the run is made of, for an embedder that has to choose how much guest memory to configure, without a debugger and
   without changing the guest. This is the API of the embedder; the guest reads the same numbers in /proc/PID/smaps (linux.h, "Files
   the layer answers"). The fields are those of smaps, whose words a reader knows. Call these functions between two calls of armu_linux_step, as for a snapshot.
   A report is computed when it is asked for and costs nothing before: the layer keeps what the guest asked for each mapping (protection, offset, file)
   as it goes, and the held memory is counted from its page books. It holds no state of its own, so it is the same across a snapshot and a restore.
   Processes are the live processes of the run, by index, in the order the layer keeps them: the initial process first, and it stays after it exited, with
   the memory it had then; the other processes are gone with their exit. The mappings of a process are by index in address order.
   Mappings. The mappings the guest made with mmap and shmat, those of the program and of its interpreter as a kernel maps them (the part of a segment the file
   holds under the file's name, the zeros after it anonymous), the heap (the name [heap]) and the stack ([stack]); neighbours that a kernel holds as one
   mapping (anonymous, or of one file at the next offset, with the same protection) are one. The name is the path of a file mapping, the bracket name of the
   heap and the stack, and empty for anonymous memory. prot is what the guest asked for (ARMU_PROT_R, _W and _X of mem.h); linux.h, "Protection", says where
   the guest is held to it. Offset is the offset in the file, 0 for anonymous memory. An mmap and an mprotect cut a mapping as they cut it in a kernel.
   rss_bytes is what the process holds for the mapping, the bytes whose pages have memory. The direct region (linux.h, "Memory") holds a mapping whole, so
   there it is the size, with one exception: a reservation, a private anonymous PROT_NONE mapping (not one of a memory file, which has the bytes of the
   file, and not one that is a lazy area), holds nothing and takes nothing from memory_bytes until mprotect
   opens it (mmap grants it whatever its size, and Rss is 0 as in a kernel); mprotect then takes the pages of the range that no mapping has taken, whole,
   and fails with ENOMEM, changing nothing, where fewer bytes are free. Pages once taken stay held when a protection takes the access away again.
   By default an anonymous nonfixed mapping of 1 MiB or more is lazy, including with MAP_NORESERVE, and so are those that linux.h ("Memory",
   "Placement") puts among the lazy areas whatever their size. With direct_mmap (linux.h) a mapping
   placed in the direct region counts its pages immediately. The stack counts whole from the start: eight times what a kernel shows for a stack that has just begun. The pages of a lazy area
   count once they were touched, as in a kernel. With first_touch_frames set, every page of every mapping counts once it was touched.
   private_dirty_bytes is what rss_bytes holds that no file has: the same number for anonymous memory (a page that holds something was written, or read
   once in a lazy area), and ARMU_MEMORY_UNKNOWN (all bits set) for a mapping of a file and for a shared one, since the layer does not read a file again
   to tell the pages still equal to it from the others.
   Where it cannot agree with a kernel: the stack and the direct region as above; a file mapping, whose pages the layer reads whole at the call of mmap and
   a kernel reads at the first access; dev and inode of the smaps lines, which the layer does not have (the JavaScript text gives 00:00 and 0).
   Totals. armu_linux_memory_run: processes and mappings count the live ones; memory_bytes is the size of the block of each process: armu_linux_config.memory_bytes, and 61440 more for a 32-bit process, whose block starts at 4096;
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
   pages counts every first touched page, those of the dropped chains too. A page of a shared object (linux.h, "Shared memory") is one page, touched
   first by whichever process makes it. */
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

/* Profile. With armu_linux_config.profile_period set, the run samples every thread as profile.h describes: each time a thread has run that many
   instructions, on the stepping thread and on workers alike, one sample at the program counter where its run returned, with the chain of
   armu_cpu_call_chain (at most 128 addresses). A run that passed more than one period is one sample of as many periods. Without exact_budget the
   sample is at the end of the block that crossed the count (profile.h, "The usual sampler"). When a thread exits, and when its process ends or
   calls execve, what it ran since its last sample is one more sample, of what it ran: the instructions of a thread's samples add up to every
   instruction it ran (armu_event.ran). The sample types, in this order: "instructions" ("count"; the period is of this type), "cpu"
   ("nanoseconds": the host time of the thread's runs since its last sample, measured as for CLOCK_THREAD_CPUTIME_ID), "syscalls" ("count") and
   "syscall" ("nanoseconds"). Every system call adds a sample at its svc with the label "syscall" (its name), 1 in "syscalls" (0 when a call that
   waited runs again) and the host time the layer took to handle it in "syscall"; the time it waited between two attempts is not in it. Each sample
   has the labels "tid" and, for a thread with a name (PR_SET_NAME), "thread".
   Address spaces (profile.h). Each process is an address space of its own, and execve starts another: a sample is named by the mappings of the
   program that ran it, whatever another process or an earlier program held at the same address. The mappings are the executable mappings of each
   space, with the path the guest mapped and its file offset, and the GNU build id of the files execve mapped (the program, the first one under its
   argv[0], and its interpreter) when they have one, as the process had them when the sample was taken: a library unloaded and another loaded at its
   address name the samples of each. A process gives its mappings again before a sample when an executable mapping changed since it last gave them,
   which costs a walk of its mappings; changes of the others (a large malloc) cost nothing. A guest that maps code at new addresses in a loop (dlopen
   and dlclose, a compiler of its own) adds a mapping to the profile at each, until the quarter of profile_limit that mappings may take is full; the
   mappings after that are dropped and counted, and the samples keep their room. A viewer finds the files under those paths below a directory of
   $PPROF_BINARY_PATH (the guest's root). The file names no function: symbolizeProfile of @armuser/linux/diagnostics adds the names of the files'
   symbol tables, which Session.profile and the command `armuser --profile` do by default.
   Scheduling. The stretch or slice a thread is given ends where its count does, and the sample is taken on the stepping thread; the thread then
   runs the rest of the stretch, counted from what the core ran, and the rest of a worker's slice goes out again at once, to the first free
   worker, before any other thread can take one: a hand-over per period. An interpreted run checks a budget at the same instructions whether a
   stretch was cut or not (armu_cpu_run, cpu.h), so where the core runs no compiled code (a core without jit or aot, or exact_budget), the turns,
   and the order the threads of a run take them in, are those of a run without a profile, on the stepping thread and on workers alike, as far as
   the host's timing leaves them the same without a profile. One exception, without exact_budget only: where a step's budget cuts a stretch that
   the profile cut before, the stretch ends up to the slack of armu_cpu_run (cpu.h) from where it ends without a profile. Compiled code stops at
   its own places (jit.h), and the cut runs begin where runs without a profile do not, which changes when pages are compiled: with compiled code
   the turns may differ from those of a run without a profile.
   Memory. The profile holds at most armu_linux_config.profile_limit bytes of tables (profile.h, "Memory"). armu_linux_profile_write writes it as
   armu_profile_write does, between two steps and after the run ended, as often as the embedder likes, and armu_linux_profile_clear empties it
   (armu_profile_clear), so that a long run is taken in windows: write, then clear. Each process gives its mappings again before its next sample,
   so the samples of every window are named. Both return ARMU_OK; ARMU_ERR_ARG for NULL p or sink;
   ARMU_ERR_STATE for a run without profile_period; ARMU_ERR_BUSY during a step or a profile write; the codes of armu_profile_write and
   armu_profile_clear. Calls on the same run from the sink follow the rules in linux.h for calls from a function of the host table
   (armu_linux_free is ignored, armu_linux_charged returns 0, and armu_linux_step, armu_linux_exec and armu_linux_set_direct_mmap return ARMU_ERR_BUSY). */
int32_t armu_linux_profile_write(armu_linux *p, armu_profile_sink_fn sink, void *user, uint64_t *size);
int32_t armu_linux_profile_clear(armu_linux *p);

/* Core file. The state of a live process as an ELF core file that a debugger opens with the program (gdb, lldb): armu_elf_core_write of elf.h with
   the threads of the process, its mappings and the notes a kernel writes. pid is a live process; the initial process stays one after the run
   ended, so the core of a program killed by a signal is written after the step that returned ARMU_LINUX_SIGNAL, with its registers at the fault.
   Call it between two calls of armu_linux_step, as for a snapshot.
   Threads: each thread of the process, the one whose turn it was first: NT_PRSTATUS with its tid, the parent, group and session of the process, its
   blocked signals and those pending for it or the process, and for the first thread the signal that ended the process (0 for a process that lives).
   Notes of the process: NT_PRPSINFO (ids, user and group, the leader's name even after its exit, the first 79 bytes of the arguments), NT_SIGINFO
   (si_signo) when a signal ended it, NT_AUXV (the auxiliary vector its program started with), NT_FILE (the mappings of files with their paths)
   and ARMU_LINUX_CORE_NOTE (below), which a debugger skips.
   Memory: one PT_LOAD segment for each mapping of the memory report (the program, the heap, the stack, mmap), with the protection the guest asked
   for. A mapping that holds no page (diagnostics.h, "Memory report": rss_bytes 0) has no contents in the file, and a page that reads as zeros is a
   hole. With a page source, a page in the source is asked of the source for the call and gets no frame: the core of a run adds nothing to what
   the run keeps resident. The hostcall region (linux.h) is not in it.
   Returns ARMU_OK; ARMU_ERR_ARG for NULL p or sink and a pid with no live process; ARMU_ERR_BUSY from a function of the host table or of the page
   source; ARMU_ERR_UNIMPL when the page source answers ARMU_HOST_FETCH_FIRST for a page and ARMU_ERR_HOST when it fails (the run goes on either
   way); the code of the sink. */
int32_t armu_linux_core_write(armu_linux *p, int64_t pid, armu_elf_core_sink_fn sink, void *user, uint64_t *size);

/* The note of armuser in a core file: name "ARMUSER", type ARMU_LINUX_CORE_NOTE. It holds what a standard core does not and a run started from the
   core needs to go on as the run that wrote it: the memory size of the process, its ids and the next id of the run, user, group and umask, its capability sets and securebits, the
   program break, the stack, the program (armu_elf_image), the turn of the scheduler, the monotonic clock and elapsed time, the cpu time and the interval timers, for each thread its tid, blocked and pending signals,
   alternate signal stack, set_tid_address and robust list words, name and whether it waits in a way a start cannot redo, the signal actions,
   the optional job stop (tag 17, one little-endian uint32_t signal from 19 through 22, absent for a running process),
   the number of tasks created and last id allocated (tag 18, two little-endian uint64_t values),
   the process layout (tag 19, eight little-endian uint64_t values giving the start and end of code, the start and end of data,
   the initial stack pointer, the start of the arguments and the start and end of the environment),
   the information of pending signals, the working directory, the mappings as the guest made them (protection, file, offset, the ranges of
   madvise, which of them grow down, and what the accesses to each range may do), the pages of the memory that are taken and the pages of the lazy areas that have memory, and the descriptor table with each open
   file: a stream of the host by its number, a file the layer opened by its path, flags, position and identity, or an end of a pipe with the bytes
   the pipe holds. Any other file is named by kind only. The flags include monotonic_passthrough (bit 3) and what a start does not carry.
   Version 2 keeps the 104-byte little-endian header of version 1 (u32 size, u32 version, then the fixed members) and tagged records
   (u32 tag, u32 length, payload padded to 8). A reader skips unknown tags and any extension at the end of the header. */
#define ARMU_LINUX_CORE_NOTE 0x41524d55   /* "ARMU" */

/* Starting from a core file. armu_linux_exec_core takes the place of armu_linux_exec: the process of a core file becomes the initial process of a
   run that has no program yet, and armu_linux_step runs it on from the registers of the core. The core is read through read (elf.h,
   armu_elf_core_file_fn, with the checks of "Reading a core file"); the function and its user pointer must stay valid for the life of the run,
   and are called on the thread that calls the layer, inside armu_linux_step too. The memory is not read here: the pages the core holds are a
   page source of the run (paging.h) that the layer gives itself, read through read when the run first touches them, and evicted as that
   section says under a resident limit, which the caller sets with armu_linux_set_resident_limit; a page the core leaves out reads as zeros.
   armu_linux_page_source_totals counts as for any source. The run has that page source and no other, so armu_linux_set_page_source and
   armu_linux_set_swap_out return ARMU_ERR_STATE, and a snapshot of the run needs the same function at the same place, as for any source.
   A core armuser wrote (any build) has the note ARMU_LINUX_CORE_NOTE, and the run goes on as the run that wrote it would have: the memory size
   of the note in place of memory_bytes (the note's size may not be above memory_bytes of the configuration, else ARMU_ERR_FORMAT; a smaller one is taken), its pages at their places in the block
   (a segment that lies neither in that memory nor in the range of the lazy areas is ARMU_ERR_FORMAT), the threads in their order with their registers and state,
   the scheduler's turn, the signal actions and pending signals, the descriptors: a stream of the host as the same number of this host, a file
   opened again by its path at its first use and refused there as after a restore when the path names another file than it named at the start
   (linux.h, "Snapshot and restore"), a pipe with its bytes. The monotonic clock continues from the core unless the new configuration
   enables monotonic_passthrough. For a core without elapsed time the saved monotonic reading is the guest time. Changing this setting
   preserves the remaining time of interval timers. Only when both runs enable it does ITIMER_REAL keep its absolute host deadline.
   A core without the setting counts as having it off. A thread that waited in a system call runs the call again at its svc.
   A core holds one process. The writer keeps the original parent in the standard notes and uses 1 for a parent left behind in the
   ARMUSER note. Version 1 cores without task counters can name that original parent in all notes. Restart uses 1 for it too.
   Without an ARMUSER note, restart uses 1 for a valid parent outside the core, whether given by NT_PRPSINFO or the first NT_PRSTATUS.
   A saved allocation cursor below 101 starts at 101. The parent id used at restart must be 0 or 1 and differ from the pid.
   A different parent, a repeated ARMUSER or NT_PRPSINFO note, a repeated thread id or a thread id of 1 gives ARMU_ERR_FORMAT. In a core with an
   ARMUSER note, NT_PRPSINFO, if present, must be 136 bytes with a NUL within the 16-byte leader name. A departed leader needs this note
   with the process's pid. The note carries at most 64 signal records for the process and 64 for each thread. Violations give ARMU_ERR_FORMAT.
   Not carried, and refused with ARMU_ERR_UNIMPL by name: child processes (running, or
   exited and not waited for), a working directory or an open file whose name was removed, POSIX timers, a shared mapping, a vfork in progress, queued real-time signals, an eventfd, epoll set,
   socket or other file of a kind of its own, a descriptor of a symbolic link itself, and a thread waiting in a host call, a vfork,
   a pseudoterminal read, a socket transfer with saved state, a partial write, a call whose descriptor no longer names the same open file,
   or with the result of a wait to return. The user and group of the note must be those of the configuration, the access mode of a stream
   the one the run gave it, and the status flags of each file those its open or pipe2 gave as F_SETFL changes them, else ARMU_ERR_FORMAT: a core gives the run nothing that a guest could not have reached by running. Credentials beyond the effective user and group, the
   supplementary groups, resource limits, what prctl and personality keep, F_SETOWN and F_SETSIG, and which programs and written files
   ETXTBSY protects start anew.
   A core without the note, as Linux writes it (gcore, core(5)), gives what it holds: the registers of each thread (pstate kept as elf.h says),
   its tid and its blocked and pending signals (with no information of the sender), the ids and the name of NT_PRPSINFO, the auxiliary vector
   of NT_AUXV, and the segments as mappings with their protection and the files NT_FILE names. memory_bytes of the configuration is the memory
   of the process, and every segment must lie in it or in the range of the lazy areas (linux.h, "Memory"), which a core of a Linux process whose
   addresses are above 2^47, or above the memory in the region below 2^40, does not: it is refused with ARMU_ERR_UNIMPL. The program is the file
   that holds AT_PHDR of the auxiliary vector, the stack is the segment that holds sp of the first thread, and the heap is the first anonymous
   writable segment above the program, without a file segment between them; the program break is its end, or the end of the program. Pages of
   a file mapping that the core leaves out (a kernel leaves out what a process only read from a file) are read from the file of that path in
   the run's file system when they are touched, and read as zeros where the file system has no such regular file; a file the process may not
   read is refused with ARMU_ERR_FORMAT, and a path that names another file when a page is touched, or a file whose identity fstat of the host
   does not give (host.h), fails the read (ARMU_STOP_HOST). The descriptors are the
   standard streams of the host, the signal actions are the defaults, and nothing else of the process is known. A system call or an instruction
   that the layer lacks is answered as for any program (linux.h).
   Returns ARMU_OK; ARMU_ERR_ARG for NULL p or read; ARMU_ERR_BUSY from a function of the host table; ARMU_ERR_STATE for a run that has its
   program, has ended or has a page source; ARMU_ERR_UNIMPL and ARMU_ERR_FORMAT as elf.h says for the file, and ARMU_ERR_FORMAT for a note of
   armuser that does not parse, for more than 1536 threads and for an id (pid, parent, group, session, tid) that is negative or 2^22, the largest pid_max of Linux, or more; ARMU_ERR_UNIMPL for what the layer does not carry (above), for registers no cpu of the engine holds (as elf.h says), for more segments than a
   process maps, more NT_FILE entries than that, an auxiliary vector longer than 1024 bytes, a note longer than 64 MiB and a run that records first touches; ARMU_ERR_NOMEM; the code of read. On an error the run has no
   program and takes armu_linux_exec or this call again, and armu_linux_message says why. */
int32_t armu_linux_exec_core(armu_linux *p, uint64_t size, armu_elf_core_file_fn read, void *user);

#ifdef __cplusplus
}
#endif
#endif
