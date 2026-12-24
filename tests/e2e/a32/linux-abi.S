.syntax unified
.arm
.global _start
.text
_start:
    mov r10, #1
    ldr r0, [sp]
    cmp r0, #2
    beq boundary
    cmp r0, #3
    bne fail
    @ Skip argv and the environment, then read auxiliary entries as 32-bit pairs.
    add r2, sp, #20
envp:
    ldr r1, [r2], #4
    cmp r1, #0
    bne envp
    mov r4, #0
auxv:
    ldmia r2!, {r0, r1}
    cmp r0, #0
    beq end_auxv
    cmp r0, #4              @ AT_PHENT
    bne pagesz
    cmp r1, #32
    bne fail
    orr r4, r4, #1
pagesz:
    cmp r0, #6              @ AT_PAGESZ
    bne entry
    cmp r1, #4096
    bne fail
    orr r4, r4, #2
entry:
    cmp r0, #9              @ AT_ENTRY
    bne hwcap
    ldr r3, =_start
    cmp r1, r3
    bne fail
    orr r4, r4, #4
hwcap:
    cmp r0, #26             @ AT_HWCAP2 is CRC32 and the cryptographic extension
    bne hwcap1
    cmp r1, #0x1f
    bne fail
    orr r4, r4, #16
    b auxv
hwcap1:
    cmp r0, #16             @ AT_HWCAP includes FAST_MULT, EDSP, both divide modes, half-precision arithmetic and the dot product
    bne auxv
    ldr r3, =0x1c7b0d6
    cmp r1, r3
    bne fail
    orr r4, r4, #8
    b auxv
end_auxv:
    cmp r4, #31
    bne fail
    sub sp, sp, #512

    @ Versioned kuser helpers and TPIDRURO share the per-thread TLS value.
    mov r10, #2
    ldr r9, =0xffff0ffc
    ldr r0, [r9]
    cmp r0, #5
    blo fail
    mov r0, sp
    ldr r7, =0xf0005
    svc #0
    sub r3, r9, #28
    blx r3
    cmp r0, sp
    bne fail
    mrc p15, 0, r1, c13, c0, 3
    cmp r1, sp
    bne fail
    mov r0, #4
    str r0, [sp]
    mov r1, #7
    mov r2, sp
    sub r8, r9, #60
    blx r8
    bcc fail
    cmp r0, #0
    bne fail
    ldr r0, [sp]
    cmp r0, #7
    bne fail
    mov r0, #4
    blx r8
    bcs fail
    cmp r0, #0
    beq fail

    @ cmpxchg64 takes pointers to the expected and desired 64-bit values.
    mov r10, #3
    mov r1, #2
    str r1, [sp, #4]
    mov r1, #7
    str r1, [sp, #8]
    mov r1, #2
    str r1, [sp, #12]
    mov r1, #41
    str r1, [sp, #16]
    mov r1, #43
    str r1, [sp, #20]
    add r0, sp, #8
    add r1, sp, #16
    mov r2, sp
    sub r3, r9, #156
    blx r3
    bcc fail
    ldr r0, [sp, #4]
    cmp r0, #43
    bne fail
    sub r3, r9, #92
    blx r3

    @ Verify the legacy and time64 copyout sizes, including the following word.
    mov r10, #4
    mvn r4, #0
    str r4, [sp, #8]
    mov r0, #1
    mov r1, sp
    movw r7, #263
    svc #0
    cmp r0, #0
    bne fail
    ldr r0, [sp, #8]
    cmp r0, r4
    bne fail
    mov r0, #1
    movw r7, #403
    svc #0
    cmp r0, #0
    bne fail
    ldr r0, [sp, #8]
    cmp r0, #0
    bne fail

    @ utsname.machine follows four 65-byte strings.
    mov r10, #5
    mov r0, sp
    mov r7, #122
    svc #0
    cmp r0, #0
    bne fail
    ldr r0, [sp, #260]
    ldr r1, =0x766d7261             @ "armv"
    cmp r0, r1
    bne fail
    ldr r0, [sp, #264]
    ldr r1, =0x00006c38             @ "8l"
    cmp r0, r1
    bne fail

    @ A lazy mmap2 must return a usable 32-bit address.
    mov r10, #6
    mov r0, #0
    mov r1, #0x100000
    mov r2, #3
    mov r3, #0x22
    mvn r4, #0
    mov r5, #0
    mov r7, #192
    svc #0
    cmn r0, #4096
    bcs fail
    str r10, [r0]
    ldr r1, [r0]
    cmp r1, r10
    bne fail
    mov r1, #0x100000
    mov r7, #91
    svc #0
    cmp r0, #0
    bne fail

    @ linux_dirent64 has the same ino, offset, reclen, type and name on both ABIs.
    mov r10, #9
    ldr r0, =root
    movw r1, #0x4000
    mov r2, #0
    mov r7, #5
    svc #0
    cmp r0, #0
    blt fail
    mov r6, r0
    mov r1, sp
    mov r2, #128
    mov r7, #217
    svc #0
    cmp r0, #24
    blt fail
    ldrh r0, [sp, #16]
    cmp r0, #24
    bne fail
    ldrb r0, [sp, #18]
    cmp r0, #4
    bne fail
    ldrb r0, [sp, #19]
    cmp r0, #46
    bne fail
    mov r0, r6
    mov r7, #6
    svc #0

    @ pread64 skips r3 and takes the offset from the aligned pair r4:r5.
    mov r10, #10
    ldr r0, =foreign
    mov r1, #0
    mov r2, #0
    mov r7, #5
    svc #0
    cmp r0, #0
    blt fail
    mov r6, r0
    mov r1, sp
    mov r2, #1
    mvn r3, #0
    mov r4, #4
    mov r5, #0
    mov r7, #180
    svc #0
    cmp r0, #1
    bne fail
    ldrb r0, [sp]
    cmp r0, #2
    bne fail
    mov r0, r6
    mov r7, #6
    svc #0

    @ A cross-class exec leaves the caller able to make another syscall.
    mov r10, #7
    ldr r0, =foreign
    mov r1, #0
    mov r2, #0
    mov r7, #11
    svc #0
    cmn r0, #8
    bne fail
success:
    mov r10, #0
fail:
    mov r0, r10
    mov r7, #1
    svc #0
@ A single boundary test, selected by argv[1].
boundary:
    ldr r1, [sp, #8]
    ldrb r1, [r1]
    sub sp, sp, #512
    cmp r1, #'r'
    beq test_range
    cmp r1, #'c'
    beq test_copy
    cmp r1, #'l'
    beq test_link
    cmp r1, #'f'
    beq test_futex
    cmp r1, #'k'
    beq test_locks
    cmp r1, #'o'
    beq test_open
    cmp r1, #'t'
    beq test_timer
    cmp r1, #'s'
    beq test_span
    cmp r1, #'m'
    beq test_mapping
    cmp r1, #'y'
    beq test_old_clock
    cmp r1, #'i'
    beq test_stat_time
    cmp r1, #'n'
    beq test_numbers
    b fail

test_range:
    @ A range crossing the ARM address limit must fail before the host sees bytes.
    mov r10, #11
    mov r0, #1
    mov r1, sp
    mvn r2, #0
    mov r7, #4
    svc #0
    cmn r0, #14
    bne fail
    b success

test_copy:
    mov r0, #1
    ldr r1, =_start
    movw r7, #403
    svc #0
    cmn r0, #14
    bne fail
    b success

test_link:
    mov r10, #12
    mvn r0, #99
    ldr r1, =link
    mov r2, sp
    mov r3, #8
    movw r7, #332
    svc #0
    cmp r0, #8
    bne fail
    mvn r0, #99
    ldr r1, =link
    mov r2, sp
    mvn r3, #0
    movw r7, #332
    svc #0
    cmn r0, #22
    bne fail
    b success

test_futex:
    mov r0, sp
    mov r1, #129
    mov r2, #1
    mov r7, #240
    svc #0
    cmp r0, #0
    bne fail

    @ A time32 timeout occupies only two words. Poison the following word so
    @ a time64 reader would reject the fractional seconds before comparing.
    mov r0, #0
    str r0, [sp]
    str r0, [sp, #4]
    mvn r0, #0
    str r0, [sp, #8]
    mov r0, sp
    mov r1, #128
    mov r2, #1
    mov r3, sp
    mov r7, #240
    svc #0
    cmn r0, #11
    bne fail
    b success

test_locks:
    mvn r0, #0
    mov r1, #5
    mov r7, #55
    svc #0
    cmn r0, #9
    bne fail
    mov r0, #1
    movw r1, #65535
    svc #0
    cmn r0, #22
    bne fail
    mov r0, #1
    mov r1, #36
    svc #0
    cmn r0, #22
    bne fail
    @ F_GETLK uses a 16-byte flock, including a signed 32-bit length.
    mov r0, #0
    str r0, [sp]
    mov r0, #8
    str r0, [sp, #4]
    mvn r0, #3
    str r0, [sp, #8]
    mov r0, #1
    mov r1, #5
    mov r2, sp
    svc #0
    cmp r0, #0
    bne fail
    ldrh r0, [sp]
    cmp r0, #2
    bne fail
    b success

test_open:
    @ A valid descriptor without O_LARGEFILE retains its caller's choice.
    mov r10, #13
    ldr r0, =foreign
    mov r1, #0
    mov r7, #5
    svc #0
    mov r6, r0
    mov r1, #3
    mov r7, #55
    svc #0
    tst r0, #0x20000
    bne fail
    mov r0, r6
    mov r7, #6
    svc #0

    ldr r0, =big
    mov r1, #0
    mov r7, #5
    svc #0
    cmn r0, #75
    bne fail
    ldr r0, =big
    movw r1, #0x201
    svc #0
    cmn r0, #75
    bne fail
    ldr r0, =big
    mov r1, #0x20000
    svc #0
    cmp r0, #0
    blt fail
    mov r1, #3
    mov r7, #55
    svc #0
    tst r0, #0x20000
    beq fail
    b success

test_timer:
    @ time64 reads seconds and nanoseconds, ignoring the high padding word.
    mov r10, #14
    mov r0, #0
    str r0, [sp]
    str r0, [sp,#4]
    str r0, [sp,#8]
    mvn r1, #0
    str r1, [sp,#12]
    mov r1, #0
    mov r2, sp
    mov r3, #0
    movw r7, #407
    svc #0
    cmp r0, #0
    bne fail
    b success

test_span:
    @ Host read into an RX segment must leave the input available.
    mov r0, #0
    ldr r1, =foreign
    mov r2, #1
    mov r7, #3
    svc #0
    cmn r0, #14
    bne fail
    mov r0, #0
    mov r1, sp
    svc #0
    cmp r0, #1
    bne fail
    b success

test_mapping:
    ldr r0, =foreign
    mov r1, #0
    mov r7, #5
    svc #0
    cmp r0, #0
    blt fail
    mov r6, r0
    mov r0, #0
    mov r1, #4096
    mov r2, #1
    mov r3, #2
    mov r4, r6
    mvn r5, #0
    mov r7, #192
    svc #0
    cmn r0, #75
    bne fail
    mov r0, r6
    mov r7, #6
    svc #0
    b success

@ Both legacy copyouts must fail before writing even the first word.
test_old_clock:
    mov r0, #0
    movw r7, #263
    b overflow_copyout
test_stat_time:
    ldr r0, =foreign
    mov r7, #195
overflow_copyout:
    mov r1, sp
    mov r4, #73
    str r4, [r1]
    svc #0
    cmn r0, #75
    bne fail
    ldr r0, [sp]
    cmp r0, r4
    bne fail
    b success

test_numbers:
    @ getpgrp is the group getpgid(0) names.
    mov r10, #15
    mov r7, #65
    svc #0
    mov r4, r0
    cmp r4, #0
    ble fail
    mov r0, #0
    mov r7, #132
    svc #0
    cmp r0, r4
    bne fail
    mov r10, #16
    @ setrlimit takes two words, and all ones is infinity.
    mov r0, #1
    str r0, [sp]
    mvn r0, #0
    str r0, [sp, #4]
    mov r0, #4
    mov r1, sp
    mov r7, #75
    svc #0
    cmp r0, #0
    bne fail
    mov r0, #4
    add r1, sp, #8
    mov r7, #191
    svc #0
    cmp r0, #0
    bne fail
    ldrd r0, r1, [sp, #8]
    cmp r0, #1
    bne fail
    cmn r1, #1
    bne fail
    mov r10, #17
    @ The interval of the round robin is two words: the third one stays.
    mov r4, #73
    str r4, [sp, #8]
    mov r0, #0
    mov r1, sp
    mov r7, #161
    svc #0
    cmp r0, #0
    bne fail
    ldr r0, [sp, #8]
    cmp r0, r4
    bne fail
    mov r10, #18
    @ A sigevent has the signal after a value of one word: SIGALRM.
    mov r0, #0
    str r0, [sp]
    str r0, [sp, #8]
    mov r0, #14
    str r0, [sp, #4]
    mov r0, #1
    mov r1, sp
    add r2, sp, #64
    mov r7, #257
    svc #0
    cmp r0, #0
    bne fail
    mov r0, #0
    str r0, [sp]
    str r0, [sp, #4]
    str r0, [sp, #12]
    mov r0, #1000
    str r0, [sp, #8]
    ldr r0, [sp, #64]
    mov r1, #0
    mov r2, sp
    mov r3, #0
    mov r7, #258
    svc #0
    cmp r0, #0
    bne fail
    ldr r0, [sp, #64]
    add r1, sp, #16
    mov r7, #259
    svc #0
    cmp r0, #0
    bne fail
    @ The value left is some of the 1000 s: not 0 and no more.
    ldr r0, [sp, #24]
    ldr r1, [sp, #28]
    orrs r2, r0, r1
    beq fail
    movw r1, #1000
    cmp r0, r1
    bgt fail
    @ The strings of argv and envp follow one another.
    mov r10, #19
    ldr r0, [sp, #516]
    ldr r1, [sp, #520]
    add r0, r0, #6                  @ "guest"
    cmp r0, r1
    bne fail
    ldr r0, [sp, #528]
    add r1, r1, #8                  @ "numbers"
    cmp r0, r1
    bne fail
    b success

root:
    .asciz "/"
link:
    .asciz "/link"
big:
    .asciz "/big"
foreign:
    .asciz "/foreign"
