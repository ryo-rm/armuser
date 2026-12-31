// The hostile cases of the fields of a core file, one row a field: each changes that field alone in a core the layer wrote
// (tests/unit/linux/core_hostile.cpp) and names the answer of the start. A run that starts must end within the bounds of that file.
//
// ARMUSER_FIELD(tag, record, offset, width, value, answer): the field at offset of the payload of a record of the note ARMUSER (tag 0: its header).
// record is the index among the records of the tag, or 100 + k for the first file of kind k. The offsets are those of the first entry of a list;
// offset 89 of a file is the first byte of the bytes of a pipe, after its path.
ARMUSER_FIELD(0, 0, 0, 4, 0xffffffff, ARMU_ERR_FORMAT)              // the size of the header
ARMUSER_FIELD(0, 0, 4, 4, 0, ARMU_ERR_FORMAT)                       // the version
ARMUSER_FIELD(0, 0, 8, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)      // memory_bytes
ARMUSER_FIELD(0, 0, 16, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // pid
ARMUSER_FIELD(0, 0, 24, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // ppid
ARMUSER_FIELD(0, 0, 32, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // pgid
ARMUSER_FIELD(0, 0, 40, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // sid
ARMUSER_FIELD(0, 0, 48, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // next_pid
ARMUSER_FIELD(0, 0, 56, 4, 1, ARMU_ERR_FORMAT)                      // uid
ARMUSER_FIELD(0, 0, 60, 4, 1, ARMU_ERR_FORMAT)                      // gid
ARMUSER_FIELD(0, 0, 64, 4, 0xffffffff, ARMU_OK)                     // umask: its permission bits
ARMUSER_FIELD(0, 0, 68, 4, 0xffffffff, ARMU_ERR_UNIMPL)             // flags: what a start does not carry, by name
ARMUSER_FIELD(0, 0, 72, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // brk_lo
ARMUSER_FIELD(0, 0, 80, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // brk
ARMUSER_FIELD(0, 0, 88, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // stack_lo
ARMUSER_FIELD(0, 0, 96, 8, 0xffffffffffffffff, ARMU_OK)             // the pending signals of the process
ARMUSER_FIELD(1, 0, 0, 8, 0, ARMU_ERR_FORMAT)                       // thread: tid
ARMUSER_FIELD(1, 0, 8, 8, 0xffffffffffffffff, ARMU_OK)              // sigmask, without SIGKILL and SIGSTOP
ARMUSER_FIELD(1, 0, 16, 8, 0xffffffffffffffff, ARMU_OK)             // pending
ARMUSER_FIELD(1, 0, 24, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // the alternate signal stack, at an address with no size
ARMUSER_FIELD(1, 0, 32, 8, 0xffffffffffffffff, ARMU_OK)             // its size
ARMUSER_FIELD(1, 0, 40, 8, 0xffffffffffffffff, ARMU_OK)             // clear_child_tid
ARMUSER_FIELD(1, 0, 48, 8, 0xffffffffffffffff, ARMU_OK)             // the robust list
ARMUSER_FIELD(1, 0, 56, 4, 1, ARMU_ERR_UNIMPL)                      // the wait it cannot redo
ARMUSER_FIELD(1, 0, 60, 4, 0xffffffff, ARMU_OK)                     // padding
ARMUSER_FIELD(1, 0, 64, 16, 0xffffffffffffffff, ARMU_OK)            // comm, cut to 15 bytes and a NUL
ARMUSER_FIELD(1, 0, 80, 8, 0xffffffffffffffff, ARMU_OK)             // image: entry
ARMUSER_FIELD(1, 0, 88, 8, 0xffffffffffffffff, ARMU_OK)             // phdr
ARMUSER_FIELD(1, 0, 96, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // lo, above hi
ARMUSER_FIELD(1, 0, 104, 8, 0xffffffffffffffff, ARMU_OK)            // hi
ARMUSER_FIELD(1, 0, 112, 8, 0xffffffffffffffff, ARMU_OK)            // base
ARMUSER_FIELD(1, 0, 120, 2, 0xffff, ARMU_OK)                        // phent
ARMUSER_FIELD(1, 0, 122, 2, 0xffff, ARMU_OK)                        // phnum
ARMUSER_FIELD(1, 0, 124, 1, 0xff, ARMU_OK)                          // pie
ARMUSER_FIELD(1, 0, 125, 1, 0xff, ARMU_OK)                          // exec_stack
ARMUSER_FIELD(1, 0, 126, 1, 0xff, ARMU_OK)                          // has_tls
ARMUSER_FIELD(1, 0, 127, 1, 0xff, ARMU_OK)                          // has_interp
ARMUSER_FIELD(2, 0, 0, 2080, 0xffffffffffffffff, ARMU_OK)           // the signal actions, without those of SIGKILL and SIGSTOP
ARMUSER_FIELD(3, 0, 0, 4, 0xffffffff, ARMU_OK)                      // signal information: of a thread the process does not have
ARMUSER_FIELD(3, 0, 4, 4, 65, ARMU_ERR_FORMAT)                      // the signal
ARMUSER_FIELD(3, 0, 8, 4, 0xffffffff, ARMU_OK)                      // the three words
ARMUSER_FIELD(3, 0, 12, 4, 0xffffffff, ARMU_OK)
ARMUSER_FIELD(3, 0, 16, 4, 0xffffffff, ARMU_OK)
ARMUSER_FIELD(3, 0, 20, 4, 0xffffffff, ARMU_OK)                     // a tail
ARMUSER_FIELD(3, 0, 24, 16, 0xffffffffffffffff, ARMU_OK)            // the tail
ARMUSER_FIELD(4, 0, 0, 1, 0x61, ARMU_ERR_FORMAT)                    // the working directory, relative
ARMUSER_FIELD(5, 0, 0, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)      // a mapping: start
ARMUSER_FIELD(5, 0, 8, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)      // end
ARMUSER_FIELD(6, 0, 0, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)      // an area of the report: start
ARMUSER_FIELD(6, 0, 8, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)      // end
ARMUSER_FIELD(6, 0, 16, 8, 0xffffffffffffffff, ARMU_OK)             // offset
ARMUSER_FIELD(6, 0, 24, 4, 0xffffffff, ARMU_OK)                     // protection, shared and a name
ARMUSER_FIELD(6, 0, 28, 4, 0xffffffff, ARMU_ERR_FORMAT)             // the length of the name
ARMUSER_FIELD(6, 0, 32, 1, 0xff, ARMU_OK)                           // the name
ARMUSER_FIELD(7, 0, 0, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)      // ranges: the list
ARMUSER_FIELD(7, 0, 8, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)      // start, past its end
ARMUSER_FIELD(7, 0, 16, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // end, where the process has no mapping
ARMUSER_FIELD(8, 0, 0, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)      // taken pages: start
ARMUSER_FIELD(8, 0, 8, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)      // length
ARMUSER_FIELD(9, 0, 0, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)      // a lazy area: start
ARMUSER_FIELD(9, 0, 8, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)      // end
ARMUSER_FIELD(10, 0, 0, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // a lent page: its address in pages
ARMUSER_FIELD(10, 0, 8, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // its page of the block
ARMUSER_FIELD(15, 0, 0, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // a protected range: start, past its end
ARMUSER_FIELD(15, 0, 8, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // end, unaligned
ARMUSER_FIELD(15, 0, 16, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)    // its protection
ARMUSER_FIELD(11, 102, 0, 4, 0xffffffff, ARMU_ERR_UNIMPL)           // a file opened by its path: kind
ARMUSER_FIELD(11, 102, 4, 4, 0xffffffff, ARMU_ERR_FORMAT)           // status
ARMUSER_FIELD(11, 102, 8, 4, 0xffffffff, ARMU_ERR_FORMAT)           // the flags of the host
ARMUSER_FIELD(11, 101, 12, 4, 99, ARMU_ERR_FORMAT)                  // a stream: its descriptor of the host
ARMUSER_FIELD(11, 102, 16, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)  // the position
ARMUSER_FIELD(11, 102, 24, 8, 0xffffffffffffffff, ARMU_OK)          // the inode, which the start takes from the host
ARMUSER_FIELD(11, 102, 32, 8, 0xffffffffffffffff, ARMU_OK)          // the identity, taken from the host
ARMUSER_FIELD(11, 102, 40, 4, 0xffffffff, ARMU_OK)                  // its kind, taken from the host
ARMUSER_FIELD(11, 102, 44, 4, 0xffffffff, ARMU_OK)                  // the dots a directory read gave
ARMUSER_FIELD(11, 102, 48, 8, 0xffffffffffffffff, ARMU_OK)          // the device number, taken from the host
ARMUSER_FIELD(11, 102, 56, 8, 0xffffffffffffffff, ARMU_OK)          // the entries a directory read gave
ARMUSER_FIELD(11, 102, 64, 8, 0xffffffffffffffff, ARMU_OK)          // the cookie of a directory read
ARMUSER_FIELD(11, 103, 72, 4, 0xffffffff, ARMU_ERR_FORMAT)          // an end of a pipe: the pipe
ARMUSER_FIELD(11, 102, 76, 4, 0xffffffff, ARMU_ERR_FORMAT)          // the length of the path
ARMUSER_FIELD(11, 103, 80, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)  // the length of the bytes of a pipe
ARMUSER_FIELD(11, 102, 88, 1, 0x78, ARMU_ERR_FORMAT)                // the path, relative
ARMUSER_FIELD(11, 103, 89, 1, 0xff, ARMU_OK)                        // the bytes of a pipe
ARMUSER_FIELD(12, 0, 0, 4, 0xffffffff, ARMU_ERR_FORMAT)             // a descriptor: its number
ARMUSER_FIELD(12, 0, 4, 4, 0xffffffff, ARMU_OK)                     // close-on-exec
ARMUSER_FIELD(12, 0, 8, 4, 0xffffffff, ARMU_ERR_FORMAT)             // its file
ARMUSER_FIELD(12, 0, 12, 4, 0xffffffff, ARMU_OK)                    // padding
ARMUSER_FIELD(13, 0, 0, 8, 0xffffffffffffffff, ARMU_OK)             // the scheduler, each counter clamped
ARMUSER_FIELD(13, 0, 8, 8, 0xffffffffffffffff, ARMU_OK)
ARMUSER_FIELD(13, 0, 16, 8, 0xffffffffffffffff, ARMU_OK)
ARMUSER_FIELD(13, 0, 24, 8, 0xffffffffffffffff, ARMU_OK)            // the waiting turns, which start from none
ARMUSER_FIELD(13, 0, 32, 8, 0xffffffffffffffff, ARMU_OK)
ARMUSER_FIELD(13, 0, 40, 8, 0xffffffffffffffff, ARMU_OK)
ARMUSER_FIELD(13, 0, 48, 8, 0xffffffffffffffff, ARMU_OK)            // the sequence of the futex waits
ARMUSER_FIELD(13, 0, 56, 8, 0xffffffffffffffff, ARMU_OK)            // padding
ARMUSER_FIELD(14, 0, 0, 8, 0xffffffffffffffff, ARMU_OK)             // the monotonic clock, negative: none
ARMUSER_FIELD(14, 0, 8, 8, 0xffffffffffffffff, ARMU_ERR_FORMAT)     // the cpu time
ARMUSER_FIELD(14, 0, 16, 8, 0xffffffffffffffff, ARMU_OK)            // the interval timer, unset
ARMUSER_FIELD(14, 0, 24, 8, 0xffffffffffffffff, ARMU_OK)
ARMUSER_FIELD(14, 0, 32, 8, 0xffffffffffffffff, ARMU_OK)            // the timer of the cpu time of the process, unset
ARMUSER_FIELD(14, 0, 40, 8, 0xffffffffffffffff, ARMU_OK)
ARMUSER_FIELD(14, 0, 48, 8, 0xffffffffffffffff, ARMU_OK)            // the timer of the cpu time of the thread, unset
ARMUSER_FIELD(14, 0, 56, 8, 0xffffffffffffffff, ARMU_OK)
ARMUSER_FIELD(14, 0, 64, 8, 0xffffffffffffffff, ARMU_OK)            // which timers are set
ARMUSER_FIELD(14, 0, 72, 8, 0xffffffffffffffff, ARMU_OK)            // padding
//
// NOTE_FIELD(type, offset, width, count, stride, value, answer): count fields of width bytes, stride apart from offset, of the first note of a type of
// a core of another kernel (the note ARMUSER renamed). For NT_AUXV the offset is the type of the entry, whose value changes.
NOTE_FIELD(1, 12, 2, 1, 0, 0xffff, ARMU_OK)                         // NT_PRSTATUS: pr_cursig
NOTE_FIELD(1, 16, 8, 1, 0, 0xffffffffffffffff, ARMU_OK)             // pr_sigpend
NOTE_FIELD(1, 24, 8, 1, 0, 0xffffffffffffffff, ARMU_OK)             // pr_sighold, without SIGKILL and SIGSTOP
NOTE_FIELD(1, 32, 4, 1, 0, 0xffffffff, ARMU_ERR_FORMAT)             // a negative tid
NOTE_FIELD(1, 36, 4, 3, 4, 0xffffffff, ARMU_OK)                     // pr_ppid, pr_pgrp, pr_sid, which NT_PRPSINFO gives
NOTE_FIELD(1, 112, 8, 34, 8, 0xffffffffffffffff, ARMU_OK)           // x0 to x30, sp, pc and pstate (N, Z, C, V and DIT)
NOTE_FIELD(2, 0, 16, 32, 16, 0xffffffffffffffff, ARMU_OK)           // NT_FPREGSET: v0 to v31
NOTE_FIELD(2, 512, 4, 1, 0, 0xffffffff, ARMU_ERR_UNIMPL)            // fpsr, bits no cpu holds
NOTE_FIELD(2, 516, 4, 1, 0, 0xffffffff, ARMU_ERR_UNIMPL)            // fpcr
NOTE_FIELD(0x401, 0, 8, 1, 0, 0xffffffffffffffff, ARMU_OK)          // NT_ARM_TLS: tpidr_el0
NOTE_FIELD(3, 24, 4, 1, 0, 0x7fffffff, ARMU_ERR_FORMAT)             // NT_PRPSINFO: pr_pid, past pid_max
NOTE_FIELD(3, 28, 4, 1, 0, 0xffffffff, ARMU_ERR_FORMAT)             // pr_ppid
NOTE_FIELD(3, 32, 4, 1, 0, 0xffffffff, ARMU_ERR_FORMAT)             // pr_pgrp
NOTE_FIELD(3, 36, 4, 1, 0, 0xffffffff, ARMU_ERR_FORMAT)             // pr_sid
NOTE_FIELD(3, 40, 16, 1, 0, 0xffffffffffffffff, ARMU_OK)            // pr_fname
NOTE_FIELD(3, 56, 80, 1, 0, 0xffffffffffffffff, ARMU_OK)            // pr_psargs
NOTE_FIELD(0x46494c45, 0, 8, 1, 0, 0xffffffffffffffff, ARMU_ERR_FORMAT)  // NT_FILE: the count
NOTE_FIELD(0x46494c45, 8, 8, 1, 0, 0xffffffffffffffff, ARMU_ERR_FORMAT)  // the page size
NOTE_FIELD(0x46494c45, 16, 8, 1, 0, 0xffffffffffffffff, ARMU_ERR_FORMAT) // a mapping: start
NOTE_FIELD(0x46494c45, 24, 8, 1, 0, 0xffffffffffffffff, ARMU_ERR_FORMAT) // end
NOTE_FIELD(0x46494c45, 32, 8, 1, 0, 0xffffffffffffffff, ARMU_ERR_FORMAT) // offset in pages
NOTE_FIELD(0x46494c45, 40, 1, 1, 0, 0x78, ARMU_OK)                  // the name
NOTE_FIELD(6, 3, 8, 1, 0, 0xffffffffffffffff, ARMU_OK)              // NT_AUXV: AT_PHDR
NOTE_FIELD(6, 4, 8, 1, 0, 0xffffffffffffffff, ARMU_OK)              // AT_PHENT
NOTE_FIELD(6, 5, 8, 1, 0, 0xffffffffffffffff, ARMU_OK)              // AT_PHNUM
NOTE_FIELD(6, 7, 8, 1, 0, 0xffffffffffffffff, ARMU_OK)              // AT_BASE
NOTE_FIELD(6, 9, 8, 1, 0, 0xffffffffffffffff, ARMU_OK)              // AT_ENTRY
