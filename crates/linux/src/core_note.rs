#![forbid(unsafe_code)]
// The note of armuser in a core file (include/armuser/diagnostics.h, "Core file", ARMU_LINUX_CORE_NOTE): what a standard core does not hold and a
// run started from the core needs to go on as the run that wrote it would have. The writer (dump.rs) encodes it; resume.rs decodes it, as
// untrusted input: every count and length is checked against the descriptor, and a note that does not parse is refused.
//
// The layout, little endian. A header of `size` bytes (104 in versions 1 and 2), then records, each a u32 tag, a u32 length and the payload padded to 8.
// A reader takes the members of the header it knows and skips the rest of it, and skips records of tags it does not know: a later version adds
// members at the end of the header and new tags, and changes none.
use crate::place::{Place, State};
use crate::report::{ExecLayout, Seg};
use crate::syscall::calls::identity_state::{self, Caps, Cred};
use crate::{ArmuLinux, File, Proc};
use alloc::rc::Rc;
use armuser_elf::ArmuElfImage;
pub(crate) use armuser_linux_logic::core_note::FileNote;
use armuser_linux_logic::core_note::{Bound, FdNote, Input, SigInfoNote, ThreadNote, NAME, NOTE};
mod decode;
mod encode;
pub(crate) use decode::decode;
pub(crate) use encode::encode;

/// The name of the note.
pub(crate) const NOTE_NAME: &[u8] = b"ARMUSER";
/// Its type.
pub(crate) const NOTE_TYPE: u32 = 0x4152_4d55;
const VERSION: u32 = 2;
const HEADER: usize = 104;
// The most entries of a list the decoder keeps: what a process of the layer has, so that a note makes no more of them than a run does.
// A mapping is at most one range, and the heap and the stack are cut where a mapping's protection is.
const THREADS: Bound = Bound::new(crate::proc::MAX_TASKS);
const MAPPINGS: Bound = Bound::new(crate::guest::MAX_AREAS);
const GUARDS: Bound = Bound::new(2 * crate::guest::MAX_AREAS);
const FILES: Bound = Bound::new(crate::syscall::MAX_FDS);
const INFOS: Bound = Bound::new(64 * (crate::proc::MAX_TASKS + 1));
// Lists of pairs grow only to what their bytes hold. resume/validate.rs compares them with the process and its memory.
const PAIRS: Bound = Bound::new(NOTE.most() / 16);

// The flags of the header.
pub(crate) const F_NO_NEW_PRIVS: u32 = 1;
pub(crate) const F_THP_DISABLE: u32 = 2;
pub(crate) const F_EXECED: u32 = 4;
pub(crate) const F_MONOTONIC_PASSTHROUGH: u32 = 8;
// What the process had that a run started from the core does not carry: such a core is refused by name.
pub(crate) const F_TIMERS: u32 = 1 << 8;
pub(crate) const F_SHARED: u32 = 1 << 9;
pub(crate) const F_VFORK: u32 = 1 << 10;
pub(crate) const F_QUEUED: u32 = 1 << 11;
pub(crate) const F_CHILDREN: u32 = 1 << 12;
pub(crate) const F_NAMELESS: u32 = 1 << 13;

const T_THREAD: u32 = 1;
const T_SIGACTIONS: u32 = 2;
const T_SIGINFO: u32 = 3;
const T_CWD: u32 = 4;
const T_MAPS: u32 = 5;
const T_VM: u32 = 6;
const T_RANGES: u32 = 7;
const T_TAKEN: u32 = 8;
const T_LAZY: u32 = 9;
const T_LENT: u32 = 10;
const T_FILE: u32 = 11;
const T_FD: u32 = 12;
const T_SCHED: u32 = 13;
const T_CLOCK: u32 = 14;
const T_GUARDS: u32 = 15;
const T_CAPS: u32 = 16;
const T_JOB: u32 = 17;
const T_TASKS: u32 = 18;
const T_LAYOUT: u32 = 19;

// The kinds of an open file.
pub(crate) const K_UNCARRIED: u32 = 0; // an eventfd, an epoll set, a socket or another file of a group's kind
pub(crate) const K_STREAM: u32 = 1; // a stream of the host (the standard streams)
pub(crate) const K_HOST: u32 = 2; // a file the layer opened by its path
pub(crate) const K_PIPE: u32 = 3; // an end of a pipe

/// What the note holds, decoded.
#[derive(Default)]
pub(crate) struct RunNote {
    pub version: u32,
    pub stop: Option<crate::proc::StopSignal>,
    pub memory_bytes: u64,
    pub pid: i64,
    pub ppid: i64,
    pub pgid: i64,
    pub sid: i64,
    pub next_pid: i64,
    pub tasks: Option<crate::proc::TaskStats>,
    pub uid: u32,
    pub gid: u32,
    pub umask: u32,
    pub flags: u32,
    pub caps: Option<Caps>,
    pub brk_lo: u64,
    pub brk: u64,
    pub stack_lo: u64,
    pub pending: u64,
    pub image: ArmuElfImage,
    pub layout: ExecLayout,
    pub threads: Vec<ThreadNote>,
    pub sigactions: Option<Vec<u8>>,
    pub infos: Vec<SigInfoNote>,
    pub cwd: Vec<u8>,
    pub maps: Vec<(u64, u64)>,
    pub vm: Vec<(u64, Seg)>,
    pub guards: Vec<(u64, u64, u64)>, // start, end and bits (guest/guards.rs)
    pub ranges: [Vec<(u64, u64)>; 5], // filed, shared, shared_ro, dontfork, wipefork
    pub taken: Vec<(u64, u64)>,
    pub lazy: Vec<(u64, u64)>,
    pub lent: Vec<(u64, u32)>,
    pub files: Vec<FileNote>,
    pub fds: Vec<FdNote>,
    pub sched: [u64; 6], // stretch, turn_ran, stretch_left, waiting, calls, turn
    pub futex_seq: u64,
    // The monotonic clock of the guest when the core was written, the cpu time of the process, and its interval timers on those clocks.
    pub clock: Option<(i64, u64)>,
    pub elapsed_ns: i64,
    pub itimer: Option<(i64, i64)>,
    pub cpu_itimer: [Option<(u64, u64)>; 2],
}

#[test]
fn version_one_layout_does_not_supply_task_counters() {
    let mut note = Vec::new();
    note.extend_from_slice(&u32::try_from(HEADER).unwrap().to_le_bytes());
    note.extend_from_slice(&1u32.to_le_bytes());
    note.resize(HEADER, 0);
    note.extend_from_slice(&18u32.to_le_bytes());
    note.extend_from_slice(&64u32.to_le_bytes());
    for v in [1u64, 100, 3, 4, 5, 6, 7, 8] {
        note.extend_from_slice(&v.to_le_bytes());
    }
    let decoded = decode(&note).unwrap();
    assert_eq!(decoded.layout.code, (1, 100));
    assert_eq!(decoded.layout.env_end, 8);
    assert!(decoded.tasks.is_none());
    note[4..8].copy_from_slice(&VERSION.to_le_bytes());
    assert!(decode(&note).is_none());
}

// Harnesses for the Kani verifier (the `rust-proofs` job of `.github/workflows/ci.yml` runs them). decode as a whole is too large for the
// verifier to finish in minutes; its every read is one of Input, proved here for all inputs. Assumed: usize is 64 bits.
#[cfg(kani)]
mod proofs {
    use super::*;

    // Input, on a descriptor of at most 24 bytes of any content at any position, for a field or record of any length (also one past 2^64 with the
    // position): no panic and no overflow, the position stays inside the descriptor, take gives exactly the bytes asked for and moves past
    // them or refuses and stays, and pad moves to the next multiple of 8 or to the end. That decode's loop of records moves forward on each
    // iteration, and so returns, is not proved here: it follows from how decode calls these, which the harness does not see.
    #[kani::proof]
    #[kani::unwind(26)]
    fn every_read_of_a_descriptor_stays_inside_it() {
        let b: [u8; 24] = kani::any();
        let (len, at, n): (usize, usize, usize) = (kani::any(), kani::any(), kani::any());
        kani::assume(len <= 24 && at <= len);
        let mut r = Input::new(&b[..len]);
        assert!(r.take(at).is_some());
        if kani::any() {
            match r.take(n) {
                Some(s) => assert!(s.len() == n && r.position() == at + n && s.as_ptr() == b[at..].as_ptr()),
                None => assert!(r.position() == at && n > len - at),
            }
        } else {
            let moved = r.pad();
            assert!(moved.is_some() && r.position() == at.next_multiple_of(8).min(len));
        }
        assert!(r.position() <= len);
        kani::cover!(r.position() == 24 && at == 17);
    }
}
