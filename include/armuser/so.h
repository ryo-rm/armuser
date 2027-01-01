/* armuser so: a dynamic loader for AArch64 shared objects, for an embedder that runs their code on the core and supplies what they import.

   It needs no guest operating system and no guest C library: it reads no file, knows no path and makes no system call. The embedder hands it the
   bytes of each ET_DYN file and an address, and gets back guest memory that holds the object, linked against the objects of the set that its scope
   searches (see Symbols) and against the addresses the embedder gives for the symbols none of those defines. Running guest code (resolvers of indirect
   functions, initialisers) is the embedder's, with armu_cpu_run. It follows the System V gABI and the ELF for the Arm 64-bit Architecture ABI with
   its TLS descriptor supplement.

   The order of calls for the objects that start together:
     armu_so_new
     for each object, a dependency after the object that needs it (armu_so_needed names them):
       armu_so_measure, armu_so_propose (or an address of the embedder's choice), map the memory, armu_so_add (or armu_so_add_scope)
     (a dependency that the set holds in another scope is not added again: armu_so_scope_see)
     armu_so_relocate
     for each i below armu_so_ifunc_count: run the resolver armu_so_ifunc gives, then armu_so_ifunc_apply with what it returned
     armu_so_tls_layout, and for each guest thread: a block of that size, armu_so_tls_init, TPIDR_EL0 = the block
     armu_so_init_list, and run each function
   An object added later is linked by the next armu_so_relocate, against the objects its scope searches; the objects linked before keep the addresses they
   got. If it has thread-local storage (armu_so_config.tls_block), call armu_so_tls_init_object for each thread that exists, after the relocation and
   the indirect functions and before the initialisers. The calls on the set, and the making of a thread's block, are one at a time (see Threads).

   Memory. The loader writes guest memory only through armu_mem_write, and only inside [addr, addr + size) of the object it loads or relocates: it
   maps and protects nothing. The embedder maps that range before armu_so_add (a direct region or a page map, readable and writable for the loader
   whatever the protection) and may protect each PT_LOAD segment as its flags say after the relocation (armu_so_phdr). The loader's own tables come
   from the calloc and free the core uses: per object a copy of its dynamic tables (program headers, dynamic section, symbols, strings, hash tables,
   relocations; never more than the file), and for the set a slot per object, the names of the unresolved symbols, the list of resolvers to run
   and what the scopes were told to see.

   Symbols. Every object is in a scope, a number: ARMU_SO_GLOBAL, which armu_so_add gives, or one the embedder passes to armu_so_add_scope. A
   reference is looked up by name in the objects of the global scope, in the order they were added, and then, if the referencing object is in
   another scope, in the objects that scope searches: its own and those armu_so_scope_see told it to see, in the order each entered that list, an
   object of its own when it was added. No other object is searched: two scopes may define the same names, and each binds to its own. Adding or
   seeing the dependencies of each object in the order of its armu_so_needed names, object after object, gives the breadth-first order of the
   gABI. The first definition found is taken, weak or not. An object linked with DT_SYMBOLIC is searched first for its
   own references, and a protected or local symbol is its object's own. STB_GNU_UNIQUE binds as STB_GLOBAL does: each scope has its own.
   A library that is loaded apart from others and the dependencies loaded for it are given one number. A dependency that the set already holds in
   another scope is not loaded again: armu_so_scope_see puts it in the list of the new scope too. It stays one object, with one instance of its
   variables, and its own references search the scope it was added to. The thread-local layout, the unresolved range and the resolver are the
   set's, shared by all scopes.
   Symbol versions are not matched: a reference takes a definition whatever version either names, and where one object defines a name more than
   once it takes the default version. Both hash tables are read, DT_GNU_HASH before DT_HASH.
   A symbol that no object searched for the reference defines, whether or not an object of another scope does, goes to the resolver of the
   configuration, which answers with a guest address, typically one inside the host-call region of the engine (armu_engine_set_hostcall_region), one
   address per imported function, so that a call of it returns ARMU_EV_HOSTCALL. When the resolver declines, a weak reference is 0, and any other gets
   an address of its own in the unresolved range of the configuration, 4 bytes apart in the order the names were first met: put that range in the
   host-call region too, and armu_so_unresolved names the symbol a guest called or read. (A reference with an addend, a pointer into an imported
   object, lies that far past the symbol's address, so only the object itself is named.)

   Relocations. R_AARCH64_RELATIVE, GLOB_DAT, JUMP_SLOT (bound at once: there is no lazy binding), ABS64, TLS_TPREL64, TLS_DTPMOD64 (1028) and
   TLS_DTPREL64 (1029; the numbers the GNU and LLVM tools give the two), TLSDESC and IRELATIVE, in DT_RELA, DT_REL, DT_JMPREL, DT_RELR (also under its
   earlier Android tags) and Android's packed tables (DT_ANDROID_REL, DT_ANDROID_RELA: the "APS2" encoding). The word a relocation changes must lie in a writable PT_LOAD segment of its
   own object. R_AARCH64_COPY, which only an executable has, text relocations and every other type fail the call by name.

   Thread-local storage, variant 1 of the AArch64 ABI. The thread pointer points at a 16-byte control block the loader leaves zero, and the block of
   each object with a PT_TLS segment follows; with tls_block = 0 in the order the objects were added, each at the lowest offset its alignment allows.
   A platform that keeps words of its own above the thread pointer names how far they reach in armu_so_config.tls_reserved; no object's block
   starts below that. An object gets its offset when it is added, so every thread-local relocation is resolved statically: TLS_TPREL64 holds the offset from the thread pointer, and a
   TLSDESC descriptor holds the address of the resolver of the configuration and that offset, which the resolver returns (armu_so_tlsdesc_stub writes
   one). Every relocation is resolved that way, TLS_TPREL64 included, whenever the object is added: there is no block that is allocated on access.
   So a block has to have room for an object before the thread that owns it is made:
     - tls_block = 0: armu_so_tls_layout reports what the objects added so far need and closes the layout: an object with a PT_TLS segment added
       after it is refused by name, since the blocks of the threads that run could not hold it.
     - tls_block nonzero: the embedder gives every thread a block of that size, aligned to tls_block_align. An object with a PT_TLS segment may be
       added at any time. It gets the lowest offset its alignment allows where its block overlaps that of no object of the set; one that does not
       fit, or whose alignment is above tls_block_align, fails armu_so_add by name (ARMU_ERR_STATE) and leaves the set as it was. The room of a
       removed object is used again and holds what that object left until armu_so_tls_init_object, for every thread, gives the variables of the added
       object their initial values, those that start at zero included: call it after the relocation and the indirect functions, whose resolvers find
       the room as it was left, and before any other code of the added object runs.
   For the general-dynamic code of a compiler without descriptors, TLS_DTPMOD64 holds the module number of the object
   (1 for the first object with a PT_TLS segment, in the order added) and TLS_DTPREL64 the offset in its block; the embedder's __tls_get_addr adds
   the thread pointer and tls_offset of armu_so_object.

   Errors. The int32_t functions return ARMU_OK, ARMU_SO_NONE where the description says so, or a negative ARMU_ERR_* code of cpu.h: ARMU_ERR_ARG for a
   bad argument, ARMU_ERR_FORMAT for a file the loader does not accept, ARMU_ERR_STATE for a call that is valid but not allowed now (an object added
   with thread-local storage that the closed layout or the thread-local block cannot take, a relocation after one that failed), ARMU_ERR_SIZE for a configuration (see armu_so_config),
   ARMU_ERR_UNMAPPED for guest memory that is not mapped, ARMU_ERR_NOMEM. armu_so_message names the reason of the last failure of a set; it is text for
   people, and the code is the contract. A file is untrusted: a malformed one fails by name, and the loader's work is bounded by the size of the
   file and of the range the object occupies. After a failed armu_so_add the range may hold part of the object, and the set does not hold it. An
   object whose relocation failed stays in the set half-linked: remove it.
   Threads. One set is used by one thread at a time.
   Strings. The names the set returns (armu_so_message_symbol, armu_so_needed, armu_so_name, armu_so_soname, armu_so_addr, armu_so_unresolved) are NUL-terminated and owned by
   the set: the caller copies one that it keeps beyond the lifetime each declaration states.
   Versions. armu_so_config is read by its size and grows only at its end. The other structures here are the records of one item and keep their layout. */
#ifndef ARMUSER_SO_H
#define ARMUSER_SO_H
#include <stddef.h>
#include <stdint.h>
#include "armuser/cpu.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct armu_so_set armu_so_set;  /* a set of objects; which symbols each sees is its scope's (see Symbols) */

enum { ARMU_SO_NONE = 1 };      /* nothing there: no such symbol, no object at the address, the end of a list */
enum { ARMU_SO_GLOBAL = 0 };    /* the scope whose definitions every object of the set sees */
#define ARMU_SO_ANY UINT32_MAX  /* armu_so_sym: the objects of the global scope; armu_so_fini_list: every object */

/* Called for a symbol that no object searched for the reference defines (see Symbols).
   For a four-argument resolver, insert uint32_t referrer between user and name and recompile, even if the callback ignores it.
   referrer is the index armu_so_add or armu_so_add_scope returned for the object that makes the reference.
   name is NUL-terminated and valid during the call. info is the st_info byte of the reference (binding << 4 | type, where type 2 is a function,
   1 an object and 0 unknown). Return 1 with *addr set, or 0 to decline. It is
   called once per reference, so the same name may come again. It must not call an armu_so_* function on the set being relocated. On WebAssembly it
   must be a C function linked into the module. */
typedef int32_t (*armu_so_resolve_fn)(void *user, uint32_t referrer, const char *name, uint32_t info, uint64_t *addr);

/* What armu_so_new reads. Start from ARMU_SO_CONFIG_INIT, which sets size, and set what the program needs; every member left alone is 0.
   size is sizeof(armu_so_config) as the caller compiled it. A size below the whole structure must end where a member ends, and leaves the members it does not reach at 0; a larger one,
   from a later header, is read as far as this library knows and every byte beyond must be 0, else armu_so_new returns ARMU_ERR_SIZE, as it does for a size that ends inside a member or a
   size below 4 or above 65536. A later release adds members at the end only. */
typedef struct {
  uint32_t size;
  uint32_t max_objects;        /* how many objects the set holds at a time; 0 = 64 */
  armu_so_resolve_fn resolve;  /* NULL declines everything */
  void *user;
  uint64_t unresolved_lo;      /* the range that gives each declined symbol an address, a multiple of 4; */
  uint64_t unresolved_size;    /* 0 = none: a declined symbol that is not weak then fails armu_so_relocate, and the message names it */
  uint64_t tlsdesc;            /* guest address of the resolver every TLS descriptor names; 0 = none: an object with R_AARCH64_TLSDESC fails by name */
  uint64_t tls_reserved;       /* the bytes at the thread pointer that are the platform's: the first object's thread-local block starts at or above
                                  it. 0 = 16, the control block of the ABI; below 16 or above 65536, armu_so_new returns ARMU_ERR_ARG */
  uint64_t tls_block;          /* the size of the thread-local block of every thread, the same for the life of the set. Nonzero: an object with a
                                  PT_TLS segment may be added at any time while its block fits beside those of the objects in the set, and armu_so_tls_layout reports this size and closes
                                  nothing. 0: armu_so_tls_layout reports the size of the objects added and closes the layout. A nonzero size below
                                  the reserved bytes: ARMU_ERR_ARG */
  uint64_t tls_block_align;    /* read with a nonzero tls_block: the alignment the embedder gives every block, a power of two from 16 to 65536,
                                  else ARMU_ERR_ARG; 0 = 16 */
} armu_so_config;
#ifdef __cplusplus
/* C++ has no designated members before C++20, and the braces `{ sizeof(armu_so_config) }` draw -Wmissing-field-initializers. */
static inline armu_so_config armu_so_config_init_(void) { armu_so_config c = {}; c.size = sizeof c; return c; }
#define ARMU_SO_CONFIG_INIT armu_so_config_init_()
#else
#define ARMU_SO_CONFIG_INIT { .size = sizeof(armu_so_config) }
#endif

/* *out is NULL after a failure: no handle is made, and the code is the whole message. */
int32_t armu_so_new(const armu_so_config *cfg, armu_so_set **out);
void armu_so_free(armu_so_set *s);   /* frees the loader's tables; guest memory is the embedder's */
const char *armu_so_message(const armu_so_set *s);  /* the reason of the last failed call on the set, else ""; valid until the next call on the set or its free */
/* If armu_so_relocate failed on an undefined symbol, ARMU_OK with the index of the referencing object in *referrer and the full name of the
   first such symbol in *name, valid until the next call on the set or its free. ARMU_SO_NONE after another failure, a successful relocation
   or removal of that object, or if there has been no failure. ARMU_ERR_ARG for a NULL argument. */
int32_t armu_so_message_symbol(const armu_so_set *s, uint32_t *referrer, const char **name);

/* The size of the range the n bytes at file occupy when loaded, a multiple of 4096, and the alignment its address needs: the largest p_align, at least 4096. */
int32_t armu_so_measure(armu_so_set *s, const void *file, size_t n, uint64_t *size, uint64_t *align);
/* The lowest address inside [lo, hi) that is a multiple of align and where size bytes overlap no object of the set. ARMU_SO_NONE if there is none. */
int32_t armu_so_propose(armu_so_set *s, uint64_t size, uint64_t align, uint64_t lo, uint64_t hi, uint64_t *addr);
/* Load the file at addr (a multiple of the alignment armu_so_measure reports), in a range that overlaps no object of the set: the range is zeroed
   and the bytes of each PT_LOAD segment are copied. file is not used after the call. name is what the embedder calls the object (at most 255
   bytes are kept); armu_so_find compares it. *object receives the index of the object, which it keeps until it is removed; a later object may
   reuse the index of a removed one. */
int32_t armu_so_add(armu_so_set *s, armu_engine *e, const void *file, size_t n, const char *name, uint64_t addr, uint32_t *object);
/* armu_so_add into a scope (see Symbols): armu_so_add is this call with ARMU_SO_GLOBAL. Any other number is a scope of the embedder's choosing,
   kept by the object until it is removed. */
int32_t armu_so_add_scope(armu_so_set *s, armu_engine *e, const void *file, size_t n, const char *name, uint64_t addr, uint32_t scope,
                          uint32_t *object);
/* The object, which the set holds, is from now on also searched from the scope (see Symbols): a dependency that another scope loaded. It is not
   moved: its own references search the scope it was added to. References resolved before keep their addresses.
   ARMU_ERR_ARG for no such object; for scope ARMU_SO_GLOBAL, which sees only its own objects; for an object the scope already searches: one of
   the global scope, one added to the scope or seen by it; and for a scope that holds no object: add the object that needs the dependency first. */
int32_t armu_so_scope_see(armu_so_set *s, uint32_t scope, uint32_t object);
uint32_t armu_so_count(const armu_so_set *s);  /* one more than the highest index in use */
/* The index of the first object whose name or DT_SONAME is name, in whatever scope, or ARMU_SO_NONE. */
int32_t armu_so_find(const armu_so_set *s, const char *name, uint32_t *object);
/* The i-th DT_NEEDED name of an object; NULL from the count on and for an object that is not in the set. The three strings are valid until the
   object is removed or the set is freed. */
const char *armu_so_needed(const armu_so_set *s, uint32_t object, uint32_t i);
const char *armu_so_name(const armu_so_set *s, uint32_t object);    /* the name given to armu_so_add (at most 255 bytes of it); NULL for an object that is not in the set */
const char *armu_so_soname(const armu_so_set *s, uint32_t object); /* DT_SONAME; NULL if the object has none or is not in the set */

/* Relocate every object added since the last call. Indirect functions are left for the two calls below. */
int32_t armu_so_relocate(armu_so_set *s, armu_engine *e);
/* The indirect functions the last armu_so_relocate left: one entry per relocation that needs the result of a resolver (R_AARCH64_IRELATIVE, and
   a reference to a symbol of type STT_GNU_IFUNC), so one resolver may come more than once. Run the resolver as a guest function (its arguments
   are a convention between the object and its platform; the loader knows none) and pass what it returned in x0 to armu_so_ifunc_apply, which writes
   the relocation. Run them before any initialiser. Entries applied are dropped by the next armu_so_relocate.
   armu_so_ifunc returns ARMU_ERR_ARG for an i that is not below armu_so_ifunc_count. */
size_t armu_so_ifunc_count(const armu_so_set *s);
int32_t armu_so_ifunc(const armu_so_set *s, size_t i, uint64_t *resolver);
int32_t armu_so_ifunc_apply(armu_so_set *s, armu_engine *e, size_t i, uint64_t value);

/* The size and alignment of the block of one thread, control block included. With armu_so_config.tls_block these are tls_block and
   tls_block_align, and the call closes nothing; else they are those of the objects added so far, and it closes the layout (see above). */
int32_t armu_so_tls_layout(armu_so_set *s, uint64_t *size, uint64_t *align);
/* Fill the block of a thread at guest address block, a multiple of the alignment: zeros, then the initial image of each object, read from the
   relocated guest memory. It writes from block to the end of the highest block of an object in the set (with tls_block = 0, to the end of the
   layout), the platform's reserved bytes included, so the embedder writes its own words afterwards, and then sets TPIDR_EL0 = block for that
   thread. Call it after armu_so_relocate and the indirect functions. */
int32_t armu_so_tls_init(armu_so_set *s, armu_engine *e, uint64_t block);
/* Fill the block of one object for one thread at guest address at: its initial image, read from the relocated guest memory, then zeros up to
   p_memsz (armu_so_info.tls_size). at is congruent to p_vaddr modulo p_align of PT_TLS; for a block in the layout it is the thread's block plus
   tls_offset. It is the call for the threads that existed when the object was added: after armu_so_relocate and the indirect functions, once for
   each of them, before an initialiser or any other code of the object runs. ARMU_SO_NONE for an object without PT_TLS; ARMU_ERR_ARG for no such
   object and an at that is not congruent or whose block wraps the address space; ARMU_ERR_UNMAPPED for guest memory that is not mapped. */
int32_t armu_so_tls_init_object(armu_so_set *s, armu_engine *e, uint32_t object, uint64_t at);
/* Write the two instructions of a TLS descriptor resolver at addr (8 bytes of executable guest memory): it returns the offset the descriptor holds
   and changes no register but x0, as the ABI requires. Put addr in armu_so_config.tlsdesc. An embedder may instead name an address of its host-call
   region there and do the same itself: x0 = the 8 bytes at x0 + 8. */
int32_t armu_so_tlsdesc_stub(armu_engine *e, uint64_t addr);

/* The initialisers of the relocated objects that no earlier call listed, in the order to run them: an object after the objects it needs, DT_INIT
   before the entries of DT_INIT_ARRAY. A DT_NEEDED name means the first object of that name in the global scope, in the order added, else among
   the objects that the scope of the needing object searches, in their order; a name that neither has orders nothing. DT_PREINIT_ARRAY is not for shared objects and is not listed. At most
   cap addresses are written to out, and *n receives the full count; a call with cap below that count lists nothing as done, so the same functions
   come again. The arrays are read from guest memory, after relocation.
   The finalisers are for the objects whose initialisers were listed: of one object, or with ARMU_SO_ANY of all, in the reverse of the order in
   which their initialisers were listed; DT_FINI_ARRAY from its last entry to its first, then DT_FINI. Finalisers may be listed any number of
   times. */
int32_t armu_so_init_list(armu_so_set *s, armu_engine *e, uint64_t *out, size_t cap, size_t *n);
int32_t armu_so_fini_list(armu_so_set *s, armu_engine *e, uint32_t object, uint64_t *out, size_t cap, size_t *n);

/* What an embedder needs to answer dl_iterate_phdr, and an unwinder to find the frames of an object. */
typedef struct {
  uint64_t bias;               /* the load bias: a p_vaddr or a symbol value plus bias is a guest address (dlpi_addr) */
  uint64_t lo, hi;             /* the range [lo, hi) the object occupies, multiples of 4096 */
  uint64_t phdr;               /* guest address of the program header table, 0 if no PT_LOAD segment holds it (armu_so_phdr has the entries anyway) */
  uint64_t dynamic;            /* guest address of the dynamic section */
  uint64_t eh_frame_hdr;       /* guest address and size of PT_GNU_EH_FRAME (.eh_frame_hdr, which locates .eh_frame), 0 if absent. AArch64 has */
  uint64_t eh_frame_hdr_size;  /* no exception index table (PT_ARM_EXIDX is AArch32's). */
  uint64_t tls_offset;         /* of the object's thread-local block from the thread pointer */
  uint64_t tls_size;           /* p_memsz of PT_TLS */
  uint32_t tls_module;         /* 0 if the object has no PT_TLS segment */
  uint32_t phnum;
} armu_so_info;
int32_t armu_so_object(armu_so_set *s, uint32_t object, armu_so_info *out);
/* The i-th program header as it is in the file, 56 bytes (Elf64_Phdr), i < phnum. */
int32_t armu_so_phdr(armu_so_set *s, uint32_t object, uint32_t i, void *out);

typedef struct {
  uint64_t addr;               /* guest address; for a thread-local symbol (type 6), its offset from the thread pointer */
  uint64_t size;               /* st_size */
  uint32_t object;
  uint8_t type, bind;          /* ELF64_ST_TYPE and ELF64_ST_BIND of the definition. Type 10 (STT_GNU_IFUNC): addr is the resolver, not the function. */
  uint8_t pad[2];
} armu_so_symbol;
/* dlsym: the definition of name in one object, or with ARMU_SO_ANY the first in the global scope, in the order added. ARMU_SO_NONE if none
   defines it; the resolver is not asked. The first definition in another scope is the first one that this call finds object by object, over the
   objects the scope searches, in their order, which the caller made with armu_so_add_scope and armu_so_scope_see. */
int32_t armu_so_sym(armu_so_set *s, uint32_t object, const char *name, armu_so_symbol *out);
/* dladdr: the object that occupies addr, and its defined symbol that covers addr (addr inside [value, value + size), or equal to value for a symbol
   of size 0), the highest such value. ARMU_SO_NONE if no object occupies addr. With an object and no symbol, out->object is set, out->addr is 0
   and the name is empty. *name, if name is not NULL, receives the symbol's name, valid until the object is removed or the set is freed ("" when
   there is none). */
int32_t armu_so_addr(const armu_so_set *s, uint64_t addr, armu_so_symbol *out, const char **name);
/* The symbol whose unresolved address covers addr (addr rounded down to 4 bytes). NULL if addr is none of them. Valid until the next armu_so_relocate
   on the set or its free. */
const char *armu_so_unresolved(const armu_so_set *s, uint64_t addr);

/* Take an object out of the set. [*lo, *hi) is what it occupied: the embedder calls armu_code_invalidate and unmaps or reuses it. Run its finalisers
   first (armu_so_fini_list). The other objects keep the addresses they resolved into it, those of a scope that saw it included, and no scope sees it
   or the object that later takes its index. With armu_so_config.tls_block the room of its thread-local block is given to objects added later, so an
   object that refers to its thread-local variables is removed with it. Its module number is not given again. When the last object added to a scope is removed, the scope forgets what armu_so_scope_see told it. */
int32_t armu_so_remove(armu_so_set *s, uint32_t object, uint64_t *lo, uint64_t *hi);

#ifdef __cplusplus
}
#endif
#endif
