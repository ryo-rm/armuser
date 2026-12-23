1:
    add w0, w0, w1
    eor w1, w1, w0
    add w2, w2, w1
    sub w0, w0, w2
    subs w3, w3, #1
    bne 1b
    svc #0
.org 64
1:
    ldr w0, [x4, x2]
    str w0, [x5, x2]
    add w2, w2, #4
    and w2, w2, #4095
    subs w3, w3, #1
    bne 1b
    svc #0
.org 128
1:
    adds w0, w0, w1
    eor w1, w1, w0, lsl #3
    add w2, w2, w1
    subs w0, w0, w2
    subs w3, w3, #1
    bne 1b
    svc #0
.org 192
1:
    fadd d0, d0, d1
    fmul d2, d0, d1
    fsub d0, d2, d1
    fadd d2, d2, d0
    subs w3, w3, #1
    bne 1b
    svc #0
.org 256
1:
    add v0.4s, v0.4s, v1.4s
    eor v1.16b, v1.16b, v0.16b
    add v2.4s, v2.4s, v1.4s
    sub v0.4s, v0.4s, v2.4s
    subs w3, w3, #1
    bne 1b
    svc #0
