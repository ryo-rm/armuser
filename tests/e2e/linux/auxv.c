// The auxiliary vector and the initial mappings, as the kernel hands them to a program. The same source runs as a static program and as a
// position-independent one with an interpreter (the oracle builds both): AT_BASE and the places of the program are what differ.
// Values that vary between runs or machines show as relations: an address is compared with the program, the break or the stack, the hardware
// capabilities are cut to the bits every CPU of the oracle and the layer has, the random bytes only have to be there.
#include "sys.h"

extern char __ehdr_start[], _end[], _start[];
struct phdr { u32 type, flags; u64 offset, vaddr, paddr, filesz, memsz, align; };
enum { AT_PHDR = 3, AT_PHENT = 4, AT_PHNUM = 5, AT_PAGESZ = 6, AT_BASE = 7, AT_FLAGS = 8, AT_ENTRY = 9, AT_UID = 11, AT_EUID = 12, AT_GID = 13, AT_EGID = 14,
  AT_PLATFORM = 15, AT_HWCAP = 16, AT_CLKTCK = 17, AT_SECURE = 23, AT_RANDOM = 25, AT_HWCAP2 = 26, AT_EXECFN = 31,
  PT_LOAD = 1, PROT_RW = 3, MAP_PRIVATE = 2, MAP_ANONYMOUS = 0x20 };
// HWCAP_FP, HWCAP_ASIMD, HWCAP_ATOMICS and HWCAP_CPUID of arch/arm64/include/uapi/asm/hwcap.h.
enum { HWCAP_BASIC = 1 | 2 | 1 << 8 | 1 << 11 };

static u64 *aux;
static int find(u64 type, u64 *value) {
  for (u64 *a = aux; a[0]; a += 2) {
    if (a[0] == type) {
      *value = a[1];
      return 1;
    }
  }
  return 0;
}
static void entry(const char *name, u64 type) {
  u64 v;
  label(name);
  if (!find(type, &v)) {
    say("absent");
    end();
  }
}
static void show_aux(const char *name, u64 type) {
  u64 v;
  entry(name, type);
  if (find(type, &v)) {
    num((long)v);
    end();
  }
}

// The strings of the initial stack in the order of their addresses: each begins where the one before it ends, argv first, then envp, then the name of
// the program, and eight zero bytes end the stack. AT_RANDOM and AT_PLATFORM lie below them.
static void layout(int argc, char **argv, char **envp) {
  char **e = envp;
  while (*e) e++;
  aux = (u64 *)(e + 1);
  u64 random = 0, platform = 0, name = 0, top = 0;
  find(AT_RANDOM, &random);
  find(AT_PLATFORM, &platform);
  find(AT_EXECFN, &name);
  char *at = argv[0];
  int in_order = 1;
  for (int i = 0; i < argc; i++) {
    in_order &= argv[i] == at;
    at += len(argv[i]) + 1;
  }
  for (char **v = envp; *v; v++) {
    in_order &= *v == at;
    at += len(*v) + 1;
  }
  yes("the strings of argv and envp follow one another", in_order);
  yes("the name of the program follows them", (char *)name == at);
  for (u64 i = 0; i <= len((char *)name) + 8; i++) top |= i > len((char *)name) ? ((u8 *)name)[i] : 0;
  yes("eight zero bytes end the stack", top == 0 && (name + len((char *)name) + 1 + 8) % 4096 == 0);
  yes("AT_PLATFORM lies below the strings", platform != 0 && platform < (u64)argv[0]);
  yes("AT_RANDOM lies below AT_PLATFORM", random != 0 && random + 16 <= platform);
}

int main(int argc, char **argv, char **envp) {
  if (argc > 1) {
    layout(argc, argv, envp);
    return 0;
  }
  char **e = envp;
  while (*e) e++;
  aux = (u64 *)(e + 1);
  u64 v, base = 0;
  struct phdr *ph = 0;
  u64 phnum = 0;
  if (find(AT_PHDR, &v)) ph = (struct phdr *)v;
  find(AT_PHNUM, &phnum);
  find(AT_BASE, &base);

  label("AT_PHDR");
  say(ph ? "" : "absent");
  if (ph) {
    num((char *)ph - __ehdr_start);   // the program headers follow the ELF header, which the first segment holds
    say(" bytes after the ELF header");
  }
  end();
  show_aux("AT_PHENT", AT_PHENT);
  show_aux("AT_PHNUM", AT_PHNUM);
  show_aux("AT_PAGESZ", AT_PAGESZ);
  entry("AT_BASE", AT_BASE);
  if (base == 0) say("0"); else say(base % 4096 ? "not page-aligned" : (char *)base > _end ? "page-aligned, above the program" : "page-aligned, below the program");
  end();
  show_aux("AT_FLAGS", AT_FLAGS);
  label("AT_ENTRY");
  say(find(AT_ENTRY, &v) ? (v == (u64)_start ? "_start" : "elsewhere") : "absent");
  end();
  show_aux("AT_UID", AT_UID);
  show_aux("AT_EUID", AT_EUID);
  show_aux("AT_GID", AT_GID);
  show_aux("AT_EGID", AT_EGID);
  entry("AT_PLATFORM", AT_PLATFORM);
  if (find(AT_PLATFORM, &v)) {
    text((const char *)v, len((const char *)v));
    end();
  }
  entry("AT_HWCAP", AT_HWCAP);
  if (find(AT_HWCAP, &v)) {
    show_hex("basic bits", v & HWCAP_BASIC);
  }
  entry("AT_HWCAP2", AT_HWCAP2);
  if (find(AT_HWCAP2, &v)) {
    say("present");
    end();
  }
  show_aux("AT_CLKTCK", AT_CLKTCK);
  show_aux("AT_SECURE", AT_SECURE);
  entry("AT_RANDOM", AT_RANDOM);
  if (find(AT_RANDOM, &v)) {
    int any = 0;
    for (int i = 0; i < 16; i++) any |= ((u8 *)v)[i];
    say(any ? "16 bytes, not all zero" : "all zero");
    end();
  }
  entry("AT_EXECFN", AT_EXECFN);
  if (find(AT_EXECFN, &v)) {
    text((const char *)v, len((const char *)v));
    end();
  }

  // The program headers the vector points at, and the places of things relative to each other.
  int loads = 0, holds = 0;
  u64 bias = 0;   // the program may be placed anywhere: the segment that starts at offset 0 holds the ELF header, which tells where
  for (u64 i = 0; ph && i < phnum; i++) {
    if (ph[i].type == PT_LOAD && ph[i].offset == 0) bias = (u64)__ehdr_start - ph[i].vaddr;
  }
  for (u64 i = 0; ph && i < phnum; i++) {
    if (ph[i].type != PT_LOAD) continue;
    loads++;
    holds |= (u64)ph >= bias + ph[i].vaddr && (u64)(ph + phnum) <= bias + ph[i].vaddr + ph[i].filesz;
  }
  yes("the program has loadable segments", loads > 0);
  yes("the ELF header is readable", __ehdr_start[0] == 0x7f && __ehdr_start[1] == 'E');
  yes("the program headers are readable", holds);
  yes("the stack pointer at the entry is 16-byte aligned", ((u64)argv - 8) % 16 == 0);
  yes("the strings of argv come after the vector", (u64)argv[0] > (u64)aux);
  u64 brk0 = (u64)sys(NR_brk, 0);
  yes("the break starts at or above the end of the image", brk0 >= (u64)_end);
  yes("the heap grows by 1 MiB", (u64)sys(NR_brk, brk0 + (1 << 20)) == brk0 + (1 << 20));
  sys(NR_brk, brk0);
  char *m = (char *)sys(NR_mmap, 0, 4096, PROT_RW, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
  yes("a fresh mapping is above the break", (u64)m > brk0 + (1 << 20));
  yes("a fresh mapping is below the stack", (u64)m < (u64)argv);
  yes("the program lies below the break", (u64)__ehdr_start < brk0);
  u64 name = 0;
  find(AT_EXECFN, &name);
  char *args[] = { "first", "", "third argument", 0 }, *env[] = { "A=1", "LONGER=value", 0 };
  show("execve", sys(NR_execve, name, args, env));
  return 0;
}
