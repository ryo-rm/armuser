use alloc::collections::VecDeque;

// Bound the metadata even if each send has a different length. Beyond
// the limit, a fault treats the rest of the segment as part of its last send.
const MAX_SEND_RUNS: usize = 512;

pub struct Sends {
    pub len: usize,
    first: usize,
    later: VecDeque<(usize, usize)>,
}

impl Sends {
    pub fn new(n: usize) -> Self {
        Self { len: n, first: n, later: VecDeque::new() }
    }

    pub fn append(&mut self, n: usize) {
        let room = self.later.len() < MAX_SEND_RUNS;
        match self.later.back_mut() {
            Some((len, count)) if *len == n => *count = count.saturating_add(1),
            Some(_) | None if room => self.later.push_back((n, 1)),
            Some(_) | None => return self.extend(n),
        }
        self.len = self.len.saturating_add(n)
    }

    pub fn extend(&mut self, n: usize) {
        self.len = self.len.saturating_add(n);
        match self.later.back_mut() {
            None => self.first = self.first.saturating_add(n),
            Some((len, 1)) => *len = len.saturating_add(n),
            Some((len, count)) => {
                *count = count.saturating_sub(1);
                let longer = len.saturating_add(n);
                self.later.push_back((longer, 1));
            }
        }
    }

    pub fn consume(&mut self, mut n: usize) {
        self.len = self.len.saturating_sub(n);
        while n >= self.first {
            n = n.saturating_sub(self.first);
            let Some((len, count)) = self.later.front_mut() else {
                self.first = 0;
                return;
            };
            self.first = *len;
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.later.pop_front();
            }
        }
        self.first = self.first.saturating_sub(n);
    }

    // A fault on a Unix stream commits only complete sends.
    pub fn boundary(&self, n: usize) -> usize {
        if n >= self.len {
            return self.len;
        }
        if self.first > n {
            return 0;
        }
        let mut at = self.first;
        for &(len, count) in &self.later {
            let fit = n.saturating_sub(at).checked_div(len).unwrap_or(0).min(count);
            at = at.saturating_add(fit.saturating_mul(len));
            if fit < count {
                break;
            }
        }
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;
    #[test]
    fn a_vector_extends_just_the_last_send() {
        let mut r = Sends::new(2);
        r.append(3);
        r.append(3);
        r.extend(2);
        assert_eq!(r.len, 10);
        assert_eq!(r.boundary(8), 5);
        r.consume(3);
        assert_eq!(r.boundary(1), 0);
        assert_eq!(r.boundary(4), 2);
        assert_eq!(r.boundary(7), 7);
    }

    #[test]
    fn compressed_lengths_match_separate_sends() {
        let lengths = [3usize, 4, 4, 2, 9, 9, 9, 9, 9, 3];
        let mut sends = Sends::new(lengths[0]);
        for &n in &lengths[1..] {
            sends.append(n)
        }
        let ends: Vec<usize> = lengths
            .into_iter()
            .scan(0usize, |k, n| {
                *k = k.saturating_add(n);
                Some(*k)
            })
            .collect();
        for done in 0..=sends.len {
            for n in 0..=sends.len {
                let expected = ends.iter().rev().find(|&&end| end <= n.saturating_add(done)).copied().unwrap_or(0);
                assert_eq!(sends.boundary(n), expected.saturating_sub(done))
            }
            sends.consume(1)
        }
    }
}
