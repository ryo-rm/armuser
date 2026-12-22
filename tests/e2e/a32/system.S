.syntax unified
.arm
.global _start
.text
_start:
    mrs r0, APSR
    cmp r0, #0x800000
    bne fail
    mrc p15, 0, r0, c14, c0, 0
    ldr r1, =1000000000
    cmp r0, r1
    bne fail
    mrrc p15, 1, r2, r3, c14
    mrrc p15, 1, r4, r5, c14
    orrs r6, r2, r3
    beq fail
    subs r6, r4, r2
    sbcs r6, r5, r3
    bcc fail
    ldr r0, =0x12345678
    mcr p15, 0, r0, c13, c0, 2
    mrc p15, 0, r1, c13, c0, 2
    cmp r0, r1
    bne fail
    mov r0, #0xf8000000
    msr APSR_nzcvq, r0
    mrs r1, APSR
    and r1, r1, #0xf8000000
    cmp r0, r1
    bne fail
    mov r7, #20
    svc #0x123
    cmp r0, #0
    ble fail
    adr r0, thumb + 1
    bx r0
.ltorg
.thumb
thumb:
    mrc p15, 0, r0, c14, c0, 0
    ldr r1, =1000000000
    cmp r0, r1
    bne fail_thumb
    mrrc p15, 1, r2, r3, c14
    orrs r2, r3
    beq fail_thumb
    movs r7, #20
    svc #0x45
    cmp r0, #0
    ble fail_thumb
    movs r0, #0
    b exit
fail_thumb:
    movs r0, #2
exit:
    movs r7, #1
    svc #0
.ltorg
.arm
fail:
    mov r0, #1
    mov r7, #1
    svc #0
