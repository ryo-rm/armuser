#![forbid(unsafe_code)]

use crate::answer::Halt;
use crate::guest::{GuestAddr, GuestMem};
use alloc::collections::VecDeque;
use armuser_linux_logic::io::Buffer;

impl GuestMem {
    // Both pieces of a wrapped queue must fit the same checked span.
    pub(crate) fn put_pipe(&mut self, dst: Buffer, bytes: &VecDeque<u8>) -> Result<(), Halt> {
        self.span_mut(GuestAddr::new(dst.addr).range(dst.len)?, |span| {
            let (head, tail) = bytes.as_slices();
            let first = head.len().min(span.len());
            let put = head.get(..first).zip(tail.get(..span.len().abs_diff(first)));
            let copied = put.and_then(|(h, t)| span.copy_from(0, h).and_then(|()| span.copy_from(first, t)));
            (copied, if copied.is_some() { dst.len } else { 0 })
        })?
        .ok_or_else(|| Halt::internal("pipe read exceeds the planned span"))
    }
}
