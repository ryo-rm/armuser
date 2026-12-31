use super::info::probe;
use super::Signo;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Destination {
    Process { pid: i64, tid: i64 },
    Group(i64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Outside {
    pub destination: Destination,
    pub signal: Option<Signo>,
}

impl Outside {
    // Zero selects the initial process. A negative pid selects one group, never all processes.
    pub fn parse(pid: i64, tid: i64, sig: u32) -> Option<Self> {
        let signal = probe(u64::from(sig)).ok()?;
        let destination = match pid {
            0.. if tid >= 0 => Destination::Process { pid, tid },
            ..=-2 if tid == 0 => Destination::Group(pid.checked_neg()?),
            _ => return None,
        };
        Some(Self { destination, signal })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_and_thread_addresses_are_disjoint() {
        for (pid, tid) in [(i64::MIN, 0), (-1, 0), (-2, 1), (0, -1)] {
            assert_eq!(Outside::parse(pid, tid, 0), None);
        }
        assert_eq!(Outside::parse(-2, 0, 0), Some(Outside { destination: Destination::Group(2), signal: None }));
        assert_eq!(Outside::parse(0, 42, 64).unwrap().destination, Destination::Process { pid: 0, tid: 42 });
        assert_eq!(Outside::parse(0, 0, 65), None);
    }
}
