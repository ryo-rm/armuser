// The shape of the system-call table (calls/ holds the rows) and the coverage report made from it.
// The dispatcher runs a call through its row, and a handler asks its row which flags and values it takes, so the report cannot say more than the code does.
use crate::generated::syscalls::SYSCALLS;
use crate::Proc;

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

// One system call of the pinned table. Every call has a row, and the row says which class it is.
#[derive(Clone, Copy)]
pub(crate) struct Call {
    pub class: Class,
    pub name: &'static str,
    pub host: &'static str, // the functions of the host table the call reaches, "" when the layer answers alone
    pub args: &'static [Arg],
    pub limits: &'static [&'static str], // the uses of the call that stop the run by name, flags and values aside
    pub names: &'static [crate::fetch::Named], // the guest memory the call may touch, as its arguments say: named before the handler runs (fetch.rs)
    pub run: fn(&mut Proc, [u64; 6]) -> i64,
}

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

// The release string and the baseline are the same release; every Absent row is newer than it.
const _: () = {
    assert!(
        BASELINE_RELEASE[0] == b'0' + BASELINE.0 && BASELINE_RELEASE[2] == b'0' + BASELINE.1 / 10 && BASELINE_RELEASE[3] == b'0' + BASELINE.1 % 10
    );
    let calls = crate::syscall::CALLS;
    let mut i = 0;
    while i < calls.len() {
        if let Class::Absent { since } = calls[i].class {
            assert!(since.0 > BASELINE.0 || (since.0 == BASELINE.0 && since.1 > BASELINE.1), "an Absent row names a call the baseline kernel has");
        }
        i += 1;
    }
};

// The rows by name, built on first use: every system call finds its row. An ordered map, so that no run depends on a hash seed. The row found last is
// kept, so that the checks of the arguments of a call (Proc::takes, Proc::limit) find it with one compare of its name and not in the map again.
pub(crate) fn call(name: &str) -> Option<&'static Call> {
    static INDEX: std::sync::OnceLock<std::collections::BTreeMap<&'static str, &'static Call>> = std::sync::OnceLock::new();
    thread_local! {
        static LAST: std::cell::Cell<Option<&'static Call>> = const { std::cell::Cell::new(None) };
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

// Every name of a row is a system call of the pinned table: a misspelt row would never run.
const _: () = {
    let calls = crate::syscall::CALLS;
    let mut i = 0;
    while i < calls.len() {
        let name = calls[i].name.as_bytes();
        let mut found = false;
        let mut j = 0;
        while j < SYSCALLS.len() {
            let s = SYSCALLS[j].1.as_bytes();
            if s.len() == name.len() {
                let mut k = 0;
                while k < s.len() && s[k] == name[k] {
                    k += 1;
                }
                if k == s.len() {
                    found = true;
                }
            }
            j += 1;
        }
        assert!(found, "a row of the call table names no system call of the pinned table");
        i += 1;
    }
    // And the other way: a call of the pinned table without a row would answer nothing, so every one has a row.
    let mut j = 0;
    while j < SYSCALLS.len() {
        let s = SYSCALLS[j].1.as_bytes();
        let mut found = false;
        let mut i = 0;
        while i < calls.len() {
            let name = calls[i].name.as_bytes();
            if s.len() == name.len() {
                let mut k = 0;
                while k < s.len() && s[k] == name[k] {
                    k += 1;
                }
                if k == s.len() {
                    found = true;
                }
            }
            i += 1;
        }
        assert!(found, "a system call of the pinned table has no row in the call table");
        j += 1;
    }
};

/// The coverage of the AArch64 Linux system-call table, as tab-separated text. One `call` line per system call of the pinned table: number, name,
/// status and, for a call that reaches the host table, the host functions. The status is `layer` (answered inside the layer), `host` (routed to the
/// host table), `absent` (added to Linux after the baseline release of linux.h, which the line names: ENOSYS), `out-of-scope` (administration and
/// privilege: the call fails with the errno the line names) or `todo` (the same, for a call ordinary programs use). An `arg` line follows for each flag or
/// value the layer tells apart (`done` or `stop`), and a `limit` line for each other use of the call that stops by name. The last lines hold the totals,
/// and `in scope: implemented N of M`, where M counts the calls that are not absent and not out of scope.
pub fn coverage() -> String {
    let mut out = String::new();
    let (mut layer, mut host, mut absent, mut oos, mut todo, mut done_args, mut stop_args, mut limits) = (0, 0, 0, 0, 0, 0, 0, 0);
    for &(nr, name) in SYSCALLS.iter() {
        let Some(c) = call(name) else {
            // Unreachable: a const check above makes a missing row a build error. Counted as a call to do rather than left out of the totals.
            todo += 1;
            out.push_str(&format!("call\t{}\t{}\ttodo\n", nr, name));
            continue;
        };
        match c.class {
            Class::Absent { since } => {
                absent += 1;
                out.push_str(&format!("call\t{}\t{}\tabsent\t{}.{}\n", nr, name, since.0, since.1));
                continue;
            }
            Class::OutOfScope { errno } => {
                oos += 1;
                out.push_str(&format!("call\t{}\t{}\tout-of-scope\t{}\n", nr, name, errno));
                continue;
            }
            Class::Todo { errno } => {
                todo += 1;
                out.push_str(&format!("call\t{}\t{}\ttodo\t{}\n", nr, name, errno));
                continue;
            }
            Class::Done => {}
        }
        if c.host.is_empty() {
            layer += 1;
            out.push_str(&format!("call\t{}\t{}\tlayer\n", nr, name));
        } else {
            host += 1;
            out.push_str(&format!("call\t{}\t{}\thost\t{}\n", nr, name, c.host));
        }
        for a in c.args {
            for (status, list) in [("done", a.done), ("stop", a.stop)] {
                for v in list {
                    if status == "done" {
                        done_args += 1;
                    } else {
                        stop_args += 1;
                    }
                    out.push_str(&format!("arg\t{}\t{}\t{}\t{}\n", name, a.name, v.0, status));
                }
            }
        }
        for l in c.limits {
            limits += 1;
            out.push_str(&format!("limit\t{}\t{}\tstop\n", name, l));
        }
    }
    out.push_str(&format!(
        "total\tcalls\t{}\tlayer\t{}\thost\t{}\tabsent\t{}\tout-of-scope\t{}\ttodo\t{}\n",
        SYSCALLS.len(),
        layer,
        host,
        absent,
        oos,
        todo
    ));
    out.push_str(&format!("total\targs\t{}\tdone\t{}\tstop\t{}\n", done_args + stop_args, done_args, stop_args));
    out.push_str(&format!("total\tlimits\t{}\n", limits));
    out.push_str(&format!("in scope: implemented {} of {}\n", layer + host, layer + host + todo));
    out
}
