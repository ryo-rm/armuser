#![forbid(unsafe_code)]
use super::*;

impl Proc {
    // The NULL-terminated array of guest strings at addr (argv or envp). used counts their bytes and words against limit.
    pub(super) fn string_array(&self, addr: u64, used: &mut u64, limit: u64) -> Result<Vec<Vec<u8>>, Halt> {
        let mut out = Vec::new();
        if addr == 0 {
            return Ok(out); // Linux takes a null array as an empty one
        }
        loop {
            let at = byte_count(out.len())
                .checked_mul(crate::abi!(self, 4, 8))
                .and_then(|o| addr.checked_add(o))
                .and_then(|a| crate::abi!(self, self.mem.read_u32(a).map(u64::from), self.mem.read_u64(a)))
                .ok_or(Errno::EFAULT)?;
            if at == 0 {
                return Ok(out);
            }
            let s = self.string_max(at, MAX_ARG_STRLEN, E2BIG).map_err(Halt::from_error)?;
            *used = used.saturating_add(byte_count(s.len()).saturating_add(crate::abi!(self, 5, 9)));
            if *used > limit {
                return Err(Errno::E2BIG.into());
            }
            out.push(s);
        }
    }

    // The errno a kernel answers before it gives up the program that execve replaces, when the files cannot be started: ENOEXEC for what binfmt_elf does not
    // take (another machine, an object file, a header table that is not usable), and ENOMEM for an image that leaves no room in guest memory. What this
    // does not see, the loader finds as it goes and the run stops by name.
    fn exec_refusal(&self, elf: &dyn ElfSource, interp: Option<&dyn ElfSource>) -> Option<Halt> {
        let top = GUEST_LO.saturating_add(self.size);
        let stack_lo = top.saturating_sub(self.stack_size());
        let errno = |(code, _): (i32, &str)| {
            Halt::from(match code {
                armuser_core::ffi::ARMU_ERR_UNMAPPED => Errno::ENOMEM,
                armuser_core::ffi::ARMU_ERR_HOST => Errno::EIO,
                _ => Errno::ENOEXEC,
            })
        };
        let mut low_end = crate::abi!(self, return self.arm_exec_refusal(elf, interp, stack_lo).map(Halt::from_error), stack_lo);
        if let Some(file) = interp {
            let image = crate::interpreter_base(file, self.size, stack_lo).and_then(|base| armuser_elf::check_from(file, base)).map_err(errno);
            match image {
                Ok(i) if i.lo >= GUEST_LO && i.hi <= stack_lo => low_end = i.lo,
                Ok(_) => return Some(Errno::ENOMEM.into()),
                Err(e) => return Some(e),
            }
        }
        match crate::program_base(elf, self.size, low_end).and_then(|base| armuser_elf::check_from(elf, base)).map_err(errno) {
            Ok(i) if i.lo >= GUEST_LO && i.hi <= low_end => None,
            Ok(_) => Some(Errno::ENOMEM.into()),
            Err(e) => Some(e),
        }
    }

    // Reads all of the file once, so that one that is not at hand, or ends before its size, fails while there is a program to return to.
    // Err is the errno, negated.
    fn open_program(&self, path: &[u8]) -> Result<ProgramFile, i64> {
        let mut st = ArmuHostStat::default();
        let r = self.stat_path(path, 0, &mut st);
        if r < 0 {
            return Err(i64::from(r));
        }
        // What a regular file needs to run is search permission as its class says (execute for the owner, the group or the others, by the file-system ids),
        // and for the privileged any execute bit; no one may execute what is not a regular file.
        if st.mode & 0o170000 != 0o100000 || !self.permits_fs(&st, 1) {
            return Err(Errno::EACCES.negated());
        }
        if self.h.state().busy.borrow().written(st.ino) {
            return Err(Errno::ETXTBSY.negated());
        }
        let Some(len) = usize::try_from(st.size).ok().filter(|_| st.size <= self.size) else { return Err(Errno::ENOEXEC.negated()) };
        let (fetch, epoch) = (&self.h.state().source.fetch, self.h.state().epoch.get());
        // The call is made again after a fetch: the fd it was asked with is read from its start.
        let hfd = match fetch.take_held(path, epoch) {
            Some(hfd) if self.h.seek(hfd, 0, ARMU_HOST_SEEK_SET) == 0 => hfd,
            held => {
                if let Some(hfd) = held {
                    self.h.close(hfd);
                }
                self.h.open(path, ARMU_HOST_O_RDONLY, 0)
            }
        };
        if hfd < 0 {
            return Err(i64::from(hfd));
        }
        self.read_program(path, hfd, len)
    }

    fn read_program(&self, path: &[u8], hfd: i32, len: usize) -> Result<ProgramFile, i64> {
        let (fetch, epoch) = (&self.h.state().source.fetch, self.h.state().epoch.get());
        let mut head = vec![0u8; len.min(program::PIECE)];
        let mut after = Vec::new();
        let mut got = 0usize;
        while got < len {
            let into = match head.get_mut(got..).filter(|r| !r.is_empty()) {
                Some(rest) => rest,
                None => {
                    after.resize(program::PIECE, 0);
                    let n = len.saturating_sub(got).min(program::PIECE);
                    after.get_mut(..n).unwrap_or_default()
                }
            };
            let r = self.h.read(hfd, into);
            if r == crate::fetch::AGAIN {
                // The contents are not at hand (host.h, "Fetch first"): the call needs the whole file, and nothing was done yet. The fd stays
                // open, so that the embedder can look the request up by it.
                fetch.file_range(0, byte_count(len), Some(path));
                // An fd held for an earlier call that never came back is closed, unless it belongs to the host before a restore.
                if let Some((old, _)) = fetch.hold(hfd, epoch, path).filter(|&(_, at)| at == epoch) {
                    self.h.close(old);
                }
                return Err(i64::from(r));
            }
            if r < 0 {
                self.h.close(hfd);
                return Err(i64::from(r));
            }
            if r == 0 {
                break;
            }
            got = got.saturating_add(usize::try_from(r).unwrap_or(0));
        }
        head.truncate(got);
        Ok(ProgramFile::new(self.h, hfd, byte_count(got), head))
    }

    // The file of the interpreter that PT_INTERP of an ELF file names. A bad header is ENOEXEC. Two cases the layer does not implement are limits, by
    // the text of the execve row: a path that is not absolute (a kernel resolves it against the working directory) and an interpreter that is not ET_DYN
    // (it would be loaded at its link addresses, which may lie in the stack).
    pub(crate) fn interpreter_of(&self, elf: &dyn ElfSource) -> Result<Option<ProgramFile>, Refused> {
        if crate::arm_only!(self.skip_interpreter(elf)?, !program::head(elf, 4).starts_with(b"\x7fELF")) {
            return Ok(None);
        }
        let Some(path) = program::interpreter(elf).map_err(|()| Refused::Errno(Errno::ENOEXEC.negated()))? else { return Ok(None) };
        if path.first() != Some(&b'/') {
            return Err(Refused::Limit(LIMIT_RELATIVE_INTERPRETER));
        }
        let out = self.exec_path(&path).map_err(Refused::Errno)?;
        let file = self.open_program(&out).map_err(Refused::Errno)?;
        if program::headers_too_long(&file) {
            return Err(Refused::Errno(Errno::ENOEXEC.negated()));
        }
        if program::head(&file, 18).get(16..18) != Some(&[3, 0][..]) {
            return Err(Refused::Limit(LIMIT_STATIC_INTERPRETER));
        }
        Ok(Some(file))
    }

    // The absolute normalized path of the program a name of the program's own (the interpreter of a script or of an ELF file) gives, against the working
    // directory, looked up as a path of the guest is, with the search permission of what it goes through checked.
    pub(crate) fn exec_path(&self, name: &[u8]) -> Result<Vec<u8>, i64> {
        let path = self.resolve_name(i64::from(AT_FDCWD), name)?;
        self.follows(&path, true)?;
        Ok(path)
    }

    // The file that execve of the file at path runs: that file, or the interpreter its #! line names, with the arguments that one gets. given is the name
    // execve was given. Err is the file that cannot be run, as it was named, and the negative errno.
    pub(crate) fn program_of(&mut self, path: Vec<u8>, given: &[u8], args: Vec<Vec<u8>>) -> Result<Found, (Vec<u8>, i64)> {
        // A script names its interpreter on its first line, and the interpreter runs with that line's argument, the name of the script as it was given,
        // and the arguments after the first. The interpreter may itself be a script, up to a depth of 5 as in a kernel.
        let mut args = args;
        let mut path = path;
        let mut named = given.to_vec();
        let mut file = self.open_program(&path).map_err(|e| (named.clone(), e))?;
        // The name of the script, which its interpreter is given; after the first round the interpreter is the script.
        let mut script = given.to_vec();
        let mut depth = 0u8;
        let mut head = program::head(&file, 256);
        while head.starts_with(b"#!") {
            if depth >= 5 {
                return Err((named, Errno::ELOOP.negated()));
            }
            depth = depth.saturating_add(1);
            let Some((interpreter, argument)) = shebang(&head) else { return Err((named, Errno::ENOEXEC.negated())) };
            let mut rewritten = vec![interpreter.clone()];
            rewritten.extend(argument);
            rewritten.push(script);
            rewritten.extend(args.into_iter().skip(1));
            args = rewritten;
            named.clone_from(&interpreter);
            path = self.exec_path(&interpreter).map_err(|e| (named.clone(), e))?;
            file = self.open_program(&path).map_err(|e| (named.clone(), e))?;
            head = program::head(&file, 256);
            script = interpreter;
        }
        if !head.starts_with(b"\x7fELF") {
            return Err((named, Errno::ENOEXEC.negated()));
        }
        Ok((path, file, args))
    }

    // Whether the file at path has a set-user-id or set-group-id bit that would give ids the process does not have. A process that may not gain
    // privileges (no_new_privs) runs such a file with its own ids, as a kernel does.
    pub(crate) fn gives_ids(&self, path: &[u8]) -> bool {
        let mut st = ArmuHostStat::default();
        let ids = identity_state::creds(self);
        !self.no_new_privs
            && self.h.stat(path, 0, &mut st) >= 0
            && ((st.mode & 0o4000 != 0 && st.uid != ids[0].eff) || (st.mode & 0o2010 == 0o2010 && st.gid != ids[1].eff))
    }

    // The file a program was loaded from: /proc/PID/exe names it, and it is busy while it runs.
    pub(crate) fn started_from(&mut self, path: &[u8]) {
        self.exe = self.real_file(path).map_or_else(|| Rc::from(path), Rc::from);
        self.remember_image(self.image, self.exe.clone());
        let mut st = ArmuHostStat::default();
        self.program = (self.stat_path(path, 0, &mut st) >= 0).then(|| self.h.state().busy.borrow_mut().execute(st.ino, st.mtime_ns));
    }

    pub(crate) fn execve(&mut self, [addr, argv, envp, ..]: Args) -> Answer {
        let path = self.resolve_following(i64::from(AT_FDCWD), addr, true).map_err(Halt::from_error)?;
        let given = self.string(addr).unwrap_or_default();
        self.execute(path, given, [argv, envp])
    }

    pub(crate) fn execute(&mut self, path: Vec<u8>, given: Vec<u8>, [argv, envp]: [u64; 2]) -> Answer {
        // Both arrays share a quarter of the stack, including the pointers.
        let (mut used, limit) = (0u64, self.stack_size() / 4);
        let args = self.string_array(argv, &mut used, limit)?;
        let env = self.string_array(envp, &mut used, limit)?;
        let (path, file, args) = self.program_of(path, &given, args).map_err(|(_, e)| Halt::from_error(e))?;
        let interp = self.check_program(&path, &file)?;
        let fresh = self.replacement()?;
        let detached = self.discard_program(fresh);
        let source = interp.as_ref().map(|i| -> &dyn ElfSource { i });
        match self.exec(&file, source, &args, &env, Some(&given)) {
            Err((code, why)) if !file.unread() && !interp.as_ref().is_some_and(ProgramFile::unread) => {
                // This stop precedes detachment and the return of a borrowed space.
                let reason = if code == ARMU_ERR_NOMEM {
                    self.h.state().source.failure().map_or(ARMU_STOP_MEMORY, |(reason, _)| reason)
                } else {
                    ARMU_STOP_UNIMPLEMENTED
                };
                self.stop(reason, &format!("execve of {}: {}", String::from_utf8_lossy(&path), why));
                return Ok(0);
            }
            Err(_) => {
                // The old image is gone. Discard an outstanding fetch before ending this process.
                let _ = self.h.state().source.fetch.take_file();
                self.after = After::Exit(11);
            }
            Ok(()) => {
                self.execed = true;
                self.started_from(&path);
            }
        }
        self.segments_detached(&detached);
        if self.vforked != Vforked::No {
            self.vforked = Vforked::No;
            self.vfork_over = true;
        }
        Ok(0)
    }

    fn check_program(&self, path: &[u8], file: &ProgramFile) -> Result<Option<ProgramFile>, Halt> {
        let head = program::head(file, 256);
        if self.gives_ids(path) {
            return Err(self.limit_halt("execve", LIMIT_SETID, ""));
        }
        if head.starts_with(b"\x7fELF") && program::headers_too_long(file) {
            return Err(Errno::ENOEXEC.into());
        }
        let interp = match self.interpreter_of(file) {
            Ok(i) => i,
            Err(Refused::Errno(_)) if file.unread() => return Err(Errno::EIO.into()),
            Err(Refused::Errno(e)) => return Err(Halt::from_error(e)),
            Err(Refused::Limit(text)) => return Err(self.limit_halt("execve", text, "")),
        };
        if !head.starts_with(b"\x7fELF") {
            return Err(Errno::ENOEXEC.into());
        }
        let source = interp.as_ref().map(|i| -> &dyn ElfSource { i });
        if let Some(refusal) = self.exec_refusal(file, source) {
            if file.unread() || interp.as_ref().is_some_and(ProgramFile::unread) {
                return Err(Errno::EIO.into());
            }
            return Err(refusal);
        }
        Ok(interp)
    }

    fn replacement(&self) -> Result<Option<Box<Proc>>, Halt> {
        if self.vforked != Vforked::Borrows && !self.mem.paged() {
            return Ok(None);
        }
        let fresh = Proc::bare(self.h, self.size, self.uid, self.gid, self.code_chunk_insns).map_err(|_| Errno::ENOMEM)?;
        #[cfg(feature = "aarch32")]
        let fresh = {
            let mut fresh = fresh;
            self.inherit_abi(&mut fresh).map_err(Halt::from_error)?;
            fresh
        };
        Ok(Some(fresh))
    }

    fn discard_program(&mut self, fresh: Option<Box<Proc>>) -> Vec<u64> {
        let borrowing = self.vforked == Vforked::Borrows;
        self.flush_threads(usize::MAX);
        self.profile_sync();
        // Release robust locks while the old space still identifies their waiters.
        self.process_leaves();
        self.space = self.h.state().new_space();
        let detached = if borrowing { Vec::new() } else { self.mem.objects_in(0, u64::MAX) };
        self.h.state().ipc.borrow_mut().forget_waiters(self.pid);
        let closing: Vec<Rc<File>> = self.fds.iter().filter(|fd| fd.cloexec).filter_map(|fd| fd.file.clone()).collect();
        for f in closing {
            self.release_locks(&f);
        }
        for fd in self.fds.iter_mut().filter(|fd| fd.cloexec) {
            *fd = Fd::default();
        }
        self.h.state().flight.loosen();
        self.reset_handlers();
        // Hooks need the original tid to follow the caller's pending signals.
        hooks::exec(self);
        self.execed_by = Some(self.th.tid);
        self.clone_child = false;
        self.only_this_thread();
        if let Some(mut fresh) = fresh {
            self.swap_space(&mut fresh);
            if borrowing {
                self.lent = Some(fresh);
            }
        }
        self.core.reset();
        self.core.invalidate(self.lo(), GUEST_LO.saturating_add(self.size).saturating_sub(self.lo()));
        detached
    }
}
// The interpreter and the argument that the first line of a script gives: "#!", spaces and tabs, the interpreter, spaces and tabs, and the rest of the
// line without the spaces and tabs at its end as one argument. A line has at most 255 bytes, and none without an interpreter or one with a line that is
// cut short is no script (None).
fn shebang(file: &[u8]) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    const BLANK: [u8; 2] = *b" \t";
    let head = file.get(2..file.len().min(255))?;
    let line = match head.iter().position(|&c| c == b'\n') {
        Some(end) => head.get(..end)?,
        None if file.len() < 256 => head,
        None => return None,
    };
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let end = line.iter().rposition(|c| !BLANK.contains(c)).map_or(0, |i| i.saturating_add(1));
    let line = line.get(..end)?;
    let start = line.iter().position(|c| !BLANK.contains(c))?;
    let line = line.get(start..)?;
    let split = line.iter().position(|c| BLANK.contains(c)).unwrap_or(line.len());
    let interpreter = line.get(..split)?.to_vec();
    let rest = line.get(split..)?;
    let argument = rest.iter().position(|c| !BLANK.contains(c)).and_then(|i| rest.get(i..)).map(|a| a.to_vec());
    Some((interpreter, argument))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_flags_precede_the_path_and_argument_array() {
        let state = Shared::new(Default::default());
        let mut p = Proc::bare(state.host(), 16 << 20, 0, 0, 32).unwrap();
        let dir = i64::from(AT_FDCWD).cast_unsigned();
        let flags = 1u64 << 47;
        assert_eq!(p.test_call(281, [dir, 0, 0, 0, flags | 2, 0]), Errno::EINVAL.negated());
        assert_eq!(p.test_call(281, [dir, 0, 0, 0, flags, 0]), Errno::EFAULT.negated());
        assert_eq!(p.test_call(221, [0; 6]), Errno::EFAULT.negated());
        assert!(!p.execed);
        assert!(p.stopped.is_none());
    }
}
