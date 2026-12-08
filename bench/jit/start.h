/* Freestanding AArch64 guest entry: set sp, call bench(), stop with brk. The checksum is the return value, left in x0. */
typedef unsigned long u64;
typedef unsigned int u32;
u64 bench(void);
__asm__(
    ".text\n"
    ".globl _start\n"
    "_start:\n"
    "  movz x9, #0x180, lsl #16\n"
    "  mov sp, x9\n"
    "  bl bench\n"
    "  brk #0\n");
/* Fixed data region the runner maps read-write. */
#define DATA ((volatile u64 *)0x400000UL)
