// The contents a run asks its embedder for (linux.h, "Fetch"; host.h, "Fetch first"): the value by which a page source or the host says that
// contents are not at hand, the list of what a step wants, the entry points that read the list, and what a system call names before it runs.
//
// How a step is kept whole. Every place that calls the page source knows in which of three ways an answer of ARMU_HOST_FETCH_FIRST is taken:
//   naming   the step has done nothing yet and can be made again: the pages go on the list of what the step wants (an instruction that
//            touched a page, the buffers a system call names before its handler runs, the frame of a signal before the signal is taken);
//   lenient  a handler that moves bytes in pieces and answers a short count where a piece cannot be reached (read, write and their kin):
//            the access fails as one outside guest memory does, and the call answers what it moved, which is at least the first piece,
//            because that one was named;
//   strict   everything else, a handler above all: the call has begun and is not made again, so the run stops and names the call and the
//            pages. A source that answers at once never comes here.
// The system call rows describe the buffers to fetch before dispatch.
// The naming runs for every system call of a run that has a page source, whether or not the source ever answers ARMU_HOST_FETCH_FIRST: the
// first such answer may come in the middle of a handler, and only what was named before keeps that call whole. For a source that answers
// at once it brings in what the handler would have brought in, a moment earlier. A run without a page source skips it by one test.
use crate::guest::GuestMem;
use crate::host::ARMU_HOST_SEEK_CUR;
use crate::{shared_of, ArmuLinux, Proc, PAGE};
use armuser_core::ffi::{ARMU_ERR_ARG, ARMU_ERR_BUSY, ARMU_OK};
use armuser_linux_logic::args::Args;
use core::cell::{Cell, RefCell};
use core::ffi::c_void;

use crate::answer::Halt;
use crate::guest::GuestAddr;
mod prefetch;
mod requests;
mod retry;
pub use requests::*;
pub(crate) use retry::Completion;
// What a system call may touch in guest memory, as its arguments say (linux.h, "Fetch": "buffers named by the arguments" and "buffers found
// only by reading guest memory"). The numbers are indexes of the arguments x0 to x5. Every form only reads: it brings pages in, or puts
// them on the list of the step, and changes nothing else, so a call whose pages are not at hand has not begun.
#[derive(Clone, Copy)]
pub(crate) enum Named {
    // `bytes` bytes at the address in the argument: a structure, a word, an array of fixed size.
    Bytes(u8, u64),
    // As many units of `unit` bytes at the address in the first argument as the second argument says.
    Sized(u8, u8, u64),
    // As many bytes at the address in the first argument as the second argument says, but at most the limit the call itself puts on what
    // it touches: a large count of the guest names no more than the handler uses.
    Capped(u8, u8, u64),
    // The buffer of a call that moves bytes in pieces and answers what it moved (the count is the second argument): the first piece is
    // named, and the call is lenient about the pieces after it.
    Io(u8, u8),
    // A NUL-terminated string of at most PATH_MAX bytes.
    Str(u8),
    // A buffer whose length is the 32-bit word the second argument points at, which the call reads and writes (a socket address).
    LenAt(u8, u8),
    // A vector of iovec (the address and the count of its elements) and the first piece of each buffer it points at. Lenient.
    Iov(u8, u8),
    // A msghdr: the structure, its name, its control buffer, its vector and the first piece of each buffer of the vector. Lenient.
    Msg(u8),
    // A vector of mmsghdr and what each msghdr of it names. Lenient.
    Mmsg(u8, u8),
    // What only the call knows how to find: it reads as the handler will, and writes nothing.
    By(fn(&Proc, &Args)),
}

// The reason a run stops with when a page that a call needed was not at hand and the call had not named it.
pub(crate) fn not_named(who: &str, block: u32, page: u32, count: u32) -> String {
    format!("page source: block {}, page {}, count {} answered ARMU_HOST_FETCH_FIRST for pages that {} did not name before it began, so it cannot be made again (linux.h, \"Fetch\")", block, page, count, who)
}

// The reason a run stops with when a host function answered ARMU_HOST_FETCH_FIRST to a call that cannot be made again.
pub(crate) fn file_not_taken(call: &str, hfd: i32, path: &[u8]) -> String {
    format!(
        "{}: the host answered ARMU_HOST_FETCH_FIRST for host fd {} ({}) where the call cannot be made again (linux.h, \"Fetch\")",
        call,
        hfd,
        String::from_utf8_lossy(path)
    )
}

use Named::By;

pub(crate) const TIMESPEC: u64 = 16;
pub(crate) const PSELECT6: &[Named] = &[By(Proc::name_pselect6)];
pub(crate) const FUTEX: Named = By(Proc::name_futex);
pub(crate) const CLONE3: Named = By(|p, a| p.name_clone3(a[0], a[1]));
pub(crate) const PRCTL: Named = By(|p, a| {
    let mut args = *a;
    args[0] = u64::from(armuser_linux_logic::args::uint(args[0]));
    p.name_prctl(&args);
});
