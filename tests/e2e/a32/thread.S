.syntax unified
.arm
.global _start
.text
_start:
    sub sp, sp, #32
    mov r8, sp
    mov r0, #0
    str r0, [r8, #4]
    str r0, [r8, #8]
    @ Shared VM, files, FS, signal handlers, SYSVSEM, THREAD, SETTLS,
    @ PARENT_SETTID, CHILD_SETTID and CHILD_CLEARTID.
    ldr r0, =0x013d0f00
    sub r1, sp, #4096
    mov r2, r8
    mov r3, #42
    add r4, r8, #4
    mov r7, #120
    svc #0
    cmp r0, #0
    beq child
    blt fail
    ldr r2, [r8]
    cmp r0, r2
    bne fail
    @ Wait for the child to wake this private futex.
    add r0, r8, #8
    mov r1, #128
    mov r2, #0
    mov r3, #0
    mov r7, #240
    svc #0
    cmp r0, #0
    bne fail
    @ Join via the child TID word and futex_time64.
    add r0, r8, #4
    mov r1, #0
    ldr r2, [r8]
    mov r3, #0
    movw r7, #422
    svc #0
    cmp r0, #0
    bne fail
    ldr r0, [r8, #4]
    cmp r0, #0
    ldreq r0, [r8, #24]
    cmpeq r0, #0x40000000
    ldreq r0, [r8, #8]
    cmpeq r0, #42
    mrc p15, 0, r0, c13, c0, 3
    cmpeq r0, #0
    bne fail
    mov r7, #248
    svc #0
child:
    sub r1, r8, #4096
    cmp sp, r1
    ldr r0, [r8]
    ldr r1, [r8, #4]
    cmpeq r0, r1
    mrc p15, 0, r0, c13, c0, 3
    cmpeq r0, #42
    bne fail
    str r0, [r8, #8]
    @ A 12-byte robust head, then an owned futex before the list link.
    add r0, r8, #12
    add r2, r8, #28
    str r2, [r0]
    mvn r3, #3
    str r3, [r0, #4]
    mov r3, #0
    str r3, [r0, #8]
    str r1, [r8, #24]
    str r0, [r2]
    mov r1, #12
    movw r7, #338
    svc #0
    cmp r0, #0
    bne fail
    add r0, r8, #8
    mov r1, #129
    mov r2, #1
    mov r7, #240
    svc #0
    cmp r0, #1
    bne fail
    @ Let the parent block on the TID before this thread exits.
    mov r7, #158
    svc #0
    mov r0, #0
    mov r7, #1
    svc #0
fail:
    mov r0, #1
    mov r7, #248
    svc #0
