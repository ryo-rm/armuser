/* armuser core: guest memory.

   Two paths. The direct region [lo, lo + size) is the fast path: one range test, and the host address is the guest address plus a constant. An access
   goes to the fast path only if it lies wholly inside the region, so an access that crosses the end falls to the page path and never touches the host memory beyond.
   Every other address uses the page path, a map of 4 KiB pages. A page map may not overlap the direct region (ARMU_ERR_ARG). An engine with no direct or frame region uses the page
   map for every address. Replacing a direct region with page mappings requires a new engine. Guest memory outside both paths faults.
   To catch null dereferences, place lo above 0: addresses below it take the page path and fault.
   An engine may have a frame region in place of the direct region (armu_mem_map_frames): the same range test, then one load of a pointer from a table of
   the embedder's that names the host memory of each 4 KiB page of the region, or says that the page has none yet. It is for an embedder that keeps
   memory only for the pages a guest has touched. What this header and cpu.h say of the direct region holds for a frame region too, except where
   armu_mem_map_frames says otherwise.

   Check point. A running cpu notices a change to the page map or to decoded code only at a check point: a taken branch or a 4 KiB page crossing (the places where a run
   without ARMU_RUN_EXACT checks its budget, cpu.h). A block (ARMU_EV_BLOCK) is a different unit: it also ends at an instruction that can fault.
   Sharing. The page map and the code cache belong to the engine. The functions below may be called from any thread, except from inside a hook callback, which may call armu_mem_read only.
   Inside armu_jit_load, armu_aot_compare or armu_jit_recorded, a mapping or permission change on that engine returns
   ARMU_ERR_BUSY if another layout change holds the lock or the change would wait for a check point.
   A change is visible to the calling thread when the call returns, and to other cpus at their next check point: a running cpu keeps the pages of
   the page map it has reached, and their host memory, until then. unmap, a replacing map and a protect that removes
   permissions also wait until every running cpu has passed a check point, so the caller may free the host memory when the call returns. The wait
   spins, and a cpu whose thread the host has descheduled passes its check point only when the host runs it again: with more running cpus than
   cores, such a call may take a time slice of the host for each cpu. A new map, a protect that adds
   permissions and an invalidation do not wait. Every change of the map replaces the engine's description of it, whose size grows with the number of separate
   ranges; the one it replaced is freed when no running cpu is still on it: at once when none runs, else by a later change. A change that finds a cpu
   running on an older description sends it through a check point, at its next taken branch or page crossing, and the first change after that frees what the cpu has left.
   Versions. As cpu.h says: a release may add and removes or changes nothing. */
#ifndef ARMUSER_MEM_H
#define ARMUSER_MEM_H
#include "armuser/cpu.h"

#ifdef __cplusplus
extern "C" {
#endif

enum { ARMU_PROT_R = 1, ARMU_PROT_W = 2, ARMU_PROT_X = 4 };   /* a prot bit that a function below does not name is ARMU_ERR_ARG: the room of a later flag */
enum { ARMU_FRAMES_CLEAN_BIT = 8 };   /* a flag of the prot of armu_mem_map_frames */
enum { ARMU_MEM_HOOK_READ = 1, ARMU_MEM_HOOK_WRITE = 2 };
typedef void (*armu_mem_hook_fn)(void *user, armu_cpu *c, uint32_t kind, uint64_t addr, uint32_t size, uint64_t value);

/* One per engine; lo and size are multiples of 4096 and size >= 4096; host memory is the caller's and must stay valid. prot applies to the whole region
   and is not 0 (armu_mem_region_set_exec makes parts of a region without ARMU_PROT_X executable). The region ends below 2^55, where addresses have
   no top byte to ignore (cpu.h): the fast path compares whole addresses. Anything else is ARMU_ERR_ARG.
   A later call may only grow size (same lo, host, prot); other cpus see the new size at their next check point, and the call does not wait for them. A grow frees the replaced
   slot table as dropped code is freed (armu_code_invalidate). Guest writes to this region do not invalidate
   decoded code: the guest uses ic ivau (CTR_EL0 reports DIC = 0) or the host calls armu_code_invalidate.
   The region may be as large as the address space: the engine allocates one pointer per 4096 bytes of size and touches those of the pages code ran in.
   The engine walks no part of the table, so its work for an invalidation, a grow or armu_engine_free does not grow with size; allocating the table
   costs what the allocator charges for a zeroed block of one pointer per 4096 bytes. */
/* In a loader callback on this engine (see Sharing), ARMU_ERR_BUSY if another change holds the layout lock. */
int32_t armu_mem_map_direct(armu_engine *e, uint64_t lo, uint64_t size, void *host, uint32_t prot);
/* The frame region [lo, lo + size). frames is a table of size / 4096 pointers of the caller's, one for each 4 KiB page of the region: the 4096 bytes
   of host memory that the page has, its frame, or NULL while the page has none. The table and the frames are the caller's and stay valid until
   armu_engine_free. A pointer has the width of the build: 4 bytes on wasm32, 8 on wasm64 and natively. (A frame is what an operating system calls
   the memory behind a page. The table is not a page table, having no permissions and no levels, and it is not the page map, which is the other
   memory of this header.)
   One per engine, in place of a direct region and for the life of the engine: it does not grow and is not unmapped. The same call again returns
   ARMU_OK and changes nothing; any other armu_mem_map_frames, and armu_mem_map_direct before or after it, is ARMU_ERR_ARG. lo and size are multiples
   of 4096, size >= 4096, and the region ends below 2^55, as a direct region and for its reason. prot is ARMU_PROT_R | ARMU_PROT_W, with or without
   ARMU_PROT_X: an access tests no permission, so every page with a frame can be read and written, and a page the guest must not reach yet is a page
   without a frame. Without ARMU_PROT_X no page is executable until armu_mem_region_set_exec makes it so, as in a direct region. Anything else is
   ARMU_ERR_ARG. The engine allocates one pointer of its own per page, as for a direct region (ARMU_ERR_NOMEM).
   With ARMU_FRAMES_CLEAN_BIT in prot, bit 0 of a pointer is the page's clean bit, as hardware keeps a dirty state per page: the frame is the
   pointer with the bit cleared, so every frame is aligned to 2 bytes at least (8 for the atomics, as below). A page whose bit is set is read
   from its frame as any other, and before anything stores to it (an instruction of a cpu, an atomic or exclusive instruction, armu_mem_write)
   the engine clears the bit, an atomic change of the pointer to the same frame without the bit, which may happen while cpus run and which
   needs no armu_code_invalidate. A store-exclusive that does not store may clear it too. So a pointer that the embedder reads with the bit
   still set, while no cpu runs, names a frame that nothing has stored to since the embedder set the bit. The embedder sets the bit with the
   pointer when it gives a page its frame (the frame then has its bytes, as below), or later while no cpu of the engine runs and no thread is
   inside a function of this header (armu_mem_write clears the bit before it copies, so a bit set in between would cover its bytes); it may
   clear it at any time. The first store to a clean page takes the slow path once; every other access costs what it costs without the flag.
   An access that lies in one page costs one load more than in a direct region; an access that lies in two pages takes the slow path, and needs
   the frames of both. A load, a store, an atomic instruction, a cache maintenance by address or a fetch that needs a page without a frame ends the
   run with ARMU_EV_NO_FRAME (cpu.h): the embedder gives the page its frame and runs the cpu again. A frame need not be aligned to 4096 bytes; on a
   frame that is not aligned to 8 bytes an exclusive or atomic instruction gives ARMU_FAULT_ALIGN, as on such memory of armu_mem_map.
   Giving a page its frame (a pointer that is NULL becomes a frame) may be done at any time, from any thread, while cpus run: first the frame gets
   its bytes, then the pointer is stored, with an atomic store of release order or stronger where another thread runs a cpu of the engine or is
   inside a function of this header. A cpu loads the pointer at every access to the page, so it finds the frame at its next access and never
   before the bytes. Two threads do not store to one pointer: the embedder gives a page one frame.
   Taking a frame away or giving a page another one (a pointer that is not NULL changes) is allowed only while no cpu of the engine runs and no
   thread is inside a function of this header, and before the next run the embedder calls armu_code_invalidate for the page. The engine is not
   told of the change: a cpu that ran would go on using the frame it had loaded the pointer of, and without the invalidation the engine keeps the
   code it decoded from the old frame and runs it. Decoded code is invalidated as in a direct region (ic ivau, armu_mem_write,
   armu_code_invalidate; not by guest stores), and a page gets decoded code only while it has a frame.
   armu_mem_read and armu_mem_write over a page without a frame return ARMU_ERR_NO_FRAME and transfer nothing. The memory hook is not called for
   accesses to the region. */
/* In a loader callback on this engine (see Sharing), ARMU_ERR_BUSY if another change holds the layout lock. */
/* The frames table must be aligned for void * or the call returns ARMU_ERR_ARG. */
int32_t armu_mem_map_frames(armu_engine *e, uint64_t lo, uint64_t size, void *const *frames, uint32_t prot);
/* Executable ranges of a direct region or a frame region made without ARMU_PROT_X, for an embedder that places code anywhere in the region and must not run its data.
   exec = 1 makes the pages of [addr, addr + size) executable, exec = 0 makes them not executable again; the pages outside the ranges made executable
   are not: a fetch there is the ARMU_EV_FAULT of a fetch from a page of the page map without ARMU_PROT_X (code = ARMU_FAULT_FETCH | ARMU_FAULT_PROT,
   addr = pc, size = 4). Reads and writes keep the prot of the region. addr and size are multiples of 4096, size > 0 (ARMU_ERR_ARG otherwise, and for
   any other value of exec); the range lies inside the region (ARMU_ERR_UNMAPPED). Without a direct region, and in a region made with ARMU_PROT_X, which
   is executable as a whole, the call is ARMU_ERR_ARG. Ranges may overlap and touch: the engine keeps their union, and a call may take away a part
   of it. There is no limit on their number: the engine keeps two addresses per separate range, copies them at every change of the address space
   and searches them only when it decodes code of the region, so running decoded code costs nothing more (ARMU_ERR_NOMEM if the allocator refuses the list).
   exec = 1 does not wait: a cpu fetches from the range at its next check point or sooner. exec = 0 drops the decoded code of the range and waits
   until every running cpu has passed a check point, as a armu_mem_protect that removes permissions: when it returns, no cpu executes an instruction
   of the range. A call that changes nothing returns at once. Growing the region keeps the ranges, and the new tail is not executable. Code in a
   range is invalidated as elsewhere in the region (ic ivau, armu_mem_write, armu_code_invalidate; not by guest stores). */
/* In a loader callback on this engine (see Sharing), ARMU_ERR_BUSY if another change holds the layout lock or this change would wait for a check point. */
int32_t armu_mem_region_set_exec(armu_engine *e, uint64_t addr, uint64_t size, uint32_t exec);
/* armu_mem_map: 4 KiB pages at any 64-bit address; addr and size are multiples of 4096, size > 0, and a range may end at 2^64. prot may be 0. host NULL = zeroed memory
   owned by the engine, freed by the engine when no page uses it; otherwise host is the caller's and must stay valid until unmap, a replacing map or armu_engine_free.
   Two maps of the caller's memory whose guest ranges touch and whose host memory touches the same way are one range to the engine, as when a block is mapped
   piece by piece: such host memory is part of one object of the caller's (one allocation or mapping), since an access across the two is one copy.
   An exclusive or atomic instruction is a host atomic operation: on host memory that is not aligned where the guest address is, it gives ARMU_FAULT_ALIGN.
   A map that overlaps an existing one replaces the overlap in one step, so no other thread sees a fault in between. Guest writes to pages that hold decoded code
   invalidate that code. On AArch32 the writing cpu sees its store by its next check point, or immediately with ARMU_RUN_EXACT.
   On AArch64 the writing cpu itself, like the others, runs the old instructions until its next check point or an ic ivau, also after an isb. A map that overlaps the direct region is ARMU_ERR_ARG, and so is a armu_mem_map_direct that overlaps a map.
   armu_mem_unmap: pages in the range that are not mapped are ignored. armu_mem_protect: every page of the range must be mapped (ARMU_ERR_UNMAPPED, nothing changed).
   Neither touches the direct region (ARMU_ERR_ARG if the range overlaps it; armu_mem_region_set_exec is its one protection change). */
/* In a loader callback on this engine (see Sharing), ARMU_ERR_BUSY if another change holds the layout lock or this change would wait for a check point. */
int32_t armu_mem_map(armu_engine *e, uint64_t addr, uint64_t size, uint32_t prot, void *host);
/* In a loader callback on this engine (see Sharing), ARMU_ERR_BUSY if another change holds the layout lock or this change would wait for a check point. */
int32_t armu_mem_unmap(armu_engine *e, uint64_t addr, uint64_t size);
/* In a loader callback on this engine (see Sharing), ARMU_ERR_BUSY if another change holds the layout lock or this change would wait for a check point. */
int32_t armu_mem_protect(armu_engine *e, uint64_t addr, uint64_t size, uint32_t prot);
/* Host access: ignores prot, reaches the direct region and the page map, and crosses from one to the other. If any byte is unmapped it returns ARMU_ERR_UNMAPPED and
   transfers nothing; if a byte lies in a page of the frame region that has no frame it returns ARMU_ERR_NO_FRAME and transfers nothing (of the two, the
   one that the first such byte of the range gives). armu_mem_write also invalidates the code it overlaps.
   Both copy with plain host loads and stores. While cpus run, armu_mem_read may reach any byte that no running cpu stores to meanwhile, and
   armu_mem_write any byte that no running cpu loads or stores meanwhile; on a byte that one does, the call and the cpu's access are a data race
   and the result is undefined, as for an access through the caller's own pointer. A value
   for a running guest goes where the guest reads it with an acquire, exclusive or atomic instruction (host atomic operations, cpu.h), and is
   stored there by another cpu's store-release or atomic instruction, or by the caller with a host atomic store of the same size and address
   into its own memory; or it is in the bytes of a frame before the frame is given (armu_mem_map_frames). */
int32_t armu_mem_read(armu_engine *e, uint64_t addr, void *buf, size_t n);
int32_t armu_mem_write(armu_engine *e, uint64_t addr, const void *buf, size_t n);
/* The host address of the guest bytes [addr, addr + size), for a host that reads or writes them in place: ARMU_OK and *host when the range lies wholly in one
   range of host memory, which is the direct region, one page of a frame region, or one range of the page map as armu_mem_map defines it (maps of one
   object whose guest and host addresses both continue, whatever their prot; memory of the engine from one call of armu_mem_map). A range that is mapped
   but lies in two of them (the direct region and the page map, two ranges of the page map, two pages of a frame region, even with frames that touch) is
   ARMU_ERR_ARG; so are size 0, a NULL e or host and a range beyond 2^64. Otherwise the code is that of armu_mem_read for the range, which the call
   checks first: ARMU_ERR_UNMAPPED, or ARMU_ERR_NO_FRAME for a page of the frame region without a frame. *host is NULL after a failure, if host is not NULL.
   It ignores prot, as armu_mem_read does. The pointer stays valid until an unmap or a replacing map of a byte of the range, or armu_engine_free, for
   memory of the engine (host NULL of armu_mem_map) too; in a frame region, while the page keeps its frame. Access through it follows the rules of
   armu_mem_read and armu_mem_write for running cpus, as for the caller's own pointer. A write through it invalidates no decoded code: the caller calls
   armu_code_invalidate, as for any write through its own pointer. In a region made with ARMU_FRAMES_CLEAN_BIT the call clears the clean bit of the
   page, as armu_mem_write does before it copies, because the engine does not see a store through the pointer; an embedder that sets the bit again
   calls armu_mem_host_ptr again before it stores through the pointer. A failed call changes no bit. It may be called where armu_mem_read may,
   a hook callback included: it takes the engine's lock as armu_mem_read does, and changes nothing but the clean bit, which running cpus also clear. */
int32_t armu_mem_host_ptr(armu_engine *e, uint64_t addr, uint64_t size, void **host);
/* Drops the decoded code of [addr, addr + size), for a host that wrote guest memory through its own pointer; a range that holds none costs a lock and no cpu anything. Decoded code that is dropped (here, by
   armu_mem_write, a guest write to a page of the page map, ic ivau, or because its mapping went) is freed when no cpu can still be running it: at once
   when no cpu runs, else when every running cpu has passed its next check point or ended its run.
   Code is decoded where a cpu first executes it, a straight line at a time, and which words are decoded at a given moment is not promised: a host
   that changes a word through its own pointer invalidates it whether or not the word has run. */
int32_t armu_code_invalidate(armu_engine *e, uint64_t addr, uint64_t size);
/* The bytes the engine holds for decoded code now, as it took them from its allocator: for an embedder that budgets its memory.
   With whole pages (armu_config.code_chunk_insns, cpu.h) a page of code costs 32 KiB and a header when its first instruction runs. With chunks of n instructions
   it costs a table of pointers then, and 32 bytes for each instruction of the chunks (n in a row, 4 n bytes of code) that a cpu has executed an
   instruction of; a word that never ran in such a chunk is paid for, the rest of the page is not. The engine takes the memory of chunks in
   blocks of the chunks of one page (about 32 KiB), fills a block before it takes the next, and gives a block back when no chunk of it is in use.
   Dropped code counts until it is freed (armu_code_invalidate), so the number is 0 after armu_code_invalidate of the whole address space while no
   cpu runs. Any thread may call it; while cpus run the number is one that held at some moment of the call. 0 for a NULL engine. */
uint64_t armu_code_cache_bytes(const armu_engine *e);
/* The allocator of decoded code. The core has no allocator: it calls the calloc and free of the program it is linked into. A core built with
   `--cfg armuser_code_allocator` (crates/core/Cargo.toml) calls these two instead for the blocks of decoded code, which are exactly the blocks armu_code_cache_bytes counts,
   and the program defines them: the core declares them and has no definition. They are for an embedder that keeps what can be made again
   apart from what cannot (the plain WebAssembly module of crates/wasm leaves the decoded code out of a compact snapshot so), and that must not
   tell the blocks by their size. The contract is that of calloc and free: armu_code_calloc returns n * size zeroed bytes aligned to 8 bytes, or
   NULL (also when the product overflows), and the core reports that as it reports a calloc that fails (cpu.h: armu_cpu_run returns ARMU_ERR_NOMEM); a block
   goes back through armu_code_free and never through free, and no block of calloc goes to armu_code_free. Both may be called from any thread
   that runs a cpu or calls a function of this header, possibly while the engine holds its lock: they must not call a function of cpu.h or of this header. Every such block is free again after armu_code_invalidate of the whole address space
   while no cpu runs, and after armu_engine_free. A core built without it, as the libraries of this repository are, calls neither. */
void *armu_code_calloc(size_t n, size_t size);
void armu_code_free(void *p);
/* One hook per engine, set only while no cpu runs. It is called by runs with ARMU_RUN_MEM_HOOK, for page-path reads and writes only, once per access (a load pair gives two calls),
   before the access executes, and not for an access that faults. The rule applies to each element of a pair: an element that faults is not reported, and an earlier
   element of the same pair is. kind is ARMU_MEM_HOOK_READ or ARMU_MEM_HOOK_WRITE; value is the first 8 bytes the access reads from memory or writes,
   little-endian. The rest of a wider access (size 16: a vector load or store, an exclusive pair) is not passed: a read gets it with armu_mem_read of addr + 8 in the callback, and a write has it in the registers of the state. An atomic instruction (CAS, SWP, LDADD and the like) gives a read and then a write whose value is its register operand, also when it stores nothing; on memory that is not writable it gives the read and then faults on the write.
   A store-exclusive whose monitor does not hold its address stores nothing and gives no call; one whose monitor holds it gives a write, also when the memory has changed since and nothing is stored.
   An exclusive pair is one access of the size of the pair. Cache maintenance by address (dc cvau and the like, ic ivau) checks its address, reads nothing and gives no call. In the callback the cpu state (armu_cpu_state_ptr of c) holds pc = the accessing instruction and the registers with their values from before it.
   The callback may read the state, call armu_mem_read and call armu_cpu_request_stop. It must not write the state: the run goes on from a copy of its own and does not see the write. It must not change the map, and it must not wait for a thread that changes the map: a change that waits, waits for this run. armu_mem_set_hook returns ARMU_ERR_BUSY while a cpu runs or a call holds one (cpu.h); fn NULL clears the hook. */
int32_t armu_mem_set_hook(armu_engine *e, armu_mem_hook_fn fn, void *user);

#ifdef __cplusplus
}
#endif
#endif
