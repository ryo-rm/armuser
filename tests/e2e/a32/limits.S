.syntax unified
.arm
.global _start
.text
.macro check nr, errno
    movw r7, #\nr
    svc #0
    cmn r0, #\errno
    bne fail
.endm
_start:
    ldr r8, [sp, #8]
    ldrb r8, [r8]
    sub sp, sp, #16
    cmp r8, #'f'
    beq fork
    cmp r8, #'v'
    beq vector
    cmp r8, #'c'
    beq child
    cmp r8, #'t'
    beq child
    cmp r8, #'b'
    beq child
    ldr r9, =0xfffff000
    mov r1, #4096
    mov r2, #3
    mov r3, #0x32
    mvn r4, #0
    mov r5, #0
    cmp r8, #'r'
    beq remap
ranges:
    mov r0, r9
    cmp r8, #'m'
    beq map
    cmp r8, #'u'
    beq unmap
    check 125, 12
    b next
map:
    check 192, 12
    b next
unmap:
    check 91, 22
next:
    cmp r1, #4096
    moveq r1, #8192
    beq ranges
    b success
remap:
    mov r2, #4096
    mov r3, #0
    mov r0, r9
    check 163, 14
    mov r0, r9
    mov r1, #8192
    check 163, 14
    @ Grow the last available mapping through the helper page and past 4 GiB.
    ldr r0, =0xfffef000
    mov r1, #4096
    mov r2, #3
    mov r3, #0x32
    mov r7, #192
    svc #0
    ldr r6, =0xfffef000
    cmp r0, r6
    bne fail
    mov r2, #0x20000
    mov r3, #0
    check 163, 12
    mov r0, r6
    mov r2, #4096
    svc #0
    cmp r0, r6
    bne fail
    mov r5, #77
    str r5, [r6]
    mov r2, #8192
    mov r3, #1
    svc #0
    cmn r0, #4096
    bcs fail
    ldr r4, [r0]
    cmp r4, r5
    bne fail
    str r5, [r0, #4092]
    add r4, r0, #4096
    str r5, [r4]
    b success
vector:
    mvn r6, #3
    mov r0, #1
    mov r1, r6
    mov r2, #1
    check 146, 14
    mov r0, #0
    check 145, 14
    mov r0, #1
    mov r2, #8
    check 4, 14
    mov r0, #0
    check 3, 14
    str r6, [sp]
    str r2, [sp, #4]
    mov r1, sp
    mov r2, #1
    mov r0, #1
    check 146, 14
    mov r0, #0
    check 145, 14
    b success
fork:
    mov r0, #17
    mov r1, #0
    mov r7, #120
    svc #0
    cmp r0, #0
    blt fail
    b success
child:
    @ The kernel copies SP and TLS as opaque values. Only guest accesses fault.
    mov r9, sp
    mov r0, #0
    str r0, [r9]
    ldr r0, =0x90f00
    mvn r1, #7
    mvn r3, #2
    mov r7, #120
    svc #0
    cmp r0, #0
    blt fail
    beq worker
    mov r7, #158
    svc #0
    ldr r1, [r9]
    cmp r1, #1
    bne fail
    ldr r1, =readonly
    ldr r1, [r1]
    cmp r1, #73
    bne fail
    ldr r1, =0xffff0ffc
    ldr r1, [r1]
    cmp r1, #5
    bne fail
    b success
worker:
    cmn sp, #8
    mrc p15, 0, r0, c13, c0, 3
    cmneq r0, #3
    bne fail
    cmp r8, #'c'
    ldreq r0, =0xffff0ffc
    mvnne r0, #3
    cmp r8, #'t'
    ldreq r0, =readonly
    movw r7, #256
    svc #0
    cmp r0, #0
    ble fail
    mov r1, #1
    str r1, [r9]
    mov r0, #0
    mov r7, #1
    svc #0
fail:
    mov r0, #1
    b exit
success:
    mov r0, #0
exit:
    mov r7, #248
    svc #0
readonly:
    .word 73
