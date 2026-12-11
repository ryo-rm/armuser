/* armuser core: compiled code, for WebAssembly builds of the core with the feature jit or aot (crates/core/Cargo.toml).

   A core built with jit compiles the decoded pages an engine runs often into WebAssembly, once armu_jit_enable was called for that engine. A core
   built with aot alone has no compiler: it runs code that a run with jit handed to the program (armu_jit_record) and the program put into modules
   ahead of time (armu_aot_install). A core built without them has none of the functions below. The declarations are there whatever the library
   has, so a program that calls a function its library lacks fails to link with that function's name. A program that chooses at compile time tests
   ARMU_HAS_AOT (jit or aot) and ARMU_HAS_JIT (jit), which the library defines for the programs that link it through the INTERFACE_COMPILE_DEFINITIONS
   of its CMake target and the Cflags of its pkg-config file. The features are for WebAssembly targets. A core built with shared-memory atomics is built with
   cfg(armuser_shared_memory) too (crates/core/Cargo.toml), and then several workers may run cpus of one engine at once, each with compiled code of its own (Workers).
   Everything here belongs to one engine: two engines of one module instance have their own settings, installed modules and counters.

   What a guest observes. A guest that follows the architecture observes the same results and the same events at the same instructions with compiled
   code as without it. Compiled code runs only in runs without ARMU_RUN_EXACT, breakpoints, ARMU_RUN_BLOCK_EVENTS and ARMU_RUN_MEM_HOOK, which are
   interpreted, so a schedule that must repeat exactly is that of an exact run.
   What an embedder observes. armu_code_cache_bytes (mem.h) counts more: a page is decoded whole before it is compiled. Where a run with a budget stops
   is not promised beyond the bound of cpu.h: compiled code stops at its own places. After a store to code without the cache maintenance the
   architecture asks for, a cpu may run old instructions of the whole page of the store (mem.h already promises nothing about which words are decoded).
   The host memory of compiled code is the host's own and not counted by armu_code_cache_bytes; armu_jit_stats counts its emitted bytes.

   Slots. Compiled code runs from slots of the function table of the module instance (its exported table, __indirect_function_table), in a range
   of it that the program reserved and gave the core (armu_jit_slots). The core names the slots of that range alone, and keeps the one map of them
   for all engines of the instance in the module's memory. The program fills a slot when the core asks (armu_jit_load), before any cpu enters it,
   and empties it when the core says it is free (armu_jit_release); a slot is named again after that. Compiled code holds no slot number of its
   own: it finds the code of another page through the page.
   Workers. With shared memory every worker has a function table of its own, and compiled code runs in the worker that compiled or installed it. Each
   worker reserves the range of slots in its table, and the core asks each that runs a cpu for a number (armu_jit_worker); the first
   ARMUSER_JIT_WORKERS workers (a CMake option of the build, 8 by default) get compiled code, and any other runs interpreted until a number is
   free: a worker that ends gives its own back (armu_jit_worker_end), and armu_jit_forget_slots gives them all back. A slot is one worker's: the core
   names it to that worker alone, and when another thread frees it, the slot is free for the other workers at once and for the worker that has it once
   that worker releases it (armu_jit_release), at its next entry into compiled code, in a run of a cpu of any engine. The modules a module made ahead
   of time is instantiated from are each worker's too: the program installs them in every worker whose cpus should run them, with the same entries
   (armu_aot_install), which a worker after the first installs while cpus run, without forgetting compiled code, and a worker that ran a cpu of the
   engine before it installed them looks its pages up again. Modules emitted for such a core import a shared memory, and code made ahead of time for
   one has another armu_aot_build.layout than code for a core without; the layout holds ARMUSER_JIT_WORKERS too, so a bundle made with another
   ARMUSER_JIT_WORKERS is refused with ARMU_ERR_FORMAT.
   Forgetting. armu_jit_enable, armu_jit_disable, armu_aot_install, armu_aot_clear and armu_jit_after_restore return ARMU_ERR_BUSY while a cpu of the
   engine runs (a host function below is called from a run, so a call from there is refused). Each that forgets holds every cpu of the engine for the
   length of the call, as armu_cpu_clear_exclusive holds one: an armu_cpu_run of a cpu of the engine that another thread starts meanwhile returns
   ARMU_ERR_BUSY, and armu_cpu_clear_exclusive, armu_sysreg_read, armu_sysreg_write and armu_event_text wait until the call is done. A program that
   gets ARMU_ERR_BUSY tries again after the runs end, not in a tight loop: each try takes the engine's lock, which runs of its cpus take too. Each
   forgets every page's compiled code, telling
   the program of the slots that go (armu_jit_after_restore does not: they were the old instance's), and each cpu starts its next run without
   any page compiled code continued in. A snapshot of the module's memory holds no slot the restored instance has, and the range it holds is the
   writer's: armu_jit_after_restore, called for every engine before any of its cpus runs, makes the engine find or compile its code again and
   forgets that range, and the program then gives the range of the restored instance (armu_jit_slots).
   Relaxed SIMD. A core built with the feature wasm-relaxed-simd (crates/core/Cargo.toml), which no released library has, computes the single-precision
   vector FMLA and FMLS (by vector and by element, 2S and 4S) in compiled code with WebAssembly's f32x4.relaxed_madd and f32x4.relaxed_nmadd. WebAssembly
   lets an engine round those once or twice, depending on the engine and the CPU, and promises only that one run of a program gets the same results
   throughout; the architecture rounds once. So the module instance first runs a check: both instructions in the running engine, on operands where the
   two roundings differ. Compiled code uses them only after the check found one rounding, and otherwise has the forms of a core built with wasm-float alone;
   no call fails for it. The check runs once for the instance, at the first armu_aot_header or the first page compiled with such a form, and again after
   armu_jit_after_restore or armu_jit_forget_slots, which forget its outcome. armu_aot_header reports the outcome (ARMU_AOT_RELAXED_MADD). The module
   itself then holds relaxed SIMD instructions: an engine without relaxed SIMD refuses to compile it.
   Versions. As cpu.h says: a release may add and removes or changes nothing. */
#ifndef ARMUSER_JIT_H
#define ARMUSER_JIT_H
#include "armuser/cpu.h"

#ifdef __cplusplus
extern "C" {
#endif

/* The layouts below are checked as cpu.h checks its own, which undefines its macro at its end. */
#if defined(__cplusplus) && __cplusplus >= 201103L
#define ARMU_STATIC_ASSERT(c, m) static_assert(c, m)
#elif !defined(__cplusplus) && defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
#define ARMU_STATIC_ASSERT(c, m) _Static_assert(c, m)
#else
#define ARMU_STATIC_ASSERT(c, m) struct armu_engine
#endif

/* armu_jit_slots: the slots [first, first + count) of the function table are the core's, for every engine of the module instance. The program
   reserves them before it gives them, empty (null) and out of the way of its own entries: an Emscripten program grows the table by count, so that
   a later addFunction takes an index past them. Call it once for the instance, before the first armu_jit_enable or armu_aot_install, which refuse
   with ARMU_ERR_STATE until then; again only after armu_jit_after_restore (Forgetting, above). The core names slots of the range alone; when none is
   free, a page stays interpreted (armu_jit_counters.pages_no_slot). Workers that share the module's memory share the range, so the program of each
   reserves the same one in its own table. ARMU_ERR_ARG for count 0 or above 16777216, first 0, or a range that holds the index 4294967295 (first + count above 4294967295, or equal to it: that index means no slot);
   ARMU_ERR_BUSY when the instance has its range; ARMU_ERR_NOMEM when the allocator refuses the map of the range (count / 8 bytes). */
int32_t armu_jit_slots(uint32_t first, uint32_t count);
/* armu_jit_forget_slots: the instance forgets its range, so that armu_jit_slots takes the next. Call it in a restored instance before any cpu runs, whether or not an
   engine is left to call armu_jit_after_restore for: the memory of a snapshot holds the range of the writer, which no engine of the restored instance may name.
   armu_linux_after_restore does it for the Linux layer. */
void armu_jit_forget_slots(void);

/* The settings of compiled code for an engine: a structure the caller fills, which begins with its size and grows only at its end, read as armu_config is
   (cpu.h; ARMU_ERR_SIZE). threshold: the entries of the run loop into a decoded page, at block boundaries, before the page is compiled; 0 compiles it at
   the first. The entries of all the engine's cpus add up, except with shared memory (Workers, above), where each cpu counts its own, with room for
   1024 pages. A cpu's count of a page starts from a count the page shares among all cpus: the entries of the cpus that found the page's room taken,
   and, once a worker compiled the page, the misses of that worker's code in it (armu_jit_counters.misses) and 65536 for each time it compiled the
   page again; so a cpu on another worker may compile such a page at its first entry. A page whose room is taken is counted in the shared count
   until that count passes the count of the page that has the room. max_code_bytes: the emitted bytes of the engine's live compiled pages (armu_jit_counters.code_bytes) past which no further page is compiled; a
   page refused so stays interpreted until it is decoded again. 0 is no limit. No page is evicted for the limit. */
typedef struct {
  uint32_t size;            /* sizeof(armu_jit_config) as the caller compiled it: the first member in every version */
  uint32_t threshold;       /* entries before a page is compiled; 0 = at the first */
  uint64_t max_code_bytes;  /* the limit of the emitted bytes of live compiled pages; 0 = none */
} armu_jit_config;
#ifdef __cplusplus
#define ARMU_JIT_CONFIG_INIT { sizeof(armu_jit_config), 0, 0 }
#else
#define ARMU_JIT_CONFIG_INIT { .size = sizeof(armu_jit_config) }
#endif
ARMU_STATIC_ASSERT(sizeof(armu_jit_config) == 16, "armu_jit_config layout");

/* armu_jit_enable: from now on the engine compiles its decoded pages with the settings of cfg; a later call replaces them. armu_jit_disable: it compiles
   no more pages (installed modules still run). Both forget the compiled code of every page (Forgetting, above). ARMU_ERR_ARG for a NULL engine or cfg,
   ARMU_ERR_STATE before armu_jit_slots, ARMU_ERR_NOMEM when the allocator refuses what the engine keeps for compiled code (256 KiB, once). */
int32_t armu_jit_enable(armu_engine *e, const armu_jit_config *cfg);
int32_t armu_jit_disable(armu_engine *e);
/* on = 1: the program gets each page the engine compiles from now on, with its key (armu_jit_recorded); 0: no more. Any other value is ARMU_ERR_ARG. */
int32_t armu_jit_record(armu_engine *e, uint32_t on);

/* What the key of a page's code holds besides the page's words and whether the engine has a frame region (which a run maps and unmaps, so the key
   alone holds it): the build and the settings of the engine that code made ahead of time must have been made for. A program that puts recorded code
   into modules writes it beside the code and refuses a module whose header differs from the engine's, by the member that differs, rather than
   install code whose keys could never match, comparing ARMU_AOT_RELAXED_MADD as its comment below says. */
typedef struct {
  uint32_t pointer_width;  /* 4 for wasm32, 8 for memory64 */
  uint32_t wasm_float;     /* 1 when the core was built with the feature wasm-float, whose code uses WebAssembly's floating-point instructions */
  uint64_t version;        /* the version of the code the compiler generates, which changes whenever the code for any word changes */
  uint64_t features;       /* the instruction features the engine leaves out (armu_config), which change how words decode, and ARMU_AOT_RELAXED_MADD */
  uint64_t layout;         /* a hash of the layouts of the core's structures that compiled code addresses */
} armu_aot_build;
ARMU_STATIC_ASSERT(sizeof(armu_aot_build) == 32, "armu_aot_build layout");
/* The bit of armu_aot_build.features, not a feature, that says the code of the engine computes FMLA and FMLS with relaxed SIMD (Relaxed SIMD, above): set
   when the core has the feature wasm-relaxed-simd and the check of the instance passed. The key of a page leaves it out. A module whose header has it is
   refused, by the member features, by an engine whose header does not; a module whose header does not have it fits an engine whose header has it, as
   long as the rest of features is the same. */
#define ARMU_AOT_RELAXED_MADD 0x8000000000000000ull
/* armu_aot_header: the header of the engine, an armu_aot_build, into out. ARMU_ERR_ARG for NULL. Any thread, at any time. (The type has a name of its
   own because C has one namespace for types and functions.) */
int32_t armu_aot_header(const armu_engine *e, armu_aot_build *out);

/* An entry of the index of modules made ahead of time: the key of a page's code (armu_jit_recorded), the number the program gives the module that
   holds the code, and the place of the code's function in the module's element segment. The program keeps the words the code was recorded
   for (armu_aot_compare): the core keeps the entry alone, so a page installed and never run costs the engine's memory 24 bytes. */
typedef struct {
  uint64_t key0;
  uint64_t key1;
  uint32_t module;    /* below n of armu_aot_install */
  uint32_t function;  /* below n of armu_aot_install; a module has the highest function of its entries + 1 functions */
} armu_aot_entry;
ARMU_STATIC_ASSERT(sizeof(armu_aot_entry) == 24, "armu_aot_entry layout");

/* armu_aot_install: the engine runs installed code from now on, for a decoded page whose key is one of the n entries and whose words are those
   recorded for it (armu_aot_compare). The entries are in increasing order of (key0, key1, module) (ARMU_ERR_ARG otherwise, and for a module or
   function not below n): a key may be in more than one module, and a page with it runs the code of the lowest. The program enters every page of
   every module, those of a key that a lower module has included, so that the slots of a module, its highest function + 1, are those its element
   segment fills. ARMU_ERR_STATE before armu_jit_slots. It replaces the modules installed before. The core
   copies the entries (ARMU_ERR_NOMEM). A module gets its instance when a cpu first enters a page of it (armu_jit_load), which lasts until armu_aot_clear,
   the next armu_aot_install or armu_engine_free. armu_aot_install with n = 0 is armu_aot_clear: the engine runs no installed code. Both forget the
   compiled code of every page (Forgetting, above). entries may be NULL when n is 0. */
int32_t armu_aot_install(armu_engine *e, const armu_aot_entry *entries, uint32_t n);
int32_t armu_aot_clear(armu_engine *e);
/* After the memory of the module was written back into a new instance (a snapshot): the engine forgets every page's compiled code and every
   instance of its installed modules, without armu_jit_release, and keeps its settings and its index; the instance forgets the range of slots of
   the writer. A core with wasm-relaxed-simd asks its check again here, and where it fails, it drops the index as armu_aot_clear does: the program installs
   its bundles again, and until this call armu_aot_header is the writer's. Call it for every engine before any cpu runs, then armu_jit_slots. */
int32_t armu_jit_after_restore(armu_engine *e);

/* The counters of an engine's compiled code. A structure the library fills: set size to sizeof(armu_jit_counters) as the caller compiled it; the library
   writes the members that size holds and zeroes the rest of it, and a later version adds members in reserved and at the end. A size below 8, above
   65536 or not a multiple of 8 is ARMU_ERR_SIZE. Each counts from the creation of the engine but live_pages and code_bytes, which hold now. With
   shared memory code_bytes also counts the bytes of a page a worker is loading (armu_jit_load), so that max_code_bytes holds for workers that
   compile at once. */
typedef struct {
  uint32_t size;               /* set by the caller */
  uint32_t reserved0;
  uint64_t pages_compiled;     /* pages compiled, a page compiled again with more entries counted again */
  uint64_t pages_refused;      /* pages the compiler could not compile or the program refused (armu_jit_load), installed modules included */
  uint64_t pages_over_budget;  /* pages not compiled for max_code_bytes */
  uint64_t pages_released;     /* compiled pages whose slot went (armu_jit_release, or forgotten after a restore) */
  uint64_t live_pages;         /* compiled pages that hold a slot now */
  uint64_t code_bytes;         /* the emitted bytes of those */
  uint64_t entries;            /* entries of the run loop into compiled code */
  uint64_t insns;              /* instructions completed in compiled code */
  uint64_t links;              /* transfers from one page's compiled code to another's without the run loop */
  uint64_t misses;             /* entries at a word the code has no entry for, which the interpreter then runs */
  uint64_t aot_lookups;        /* decoded pages looked up among the installed modules */
  uint64_t aot_matches;        /* those whose key was installed and whose words were the recorded ones */
  uint64_t aot_loads;          /* instances of installed modules the program made */
  uint64_t aot_mismatches;     /* decoded pages whose key was installed and whose words were not the recorded ones, which run without that code */
  uint64_t pages_no_slot;      /* pages that stayed interpreted because no slot of the range (armu_jit_slots) was free, installed modules included */
  uint64_t reserved[6];
} armu_jit_counters;
ARMU_STATIC_ASSERT(sizeof(armu_jit_counters) == 176, "armu_jit_counters layout");
int32_t armu_jit_stats(const armu_engine *e, armu_jit_counters *out);   /* ARMU_ERR_ARG for NULL; any thread, the numbers of some moment of the call */

/* What compiled code calls for an instruction it leaves to the interpreter. The program imports it into every instance it makes for armu_jit_load
   as env.step, and never calls it. */
uint32_t armu_jit_step(void *state, void *ctx, uint32_t word, uint64_t pc);

/* The host functions. A core with the feature calls these, and the program defines them: the core declares them and has no definition (the
   standalone module imports them from env). e is the engine they act for. Every module the core hands over or the program installs imports
   env.mem (the module's memory), env.tab (its function table) and env.step (armu_jit_step); an installed module also imports env.tbase, the first
   of its slots, where its element segment puts its functions.
   armu_jit_load: fill the count slots from slot. With code, a module of size bytes that the core made for one page, readable during the call: the
   program compiles and instantiates it and puts its export "f" into the slot (count is 1). With code NULL: the program instantiates its installed
   module number `module` with env.tbase = slot (count is the functions of the module), and refuses a module whose element segments write
   outside the count slots, before it writes them. ARMU_OK when the slots are filled; any other value refuses,
   and the page runs without that code. It is called from a run of a cpu of e, with no lock held. */
int32_t armu_jit_load(armu_engine *e, uint32_t slot, uint32_t count, const uint8_t *code, size_t size, uint32_t module);
/* armu_jit_release: no cpu of e can enter the count slots from slot any more: the program empties them and drops their instance. The core calls it
   when the decoded page of the code is freed or compiled code is forgotten, and for every slot of e at armu_engine_free; it may hold the engine's
   lock, so the function must call nothing of the core. A count of 1 is a page's code, a larger one an installed module's instance. */
void armu_jit_release(armu_engine *e, uint32_t slot, uint32_t count);
/* armu_aot_compare: ARMU_OK when the 1024 words of a decoded page, at words, are those the program recorded for the function `function` of its
   installed module `module` (armu_jit_recorded); any other value says they are not, and the page runs without that code. The core asks once for
   each decoded page whose key it finds among the entries, before it enters the code or has the module instantiated. It is called from a run of a
   cpu of e, with no lock held. With shared memory, ARMU_ERR_STATE says that the calling worker has not installed the modules: the page is not
   counted in aot_mismatches, and the worker looks it up again once it installs them. */
int32_t armu_aot_compare(armu_engine *e, uint32_t module, uint32_t function, const uint32_t *words);
/* armu_jit_worker, in a core built with shared memory alone: the number of the calling worker, below workers (ARMUSER_JIT_WORKERS of the core's
   build), after the worker's function table has the slots [first, first + count) of armu_jit_slots, empty (the program reserves them in a worker as
   in the first). numbers holds a pair of words for each number below workers, both 0 while the number is free: a worker claims one by an atomic
   compare-exchange of its first word from 0 to a token of its own, not 0 and unlikely to be any other worker's (64 random bits in all), and writes
   the rest of the token to the second. It returns that number while the two words hold its token; armu_jit_forget_slots zeroes them all, and
   armu_jit_worker_end those of the caller, and the worker then empties the slots of the range in its table and claims again. take 0: a worker without
   a number claims none. 4294967295 for no number: take 0, no number free, or a range the worker cannot reserve, and it runs no compiled code. It is
   called from a run, or where armu_jit_release may be, and must call nothing of the core. */
uint32_t armu_jit_worker(uint32_t first, uint32_t count, uint32_t *numbers, uint32_t workers, uint32_t take);
/* armu_jit_worker_end, in a core built with shared memory alone: the calling worker gives its number back, so that a worker that starts later can
   take it. The program calls it on a worker before the worker ends, when no cpu runs on it and none will; nothing when the worker has no number.
   Every engine forgets the worker's compiled code first, under its lock and while the worker still has the number, as its cpus may run on other
   workers: each decoded page its slot and its look of the installed modules, and each installed module its instance in the worker, which the
   worker releases (armu_jit_release) in its own table. Only then is the pair of words of the number zeroed (armu_jit_worker), if it still holds
   the worker's token. armu_jit_forget_slots beside the call may give the number to another worker, which keeps it, and the code it compiles from
   then on. A worker that runs a cpu after the call finds that its number went, empties the slots of the range in its table and claims again, as
   after armu_jit_forget_slots. */
void armu_jit_worker_end(void);
/* armu_jit_engine_serial, in a core built with shared memory alone: a number of e, not 0, that no other engine of the instance had. A worker keeps
   what it installed for an engine (armu_aot_compare, armu_jit_load) with this number: an engine freed on another worker may leave it there, and an
   engine made later at the same address has another number. 0 for a NULL e. */
uint64_t armu_jit_engine_serial(const armu_engine *e);
/* armu_jit_recorded: while e records (armu_jit_record), the module of each page it compiles, of size bytes and readable during the call (the one
   armu_jit_load just got), the guest address base of the page, the key (key0, key1) of the page's words, of the engine's header (armu_aot_header)
   and of its frame region, under which armu_aot_install finds the code for a page with the same words in another run, and the page's 1024 words,
   readable during the call, which armu_aot_compare compares then. The code works at any base. A page with a word in the hostcall region has no key
   and is not recorded, nor is one with a word decoded before a store changed it (mem.h: such a store drops no decoded code), whose code is not
   that of the words it holds. Called from a run of a cpu of e, with no lock held. */
void armu_jit_recorded(armu_engine *e, uint64_t key0, uint64_t key1, uint64_t base, const uint8_t *code, size_t size, const uint32_t *words);

#if defined(__EMSCRIPTEN__)
/* An Emscripten program that links the core of an install tree built with ARMUSER_JIT or ARMUSER_AOT takes the host functions above from the JavaScript
   library of that tree, lib/armuser_jit.js, over the program's own memory and function table; the README, "The core alone", gives the link line.
   The library reserves the slots of compiled code before main: it grows the table by Module.armuserJitSlots entries (default 16384) and gives
   them to the core (armu_jit_slots). A program that reserves a range itself sets Module.armuserJitSlots to 0 and calls armu_jit_slots with its own range. A program
   that restores a snapshot of its memory calls armu_jit_after_restore for every engine and then armu_jit_slots_again(), which has the core forget the range of the
   writer and gives it the one the library reserved in this instance; ARMU_ERR_STATE when the library reserved none. The library also adds two members to the Module object: Module.armuserAot, an array of bundle modules that packAot of @armuser/core made, each a compiled
   WebAssembly.Module, set before or after the program starts; and Module.armuserAotRecord, a function called with each page an engine records
   (armu_jit_recorded), as the object { key, base, code, words, header } that packAot takes; an exception it throws is written to stderr, and the
   run goes on. Everything else the program calls in C.
   armu_aot_install_modules, defined by that library: armu_aot_install for e with the entries of the modules of Module.armuserAot, read against the
   header of e, a key in two modules entered for each; when armu_aot_install accepts them (it returns its result), those modules become the ones
   armu_jit_load and armu_aot_compare use for e, and with an empty Module.armuserAot (armu_aot_clear) none. ARMU_ERR_ARG for a NULL e or a
   Module.armuserAot that is not an array of modules; ARMU_ERR_FORMAT for a module that is not a bundle or was made for another build, which it names
   on stderr with the member of the header that differs; ARMU_ERR_NOMEM when malloc refuses room for the entries. armu_aot_entries, also the
   library's, reads the same entries, writes the first cap of them to out and returns how many there are (ARMU_ERR_ARG too for a NULL out with cap
   above 0), and installs nothing, changes nothing. The library keeps the modules installed for an address, and the words they were recorded for,
   until armu_aot_install_modules installs others for it or clears it (with an empty Module.armuserAot): call that before armu_engine_free, as the
   address may be an engine's again. With shared memory, another worker drops what it kept for a freed engine when it meets a new engine at that
   address (armu_jit_engine_serial). A program of this library installs only through armu_aot_install_modules, not armu_aot_install. The library's armu_jit_load refuses
   a slot past the end of the table or not empty, so that compiled code never takes the place of the program's own entries. */
int32_t armu_aot_install_modules(armu_engine *e);
int32_t armu_aot_entries(armu_engine *e, armu_aot_entry *out, uint32_t cap);
int32_t armu_jit_slots_again(void);
#endif
#undef ARMU_STATIC_ASSERT

#ifdef __cplusplus
}
#endif
#endif
