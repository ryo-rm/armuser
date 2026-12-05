/* An indirect function: the linker emits R_AARCH64_IRELATIVE for the call inside this object and for the pointer, and other objects that name
   pick see a symbol of type STT_GNU_IFUNC. The resolver gets what the embedder passes it; here the first argument selects. */
static int pick_small(int x) { return x + 1; }
static int pick_large(int x) { return x + 1000; }
static void *pick_resolver(unsigned long choice) { return choice ? (void *) pick_large : (void *) pick_small; }
int pick(int x) __attribute__((ifunc("pick_resolver")));
int (*pick_pointer)(int) = pick;
int pick_call(int x) { return pick(x); }

/* One that is hidden from other objects: nothing looks it up, so its relocation is R_AARCH64_IRELATIVE, with the resolver in the addend. */
static int quiet_small(int x) { return x + 2; }
static int quiet_large(int x) { return x + 2000; }
static void *quiet_resolver(unsigned long choice) { return choice ? (void *) quiet_large : (void *) quiet_small; }
int quiet(int x) __attribute__((ifunc("quiet_resolver"), visibility("hidden")));
int (*quiet_pointer)(int) = quiet;
int quiet_call(int x) { return quiet(x); }
