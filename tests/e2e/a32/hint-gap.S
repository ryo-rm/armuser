.syntax unified
.arm
.global _start
.text
_start:
    @ mmap2 with a hint in the gap between the two segments: 0x18000.
    movw r0, #0x8000
    movt r0, #1
    mov r1, #4096
    mov r2, #3
    mov r3, #0x22
    mvn r4, #0
    mov r5, #0
    mov r7, #192
    svc #0
    cmn r0, #4096
    bhi fail
    str r1, [r0]
    mov r0, #0
    mov r7, #248
    svc #0
fail:
    mov r0, #1
    mov r7, #248
    svc #0

.data
    .word 1
