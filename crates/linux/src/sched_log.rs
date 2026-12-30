#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::Path;

pub(crate) type Event = [u32; 10];

fn module(mut out: impl Write, events: &[Event], dropped: u32) -> io::Result<()> {
    writeln!(out, "---- MODULE SchedulerLog ----\nEXTENDS Integers\nDropped == {dropped}\nRecords == <<")?;
    let mut dictionary = HashMap::new();
    for e in events {
        let next = dictionary.len().saturating_add(1);
        if let std::collections::hash_map::Entry::Vacant(entry) = dictionary.entry(e) {
            entry.insert(next);
            if next > 1 {
                writeln!(out, ",")?;
            }
            let [kind, args @ ..] = e;
            write!(out, "[kind |-> {kind}, args |-> <<")?;
            for (i, value) in args.iter().enumerate() {
                if i > 0 {
                    write!(out, ",")?;
                }
                // TLC parses the magnitude of a negative literal as an integer first.
                if *value == 0x8000_0000 {
                    write!(out, "(-2147483647-1)")?;
                } else {
                    write!(out, "{}", value.cast_signed())?;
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
        write!(out, "{}", dictionary.get(e).ok_or_else(|| io::Error::other("missing scheduler record"))?)?;
    }
    writeln!(out, "\n>>\n====")?;
    out.flush()
}

pub(crate) fn write(to: Option<&Path>, events: &[Event], dropped: u32) -> io::Result<()> {
    if events.is_empty() {
        return Err(io::Error::other("empty scheduler run"));
    }
    if let Some(to) = to {
        module(io::BufWriter::new(std::fs::File::create_new(to)?), events, dropped)?;
    }
    Ok(())
}
