.syntax unified
.arm
.global _start
.text
_start:
    mov r0, #1
    adr r1, message
    mov r2, #16
    mov r7, #4
    svc #0
    cmp r0, r2
    movne r0, #1
    moveq r0, #0
    mov r7, #1
    svc #0
message:
    .ascii "Hello from A32!\n"
.if (. - message) != 16
.error "message length"
.endif
