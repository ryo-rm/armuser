/* The library that packages/linux/test/ffi_*.test.ts loads through @armuser/linux/ffi: a function for each kind of argument and result, functions that call back,
   and the ways a call can go wrong. It includes no header: the declarations are those of POSIX and of the C library of the guest, which the
   dynamic linker resolves when it loads the library. */
extern int *__errno_location(void);
extern void exit(int status);
extern int pthread_create(unsigned long *thread, const void *attr, void *(*run)(void *), void *arg);
extern int pthread_join(unsigned long thread, void **result);
extern int sched_yield(void);
struct timespec { long tv_sec, tv_nsec; };
extern int nanosleep(const struct timespec *want, struct timespec *left);
extern int open(const char *path, int flags, ...);
extern long read(int fd, void *buf, unsigned long n);
extern int close(int fd);
extern int dep_value(void);

/* Integers of every width, signed and unsigned: each result shows that the argument arrived with its width and its sign. */
signed char i8_neg(signed char v) { return (signed char) -v; }
unsigned char u8_inc(unsigned char v) { return (unsigned char) (v + 1); }
short i16_neg(short v) { return (short) -v; }
unsigned short u16_inc(unsigned short v) { return (unsigned short) (v + 1); }
int i32_neg(int v) { return -v; }
unsigned u32_inc(unsigned v) { return v + 1; }
long i64_neg(long v) { return -v; }
unsigned long u64_inc(unsigned long v) { return v + 1; }
long widen(signed char a, unsigned char b, short c, unsigned short d, int e, unsigned f) { return (long) a + b + c + d + e + f; }
_Bool both(_Bool a, _Bool b) { return a && b; }
unsigned long size_twice(unsigned long n) { return 2 * n; }
long diff(long a, long b) { return a - b; }

/* Floating point in the vector registers, beside integers in the general ones. */
double mix(int a, double b, float c, long d, float e) { return a + b + c + (double) d + e; }
float half(float v) { return v / 2; }

/* More arguments than registers: the ninth and later of each class are on the stack, each in a slot of 8 bytes. */
long sum10(long a, long b, long c, long d, long e, long f, long g, long h, long i, long j) { return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + 7 * g + 8 * h + 9 * i + 10 * j; }
double many(long a, long b, long c, long d, long e, long f, long g, long h, double p, double q, double r, double s, double t, double u, double v, double w,
            signed char on_stack, float also, double last, int end) {
  return (double) (a + b + c + d + e + f + g + h) + p + q + r + s + t + u + v + w + on_stack + also + last + end;
}
long vsum(int n, ...) {
  __builtin_va_list ap;
  long total = 0;
  __builtin_va_start(ap, n);
  for (int i = 0; i < n; i++) total += __builtin_va_arg(ap, long);
  __builtin_va_end(ap);
  return total;
}

/* Pointers and memory of the guest. */
unsigned long length(const char *s) { unsigned long n = 0; while (s[n]) n++; return n; }
char *reverse(char *s) {
  for (unsigned long i = 0, j = length(s); i + 1 < j; i++, j--) { char c = s[i]; s[i] = s[j - 1]; s[j - 1] = c; }
  return s;
}
struct point { int x, y; double weight; long tag; };
void scale(struct point *p, int by) { p->x *= by; p->y *= by; p->weight *= by; p->tag += by; }
double total(const double *values, long n) { double t = 0; for (long i = 0; i < n; i++) t += values[i]; return t; }

/* Structures by value: two integers in one register, two words in two. */
struct pair { int a, b; };
struct pair swap(struct pair p) { struct pair r = { p.b, p.a }; return r; }
struct wide { long a; unsigned char b; };
long wide_sum(long before, struct wide w, int after) { return before + w.a + w.b + after; }

/* Calls back. */
long apply(long (*f)(long), long v) { return f(v) + 1; }
double apply_many(double (*f)(long, long, long, long, long, long, long, long, long, double, double, double, double, double, double, double, double, double, float, unsigned char), int scale) {
  return f(1, 2, 3, 4, 5, 6, 7, 8, 9, .5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5, 8.5, 0.25f, 200) * scale;
}
static long (*kept)(long);
void keep(long (*f)(long)) { kept = f; }
long call_kept(long v) { return kept(v); }

/* errno, and the ways a call ends the process. */
int fail_with(int e) { *__errno_location() = e; return -1; }
long crash(void) { return *(volatile long *) 8; }
void quit(int status) { exit(status); }

/* Threads. A counter that another thread advances for as long as it is given turns, a thread that calls back, and a wait for a thread. */
volatile long counter;   /* exported: the test reads it between two calls */
static volatile int stop;
static unsigned long worker;
static void *count(void *arg) { (void) arg; while (!stop) { counter++; sched_yield(); } return (void *) counter; }
int start_counter(void) { stop = 0; return pthread_create(&worker, 0, count, 0); }
long read_counter(void) { return counter; }
long stop_counter(void) { void *r; stop = 1; pthread_join(worker, &r); return (long) r; }
static long (*thread_callback)(long);
static volatile long thread_result;
static void *call_from_thread(void *arg) { thread_result = thread_callback((long) arg); return 0; }
int start_caller(long (*f)(long), long v) { unsigned long t; thread_callback = f; return pthread_create(&t, 0, call_from_thread, (void *) v); }
long caller_result(void) { return thread_result; }
/* A call that returns while the thread it started is still inside a call that its callback made: relay waits until that call has begun. */
static volatile int raised;
long raise_flag(long turns) { raised = 1; for (long i = 0; i < turns; i++) sched_yield(); return turns; }
long relay(long (*f)(long), long v) {
  unsigned long t;
  raised = 0;
  thread_callback = f;
  if (pthread_create(&t, 0, call_from_thread, (void *) v) != 0) return -1;
  while (!raised) sched_yield();
  return 5;
}

/* What needs the host: a file is read at once, a sleep waits. */
long first_bytes(const char *path, char *buf, long n) {
  int fd = open(path, 0);
  if (fd < 0) return -1;
  long got = read(fd, buf, (unsigned long) n);
  close(fd);
  return got;
}
long nap(long ns) { struct timespec t = { ns / 1000000000, ns % 1000000000 }; return nanosleep(&t, 0); }

/* The dependency and its constructor, a constructor of this library, and storage of the thread. */
static int constructed;
__attribute__((constructor)) static void construct(void) { constructed = dep_value() + 1; }
int via_dependency(void) { return constructed; }
static __thread long per_thread = 7;
long bump_thread_local(void) { return ++per_thread; }
int shared_data = 1234;
/* A call that does not return. */
static volatile long spins;
long spin(void) { for (;;) spins++; }
// Calls the host for ever: a budget has to end it although no step of it uses its instructions up.
long spin_calls(long (*f)(long)) { for (;;) spins += f(1); }
// Computes n turns of a loop between two calls of the host, for ever: what it ran before each call counts against a budget.
long spin_then_call(long (*f)(long), long n) { for (;;) { for (long i = 0; i < n; i++) spins++; spins += f(1); } }
