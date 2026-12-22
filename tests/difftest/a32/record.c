// A 32-bit Linux tracer and its own child. Kernel single-step also observes the target of a branch.
#define _GNU_SOURCE
#include "stop-check.h"
#include <errno.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/ptrace.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <unistd.h>

enum { PC = 0x30000100, DATA = 0x31000000, FETCH = 0x32000ffe, USER_PSR = 0xfe0ffc30u };
// NT_ARM_VFP is 32 little-endian D registers followed by FPSCR, without tail padding.
struct fp_state { uint32_t words[64], fpscr; };
enum { SUCCESSORS = 7, SHORT_CODE = 24, LONG_CODE = 48 };
struct input { uint32_t insn, r[16], cpsr, mem[32], follow; struct fp_state fp; uint32_t successors, next[SUCCESSORS]; };
struct output { uint32_t signal, r[16], psr, mem[32], signal_address; int32_t signal_code; uint32_t next_word; struct fp_state fp; uint32_t repaired[32]; };
_Static_assert(sizeof(long) == 4 && sizeof(struct input) == 496 && sizeof(struct output) == 600, "ARM EABI");

static pid_t child;
static void cleanup(void) {
    if (child > 0) {
        kill(child, SIGKILL);
        while (waitpid(child, NULL, 0) < 0 && errno == EINTR) {}
    }
}
static void fail(const char *why) { perror(why); exit(1); }
static int stopped(void) {
    int status;
    if (waitpid(child, &status, 0) != child || !WIFSTOPPED(status)) fail("child failed to stop");
    return WSTOPSIG(status);
}
static void trace(int request, uintptr_t address, void *value) {
    if (ptrace(request, child, (void *)address, value) == -1) fail("ptrace");
}
static void fp_regs(int request, struct fp_state *fp) {
    struct iovec iov = { .iov_base = fp, .iov_len = sizeof *fp };
    trace(request, 0x400, &iov);
    if (iov.iov_len != sizeof *fp) fail("short NT_ARM_VFP regset");
}
static void *pages(uintptr_t address, size_t size, int prot, int flags) {
    void *p = mmap((void *)address, size, prot, flags | MAP_ANONYMOUS, -1, 0);
    if (p != (void *)address) fail("fixed guest page unavailable");
    return p;
}
// The child returns to its original stopped context to change its own guard
// mapping. Resume the saved fault registers only after that operation succeeds.
struct repair { uint32_t address; int map; };
static void change_page(volatile struct repair *command, uint32_t address, int map, uint32_t initial[18]) {
    command->address = address;
    command->map = map;
    trace(PTRACE_SETREGS, 0, initial);
    trace(PTRACE_CONT, 0, NULL);
    if (stopped() != SIGSTOP) fail("change guard mapping");
}

static int step(const struct input *in, uint32_t regs[18], uint32_t *data, int repaired_data, size_t count) {
    uint32_t pc = regs[15], cpsr = regs[16];
    // Single stepping would clear a live exclusive monitor on exception entry.
    int pair = in->follow == 6;
    trace(pair ? PTRACE_CONT : PTRACE_SINGLESTEP, 0, NULL);
    int sig = stopped();
    trace(PTRACE_GETREGS, 0, regs);
    siginfo_t info;
    trace(PTRACE_GETSIGINFO, 0, &info);
    int valid = pair ? valid_sequence_stop(pc, regs[15], 1 + in->successors, sig, info.si_code)
                     : valid_stop(in->insn, cpsr, pc, regs[15], sig, info.si_code);
    if (info.si_signo != sig || !valid) {
        fprintf(stderr, "case %zu instruction %08x PC %08x -> %08x signal %d code %d\n",
                count, in->insn, pc, regs[15], sig, info.si_code);
        exit(1);
    }
    struct output out = {0};
    fp_regs(PTRACE_GETREGSET, &out.fp);
    out.signal = (uint32_t)sig;
    out.signal_address = (uint32_t)(uintptr_t)info.si_addr;
    out.signal_code = info.si_code;
    memcpy(out.r, regs, sizeof out.r);
    out.psr = regs[16] & USER_PSR;
    memcpy(out.mem, data, sizeof out.mem);
    if (repaired_data) {
        for (unsigned i = 0; i < 32; ++i) {
            errno = 0;
            long value = ptrace(PTRACE_PEEKDATA, child, (void *)(uintptr_t)(DATA + 4096 + i * 4), NULL);
            if (value == -1 && errno) fail("read repaired word");
            out.repaired[i] = (uint32_t)value;
        }
        out.next_word = out.repaired[0];
    }
    if (fwrite(&out, sizeof out, 1, stdout) != 1) fail("record");
    return sig;
}
static unsigned width(uint32_t insn, uint32_t cpsr) {
    return (cpsr & 32) && (uint16_t)insn < 0xe800 ? 2 : 4;
}

static void install_code(const struct input *in) {
    if (in->follow == 2) {
        trace(PTRACE_POKETEXT, FETCH - 2, (void *)(uintptr_t)(in->insn << 16));
        return;
    }
    uint32_t pc = in->r[15], start = pc & ~3u;
    // A sequence that does not fit in six words replaces twelve; the word at PC + 32 then belongs to it.
    uint32_t code[LONG_CODE / 4] = {0, 0, 0x00070003, 0x000b0005};
    uint8_t *at = (uint8_t *)code + (pc - start);
    uint32_t word = in->insn;
    for (unsigned i = 0;; ++i) {
        unsigned len = width(word, in->cpsr);
        memcpy(at, &word, len);
        at += len;
        if (i == in->successors) break;
        word = in->next[i];
    }
    if (in->follow == 6) {
        uint32_t breakpoint = (in->cpsr & 32) ? 0xbe00 : 0xe1200070;
        memcpy(at, &breakpoint, sizeof breakpoint);
        at += sizeof breakpoint;
    } else if (in->follow == 3) {
        uint16_t next = 0x2107;
        memcpy(at, &next, sizeof next);
        at += sizeof next;
    } else if (in->follow == 4) {
        uint32_t next = (in->cpsr & 32) ? 0x2ba4ee73 : 0xee732ba4;
        memcpy(at, &next, sizeof next);
        at += sizeof next;
    }
    size_t extent = (size_t)(at - (uint8_t *)code);
    int longer = extent > SHORT_CODE;
    if (longer && (start != PC || extent > LONG_CODE)) fail("sequence does not fit");
    if (longer && extent <= 32) code[8] = in->mem[0];
    // Literal pages use distinctive aligned words, including those on the adjacent page.
    if (start != PC) {
        uint32_t w = (in->cpsr & 32) ? in->insn >> 16 | in->insn << 16 : in->insn;
        unsigned base = (pc + ((in->cpsr & 32) ? 4 : 8)) & ~3u;
        unsigned off = (w & 255) * 4, target = (w & (1u << 23)) ? base + off : base - off;
        for (unsigned i = 0; i < 4; ++i) {
            unsigned address = target - 4 + 4*i;
            if (address >= start && address < start + SHORT_CODE) code[(address-start)/4] = in->mem[i];
            else trace(PTRACE_POKETEXT, address, (void *)(uintptr_t)in->mem[i]);
        }
        memcpy((uint8_t *)code + (pc - start), &in->insn, 4);
    }
    for (unsigned i = 0; i < (longer ? LONG_CODE : SHORT_CODE) / 4; ++i) trace(PTRACE_POKETEXT, start + 4*i, (void *)(uintptr_t)code[i]);
    if (!longer) trace(PTRACE_POKETEXT, PC + 32, (void *)(uintptr_t)in->mem[0]);
}

int main(int argc, char **argv) {
    if (argc == 2 && strcmp(argv[1], "--count") == 0) {
        struct input row;
        size_t steps = 0, n;
        while ((n = fread(&row, 1, sizeof row, stdin)) == sizeof row)
            steps += row.follow >= 6 ? 1 : 1 + (row.follow != 0) + row.successors;
        if (n || ferror(stdin)) return 1;
        printf("%zu\n", steps);
        return 0;
    }
    if (argc == 2 && strcmp(argv[1], "--size") == 0) {
        printf("%zu\n", sizeof(struct input));
        return 0;
    }
    if (argc != 1) return 1;
    if (sysconf(_SC_PAGESIZE) != 4096) return 1;
    uint32_t *mapping = pages(DATA, 8192, PROT_READ | PROT_WRITE, MAP_SHARED);
    uint32_t *data = mapping + 992; // The observed window ends at the page boundary.
    pages((PC & ~4095u) - 0x100000, 0x201000, PROT_READ | PROT_EXEC, MAP_PRIVATE);
    pages(FETCH & ~4095u, 8192, PROT_READ | PROT_EXEC, MAP_PRIVATE);
    volatile struct repair *command = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    if (command == MAP_FAILED) fail("repair command");
    child = fork();
    if (child == -1) fail("fork");
    if (child == 0) {
        if (munmap(mapping + 1024, 4096) != 0) _exit(1);
        if (ptrace(PTRACE_TRACEME, 0, NULL, NULL) == -1) _exit(1);
        if (munmap((void *)(FETCH + 2), 4096) != 0) _exit(1);
        for (;;) {
            raise(SIGSTOP);
            uint32_t addr = command->address;
            if (command->map == 3) {
                pages(addr, 4096, PROT_READ, MAP_PRIVATE);
            } else if (command->map == 2) {
                pages(addr, 4096, PROT_NONE, MAP_PRIVATE);
            } else if (command->map) {
                int prot = addr == FETCH + 2 ? PROT_READ | PROT_EXEC : PROT_READ | PROT_WRITE;
                pages(addr, 4096, prot, MAP_PRIVATE);
            } else if (munmap((void *)(uintptr_t)addr, 4096)) _exit(1);
        }
    }
    atexit(cleanup);
    if (stopped() != SIGSTOP) fail("initial stop");
    // Distinct halfwords make PC-relative table and literal reads observable at both alignments.
    trace(PTRACE_POKETEXT, PC + 8, (void *)(uintptr_t)0x00070003);
    trace(PTRACE_POKETEXT, PC + 12, (void *)(uintptr_t)0x000b0005);
    trace(PTRACE_SETOPTIONS, 0, (void *)(uintptr_t)PTRACE_O_EXITKILL);
    uint32_t initial[18]; // EABI GETREGS order: r0..pc, CPSR, orig_r0.
    trace(PTRACE_GETREGS, 0, initial);
    struct input in;
    size_t n, count = 0;
    while ((n = fread(&in, 1, sizeof in, stdin)) == sizeof in) {
        const uint32_t pc = in.r[15];
        if (in.follow > 7 || in.successors > SUCCESSORS || (in.successors && in.follow && in.follow != 6) ||
            (in.follow == 2 ? pc != FETCH : pc < (PC & ~4095u) || pc > (PC & ~4095u) + 4100) ||
            (pc & ((in.cpsr & 32) ? 1u : 3u)) || (in.cpsr & ~USER_PSR) || !(in.cpsr & 0x10)) return 1;
        uint32_t regs[18];
        memcpy(regs, initial, sizeof regs);
        memcpy(regs, in.r, sizeof in.r);
        regs[16] = in.cpsr;
        regs[17] = (uint32_t)-1;
        memcpy(data, in.mem, sizeof in.mem);
        install_code(&in);
        if (in.follow == 7) {
            change_page(command, DATA + 4096, 3, initial);
            for (unsigned i = 0; i < 32; ++i)
                trace(PTRACE_POKETEXT, DATA + 4096 + i*4, (void *)(uintptr_t)(0x76543210u ^ i*0x01010101u));
        }
        if (in.follow == 5) change_page(command, DATA + 4096, 2, initial);
        trace(PTRACE_SETREGS, 0, regs);
        trace(PTRACE_GETREGS, 0, regs);
        fp_regs(PTRACE_SETREGSET, &in.fp);
        struct fp_state restored;
        fp_regs(PTRACE_GETREGSET, &restored);
        if (memcmp(&in.fp, &restored, sizeof restored) || memcmp(in.r, regs, sizeof in.r) || (regs[16] & USER_PSR) != in.cpsr) {
            fprintf(stderr, "case %zu input state changed on restore\n", count);
            return 1;
        }
        int sig = step(&in, regs, data, in.follow == 7, count);
        if (in.follow == 7) {
            change_page(command, DATA + 4096, 0, initial);
            ++count;
            continue;
        }
        if (in.follow == 6) {
            ++count;
            continue;
        }
        if (in.successors) {
            for (unsigned i = 0; i < in.successors; ++i) {
                if (sig != SIGTRAP) fail("sequence did not retire");
                struct input next = in;
                next.insn = in.next[i];
                sig = step(&next, regs, data, 0, count);
            }
        } else if (in.follow == 3 || in.follow == 4) {
            if (sig != SIGTRAP) fail("first instruction did not retire");
            struct input next = in;
            next.insn = in.follow == 3 ? 0x2107 : (in.cpsr & 32) ? 0x2ba4ee73 : 0xee732ba4;
            step(&next, regs, data, 0, count);
        } else if (in.follow) {
            if (sig != SIGSEGV || regs[15] != in.r[15]) fail("expected restartable fault");
            uint32_t page = in.follow == 2 ? FETCH + 2 : DATA + 4096;
            fp_regs(PTRACE_GETREGSET, &restored);
            if (in.follow == 5) change_page(command, page, 0, initial);
            change_page(command, page, 1, initial);
            if (in.follow == 2) trace(PTRACE_POKETEXT, page, (void *)(uintptr_t)(in.insn >> 16));
            else for (unsigned i = 0; i < 32; ++i)
                trace(PTRACE_POKETEXT, page + i*4, (void *)(uintptr_t)(0x76543210u ^ i*0x01010101u));
            trace(PTRACE_SETREGS, 0, regs);
            fp_regs(PTRACE_SETREGSET, &restored);
            if (step(&in, regs, data, in.follow != 2, count) != SIGTRAP) fail("retry did not retire");
            change_page(command, page, 0, initial);
        }
        ++count;
    }
    if (!count || n || ferror(stdin) || fflush(stdout)) return 1;
    fprintf(stderr, "%zu cases\n", count);
    return 0;
}
