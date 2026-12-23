.syntax unified
.arm
.global _start
.text
_start:
    movw r7, #65535
    svc #0
    cmn r0, #38
    bne fail
    @ A known call returning ENOSYS must preserve the original unknown-call diagnostic.
    mov r1, #63
    mov r7, #240
    svc #0
    cmn r0, #38
fail:
    moveq r0, #0
    movne r0, #1
    mov r7, #1
    svc #0
