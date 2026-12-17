use std::collections::HashMap;
use std::io::{self, Write};
use std::path::Path;

pub(crate) type Event = [u32; 10];

fn module(mut out: impl Write, events: &[Event], dropped: u32) -> io::Result<()> {
    writeln!(out, "---- MODULE SchedulerLog ----\nEXTENDS Integers\nDropped == {dropped}\nRecords == <<")?;
    let mut dictionary = HashMap::new();
    for e in events {
        let next = dictionary.len() + 1;
        if let std::collections::hash_map::Entry::Vacant(entry) = dictionary.entry(e) {
            entry.insert(next);
            if next > 1 {
                writeln!(out, ",")?;
            }
            write!(out, "[kind |-> {}, args |-> <<", e[0])?;
            for (i, value) in e[1..].iter().enumerate() {
                if i > 0 {
                    write!(out, ",")?;
                }
                // TLC parses the magnitude of a negative literal as an integer first.
                if *value == 0x8000_0000 {
                    write!(out, "(-2147483647-1)")?;
                } else {
                    write!(out, "{}", *value as i32)?;
                }
            }
            write!(out, ">>]")?;
        }
    }
    writeln!(out, "\n>>\nOrder == <<")?;
    for (i, e) in events.iter().enumerate() {
        if i > 0 {
            write!(out, ",")?;
        }
        if i > 0 && i % 32 == 0 {
            writeln!(out)?;
        }
        write!(out, "{}", dictionary[e])?;
    }
    writeln!(out, "\n>>\n====")?;
    out.flush()
}

pub(crate) fn write(to: &Path, events: &[Event], dropped: u32, had_workers: bool) -> io::Result<()> {
    if events.is_empty() {
        return Err(io::Error::other("empty scheduler run"));
    }
    if had_workers {
        module(io::BufWriter::new(std::fs::File::create_new(to)?), events, dropped)?;
    }
    Ok(())
}
