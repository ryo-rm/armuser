.syntax unified
.arm
.global _start
.text
_start:
    mov r0, #0
    mov r1, #0x2000000
loop:
    add r0, r0, r1
    eor r0, r0, r0, ror #11
    subs r1, r1, #1
    bne loop
    push {r0}
    mov r0, #1
    mov r1, sp
    mov r2, #4
    mov r7, #4
    svc #0
    mov r0, #0
    mov r7, #1
    svc #0
