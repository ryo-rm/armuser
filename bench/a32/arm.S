.syntax unified
.fpu neon-vfpv4
.arm
1:
    add r0, r0, r1
    eor r1, r1, r0
    add r2, r2, r1
    sub r0, r0, r2
    subs r3, r3, #1
    bne 1b
    svc #0
.org 64
1:
    ldr r0, [r4, r2]
    str r0, [r5, r2]
    add r2, r2, #4
    bic r2, r2, #4096
    subs r3, r3, #1
    bne 1b
    svc #0
.org 128
.thumb
1:
    adds r0, r0, r1
    eor.w r1, r1, r0, lsl #3
    add.w r2, r2, r1
    subs r0, r0, r2
    subs r3, #1
    bne 1b
    svc #0
.org 192
.arm
1:
    vadd.f64 d0, d0, d1
    vmul.f64 d2, d0, d1
    vsub.f64 d0, d2, d1
    vadd.f64 d2, d2, d0
    subs r3, r3, #1
    bne 1b
    svc #0
.org 256
1:
    vadd.i32 q0, q0, q1
    veor q1, q1, q0
    vadd.i32 q2, q2, q1
    vsub.i32 q0, q0, q2
    subs r3, r3, #1
    bne 1b
    svc #0
