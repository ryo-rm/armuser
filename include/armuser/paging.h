/* armuser linux: pages on demand, with or without a snapshot: the page source, the read of a block, the resident limit, swap and their totals. linux.h has the run. */
#ifndef ARMUSER_PAGING_H
#define ARMUSER_PAGING_H
#include <stddef.h>
#include <stdint.h>
#include "armuser/linux.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Compact snapshot and the page source.
   Nothing of this section is active unless the embedder calls armu_linux_set_page_source: until then each process uses the guest memory described in linux.h, "Memory".
   A snapshot (linux.h, "Snapshot and restore") is the copy of all memory, so its restore is an instance as large as the run was at its largest, whatever the restored
   run goes on to touch. A compact snapshot leaves the guest pages out: the embedder stores them itself, named by block and page number, and its
   page source gives a page back when the restored run first touches it. The layer makes no file and no store of its own: whatever holds page
   contents outside memory is the embedder's, and the layer reaches it through the one function the embedder gives.
   Blocks and pages. A block is the guest memory of one process at the call of armu_linux_set_page_source: the live processes are numbered then
   from 0 in the order of the memory report (armu_linux_memory_process), the initial process first, and block b is the memory of process b. A
   page is 4096 bytes of a block, numbered from 0 to memory_bytes / 4096 - 1. The two numbers name a page for the embedder's store and nothing else:
   no block is added later (see "fork" below), so the store is complete when the call returns and is only read from then on.
   The steps, all between two calls of armu_linux_step, as for a snapshot, with no armu_linux_step between them:
   1. armu_linux_block_read copies pages out of a block, a group of adjacent pages at a time, and tells how many of them hold something. The
      embedder stores the groups in which a page does. A page that holds nothing is never asked of the source; one that holds something and is all
      zero may be asked, so a store that leaves zero pages out answers zeros for them.
   2. armu_linux_set_page_source changes the form of the run. Every process gets an engine whose guest memory is a frame region (mem.h,
      armu_mem_map_frames) in place of its direct region, and the block goes back to where it came from; the decoded code goes with the old
      engines, as after armu_linux_drop_code_cache; a thread keeps its registers and loses its exclusive monitor, as at a thread switch. Every
      page that held something is now in the source: it has no frame, and the layer holds none of its bytes. The lazy areas, the mappings and
      everything else of the run are as they were.
   3. In a build that has a snapshot, the embedder now copies the memory the layer keeps, which holds no guest page, and has the compact snapshot:
      that copy and its store. The plain module of crates/wasm tells where the kept memory ends (armu_wasm_kept_end). The restore writes the kept
      memory back, calls armu_linux_after_restore and runs, as for any snapshot; the function and its user pointer are state of the run, so the
      instance that restores must have the same function at the same place, which an instance of the same module build has.
   The run that was changed goes on too, on the pages of its source, exactly as a restore of it does: this is the form a native build tests.
   After the change. A page gets its frame, 4096 bytes from the allocator of the layer, when it is first touched: by an instruction of the guest
   (the core's ARMU_EV_NO_FRAME, which the layer answers inside armu_linux_step, so that the instruction runs again and the guest sees nothing),
   by a system call that reads or writes it, or by the layer (a signal frame). For a page in the source the layer calls the source and the page
   is resident with the bytes it was stored with; a mapped page that holds nothing gets a frame of zeros and no call. A page that an
   instruction brings in ends the stretch of its thread, as a fault that the layer answers does, so the threads of a run with a page source may
   take their turns in another order than those of the run without one; the turns still follow from the state of the run alone. The memory a
   process holds in frames follows what it touches, not memory_bytes: per process the layer keeps a table of one pointer per page of memory_bytes, the
   core one more, and a few bits per page; a resident page of a lazy area whose frame does not adjoin its neighbour's also costs an extent
   of the core's page map. An instruction that touches a page of the region that no mapping holds, or a reservation that mprotect has
   not opened, gets the signal a kernel sends (SIGSEGV with SEGV_MAPERR or SEGV_ACCERR), as with first_touch_frames, where the direct region
   lets it through: such a page has no frame and nothing stored. Everything else the guest can observe is as before the change, and so are
   the numbers of the layer: a page in the source counts as held, as it did while it lay in the block, so memory_bytes limits a process as before
   and the memory report, mincore, sysinfo and /proc/self/status answer as before; what is resident is told by armu_linux_page_source_totals.
   The source. armu_page_source_fn writes the pages [page, page + count) of the block to dst, count * 4096 bytes, each page as armu_linux_block_read
   gave it, and returns ARMU_OK. The layer asks only for pages that are in the source, count >= 1 of them that are neighbours, at most
   ARMU_PAGE_SOURCE_COUNT_MAX at a time, and a page may be asked again (after an eviction, by a child of a fork, by the comparison of an
   eviction of a page of a lazy area). The call is made inside armu_linux_step and inside armu_linux_set_resident_limit, on the calling thread, and the answer is
   awaited: a source that does not have the pages at hand answers ARMU_HOST_FETCH_FIRST (host.h) and gives them at a later call ("Fetch" below);
   one that holds every page, as the store of an embedder in memory does, never answers it. It follows the rule of a function of the host table: it calls no function of this header on the
   run but armu_linux_notify. Any other return value is a failure, and the layer never makes up the bytes of a page: inside armu_linux_step
   the run stops (ARMU_LINUX_STOP), and armu_linux_message names the page source, the block, the page, the count and the value returned.
   The layer stops the run by name likewise when its allocator has no memory for a frame, which is the embedder's shortage and not the
   guest's limit.
   Eviction. With a resident limit set (armu_linux_set_resident_limit; off unless set), the layer takes frames away again: when the bytes
   of resident pages are above the limit at the end of a call of armu_linux_step, whatever it returns, or at the call that sets the limit, it
   evicts pages until they are not, or until no page can be evicted. Only a page that holds its stored contents is evicted: one that came
   from the source and that nothing has stored to since, which the layer knows without reading the page (the clean bit of the frame region,
   mem.h, ARMU_FRAMES_CLEAN_BIT), so such an eviction costs no call of the source. A page of a lazy area, which the page map of the core
   holds and which has no such bit, is read from the source again and evicted if its frame holds, byte for byte, what the source returns
   for it now; a failure of that call, ARMU_HOST_FETCH_FIRST included, leaves the page resident and stops nothing. A page that was stored to, even
   with the bytes it had, and a page that was never in the source, stay resident for as long as they are mapped: the layer keeps no changed
   page outside memory, unless the embedder gives it a place to write pages to ("Swap" below). An evicted page is in the source again, its frame goes back to the allocator, and its decoded code is dropped (mem.h,
   armu_code_invalidate). Eviction also happens inside a call of armu_linux_step, between two stretches of guest threads, never while a thread
   runs or in the middle of a system call: once the resident pages are a headroom above the limit, which is a sixteenth of the limit, at least
   16 pages and at most 256. Where more than the limit was resident when the call began or stayed so after its last eviction, the headroom
   counts from there, as far as that much is still resident. After an eviction in which a write to swap failed and that left more pages above
   the limit than it took, the headroom is at least what was left above, so that a store that takes nothing is not offered every page again for
   each few new ones. The limit is no cap: a stretch or a system call holds every page it touches
   until it ends, an access never fails or waits because of the limit, and resident_bytes may stay above it when the changed pages alone are
   more; evictions_above_limit counts the evictions that ended so. Which of the pages that can go are evicted is not promised; it follows from
   the state of the run alone, never from a clock or from chance, and the guest observes none of it.
   fork and execve. The child of a fork has the form of its parent. It gets tables of its own, a frame of its own with a copy for every page
   its parent has a frame for, and for a page its parent has in the source the same block and the same page number: a child reads the pages of
   the block its parent came from, and so do its children. The cost of a fork follows the resident pages and the size of the tables, not what is
   stored. execve gives the frames of the old program back and leaves none of its pages in the source; the new program gets frames as it
   touches pages. The exit of a process gives its frames back. A block is served for the life of the run, since a process that came from it,
   or a later child, may still ask for it.
   A run takes one page source. A snapshot of all memory of a run that has one is a snapshot as before, frames included, and its restore
   needs the same source. */
#define ARMU_PAGE_SOURCE_COUNT_MAX 16
typedef int32_t (*armu_page_source_fn)(void *user, uint32_t block, uint32_t page, uint32_t count, void *dst);
/* Copies the pages [page, page + count) of block `block` to dst, count * 4096 bytes: a page that holds something (a mapping, the stack, the
   heap or a lazy area has it) with its bytes, any other as zeros. Stores in *pages the number of the pages that hold something, 0 to count: a
   group with 0 needs no place in the store. It changes nothing and may be called for any ranges in any order. ARMU_OK; ARMU_ERR_ARG for NULL (also
   pages), for a block that is no live process, for count = 0 or a range that does not lie in the block; ARMU_ERR_STATE where
   armu_linux_set_page_source is (no program yet, the run ended, or a page source already); ARMU_ERR_BUSY from a function of the host table. *pages is written on ARMU_OK only. */
int32_t armu_linux_block_read(const armu_linux *p, uint32_t block, uint32_t page, uint32_t count, void *dst, uint32_t *pages);
/* Step 2 above. On any error the run is as it was, in the form it had, and goes on: ARMU_ERR_ARG for a NULL handle or function; ARMU_ERR_STATE for a run that has
   no program yet (before armu_linux_exec) or has ended (ARMU_LINUX_EXIT, ARMU_LINUX_SIGNAL, ARMU_LINUX_STOP), and for a run that has a page source already;
   ARMU_ERR_BUSY from a function of the host table; ARMU_ERR_UNIMPL for a run whose state the change does not cover, which is a run that records
   first touches (first_touch_frames); ARMU_ERR_NOMEM when the allocator has no memory for the engines and tables of the new form. */
int32_t armu_linux_set_page_source(armu_linux *p, armu_page_source_fn source, void *user);
/* The resident limit in bytes, a multiple of 4096, or 0 for none, which is how a run starts: see "Eviction". It is state of the run, so a
   restore has the limit of its snapshot until the embedder sets another. The call evicts at once when the resident pages are above the new
   limit. ARMU_ERR_ARG for NULL and for a value that is no multiple of 4096 (checked first); ARMU_ERR_STATE for a run without a page source; ARMU_ERR_BUSY from a function of
   the host table or of the source. */
int32_t armu_linux_set_resident_limit(armu_linux *p, uint64_t bytes);
/* What the page source of the run has done. The counts begin at armu_linux_set_page_source and are state of the run: a restore goes on from
   those of its snapshot. ARMU_OK, or ARMU_ERR_ARG for NULL. */
typedef struct {
  uint64_t blocks;                /* the blocks the source serves; 0 for a run without a page source, and then every other member is 0 */
  uint64_t resident_bytes;        /* the guest pages of all processes that have a frame now */
  uint64_t resident_peak_bytes;   /* the most resident_bytes was at a time, inside a step too */
  uint64_t resident_limit_bytes;  /* armu_linux_set_resident_limit; 0 = none */
  uint64_t source_bytes;          /* the pages of all processes that are in the source now and have no frame */
  uint64_t pages_brought_in;      /* pages the source wrote into a frame for the guest; a page evicted and brought in again counts again */
  uint64_t pages_evicted;
  uint64_t source_calls;          /* calls of the source, those of eviction's comparison included */
  uint64_t evictions_above_limit; /* evictions that ended with resident_bytes above the limit ("Eviction") */
  uint64_t swap_bytes;            /* the part of source_bytes that the layer wrote out ("Swap"); 0 without swap */
  uint64_t pages_swapped_out;     /* pages armu_swap_out_fn took; a page written out again counts again */
  uint64_t swap_out_failures;     /* calls of armu_swap_out_fn that returned anything but ARMU_OK */
  uint64_t reserved[4];           /* 0: the place of a later counter */
} armu_page_source_totals;
#if defined(__cplusplus) && __cplusplus >= 201103L
static_assert(sizeof(armu_page_source_totals) == 128, "armu_page_source_totals is 128 bytes for good");
#elif !defined(__cplusplus) && defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(armu_page_source_totals) == 128, "armu_page_source_totals is 128 bytes for good");
#endif
int32_t armu_linux_page_source_totals(const armu_linux *p, armu_page_source_totals *out);

/* Swap.
   Nothing of this section is active unless the embedder calls armu_linux_set_swap_out: without it a page the run stored to stays resident as
   "Eviction" says, and nothing below costs anything.
   With it, the place the page source reads from is one the layer also writes to, and an eviction under the resident limit takes every resident
   page: one that holds its stored contents and was not stored to goes as before, and one that was stored to, or never was in the source (fresh
   anonymous memory, the break, the stack), is first written out with armu_swap_out_fn and then loses its frame. A page of a lazy area, which
   has no clean bit, is written out whenever it goes. A page that holds zeros only is not written: it loses its frame and reads as zeros. A later touch brings it back
   through the page source, as any page in the source, and it comes back clean, so that it goes again without a write unless it is stored to.
   So a run whose memory is larger than the limit runs to the end it has without one, with resident_bytes at the limit at every return of
   armu_linux_step but for the pages the step that asks for contents keeps ("Fetch"); inside a step it holds what "Eviction" says.
   Keys. The layer writes page p of a process to (block, p), where the block is one the process has for itself: the blocks of the source are
   0 to blocks - 1 (armu_page_source_totals) and are never written, and a block a process writes to is numbered from blocks on. A block is
   given to a process at its first write and is its own until it ends (its exit, or the end of the run); then its number serves the next
   process that writes. The store is one keyed space: armu_page_source_fn must give, for (block, page), the bytes armu_swap_out_fn last took
   for it, and for a page of a block of the source the bytes it was stored with. The layer asks for a page of a written block only after it
   wrote that page for the process that holds the block now, so a store may keep what an ended process wrote or drop it: the layer does not
   say when a block is given up, and a store holds at most the pages of the processes that live at a time.
   armu_swap_out_fn takes the pages [page, page + count) of the block from src, count * 4096 bytes, 1 <= count <= ARMU_PAGE_SOURCE_COUNT_MAX,
   and returns ARMU_OK once it holds them; the bytes are valid only during the call. It is called inside armu_linux_step and inside
   armu_linux_set_resident_limit, on the calling thread, and follows the rule of the page source: it calls no function of this header on the
   run but armu_linux_notify. Any other return value is a failure that loses nothing: the page stays resident with its bytes, the eviction
   goes on with the other pages, and swap_out_failures counts it. When an eviction inside a step had such a failure and ends above the limit,
   the step returns ARMU_LINUX_YIELD, before its budget is used up, so that the embedder can make room. There is no asking form: a store that cannot take a page at once answers
   a failure. A page that was written out and that the source does not give (any value but ARMU_OK, or ARMU_HOST_FETCH_FIRST where "Fetch" does not
   take it) stops the run by name as for any page of the source; the layer does not check the bytes the source gives.
   fork. The child gets a block of its own: each page its parent has written out and has no frame for is read through the source and written
   to the child's block at the fork (a write that fails gives the child a frame with the page instead), and a page its parent has written
   out and has a frame for is the child's own frame. A child never reads its parent's block, so the parent may write over it afterwards. The
   cost of a fork follows the pages its parent has written out as well. The source must give those pages at once: ARMU_HOST_FETCH_FIRST for one
   of them stops the run by name at the fork.
   execve and exit. execve gives up the written pages of the old program; the process keeps its block. The exit of a process gives up its
   pages and its block.
   Snapshot. The written pages are in the store and not in the memory of the layer, so a snapshot of a run that has swap is its memory and the
   written blocks of the store as they were at that moment: the store goes on being written by the run, so an embedder that keeps the
   snapshot copies those blocks with it (the blocks of the source do not change), and each restore of it needs a copy of its own. A run that
   has a page source has no second compact snapshot, with or without swap.
   The function and its user pointer are state of the run, as those of the page source. */
typedef int32_t (*armu_swap_out_fn)(void *user, uint32_t block, uint32_t page, uint32_t count, const void *src);
/* Gives the run its place to write pages to. It may be called again, with the same store. ARMU_ERR_ARG for NULL and for a NULL function; ARMU_ERR_STATE for a
   run without a page source; ARMU_ERR_BUSY from a function of the host table or of the source. */
int32_t armu_linux_set_swap_out(armu_linux *p, armu_swap_out_fn swap_out, void *user);

#ifdef __cplusplus
}
#endif
#endif
