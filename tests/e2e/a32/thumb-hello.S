.syntax unified
.thumb
.global _start
.text
.thumb_func
_start:
    movs r0, #1
    adr r1, message
    movw r2, #18
    movs r7, #4
    svc #0
    cmp r0, r2
    ite eq
    moveq r0, #0
    movne r0, #1
    movs r7, #1
    svc #0
.balign 4
message:
    .ascii "Hello from Thumb!\n"
.if (. - message) != 18
.error "message length"
.endif
