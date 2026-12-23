.syntax unified
.arm
.global _start
.text
_start:
    mov r0, #0x4000
    ldr r7, =0xf0005
    svc #0
    blx read_tls
    cmp r1, #0x4000
    bne fail
    ldr r0, [sp, #8]
    ldrb r8, [r0]
    cmp r8, #'s'
    beq stack
    cmp r8, #'h'
    beq heap
    mov r0, #0
    mov r1, #0x800000
    mov r2, #3
    mov r3, #0x22
    mvn r4, #0
    mov r5, #0
    mov r7, #192
    svc #0
    add r6, r0, #0x800000
    cmp r8, #'w'
pages:
    streq r5, [r0]
    ldrne r5, [r0]
    add r0, r0, #4096
    cmp r8, #'1'
    beq done
    cmp r0, r6
    beq done
    cmp r8, #'w'
    b pages
heap:
    mov r0, #0
    mov r7, #45
    svc #0
    mov r6, r0
    add r0, r0, #4096
    svc #0
    b protect
stack:
    lsr r6, sp, #12
    lsl r6, r6, #12
protect:
    mov r0, r6
    mov r1, #4096
    mov r2, #0
    mov r7, #125
    svc #0
    cmp r0, #0
    bne fail
    ldr r5, [r6]
fail:
    mov r0, #1
    b exit
done:
    mov r0, #0
exit:
    mov r7, #1
    svc #0

.thumb
.thumb_func
read_tls:
    mrc p15, 0, r1, c13, c0, 3
    bx lr
