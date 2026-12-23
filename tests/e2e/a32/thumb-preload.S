.syntax unified
.thumb
.global _start
.text
.thumb_func
_start:
    movs r0, #0
    pld [r0]
    pli [r0, #4]
    movs r0, #1
    adr r1, message
    movs r2, #8
    movs r7, #4
    svc #0
    movs r0, #0
    movs r7, #1
    svc #0
.balign 4
message:
    .ascii "preload\n"
