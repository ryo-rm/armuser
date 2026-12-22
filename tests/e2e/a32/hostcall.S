.syntax unified
.arm
.global _start
.text
_start:
    mov r0, #1
    mov r1, #2
    mov r2, #3
    mov r3, #4
    mov r4, #5
    push {r4, lr}
    movw r4, #0x1003
    movt r4, #0xffff
    blx r4
    cmp r0, #15
    bne failed
    adr r4, thumb_call + 1
    bx r4
failed:
    mov r0, #1
    mov r7, #1
    svc #0
.thumb
thumb_call:
    movw r4, #0x1004
    movt r4, #0xffff
    blx r4
    subs r0, #42
    movs r7, #1
    svc #0
