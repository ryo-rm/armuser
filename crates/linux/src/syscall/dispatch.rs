#![forbid(unsafe_code)]

use super::*;
use crate::table::Files;
use armuser_linux_logic::args::{uint, Args};
use armuser_linux_logic::errno::Errno;
use calls::passing_state::PendingSend;

pub(crate) fn syscall_name(nr: u64) -> Option<&'static str> {
    table::numbered(nr).map(|row| row.name)
}

impl Proc {
    /// Record a wait or stop before the caller handles a partial transfer or restores file state.
    #[inline]
    pub(super) fn finish_call(&mut self, result: crate::answer::Answer) -> i64 {
        match result {
            Ok(value) => value.cast_signed(),
            Err(halt) => self.halt(halt),
        }
    }

    // Stops the run at one of the limits the row of a call lists. Returns 0 so that a system call can return it.
    pub(crate) fn limit(&mut self, call: &str, text: &str, detail: &str) -> i64 {
        self.halt(self.limit_halt(call, text, detail))
    }

    #[cfg(test)]
    pub(crate) fn test_call(&mut self, nr: u64, args: Args) -> i64 {
        crate::arm_only!(self.dispatch::<false>(nr, args), self.dispatch(nr, args))
    }

    pub(crate) fn dispatch<#[cfg(feature = "aarch32")] const ARM: bool>(&mut self, nr: u64, a: Args) -> i64 {
        let row = crate::arm_only!(if ARM { self.th.call.and_then(|c| c.row) } else { table::numbered(nr) }, table::numbered(nr));
        let Some(call) = row else { return Errno::ENOSYS.negated() };
        match call.class {
            Class::OutOfScope { errno } | Class::Todo { errno } => return err(errno),
            Class::Done | Class::Absent { .. } => {}
        }
        let brk = self.brk;
        let used = self.files_used(call.files, a);
        let again = self.th.resumed();
        if !again {
            for f in used.iter().flatten() {
                f.note_io();
            }
        }
        let at = (self.h.state().profile_period.get() != 0).then(|| self.profile_at());
        let result = match &self.th.stream {
            Some(wait) if !wait.can_resume(self, u64::from(uint(a[0]))) => self.finish_stream_prefix(),
            _ => call.run.invoke(self, a),
        };
        if let Some(at) = &at {
            self.profile_call(at, call.name, again);
        }
        for pipe in used.iter().flatten().filter_map(|f| f.pipe.as_ref()) {
            pipe.note();
        }
        if self.mem.recording() {
            self.record_touches(crate::touch::KIND_CALL, memory_change(call.name, a, brk, result));
        }
        // A file reopened by a restore may no longer be the file the guest used.
        let result = match self.h.state().stale.take() {
            Some(reason) => self.stop(ARMU_STOP_UNIMPLEMENTED, reason),
            None => result,
        };
        if call.files == Files::Hold {
            let [first, _] = used;
            self.finish_io(first);
        }
        result
    }

    fn finish_io(&mut self, file: Option<Rc<File>>) {
        if !matches!(self.after, After::Block) || self.stopped.is_some() || matches!(self.th.wait, Wait::TerminalRead(_)) {
            self.th.send = None;
        } else if self.th.send.is_none() {
            // The send slot is a per-thread GC root. Signal delivery and thread teardown drop it too.
            self.th.send = file.map(|sender| PendingSend { sender, with: Default::default() });
        }
    }

    fn files_used(&self, files: Files, [first, second, third, ..]: Args) -> [Option<Rc<File>>; 2] {
        let file = |fd| self.file(u64::from(uint(fd))).cloned();
        match files {
            Files::Hold => {
                let held = if let Wait::TerminalRead(read) = &self.th.wait {
                    Some(read.file.clone())
                } else {
                    self.th.send.as_ref().map(|saved| saved.sender.clone()).or_else(|| file(first))
                };
                [held, None]
            }
            Files::First => [file(first), None],
            Files::FirstTwo => [file(first), file(second)],
            Files::FirstAndThird => [file(first), file(third)],
            Files::None => [None, None],
        }
    }
}

fn memory_change(name: &str, [_, len, new_len, ..]: Args, brk: u64, result: i64) -> Option<(u8, u64)> {
    let ok = !(-4095..0).contains(&result);
    match name {
        "mmap" if ok => Some((crate::touch::KIND_MMAP, len)),
        "brk" => Some((crate::touch::KIND_BRK, result.cast_unsigned().saturating_sub(brk))),
        "mremap" if ok => Some((crate::touch::KIND_MREMAP, new_len.saturating_sub(len))),
        _ => None,
    }
}

pub(super) const fn bits(name: &'static str, radix: u8, done: &'static [(&'static str, u64)], stop: &'static [(&'static str, u64)]) -> Arg {
    Arg { name, bits: true, radix, done, stop }
}
pub(super) const fn value(name: &'static str, radix: u8, done: &'static [(&'static str, u64)], stop: &'static [(&'static str, u64)]) -> Arg {
    Arg { name, bits: false, radix, done, stop }
}
#[expect(clippy::too_many_arguments, reason = "row constructor shared by the system call groups")]
pub(super) const fn typed(
    name: &'static str,
    host: &'static str,
    args: &'static [Arg],
    limits: &'static [&'static str],
    names: &'static [crate::fetch::Named],
    run: fn(&mut Proc, Args) -> crate::answer::Answer,
) -> Call {
    Call { files: Files::of(name), class: Class::Done, name, host, args, limits, names, run: Run(run) }
}
fn enosys(_: &mut Proc, _: Args) -> crate::answer::Answer {
    Err(Errno::ENOSYS.into())
}
// The rows of the calls the layer does not implement carry no handler: the dispatcher answers them from the class.
pub(super) const fn absent(name: &'static str, major: u8, minor: u8) -> Call {
    Call { files: Files::None, class: Class::Absent { since: (major, minor) }, name, host: "", args: &[], limits: &[], names: &[], run: Run(enosys) }
}
pub(super) const fn out_of_scope(name: &'static str, errno: i32) -> Call {
    Call { files: Files::None, class: Class::OutOfScope { errno }, name, host: "", args: &[], limits: &[], names: &[], run: Run(enosys) }
}
pub(super) const fn todo(name: &'static str, errno: i32) -> Call {
    Call { files: Files::None, class: Class::Todo { errno }, name, host: "", args: &[], limits: &[], names: &[], run: Run(enosys) }
}

pub(crate) static CALLS: &[Call] = &calls::ALL;
