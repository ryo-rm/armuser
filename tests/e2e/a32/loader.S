.syntax unified
.arm
.global _start
.text
_start:
    @ argc=1, empty environment. Walk key/value pairs.
    add r3, sp, #16
    mov r8, #0
    mov r9, #0
    mov r10, #0
1:
    ldmia r3!, {r0,r1}
    cmp r0, #3
    moveq r8, r1
    cmp r0, #7
    moveq r9, r1
    cmp r0, #9
    moveq r10, r1
    cmp r0, #0
    bne 1b
    ldr r0, [r8, #-52]
    ldr r1, [r9]
    ldr r2, =0x464c457f
    cmp r0, r2
    cmpeq r1, r2
    bne fail
    @ The linker leaves a hole between the headers and the text.
    add r0, r9, #4096
    mov r1, #4096
    mov r2, #1
    mov r7, #125
    svc #0
    cmn r0, #12
    bne fail
    mov r0, sp
    mov r1, #12
    movw r7, #338
    svc #0
    cmp r0, #0
    bne fail
    movw r7, #398
    svc #0
    cmn r0, #38
    bne fail
    adr r0, path
    mov r1, #0
    mov r7, #5
    svc #0
    mov r4, r0
    mov r0, #0
    mov r1, #4096
    mov r2, #1
    movw r3, #0x802
    mov r5, #0
    mov r7, #192
    svc #0
    @ Replace the first mapping with the file's second page.
    movw r3, #0x812
    mov r5, #1
    svc #0
    mov r6, r0
    mov r2, #5
    mov r7, #125
    svc #0
    cmp r0, #0
    bne fail
    blx r6
    cmp r0, #42
    bxeq r10
fail:
    mov r0, #77
    mov r7, #1
    svc #0
path:
    .asciz "/lib.so"
