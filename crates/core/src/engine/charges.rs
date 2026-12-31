#![forbid(unsafe_code)]

use crate::bits::index;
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
            if index(i) == self.accounts.len() {
                let mut grown = Block::zeroed(self.accounts.len().max(4).checked_mul(2)?)?;
                grown.get_mut(..self.accounts.len())?.copy_from_slice(&self.accounts);
                self.accounts = grown;
            }
            self.used += 1;
            i
        } else {
            let i = self.free - 1;
            self.free = self.accounts.get(index(i))?.bytes;
            i
        };
        *self.accounts.get_mut(index(i))? = Account { members, bytes };
        Some(GROUP | i)
    }

    pub(crate) fn credit(&self, charges: &[u32]) -> u64 {
        let mut bytes = 0u64;
        for (i, &c) in charges.iter().enumerate() {
            if c < GROUP {
                bytes += u64::from(c);
            } else if !charges.get(..i).is_some_and(|earlier| earlier.contains(&c)) {
                if let Some(a) = self.accounts.get(index(c ^ GROUP)) {
                    if charges.iter().filter(|&&v| v == c).count() == index(a.members) {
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
        let Some(a) = self.accounts.get_mut(index(i)) else { return 0 };
        let Some(left) = a.members.checked_sub(1) else { return 0 };
        a.members = left;
        if a.members != 0 {
            return 0;
        }
        let bytes = core::mem::replace(&mut a.bytes, self.free);
        self.free = i + 1;
        u64::from(bytes)
    }
}
