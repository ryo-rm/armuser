.global _start
_start:
    mov x20, #0x400000
    mov x21, #0x500000
    mov x23, #0x700000
    mov x8, #0x200000
    mov x9, #0x800000
    stp x8, x9, [x20]
    str xzr, [x20, #16]
    b loop

#ifdef VENEERS
#define CALL(n) bl veneer##n
#else
#define CALL(n) bl F##n
#endif
.org 0xdc0
loop:
    mov x0, x20
    CALL(1)
    mov x19, x0
    mov x0, x20
    add x22, x19, #1
    mov x1, x22
    CALL(3)
    mov x0, x20
    ldrb w24, [x21], #1
    CALL(2)
    mov x2, x0
    mov x1, x22
    mov x0, x20
    strb w24, [x2, x19]
    CALL(4)
    cmp x23, x21
    b.ne loop
    ldr x0, [x20, #16]
    brk #0
slow:
    brk #1

#ifndef LOCAL
.org 0xb51000 - 0x2e000
#endif
F1:
    ldr x0, [x0, #16]
    ret
F2:
    ldr x0, [x0, #8]
    ret
F3:
    ldr x9, [x0]
    cmp x9, x1
    b.hs R
    mov x8, x1
    ldr x1, [x0, #16]
    sub x2, x8, x1
    sub x8, x9, x1
    cmp x8, x2
    b.lo failure
R:
    ret
failure:
    b slow
F4:
    str x1, [x0, #16]
    ret

#ifdef VENEERS
.org 0xb51000
.irp n,1,2,3,4
veneer\n:
    b F\n
    nop
    nop
    nop
.endr
#endif
