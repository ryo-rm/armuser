use crate::engine::Block;

pub(crate) const GROUP: u32 = 1 << 31;

#[derive(Clone, Copy)]
pub(crate) struct Account {
    members: u32,
    bytes: u32,
}

pub(crate) struct Charges {
    accounts: Block<Account>,
    free: u32,
    used: u32,
}

impl Charges {
    pub(crate) const EMPTY: Self = Self { accounts: Block::empty(), free: 0, used: 0 };

    pub(crate) fn group(&mut self, members: u32, bytes: u32) -> Option<u32> {
        let i = if self.free == 0 {
            let i = self.used;
            if i as usize == self.accounts.len() {
                let mut grown = Block::zeroed(self.accounts.len().max(4).checked_mul(2)?)?;
                grown.get_mut(..self.accounts.len())?.copy_from_slice(&self.accounts);
                self.accounts = grown;
            }
            self.used += 1;
            i
        } else {
            let i = self.free - 1;
            self.free = self.accounts.get(i as usize)?.bytes;
            i
        };
        *self.accounts.get_mut(i as usize)? = Account { members, bytes };
        Some(GROUP | i)
    }

    pub(crate) fn credit(&self, charges: &[u32]) -> u64 {
        let mut bytes = 0u64;
        for (i, &c) in charges.iter().enumerate() {
            if c < GROUP {
                bytes += u64::from(c);
            } else if !charges.get(..i).is_some_and(|earlier| earlier.contains(&c)) {
                if let Some(a) = self.accounts.get((c ^ GROUP) as usize) {
                    if charges.iter().filter(|&&v| v == c).count() == a.members as usize {
                        bytes += u64::from(a.bytes);
                    }
                }
            }
        }
        bytes
    }

    pub(crate) fn retire(&mut self, c: u32) -> u64 {
        if c < GROUP {
            return u64::from(c);
        }
        let i = c ^ GROUP;
        let Some(a) = self.accounts.get_mut(i as usize) else { return 0 };
        a.members -= 1;
        if a.members != 0 {
            return 0;
        }
        let bytes = core::mem::replace(&mut a.bytes, self.free);
        self.free = i + 1;
        u64::from(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::Charges;

    #[test]
    fn replacing_a_subset_keeps_the_charge_until_the_last_member() {
        let mut charges = Charges::EMPTY;
        let first = charges.group(3, 100).unwrap();
        let second = charges.group(2, 200).unwrap();
        assert_eq!(charges.credit(&[7, first, second, first, second]), 207);
        assert_eq!(charges.retire(first), 0);
        assert_eq!(charges.credit(&[first, first, second]), 100);
        assert_eq!(charges.retire(second), 0);
        assert_eq!(charges.retire(second), 200);
        assert_eq!(charges.group(2, 300), Some(second));
        assert_eq!(charges.retire(first), 0);
        assert_eq!(charges.retire(first), 100);
        assert_eq!(charges.credit(&[second, second]), 300);
    }

    #[test]
    fn growing_the_accounts_preserves_live_groups() {
        let mut charges = Charges::EMPTY;
        let mut groups = [0; 32];
        for (i, group) in groups.iter_mut().enumerate() {
            *group = charges.group(2, 10 + i as u32).unwrap();
        }
        for (i, &group) in groups.iter().enumerate().rev() {
            assert_eq!(charges.retire(group), 0);
            assert_eq!(charges.retire(group), 10 + i as u64);
        }
    }
}
