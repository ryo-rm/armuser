.macro row a,b,c,d,s,k
    fmla v\a\().4s, v0.4s, v\s\().s[\k]
    fmla v\b\().4s, v1.4s, v\s\().s[\k]
    fmla v\c\().4s, v2.4s, v\s\().s[\k]
    fmla v\d\().4s, v3.4s, v\s\().s[\k]
.endm
tile:
    mov x3, x0
    add x4, x0, #3072
    add x5, x4, #192
    add x6, x5, #192
    add x7, x6, #192
    mov x8, #48
    .irp r, 16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    movi v\r\().4s, #0
    .endr
reduce:
    ldr q4, [x4], #16
    ldr q5, [x5], #16
    ldr q6, [x6], #16
    ldr q7, [x7], #16
    .irp lane, 0,1,2,3
    .if \lane == 0
    ldp q0, q1, [x3], #256
    .else
    ldp q0, q1, [x3, #(64*\lane-256)]
    .endif
    ldp q2, q3, [x3, #(64*\lane-224)]
    row 16,17,18,19,4,\lane
    row 20,21,22,23,5,\lane
    row 24,25,26,27,6,\lane
    row 28,29,30,31,7,\lane
    .endr
    sub x8, x8, #4
    cbnz x8, reduce
    stp q16, q17, [x1, #0]
    stp q18, q19, [x1, #32]
    stp q20, q21, [x1, #64]
    stp q22, q23, [x1, #96]
    stp q24, q25, [x1, #128]
    stp q26, q27, [x1, #160]
    stp q28, q29, [x1, #192]
    stp q30, q31, [x1, #224]
    sub x2, x2, #1
    cbnz x2, tile
    brk #0
