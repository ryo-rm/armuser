ENTRY(_start)
PHDRS { text PT_LOAD FLAGS(5); data PT_LOAD FLAGS(6); }
SECTIONS {
    . = 0x10000;
    .text : { *(.text*) } :text
    . = 0x20000;
    .data : { *(.data*) } :data
    /DISCARD/ : { *(.note*) *(.comment*) }
}
