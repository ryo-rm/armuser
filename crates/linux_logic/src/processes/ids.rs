use alloc::vec::Vec;

pub const FIRST_PID: i64 = 100;
pub const PID_LIMIT: i64 = 1 << 22;
const WRAP_PID: i64 = 300;
pub const NO_PARENT: i64 = 1;
pub const MAX_TASKS: usize = 1536;

#[inline]
pub fn valid_id(id: i64) -> bool {
    (1..PID_LIMIT).contains(&id)
}

#[inline]
pub fn valid_tid(id: i64) -> bool {
    id != NO_PARENT && valid_id(id)
}

#[inline]
pub fn pid_cursor(next: i64) -> i64 {
    if next >= PID_LIMIT {
        WRAP_PID
    } else {
        next.max(FIRST_PID + 1)
    }
}

/// A zombie holds a place until reaped. Commit the cursor only after creation succeeds.
#[inline]
pub fn available(next: i64, tasks: usize, in_use: impl FnOnce(i64) -> bool, held: impl Iterator<Item = i64>) -> Option<i64> {
    if tasks >= MAX_TASKS {
        return None;
    }
    let start = pid_cursor(next);
    if !in_use(start) {
        return Some(start);
    }
    after_collision(start, held)
}

fn slot(id: i64) -> Option<(usize, u64)> {
    let id = usize::try_from(id).ok()?;
    Some((id / 64, 1 << (id % 64)))
}

// On collision, mark each distinct reference once and search at most one pass.
fn after_collision(start: i64, held: impl Iterator<Item = i64>) -> Option<i64> {
    let words = usize::try_from(PID_LIMIT / 64).ok()?;
    let mut busy = Vec::new();
    busy.try_reserve_exact(words).ok()?;
    busy.resize(words, 0u64);
    for id in held {
        let (word, bit) = slot(id)?;
        *busy.get_mut(word)? |= bit;
    }
    for id in (start.checked_add(1)?..PID_LIMIT).chain(WRAP_PID..start) {
        let (word, bit) = slot(id)?;
        if busy.get(word)? & bit == 0 {
            return Some(id);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_skips_references_and_reserved_ids() {
        let held = [PID_LIMIT - 1, 300, 300, 301, 303];
        let busy = |id| held.contains(&id);
        assert_eq!(available(PID_LIMIT - 1, MAX_TASKS - 1, busy, held.into_iter()), Some(302));
        assert_eq!(available(PID_LIMIT, 1, busy, held.into_iter()), Some(302));
        assert_eq!(available(1, 1, busy, held.into_iter()), Some(101));
        assert_eq!(available(1, MAX_TASKS, busy, held.into_iter()), None);
    }
}
