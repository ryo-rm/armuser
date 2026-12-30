ENTRY(locks)
SECTIONS {
    .text 0x10000 : { *(.text.entry) *(.text*) }
    .rodata : { *(.rodata*) }
}
