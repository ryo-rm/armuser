.syntax unified
.arm
.text
.global _start
_start:
#ifdef SIGNAL
    mov r0, #0
    add r1, r0, #1
    ldr r2, [r0]
#elif defined(KUSER)
    mov r0, sp
    ldr r7, =0xf0005
    svc #0
    ldr r6, =0xffff0fe0
    blx r6
    cmp r0, sp
    bne fail
    mov r0, #5
    push {r0,r1}
    mov r1, #9
    mov r2, sp
    sub r6, r6, #32
    blx r6
    bcc fail
    ldr r0, [sp]
    cmp r0, #9
    bne fail
#elif defined(RELOCATE)
    @ Make the text writable, execute the old target, relocate an absolute
    @ pointer in the same executable page and call through it again.
    mov r0, #0x10000
    mov r1, #4096
    mov r2, #7
    mov r7, #125
    svc #0
    cmp r0, #0
    bne fail
    bl dispatch
    cmp r0, #1
    bne fail
    ldr r1, =replacement
    adr r2, slot
    str r1, [r2]
    ldr r1, =0xe3a00003
    adr r2, replacement
    str r1, [r2]
    bl dispatch
    cmp r0, #3
    bne fail
    b pass
dispatch:
    ldr pc, slot
slot:
    .word original
original:
    mov r0, #1
    bx lr
replacement:
    mov r0, #2
    bx lr
#elif defined(EXCLUSIVE)
    sub sp, sp, #16
    mov r8, sp
    mov r0, #0
    str r0, [r8]
    str r0, [r8, #4]
    ldr r0, =0x10f00
    sub r1, sp, #4096
    mov r7, #120
    svc #0
    cmp r0, #0
    blt fail
    mov r9, r0
    mov r4, #16384
again:
    ldrex r1, [r8]
    add r1, r1, #1
    strex r2, r1, [r8]
    cmp r2, #0
    bne again
    subs r4, r4, #1
    bne again
    cmp r9, #0
    bne parent
    mov r0, #1
    str r0, [r8, #4]
    mov r0, #0
    mov r7, #1
    svc #0
parent:
    ldr r0, [r8, #4]
    cmp r0, #0
    beq parent
    ldr r0, [r8]
    cmp r0, #32768
    bne fail
#endif
pass:
    mov r0, #0
    b done
fail:
    mov r0, #1
done:
    mov r7, #248
    svc #0
