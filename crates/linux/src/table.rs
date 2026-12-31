#![forbid(unsafe_code)]

// The shape of the system-call table (calls/ holds the rows) and the coverage report made from it.
// The dispatcher runs a call through its row, and a handler asks its row which flags and values it takes, so the report cannot say more than the code does.
use crate::generated::syscalls::SYSCALLS;
use crate::Proc;
use alloc::collections::BTreeMap;
use armuser_linux_logic::args::Args;
use core::cell::Cell;
use std::sync::OnceLock;

// One argument whose flags or values the layer tells apart. `done` lists what the layer takes, and `stop` names the values Linux defines and the
// layer does not implement, so that the stop can name them. A value in neither list gets what the handler answers: an errno or a stop.
pub(crate) struct Arg {
    pub name: &'static str,
    pub bits: bool, // flags that combine, or one value out of a list
    pub radix: u8,  // how a stop prints the value: 8, 10 or 16
    pub done: &'static [(&'static str, u64)],
    pub stop: &'static [(&'static str, u64)],
}

// The Linux release the layer reports through uname (linux.h). A system call added after it answers ENOSYS, as a kernel of that release does.
// Calls the layer implements that are newer stay implemented: a kernel with backports is a kernel. The release string and the version are one fact.
pub(crate) const BASELINE: (u8, u8) = (5, 10);
pub(crate) const BASELINE_RELEASE: &[u8] = b"5.10.0";
// The answers the tests compare with a kernel's were recorded on a newer one (tests/e2e/linux/expected/KERNEL), so where a call of 5.10 or
// older answers otherwise since 5.10 the layer gives the newer answer.

// The auxiliary vector of a program shows the hwcap bits that the reported release defines. A guest that tests a bit finds a bit that no kernel of that
// release sets, and takes the feature as one it may use: so the bits the core reports that are newer than BASELINE stay out. Each row is a bit mask and
// the first Linux release that contains the commit that defines it in arch/arm64/include/uapi/asm/hwcap.h. A bit that no row names is hidden: the row
// is added when the core learns to report it. The ID registers are not masked: the core answers them as the engine's features say, and no oracle here
// is a 5.10 kernel.
const HWCAP_SINCE: &[(u64, (u8, u8))] = &[
    (1 << 0 | 1 << 1, (3, 7)),                             // FP, ASIMD
    (1 << 3 | 1 << 4 | 1 << 5 | 1 << 6 | 1 << 7, (3, 14)), // AES, PMULL, SHA1, SHA2, CRC32
    (1 << 8, (4, 3)),                                      // ATOMICS
    (1 << 9 | 1 << 10, (4, 6)),                            // FPHP, ASIMDHP
    (1 << 11 | 1 << 12, (4, 11)),                          // CPUID, ASIMDRDM
    (1 << 13 | 1 << 14 | 1 << 15, (4, 12)),                // JSCVT, FCMA, LRCPC
    (1 << 16, (4, 14)),                                    // DCPOP
    (1 << 17 | 1 << 20 | 1 << 21, (4, 15)),                // SHA3, ASIMDDP, SHA512
    (1 << 23, (4, 16)),                                    // ASIMDFHM
    (1 << 24 | 1 << 26 | 1 << 27, (4, 17)),                // DIT, ILRCPC, FLAGM
    (1 << 29, (5, 0)),                                     // SB
];
const HWCAP2_SINCE: &[(u64, (u8, u8))] = &[
    (1 << 0, (5, 2)),            // DCPODP
    (1 << 7 | 1 << 8, (5, 3)),   // FLAGM2, FRINT
    (1 << 13 | 1 << 14, (5, 6)), // I8MM, BF16
    (1 << 31, (5, 19)),          // WFXT
];

// The bits of hwcap and hwcap2 that the reported release defines.
pub(crate) fn visible_hwcaps(hwcap: u64, hwcap2: u64) -> (u64, u64) {
    let known = |rows: &[(u64, (u8, u8))], v: u64| rows.iter().filter(|r| r.1 <= BASELINE).fold(0, |m, r| m | r.0) & v;
    (known(HWCAP_SINCE, hwcap), known(HWCAP2_SINCE, hwcap2))
}

// What the layer does with a system call of the pinned table.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Class {
    Done,                       // implemented: the row has the handler, the flags and the limits
    Absent { since: (u8, u8) }, // added to Linux in this release, after the baseline: ENOSYS
    OutOfScope { errno: i32 },  // administration and privilege: the errno a process without privilege gets, or a kernel without the call
    Todo { errno: i32 },        // ordinary programs use it and the layer does not implement it: the errno of a kernel built without it
}

/// Descriptor arguments used for readiness notifications and retry ownership.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Files {
    None,
    First,
    FirstTwo,
    FirstAndThird,
    Hold,
}

impl Files {
    pub(crate) const fn of(name: &str) -> Self {
        match name.as_bytes() {
            b"read" | b"readv" | b"preadv2" | b"write" | b"writev" | b"pwritev2" | b"recvfrom" | b"recvmsg" | b"recvmmsg" | b"accept"
            | b"accept4" => Self::Hold,
            b"connect" | b"shutdown" | b"vmsplice" => Self::First,
            b"sendfile" | b"tee" => Self::FirstTwo,
            b"splice" => Self::FirstAndThird,
            _ => Self::None,
        }
    }
}

// One system call of the pinned table. Every call has a row, and the row says which class it is.
#[derive(Clone, Copy)]
pub(crate) struct Call {
    pub class: Class,
    pub name: &'static str,
    pub host: &'static str, // the functions of the host table the call reaches, "" when the layer answers alone
    pub args: &'static [Arg],
    pub limits: &'static [&'static str], // the uses of the call that stop the run by name, flags and values aside
    pub names: &'static [crate::fetch::Named], // the guest memory the call may touch, as its arguments say: named before the handler runs (fetch.rs)
    pub run: Run,
    pub files: Files,
}

/// Only the dispatcher converts a typed result to the return register.
#[derive(Clone, Copy)]
pub(crate) struct Run(pub fn(&mut Proc, Args) -> crate::answer::Answer);

impl Arg {
    pub fn mask(&self) -> u64 {
        self.done.iter().fold(0, |m, d| m | d.1)
    }
    // None when the layer takes v. Otherwise the text that names what it does not take.
    pub fn refuse(&self, call: &str, v: u64) -> Option<String> {
        let bad = if self.bits { v & !self.mask() } else { v };
        if (self.bits && bad == 0) || (!self.bits && self.done.iter().any(|d| d.1 == v)) {
            return None;
        }
        let names: Vec<&str> = self.stop.iter().filter(|s| if self.bits { s.1 & bad == s.1 } else { s.1 == bad }).map(|s| s.0).collect();
        let shown = match self.radix {
            8 => format!("0{:o}", bad),
            16 => format!("0x{:x}", bad),
            _ => format!("{}", bad),
        };
        let named = if names.is_empty() { String::new() } else { format!(" ({})", names.join(" | ")) };
        Some(format!("unimplemented {} {} {}{}", call, self.name, shown, named))
    }
}

const _: () = assert!(matches!(BASELINE_RELEASE, [major, b'.', tens, ones, b'.', b'0']
    if *major == b'0' + BASELINE.0 && *tens == b'0' + BASELINE.1 / 10 && *ones == b'0' + BASELINE.1 % 10));

// Each number names exactly one row. Reject gaps in coverage, duplicates and stale rows at build time.
static NUMBERED: [Option<&Call>; 512] = {
    let mut index = [None; 512];
    let mut slots = index.as_mut_slice();
    let mut pinned = SYSCALLS.as_slice();
    let mut number = 0u32;
    assert!(pinned.len() == crate::syscall::CALLS.len());
    while let Some((slot, rest)) = slots.split_first_mut() {
        if let Some((&(nr, name), more)) = pinned.split_first() {
            if nr == number {
                *slot = named(name);
                assert!(slot.is_some(), "missing system call");
                pinned = more;
            }
        }
        slots = rest;
        number = number.saturating_add(1);
    }
    assert!(pinned.is_empty(), "system call number outside the table");
    index
};

const fn same(a: &str, b: &str) -> bool {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    while let (Some((left, more_a)), Some((right, more_b))) = (a.split_first(), b.split_first()) {
        if *left != *right {
            return false;
        }
        a = more_a;
        b = more_b;
    }
    true
}

const fn named(name: &str) -> Option<&'static Call> {
    let mut calls = crate::syscall::CALLS;
    while let Some((call, rest)) = calls.split_first() {
        if same(name, call.name) {
            if let Class::Absent { since } = call.class {
                assert!(since.0 > BASELINE.0 || (since.0 == BASELINE.0 && since.1 > BASELINE.1), "the baseline kernel has this call");
            }
            return Some(call);
        }
        calls = rest;
    }
    None
}

#[inline]
pub(crate) fn numbered(nr: u64) -> Option<&'static Call> {
    NUMBERED.get(usize::try_from(nr).ok()?).copied().flatten()
}

// The rows by name, built on first use: every system call finds its row. An ordered map, so that no run depends on a hash seed. The row found last is
// kept, so that the checks of the arguments of a call (Proc::check_arg, Proc::limit_halt) find it with one compare of its name and not in the map again.
pub(crate) fn call(name: &str) -> Option<&'static Call> {
    static INDEX: OnceLock<BTreeMap<&'static str, &'static Call>> = OnceLock::new();
    thread_local! {
        static LAST: Cell<Option<&'static Call>> = const { Cell::new(None) };
    }
    if let Some(row) = LAST.with(|l| l.get()).filter(|row| row.name == name) {
        return Some(row);
    }
    let row = INDEX.get_or_init(|| crate::syscall::CALLS.iter().map(|c| (c.name, c)).collect()).get(name).copied();
    if row.is_some() {
        LAST.with(|l| l.set(row));
    }
    row
}

pub(crate) fn arg(call_name: &str, arg_name: &str) -> Option<&'static Arg> {
    call(call_name)?.args.iter().find(|a| a.name == arg_name)
}

// The message of a stop at one of the limits of a call. A text the row does not list says so, which a test of the message then shows.
pub(crate) fn limit(call_name: &str, text: &str, detail: &str) -> String {
    let listed = call(call_name).is_some_and(|c| c.limits.contains(&text));
    let detail = if detail.is_empty() { String::new() } else { format!("{}: ", detail) };
    format!("unimplemented {} {}{}{}", call_name, detail, text, if listed { "" } else { " (a limit the call table does not list)" })
}

#[derive(Default)]
struct Totals {
    layer: usize,
    host: usize,
    absent: usize,
    oos: usize,
    todo: usize,
    done_args: usize,
    stop_args: usize,
    limits: usize,
}

impl Totals {
    fn status(&mut self, call: &Call) -> String {
        match call.class {
            Class::Absent { since: (major, minor) } => {
                self.absent = self.absent.saturating_add(1);
                format!("absent\t{major}.{minor}")
            }
            Class::OutOfScope { errno } => {
                self.oos = self.oos.saturating_add(1);
                format!("out-of-scope\t{errno}")
            }
            Class::Todo { errno } => {
                self.todo = self.todo.saturating_add(1);
                format!("todo\t{errno}")
            }
            Class::Done if call.host.is_empty() => {
                self.layer = self.layer.saturating_add(1);
                "layer".into()
            }
            Class::Done => {
                self.host = self.host.saturating_add(1);
                format!("host\t{}", call.host)
            }
        }
    }

    fn describe(&mut self, out: &mut String, nr: u32, call: &Call) {
        let name = call.name;
        out.push_str(&format!("call\t{nr}\t{name}\t{}\n", self.status(call)));
        for a in call.args {
            self.done_args = self.done_args.saturating_add(a.done.len());
            self.stop_args = self.stop_args.saturating_add(a.stop.len());
            for (status, list) in [("done", a.done), ("stop", a.stop)] {
                for (value, _) in list {
                    out.push_str(&format!("arg\t{name}\t{}\t{value}\t{status}\n", a.name));
                }
            }
        }
        self.limits = self.limits.saturating_add(call.limits.len());
        for limit in call.limits {
            out.push_str(&format!("limit\t{name}\t{limit}\tstop\n"));
        }
    }
}

/// The coverage of the AArch64 Linux system-call table, as tab-separated text. One `call` line per system call of the pinned table: number, name,
/// status and, for a call that reaches the host table, the host functions. The status is `layer` (answered inside the layer), `host` (routed to the
/// host table), `absent` (added to Linux after the baseline release of linux.h, which the line names: ENOSYS), `out-of-scope` (administration and
/// privilege: the call fails with the errno the line names) or `todo` (the same, for a call ordinary programs use). An `arg` line follows for each flag or
/// value the layer tells apart (`done` or `stop`), and a `limit` line for each other use of the call that stops by name. The last lines hold the totals,
/// and `in scope: implemented N of M`, where M counts the calls that are not absent and not out of scope.
pub fn coverage() -> String {
    let mut out = String::new();
    let mut totals = Totals::default();
    for &(nr, _) in &SYSCALLS {
        if let Some(call) = numbered(u64::from(nr)) {
            totals.describe(&mut out, nr, call);
        }
    }
    let Totals { layer, host, absent, oos, todo, done_args, stop_args, limits } = totals;
    let implemented = layer.saturating_add(host);
    out.push_str(&format!(
        "total\tcalls\t{}\tlayer\t{}\thost\t{}\tabsent\t{}\tout-of-scope\t{}\ttodo\t{}\n",
        SYSCALLS.len(),
        layer,
        host,
        absent,
        oos,
        todo
    ));
    out.push_str(&format!("total\targs\t{}\tdone\t{}\tstop\t{}\n", done_args.saturating_add(stop_args), done_args, stop_args));
    out.push_str(&format!("total\tlimits\t{}\n", limits));
    out.push_str(&format!("in scope: implemented {} of {}\n", implemented, implemented.saturating_add(todo)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entry_uses_the_same_row_for_dispatch_and_prefetch() {
        for &(nr, name) in &SYSCALLS {
            let row = numbered(u64::from(nr)).unwrap();
            assert!(core::ptr::eq(row, call(name).unwrap()));
        }
        for nr in [300, 512, 1 << 32, u64::MAX] {
            assert!(numbered(nr).is_none());
        }
    }
}
