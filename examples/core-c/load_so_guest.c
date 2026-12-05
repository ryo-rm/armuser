/* The shared object examples/core-c/load_so.c loads. It is built without a C library: what it imports, the embedder supplies. */
typedef unsigned long size_t;
void *malloc(size_t n);
void free(void *p);
void *memcpy(void *to, const void *from, size_t n);
size_t strlen(const char *s);
int puts(const char *s);
void each(const int *values, int n, void (*visit)(int value, void *user), void *user);   /* the host calls visit for every value */
int launch_rocket(int fuel);                                                             /* nobody supplies this one */

static const char *greeting;
__thread int calls;

/* The initialiser calls an import, so the compiler cannot run it at build time and fold its effect into the data. */
__attribute__((constructor)) static void start(void) {
  greeting = "hello";
  puts("the initialiser ran");
}

/* Returns "<greeting>, <name>" in memory from the host's malloc; release gives it back. */
char *greet(const char *name) {
  size_t g = strlen(greeting), n = strlen(name);
  char *text = malloc(g + n + 3);
  memcpy(text, greeting, g);
  memcpy(text + g, ", ", 2);
  memcpy(text + g + 2, name, n + 1);
  puts(text);
  calls++;
  return text;
}

void release(char *text) { free(text); }

static void add(int value, void *user) { *(int *) user += value; }

/* The host's each calls add, a function of this object, once per value: guest code that runs inside a host function. */
int sum(const int *values, int n) {
  int total = 0;
  each(values, n, add, &total);
  calls++;
  return total + calls;
}

int launch(int fuel) { return launch_rocket(fuel) + 1; }
