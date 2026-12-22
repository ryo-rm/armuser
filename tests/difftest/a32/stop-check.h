// Inputs and outputs of the ARM Linux single-step interface.
#include <signal.h>
#include <stdint.h>
static int breakpoint(uint32_t insn, int thumb) {
    if (thumb) return (insn & 0xff00) == 0xbe00 || (insn & 0xffff) == 0xde01 || insn == 0xa000f7f0;
    return (insn & 0x0ff000f0) == 0x01200070 || (insn & 0x0fffffff) == 0x07f001f0;
}
static int valid_stop(uint32_t insn, uint32_t cpsr, uint32_t pc, uint32_t next_pc, int sig, int code) {
    if (sig != SIGTRAP) return code > 0 && (sig == SIGSEGV || sig == SIGILL || sig == SIGBUS);
    int thumb = (cpsr & 32) != 0;
    if (code == 1 && breakpoint(insn, thumb)) return next_pc == pc;
    int svc = thumb ? (insn & 0xff00) == 0xdf00 : (insn >> 28) != 15 && (insn & 0x0f000000) == 0x0f000000;
    if (code != 2 && !(svc && code == 0)) return 0; // TRAP_TRACE
    return !svc || next_pc == pc + (thumb ? 2u : 4u);
}

// Uninterrupted sequences contain only 32-bit instructions. A synchronous
// exception within one is an observation, just like the final breakpoint.
static int valid_sequence_stop(uint32_t pc, uint32_t next_pc, unsigned words, int sig, int code) {
    uint32_t offset = next_pc - pc;
    if (sig == SIGTRAP) return code == 1 && offset == 4 * words;
    return offset < 4 * words && offset % 4 == 0 && valid_stop(0, 0, pc, next_pc, sig, code);
}
