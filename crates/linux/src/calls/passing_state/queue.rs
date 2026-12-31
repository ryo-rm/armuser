#![forbid(unsafe_code)]

use super::*;
use alloc::borrow::Cow;
use alloc::collections::VecDeque;
use armuser_linux_logic::io::byte_count;
use armuser_linux_logic::sockets::sends::Sends;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::syscall::calls) enum Fragment {
    First,
    More,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::syscall::calls) enum Credentials {
    Ignore,
    Report,
}

struct Segment {
    sends: Sends,
    cred: Option<Cred>,
    files: Vec<PassedFile>,
    packet: Option<Packet>,
}

#[derive(Default)]
pub(crate) struct Queue {
    bytes: VecDeque<u8>,
    segments: VecDeque<Segment>,
}

impl Queue {
    pub(crate) fn len(&self) -> usize {
        self.bytes.len()
    }
    // An empty message counts as something to receive.
    pub(crate) fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }
    // The number of messages, in a queue of messages.
    pub(crate) fn count(&self) -> usize {
        self.segments.len()
    }
    // What the queue holds of the budget: its bytes, and a fixed cost for each message.
    pub(crate) fn cost(&self) -> u64 {
        let messages = byte_count(self.segments.iter().filter(|s| s.packet.is_some()).count());
        byte_count(self.bytes.len()).saturating_add(messages.saturating_mul(crate::syscall::calls::packets_state::MESSAGE_COST))
    }
    pub(crate) fn first_len(&self) -> usize {
        self.segments.front().map_or(0, |s| s.sends.len)
    }
    // Taking ownership on an empty queue costs 0.46× native and 0.55× wasm32 for a 64 KiB round trip.
    fn append(&mut self, data: Cow<'_, [u8]>) {
        match data {
            Cow::Owned(bytes) if self.bytes.is_empty() => self.bytes = bytes.into(),
            Cow::Borrowed(bytes) => self.bytes.extend(bytes),
            Cow::Owned(bytes) => self.bytes.extend(bytes.as_slice()),
        }
    }
    pub(crate) fn push_packet(&mut self, data: Vec<u8>, Attachment { cred, files }: Attachment, packet: Packet) {
        let len = data.len();
        self.append(Cow::Owned(data));
        self.segments.push_back(Segment { sends: Sends::new(len), cred, files, packet: Some(packet) });
    }
    pub(crate) fn peek_packet(&self, skip: usize) -> Option<(Vec<u8>, Cred, Addr, Vec<Rc<File>>)> {
        let (s, offset) = self.at(skip)?;
        let from = s.packet.as_ref()?.from.clone();
        let bytes = self.window(skip, s.sends.len.saturating_sub(offset))?.into_owned();
        Some((bytes, s.cred.unwrap_or(NOBODY), from, s.files.iter().map(|f| f.file.clone()).collect()))
    }
    #[must_use]
    pub(crate) fn pop_packet(&mut self) -> Vec<PassedFile> {
        let Some(s) = self.segments.pop_front() else { return Vec::new() };
        self.bytes.drain(..s.sends.len.min(self.bytes.len()));
        s.files
    }
    // No bytes carry nothing: the files are given back. A continuation extends the previous send.
    #[must_use]
    pub(in crate::syscall::calls) fn push<'a>(
        &mut self,
        data: impl Into<Cow<'a, [u8]>>,
        Attachment { cred, files }: Attachment,
        fragment: Fragment,
    ) -> Vec<PassedFile> {
        let data = data.into();
        if data.is_empty() {
            return files;
        }
        let len = data.len();
        self.append(data);
        match self.segments.back_mut() {
            Some(last) if fragment == Fragment::More => last.sends.extend(len),
            Some(last) if last.files.is_empty() && files.is_empty() && last.cred == cred => last.sends.append(len),
            _ => self.segments.push_back(Segment { sends: Sends::new(len), cred, files, packet: None }),
        }
        Vec::new()
    }
    fn at(&self, mut skip: usize) -> Option<(&Segment, usize)> {
        for s in &self.segments {
            if skip == 0 || skip < s.sends.len {
                return Some((s, skip));
            }
            skip = skip.saturating_sub(s.sends.len);
        }
        None
    }
    // Descriptors and a change of credentials delimit a receive, also when a peek starts inside the queue.
    pub(in crate::syscall::calls) fn span(&self, credentials: Credentials, mut skip: usize) -> (usize, Option<Cred>) {
        let first = self.at(skip).and_then(|(s, _)| s.cred);
        let mut n = 0usize;
        for s in &self.segments {
            if skip >= s.sends.len {
                skip = skip.saturating_sub(s.sends.len);
                continue;
            }
            if credentials == Credentials::Report && s.cred != first {
                break;
            }
            n = n.saturating_add(s.sends.len.saturating_sub(skip));
            skip = 0;
            if !s.files.is_empty() {
                break;
            }
        }
        (n, Some(first.unwrap_or(NOBODY)))
    }
    // Borrowing until a read wraps costs 0.40× native and 0.37× wasm32 when shifting a full 64 KiB queue one byte at a time.
    pub(in crate::syscall::calls) fn window(&self, skip: usize, len: usize) -> Option<Cow<'_, [u8]>> {
        let (head, tail) = self.bytes.as_slices();
        if let Some(start) = skip.checked_sub(head.len()) {
            return Some(Cow::Borrowed(tail.get(start..)?.get(..len)?));
        }
        let first = head.get(skip..)?;
        if let Some(bytes) = first.get(..len) {
            return Some(Cow::Borrowed(bytes));
        }
        let rest = tail.get(..len.checked_sub(first.len())?)?;
        let mut bytes = Vec::with_capacity(len);
        bytes.extend_from_slice(first);
        bytes.extend_from_slice(rest);
        Some(Cow::Owned(bytes))
    }

    pub(crate) fn boundary(&self, n: usize) -> usize {
        let mut at = 0usize;
        for s in &self.segments {
            let room = n.saturating_sub(at);
            if room < s.sends.len {
                return at.saturating_add(s.sends.boundary(room));
            }
            at = at.saturating_add(s.sends.len)
        }
        at
    }

    #[must_use]
    pub(crate) fn take(&mut self, n: usize) -> Vec<PassedFile> {
        let mut n = n.min(self.bytes.len());
        self.bytes.drain(..n);
        let mut files = Vec::new();
        while n != 0 {
            let Some(first) = self.segments.front_mut() else { break };
            files.append(&mut first.files);
            if first.sends.len > n {
                first.sends.consume(n);
                break;
            }
            n = n.saturating_sub(first.sends.len);
            self.segments.pop_front();
        }
        files
    }
    // Gives the descriptors of the first message and leaves its bytes.
    #[must_use]
    pub(crate) fn detach(&mut self) -> Vec<PassedFile> {
        self.segments.front_mut().map(|s| core::mem::take(&mut s.files)).unwrap_or_default()
    }
    pub(crate) fn peek_files(&self, skip: usize, n: usize) -> Vec<Rc<File>> {
        let mut at = 0usize;
        let mut files = Vec::new();
        for s in &self.segments {
            if at >= skip.saturating_add(n) {
                break;
            }
            at = at.saturating_add(s.sends.len);
            if at > skip {
                files.extend(s.files.iter().map(|f| f.file.clone()));
            }
        }
        files
    }
    pub(super) fn files(&self) -> impl Iterator<Item = &Rc<File>> {
        self.segments.iter().flat_map(|s| &s.files).map(|f| &f.file)
    }
    #[must_use]
    pub(crate) fn clear(&mut self) -> Vec<PassedFile> {
        self.bytes.clear();
        self.segments.drain(..).flat_map(|s| s.files).collect()
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        let files = self.clear();
        if let Some(state) = files.first().map(|f| f.file.host) {
            release(state.state(), files);
        }
    }
}

#[test]
fn windows_across_the_ring_boundary_preserve_the_queue() {
    let mut q = Queue::default();
    let _ = q.push(b"abcd".to_vec(), Attachment::default(), Fragment::First);
    let _ = q.take(3);
    let _ = q.push(&b"efg"[..], Attachment::default(), Fragment::First);
    assert_eq!(&*q.window(1, 2).unwrap(), b"ef");
    assert_eq!(&*q.window(0, 4).unwrap(), b"defg");
    assert_eq!(&*q.window(0, 1).unwrap(), b"d");
    assert_eq!(&*q.window(4, 0).unwrap(), b"");
    assert!(q.window(usize::MAX, 1).is_none());
    assert!(q.window(2, usize::MAX).is_none());
    assert_eq!(q.len(), 4);
}
