loop:
#ifdef CLEAR_FPSR
    msr fpsr, xzr
#endif
    mov x3, x0
    mov x4, x1
    ld1 {v0.4s-v3.4s}, [x3], #64
    ld1r {v4.4s}, [x3], x5
    ld3 {v5.4s-v7.4s}, [x3]
    ld1 {v5.s}[2], [x3], #4
    st1 {v5.s}[3], [x4], x5
    st3 {v5.4s-v7.4s}, [x4]

    fmul v8.4s, v0.4s, v3.s[0]
    fmla v8.4s, v1.4s, v3.s[1]
    fmla v8.4s, v2.4s, v3.s[2]
    fmul v9.4s, v8.4s, v8.4s
    faddp v9.4s, v9.4s, v9.4s
    faddp v10.4s, v9.4s, v9.4s

    fsqrt v11.4s, v10.4s
    fdiv v12.4s, v8.4s, v11.4s
    frsqrte v13.4s, v10.4s
    fmul v14.4s, v13.4s, v13.4s
    frsqrts v14.4s, v14.4s, v10.4s
    fmul v13.4s, v13.4s, v14.4s

    fmov s15, #1.0
    fabs s16, s12
    fneg s17, s16
    fcmp s16, s15
    fccmp s17, s15, #0, lt
    fcsel s18, s16, s15, lt
    fmov s19, s18
    fabs v20.4s, v12.4s
    fneg v21.4s, v20.4s
    fmax v22.4s, v21.4s, v12.4s
    fmin v23.4s, v22.4s, v4.4s
    fcmgt v24.4s, v23.4s, v0.4s
    bsl v24.16b, v23.16b, v21.16b
    fcvtzs v25.4s, v8.4s
    scvtf v26.4s, v25.4s
    ucvtf v27.4s, v25.4s

    fmul v28.2d, v1.2d, v2.2d
    fadd v29.2d, v28.2d, v0.2d
    fdiv v30.2d, v29.2d, v1.2d
    faddp d31, v30.2d
    st1 {v28.2d-v31.2d}, [x4], #64

    ext v10.16b, v1.16b, v1.16b, #4
    rev64 v11.4s, v2.4s
    fmul v12.4s, v10.4s, v2.4s
    fmls v12.4s, v11.4s, v1.4s
    fmla v12.4s, v0.4s, v3.s[3]
    st1 {v12.4s}, [x4]
    subs x2, x2, #1
    b.ne loop
    brk #0
