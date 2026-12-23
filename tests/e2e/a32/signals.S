.syntax unified
.arm
.global _start
.text
.macro call number
    movw r7, #\number
    svc #0
    cmp r0, #0
    blt fail
.endm
.macro install sig, action
    mov r0, #\sig
    ldr r1, =\action
    mov r2, #0
    mov r3, #8
    call 174
.endm
_start:
    sub sp, sp, #64
    sub r9, sp, #4096
    str r9, [sp]
    mov r0, #0
    str r0, [sp, #4]
    str r0, [sp, #16]
    mov r0, #2048
    str r0, [sp, #8]
    mov r0, sp
    mov r1, #0
    call 186
    mov r0, #0
    mov r1, #0
    add r2, sp, #32
    mov r3, #8
    call 175
    ldr r0, [sp, #32]
    cmp r0, #0
    bne fail
    install 10, action
    call 20
    mov r8, r0
    call 224
    mov r6, r0
    mov r0, r8
    mov r1, #10
    call 37
    ldr r0, [sp, #16]
    cmp r0, #1
    bne fail
    mov r0, r6
    mov r1, #10
    call 238
    ldr r0, [sp, #16]
    cmp r0, #2
    bne fail
    install 12, legacy
    mov r0, r8
    mov r1, r6
    mov r2, #12
    call 268
    ldr r0, [sp, #16]
    cmp r0, #3
    bne fail
    install 11, fault_action
    mov r4, #16
    ldr r0, [r4]
    ldr r0, [sp, #16]
    cmp r0, #4
    bne fail
    install 4, fault_action
illegal:
    udf #0
    install 7, fault_action
    add r4, sp, #1
    ldrex r0, [r4]
    ldr r0, [sp, #16]
    cmp r0, #6
    bne fail

    @ Interrupt a waiting parent, then restart a second wait.
    install 12, restart
    mov r5, sp
    mov r0, #0
    str r0, [r5, #24]
    str r0, [r5, #28]
    ldr r0, =0x50f00
    sub r1, sp, #8192
    call 120
    beq sender
    add r0, r5, #24
    mov r1, #128
    mov r2, #0
    mov r3, #0
    mov r7, #240
    svc #0
    cmn r0, #4
    bne fail
    add r0, r5, #28
    mov r1, #128
    mov r2, #0
    mov r3, #0
    call 240
    ldr r0, [sp, #16]
    cmp r0, #8
    bne fail
    mov r0, #0
    mov r7, #248
    svc #0
sender:
    mov r0, r6
    mov r1, #10
    call 238
    call 158
    mov r0, r8
    mov r1, r6
    mov r2, #12
    call 268
    call 158
    add r0, r5, #28
    mov r1, #129
    mov r2, #1
    call 240
    cmp r0, #1
    bne fail
    mov r0, #0
    mov r7, #1
    svc #0
fail:
    mov r0, #1
    mov r7, #248
    svc #0

legacy_handler:
    ldr r3, [sp, #84]
    b count
fault_handler:
    ldr r3, [r1, #12]
    cmp r0, #4
    adreq r4, illegal
    cmp r3, r4
    bne fail
    ldr r3, [r2, #92]
    add r3, r3, #4
    str r3, [r2, #92]
    ldr r3, [r2, #84]
count:
    ldr r0, [r3, #16]
    add r0, r0, #1
    str r0, [r3, #16]
    bx lr
restorer:
    mov r7, #173
    svc #0

.thumb
.thumb_func
handler:
    cmp sp, r9
    blo bad
    ldr r3, [r1]
    cmp r3, #10
    bne bad
    ldr r3, [r2, #232]
    ldr r4, =0x56465001
    cmp r3, r4
    bne bad
    ldr r3, [r2, #84]
    ldr r0, [r3, #16]
    adds r0, #1
    str r0, [r3, #16]
    bx lr
bad:
    movs r0, #2
    movs r7, #248
    svc #0
.align 2
action: .word handler, 0x08000004, 0, 0, 0
restart: .word legacy_handler, 0x10000000, 0, 0, 0
legacy: .word legacy_handler, 0, 0, 0, 0
fault_action: .word fault_handler, 0x04000004, restorer, 0, 0
