.arch armv8.4-a+fp16
loop:
    mov x3, x0
    mov x4, x1
    ld1 {v1.4s,v2.4s}, [x3], #32
    ld1 {v3.d}[1], [x3], x5
    ld1 {v4.4s}, [x3], x5
    st1 {v1.4s,v2.4s}, [x4], #32
    st1 {v3.d}[1], [x4], x5
    st1 {v4.4s}, [x4], x5

    fcmgt v0.2s, v1.2s, v2.2s
    fmov w6, s0
    fabd v0.2s, v1.2s, v2.2s
    fccmp s1, s2, #0, al
    fcsel s0, s1, s2, gt
    fabs s0, s1
    fneg s0, s1
    fcvt s0, d1
    fcvt d0, s1
    fmov s0, w6
    fmov d0, x6
    fmov x6, d1
    fmov h0, w6
    fmov w6, h1
    fmov h0, x6
    fmov x6, h1
    fmov v0.d[1], x6
    fmov x6, v1.d[1]
    mov v0.s[3], v1.s[1]
    mov v0.d[1], x6
    mov d0, v1.d[1]
    umov w6, v1.h[2]
    dup v0.4s, v1.s[2]
    dup v0.2d, x6

.irp t,2s,4s,2d
    fabd v0.\t, v1.\t, v2.\t
    fcmgt v0.\t, v1.\t, v2.\t
    fcmge v0.\t, v1.\t, v2.\t
    fcmeq v0.\t, v1.\t, v2.\t
    fcmgt v0.\t, v1.\t, #0.0
    fcmge v0.\t, v1.\t, #0.0
    fcmeq v0.\t, v1.\t, #0.0
    fcmlt v0.\t, v1.\t, #0.0
    fcmle v0.\t, v1.\t, #0.0
    scvtf v0.\t, v1.\t
    ucvtf v0.\t, v1.\t
    fcvtzs v0.\t, v1.\t
    fcvtzu v0.\t, v1.\t
.endr
.irp t,s,d
    fabd \t\()0, \t\()1, \t\()2
    fcmgt \t\()0, \t\()1, \t\()2
    fcmge \t\()0, \t\()1, \t\()2
    fcmeq \t\()0, \t\()1, \t\()2
    fcmgt \t\()0, \t\()1, #0.0
    fcmge \t\()0, \t\()1, #0.0
    fcmeq \t\()0, \t\()1, #0.0
    fcmlt \t\()0, \t\()1, #0.0
    fcmle \t\()0, \t\()1, #0.0
    scvtf \t\()0, \t\()1
    ucvtf \t\()0, \t\()1
    fcvtzs \t\()0, \t\()1
    fcvtzu \t\()0, \t\()1
    scvtf \t\()0, w5
    ucvtf \t\()0, w5
    fcvtzs w6, \t\()1
    fcvtzu w6, \t\()1
    scvtf \t\()0, x5
    ucvtf \t\()0, x5
    fcvtzs x6, \t\()1
    fcvtzu x6, \t\()1
.endr
    fmov v7.2d, #1.5
.irp op,fmul,fmla,fmls
    \op v0.2s, v1.2s, v2.s[1]
    \op v0.4s, v1.4s, v2.s[3]
    \op s0, s1, v2.s[1]
    \op v0.2d, v7.2d, v7.d[1]
    \op d0, d7, v7.d[1]
.endr
    ldar x6, [x1]
    ldar w6, [x1]
    ldarh w6, [x1]
    ldarb w6, [x1]
    stlr x6, [x1]
    stlr w6, [x1]
    stlrh w6, [x1]
    stlrb w6, [x1]
    ldapr x6, [x1]
    ldlar x6, [x1]
    stllr x6, [x1]
    dmb ish
    dsb ish
    isb
    subs x2, x2, #1
    b.ne loop
    brk #0
