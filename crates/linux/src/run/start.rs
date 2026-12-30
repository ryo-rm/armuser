use super::*;

#[allow(unsafe_code)]
unsafe fn strings(v: *const *const c_char) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    if v.is_null() {
        return out;
    }
    let mut i = 0;
    while !(*v.add(i)).is_null() {
        out.push(CStr::from_ptr(*v.add(i)).to_bytes().to_vec());
        i = i.saturating_add(1);
    }
    out
}

/// `armu_linux_exec`: loads a program into the initial process, with its arguments and environment.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_exec(p: *mut ArmuLinux, elf: *const u8, n: usize, argv: *const *const c_char, envp: *const *const c_char) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    // Hold the run across loader callbacks so the host cannot free or reenter it.
    let shared = shared_of(p);
    if shared.running.replace(true) {
        return ARMU_ERR_BUSY;
    }
    let k = &mut *p;
    let r = refused_start(k, "armu_linux_exec", (!elf.is_null()).then_some(elf)).unwrap_or_else(|| {
        let file = core::slice::from_raw_parts(elf, n);
        exec_started(k, &file, argv, envp)
    });
    shared.running.set(false);
    r
}

/// `armu_linux_exec_read`: [`armu_linux_exec`] of a program that is read through a function, piece by piece.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_exec_read(
    p: *mut ArmuLinux,
    size: u64,
    read: Option<ArmuProgramReadFn>,
    user: *mut c_void,
    argv: *const *const c_char,
    envp: *const *const c_char,
) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    let shared = shared_of(p);
    if shared.running.replace(true) {
        return ARMU_ERR_BUSY;
    }
    let k = &mut *p;
    let r = refused_start(k, "armu_linux_exec_read", read).unwrap_or_else(|| {
        let Some(read) = read else { return ARMU_ERR_ARG };
        let file = program::CallerFile::new(k.state.host(), read, user, size);
        let code = exec_started(k, &file, argv, envp);
        if code != ARMU_OK && file.unread() {
            k.set_message("armu_linux_exec_read: the program could not be read");
            return ARMU_ERR_HOST;
        }
        code
    });
    shared.running.set(false);
    r
}

fn refused_start<T>(k: &mut ArmuLinux, call: &str, given: Option<T>) -> Option<i32> {
    let (code, why) = if k.result != 0 {
        (ARMU_ERR_STATE, "the run has ended")
    } else if given.is_none() {
        (ARMU_ERR_ARG, "no file was given")
    } else if k.procs.first().is_none_or(|f| f.has_program()) {
        (ARMU_ERR_STATE, "the run has its program already")
    } else {
        return None;
    };
    k.set_message(&format!("{call}: {why}"));
    Some(code)
}

#[allow(unsafe_code)]
unsafe fn exec_started(k: &mut ArmuLinux, file: &dyn ElfSource, argv: *const *const c_char, envp: *const *const c_char) -> i32 {
    match enter_cwd(k) {
        ARMU_OK => exec_held(k, file, (&strings(argv), &strings(envp)), None),
        refused => refused,
    }
}

fn enter_cwd(k: &mut ArmuLinux) -> i32 {
    let (Some(dir), Some(first)) = (&k.cwd, k.procs.first_mut()) else { return ARMU_OK };
    match first.chdir_target(dir) {
        Ok(real) => {
            first.cwd = real;
            ARMU_OK
        }
        Err(e) => {
            let why = format!("the working directory {} cannot be used: errno {}", String::from_utf8_lossy(dir), e.saturating_neg());
            k.set_message(&why);
            ARMU_ERR_HOST
        }
    }
}

/// `armu_linux_exec_path`: [`armu_linux_exec`] of the file at a path of the guest, found and run as `execve` does.
///
/// # Safety
/// The pointers are as `include/armuser/linux.h` says.
#[no_mangle]
#[allow(unsafe_code)]
pub unsafe extern "C" fn armu_linux_exec_path(p: *mut ArmuLinux, path: *const c_char, argv: *const *const c_char, envp: *const *const c_char) -> i32 {
    if p.is_null() {
        return ARMU_ERR_ARG;
    }
    let shared = shared_of(p);
    if shared.running.replace(true) {
        return ARMU_ERR_BUSY;
    }
    let k = &mut *p;
    let r = refused_start(k, "armu_linux_exec_path", (!path.is_null()).then_some(path)).unwrap_or_else(|| {
        // The list of an earlier call is gone (linux.h, "Fetch").
        shared.source.fetch.begin_run();
        let code = match enter_cwd(k) {
            ARMU_OK => exec_named(k, CStr::from_ptr(path).to_bytes(), strings(argv), &strings(envp)),
            refused => refused,
        };
        // A call that asks for contents keeps the file it opened for the next one; any other is over with it.
        if code != ARMU_LINUX_FETCH.cast_signed() {
            if let Some(first) = k.procs.first() {
                first.close_held();
            }
        }
        code
    });
    shared.running.set(false);
    r
}

fn exec_named(k: &mut ArmuLinux, path: &[u8], args: Vec<Vec<u8>>, env: &[Vec<u8>]) -> i32 {
    let Some(first) = k.procs.first_mut() else { return ARMU_ERR_STATE };
    let found = first.exec_path(path).map_err(|e| (path.to_vec(), e)).and_then(|at| first.program_of(at, path, args));
    let (at, file, args) = match found {
        Ok(found) => found,
        Err((name, e)) if e == i64::from(fetch::AGAIN) => return ask(k, &name),
        Err((name, e)) => {
            let code = if e == i64::from(proc::ENOEXEC).saturating_neg() { ARMU_ERR_FORMAT } else { ARMU_ERR_HOST };
            let why = format!("{} cannot be run: errno {}", String::from_utf8_lossy(&name), e.saturating_neg());
            k.set_message(&why);
            return code;
        }
    };
    if first.gives_ids(&at) {
        k.set_message(&table::limit("execve", proc::LIMIT_SETID, ""));
        return ARMU_ERR_UNIMPL;
    }
    let code = exec_held(k, &file, (&args, env), Some(path));
    if code == ARMU_OK {
        if let Some(first) = k.procs.first_mut() {
            first.started_from(&at);
        }
    }
    code
}

// ARMU_LINUX_FETCH: the file the host answered ARMU_HOST_FETCH_FIRST for goes on the list.
fn ask(k: &mut ArmuLinux, name: &[u8]) -> i32 {
    let Some(first) = k.procs.first() else { return ARMU_ERR_STATE };
    let fetch = &first.h.state().source.fetch;
    let Some((want, path)) = fetch.take_file() else {
        k.set_message(&format!("{} cannot be run: the host answered ARMU_HOST_FETCH_FIRST without a read", String::from_utf8_lossy(name)));
        return ARMU_ERR_HOST;
    };
    fetch.want_file(want, path, first.pid);
    fetch.publish();
    ARMU_LINUX_FETCH.cast_signed()
}

// Refuse unsupported ELF types here. The loader diagnoses malformed headers.
fn not_run(file: &dyn ElfSource) -> Option<&'static str> {
    let arm = arm_only!(a32::is_arm(file), false);
    let file = program::head(file, 64);
    if file.len() < 64 || !file.starts_with(b"\x7fELF") {
        return None;
    }
    if !arm && (file.get(4..6)? != [2, 1] || file.get(18..20)? != [183, 0]) {
        return Some("not a little-endian AArch64 ELF64 file");
    }
    if file.get(16..18)? != [2, 0] && file.get(16..18)? != [3, 0] {
        return Some("ELF type is neither ET_EXEC nor ET_DYN");
    }
    None
}

// The layer chooses dyn_base, so ARMU_ERR_ARG here means invalid alignment in the file.
fn refusal(code: i32) -> i32 {
    match code {
        ARMU_ERR_UNMAPPED => ARMU_ERR_NOMEM,
        ARMU_ERR_ARG => ARMU_ERR_FORMAT,
        other => other,
    }
}

// Loads file, and the interpreter it names, as the program of the initial process. execfn is the path of a start by path, which may fetch contents.
fn exec_held(k: &mut ArmuLinux, file: &dyn ElfSource, (args, env): (&[Vec<u8>], &[Vec<u8>]), execfn: Option<&[u8]>) -> i32 {
    let Some(first) = k.procs.first_mut() else {
        return ARMU_ERR_STATE;
    };
    if let Some(why) = not_run(file) {
        k.set_message(why);
        return ARMU_ERR_UNIMPL;
    }
    #[cfg(feature = "aarch32")]
    if let Err((code, why)) = first.check_arm_image(file, GUEST_LO.saturating_add(first.size)) {
        k.set_message(&why);
        return code;
    }
    let name = program::interpreter(file).ok().flatten().map(|path| String::from_utf8_lossy(&path).into_owned());
    let interp = match first.interpreter_of(file) {
        Ok(i) => i,
        Err(e) => return refused_interpreter(k, name, execfn, e),
    };
    let interp = interp.as_ref().map(|i| -> &dyn ElfSource { i });
    if let Some(why) = interp.and_then(not_run) {
        k.set_message(why);
        return ARMU_ERR_UNIMPL;
    }
    match arm_only!(initial!(k, file, interp, args, env, execfn), first.exec(file, interp, args, env, execfn)) {
        Ok(()) => {
            k.state.terminals.borrow_mut().program_loaded();
            ARMU_OK
        }
        Err((code, why)) => {
            // A host that did not give what it had given of the interpreter may have left a request, which no step has.
            if let Some(first) = k.procs.first() {
                let _ = first.h.state().source.fetch.take_file();
            }
            // A refusal after the image was loaded leaves no program: the run can take another one, and a run of it stops by name.
            if let Some(first) = k.procs.first_mut() {
                first.image = ArmuElfImage::default();
                // What the refused file wrote stays in the block, and a block is no longer fresh once a program was written to it: the next program's
                // stack is taken, which zeroes it, and not held as the zeros of a fresh block.
                first.mem.started();
            }
            k.set_message(&why);
            refusal(code)
        }
    }
}

fn refused_interpreter(k: &mut ArmuLinux, name: Option<String>, execfn: Option<&[u8]>, error: proc::Refused) -> i32 {
    let Some(first) = k.procs.first_mut() else { return ARMU_ERR_STATE };
    match error {
        // armu_linux_exec is no step and does not fetch (linux.h, "Fetch"): the message names the file the host did not have at hand.
        proc::Refused::Errno(e) if e == i64::from(fetch::AGAIN) && execfn.is_some() => ask(k, name.as_deref().unwrap_or_default().as_bytes()),
        proc::Refused::Errno(e) if e == i64::from(fetch::AGAIN) => {
            let path = first.h.state().source.fetch.take_file().map(|(_, path)| path).unwrap_or_default();
            first.close_held();
            k.set_message(&format!("the interpreter {} is not at hand: the host answered ARMU_HOST_FETCH_FIRST, which armu_linux_exec does not fetch (linux.h, \"Fetch\")", String::from_utf8_lossy(&path)));
            ARMU_ERR_HOST
        }
        proc::Refused::Errno(e) if name.is_none() => {
            k.set_message(&format!("the interpreter cannot be used: errno {}", e.saturating_neg()));
            ARMU_ERR_FORMAT
        }
        proc::Refused::Errno(e) => {
            k.set_message(&format!("the interpreter {} cannot be used: errno {}", name.unwrap_or_default(), e.saturating_neg()));
            ARMU_ERR_HOST
        }
        proc::Refused::Limit(text) => {
            k.set_message(&table::limit("execve", text, ""));
            ARMU_ERR_UNIMPL
        }
    }
}
