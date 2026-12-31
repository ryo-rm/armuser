// Summarize the Pi's raw observations independently of emulator execution.
// Keep differing results for the same encoding and split visible.
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct Readings {
    fpscr: BTreeMap<bool, Vec<(u32, u32)>>,
    faults: BTreeMap<(bool, u32, u32), BTreeMap<String, BTreeSet<u32>>>,
}

impl Readings {
    pub(super) fn observe(&mut self, name: &str, step: usize, input: &[u32], output: &[u32]) {
        let thumb = input[17] & 32 != 0;
        if name == "v-status-pair" && step == 1 && output[0] == 5 {
            self.fpscr.entry(thumb).or_default().push((input[2], output[3]));
        }
        let structure = name.starts_with("neon-") && name.ends_with("-page");
        if step != 0 || !structure && !name.starts_with("v-list-fault-") {
            return;
        }
        let word = if thumb { input[0].rotate_left(16) } else { input[0] };
        let rn = 1 + super::index(word >> 16 & 15);
        let base = input[rn];
        let first = if !structure && word >> 24 & 1 != 0 { base - 4 * (word & 255) } else { base };
        let split = super::DATA + 128 - first;
        // A changed-word mask distinguishes gaps and a fault inside a D register.
        let changes =
            |before: &[u32], after: &[u32]| before.iter().zip(after).enumerate().fold(0u64, |mask, (i, (a, b))| mask | (u64::from(a != b) << i));
        let memory = changes(&input[18..50], &output[18..50]);
        let fp = changes(&input[51..115], &output[53..117]);
        let prefix = if memory == 0 {
            "unchanged".into()
        } else if split >= 4 && split.is_multiple_of(4) && memory == u64::from(u32::MAX << (32 - split / 4)) {
            "all accessible words changed".into()
        } else {
            format!("changed word mask {memory:#010x}")
        };
        let evidence = format!(
            "signal {}/{}, memory {prefix}, FP word mask {fp:#x}, base delta {:+}",
            output[0],
            output[51],
            i64::from(output[rn]) - i64::from(base)
        );
        self.faults.entry((thumb, word, input[50])).or_default().entry(evidence).or_default().insert(split);
    }

    pub(super) fn report(self) {
        let isa = |thumb| if thumb { "T32" } else { "A32" };
        for (thumb, rows) in self.fpscr {
            let mask = rows.iter().filter(|(write, _)| write.is_power_of_two()).fold(0, |mask, (_, read)| mask | read);
            let exceptions: Vec<_> = rows.iter().filter(|(w, r)| (w & mask) != *r).collect();
            eprintln!(
                "{} guest FPSCR, {} retired pairs, walking-one mask {mask:#010x}, pairs differing from write & mask {exceptions:x?}",
                isa(thumb),
                rows.len()
            );
        }
        for ((thumb, word, guard), outcomes) in self.faults {
            for (outcome, splits) in outcomes {
                eprintln!(
                    "{} {word:08x} {} fault after {splits:?} bytes: {outcome}",
                    isa(thumb),
                    if guard == 5 { "permission" } else { "translation" }
                );
            }
        }
    }
}
