#![forbid(unsafe_code)]
use super::*;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Completion {
    Returned(i64),
    Interrupted,
}

// Only these calls can report AGAIN without a partial transfer or another committed effect.
const AGAIN_CALLS: &[&str] = &[
    "read",
    "pread64",
    "readv",
    "preadv",
    "preadv2",
    "write",
    "pwrite64",
    "writev",
    "pwritev",
    "pwritev2",
    "ftruncate",
    "truncate",
    "fallocate",
    "sendfile",
    "copy_file_range",
    "mmap",
    "madvise",
    "execve",
    "execveat",
];
// Those of them that answer the bytes they moved when the host fails after some: a short count, as a kernel may answer.
const SHORT_CALLS: &[&str] =
    &["read", "pread64", "readv", "preadv", "preadv2", "write", "pwrite64", "writev", "pwritev", "pwritev2", "sendfile", "copy_file_range"];

impl Proc {
    pub(crate) fn retry_file(&self, _nr: u64, result: Completion) -> Result<bool, String> {
        let again = result == Completion::Returned(i64::from(AGAIN));
        let fetch = &self.h.state().source.fetch;
        if fetch.restart.replace(false) {
            // The flag is set only by an ioctl that returned AGAIN with pages on the list: any other state is a layer fault, stopped by name.
            return if again && fetch.wanting() {
                Ok(true)
            } else {
                Err("ioctl: the host answered ARMU_HOST_FETCH_FIRST where the call cannot be made again (linux.h, \"Devices of the host\")"
                    .to_string())
            };
        }
        let Some((want, path)) = fetch.take_file() else { return Ok(false) };
        let name =
            crate::abi!(self, self.th.call.map_or("a system call", |c| c.name()), crate::syscall::syscall_name(_nr).unwrap_or("a system call"));
        // The file of the descriptor, unless the handler said which file it read (execve).
        let path = if path.is_empty() {
            self.fds.iter().filter_map(|fd| fd.file.as_ref()).find(|f| f.reopen && f.hfd.get() == want.hfd).map(|f| f.path()).unwrap_or_default()
        } else {
            path
        };
        if again && AGAIN_CALLS.contains(&name) {
            // host.h restricts the answer to a regular file opened by its path: for any other descriptor there is nothing to ask the embedder
            // to fetch, and the call would be made again for ever.
            if path.is_empty() {
                return Err(format!(
                    "host {} answered ARMU_HOST_FETCH_FIRST for host fd {}, which is no file opened by its path (host.h, \"Fetch first\")",
                    name, want.hfd
                ));
            }
            let mut want = want;
            if want.offset == AT_POSITION {
                // The position of the file, where the function did not say which: asked of the host now that the file is known to be one.
                want.offset = u64::try_from(self.h.seek(want.hfd, 0, ARMU_HOST_SEEK_CUR)).unwrap_or(0);
            }
            fetch.want_file(want, path, self.pid);
            return Ok(true);
        }
        if matches!(result, Completion::Returned(r) if r>0) && SHORT_CALLS.contains(&name) {
            return Ok(false);
        }
        Err(file_not_taken(name, want.hfd, &path))
    }

    // Closes the fd held for a call that was not made again (Wants::hold), unless it belongs to the host before a restore.
    pub(crate) fn close_held(&self) {
        let st = self.h.state();
        if let Some((hfd, _)) = st.source.fetch.release_held().filter(|&(_, at)| at == st.epoch.get()) {
            self.h.close(hfd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_read_consumes_the_pending_file_without_retry() {
        let shared = crate::host::Shared::new(Default::default());
        let h = shared.host();
        let proc = Proc::bare(h, 32 << 20, 0, 0, 32).unwrap();
        let fetch = &h.state().source.fetch;
        fetch.file(123, AT_POSITION, 42);
        assert_eq!(proc.retry_file(63, Completion::Returned(2)), Ok(false));
        assert!(!fetch.file_wanted());
        assert!(!fetch.wanting());
        fetch.file(123, AT_POSITION, 42);
        assert!(proc.retry_file(63, Completion::Returned(i64::from(AGAIN))).is_err());
        assert!(!fetch.file_wanted());
    }

    #[test]
    fn a_failed_ioctl_retry_does_not_leave_the_restart_flag_set() {
        let shared = crate::host::Shared::new(Default::default());
        let h = shared.host();
        let proc = Proc::bare(h, 32 << 20, 0, 0, 32).unwrap();
        let fetch = &h.state().source.fetch;
        fetch.again_ioctl();
        assert!(proc.retry_file(29, Completion::Returned(i64::from(AGAIN))).is_err());
        assert_eq!(proc.retry_file(29, Completion::Returned(i64::from(AGAIN))), Ok(false));
    }
}
