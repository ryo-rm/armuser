loop:
    ldp q1, q2, [x0]
    mov x6, #-17
    mov x7, #3
    fadd s0, s1, s2
    fsub s0, s1, s2
    fnmul s0, s1, s2
    fmov v3.8h, #1.5
    fmov v4.8h, #2.0
    fadd h0, h3, h4
    fsub h0, h3, h4
    fnmul h0, h3, h4
    faddp h0, v3.2h
    fadd v0.4h, v3.4h, v4.4h
    fsub v0.4h, v3.4h, v4.4h
    faddp v0.4h, v3.4h, v4.4h
    fadd v0.8h, v3.8h, v4.8h
    fsub v0.8h, v3.8h, v4.8h
    faddp v0.8h, v3.8h, v4.8h
    fabs v0.4h, v3.4h
    fneg v0.4h, v3.4h
    fabs v0.8h, v3.8h
    fneg v0.8h, v3.8h
    fmov s0, s1
    faddp s0, v1.2s
    fadd d0, d1, d2
    fsub d0, d1, d2
    fnmul d0, d1, d2
    fmov d0, d1
    faddp d0, v1.2d
    fadd v0.2s, v1.2s, v2.2s
    fsub v0.2s, v1.2s, v2.2s
    faddp v0.2s, v1.2s, v2.2s
    fabs v0.2s, v1.2s
    fneg v0.2s, v1.2s
    fadd v0.4s, v1.4s, v2.4s
    fsub v0.4s, v1.4s, v2.4s
    faddp v0.4s, v1.4s, v2.4s
    fabs v0.4s, v1.4s
    fneg v0.4s, v1.4s
    fadd v0.2d, v1.2d, v2.2d
    fsub v0.2d, v1.2d, v2.2d
    faddp v0.2d, v1.2d, v2.2d
    fabs v0.2d, v1.2d
    fneg v0.2d, v1.2d
    sdiv w8, w6, w7
    udiv w8, w6, w7
    sdiv x8, x6, x7
    udiv x8, x6, x7
    sminp v0.8b, v1.8b, v2.8b
    smaxp v0.8b, v1.8b, v2.8b
    uminp v0.8b, v1.8b, v2.8b
    umaxp v0.8b, v1.8b, v2.8b
    addp v0.8b, v1.8b, v2.8b
    ext v0.8b, v1.8b, v2.8b, #3
    sminp v0.16b, v1.16b, v2.16b
    smaxp v0.16b, v1.16b, v2.16b
    uminp v0.16b, v1.16b, v2.16b
    umaxp v0.16b, v1.16b, v2.16b
    addp v0.16b, v1.16b, v2.16b
    ext v0.16b, v1.16b, v2.16b, #3
    sminp v0.4h, v1.4h, v2.4h
    smaxp v0.4h, v1.4h, v2.4h
    uminp v0.4h, v1.4h, v2.4h
    umaxp v0.4h, v1.4h, v2.4h
    addp v0.4h, v1.4h, v2.4h
    sminp v0.8h, v1.8h, v2.8h
    smaxp v0.8h, v1.8h, v2.8h
    uminp v0.8h, v1.8h, v2.8h
    umaxp v0.8h, v1.8h, v2.8h
    addp v0.8h, v1.8h, v2.8h
    sminp v0.2s, v1.2s, v2.2s
    smaxp v0.2s, v1.2s, v2.2s
    uminp v0.2s, v1.2s, v2.2s
    umaxp v0.2s, v1.2s, v2.2s
    addp v0.2s, v1.2s, v2.2s
    sminp v0.4s, v1.4s, v2.4s
    smaxp v0.4s, v1.4s, v2.4s
    uminp v0.4s, v1.4s, v2.4s
    umaxp v0.4s, v1.4s, v2.4s
    addp v0.4s, v1.4s, v2.4s
    addp v0.2d, v1.2d, v2.2d
    xtn v0.8b, v1.8h
    xtn2 v0.16b, v2.8h
    xtn v0.4h, v1.4s
    xtn2 v0.8h, v2.4s
    xtn v0.2s, v1.2d
    xtn2 v0.4s, v2.2d
    mov v0.b[1], v1.b[0]
    mov v0.b[1], w6
    mov b0, v1.b[1]
    umov w8, v1.b[1]
    smov x8, v1.b[1]
    mov v0.h[1], v1.h[0]
    mov v0.h[1], w6
    mov h0, v1.h[1]
    umov w8, v1.h[1]
    smov x8, v1.h[1]
    mov v0.s[1], v1.s[0]
    mov v0.s[1], w6
    mov s0, v1.s[1]
    umov w8, v1.s[1]
    smov x8, v1.s[1]
    mov v0.d[1], v1.d[0]
    mov v0.d[1], x6
    mov d0, v1.d[1]
    umov x8, v1.d[1]
    smov w8, v1.b[1]
    smov w8, v1.h[1]
    addp d0, v1.2d
    subs x2, x2, #1
    b.ne loop
    brk #0
