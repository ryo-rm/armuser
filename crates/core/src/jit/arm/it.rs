#![forbid(unsafe_code)]
use crate::jit::wasm::*;

use super::*;

fn next(it: u8) -> u8 {
    if it & 7 == 0 {
        0
    } else {
        it & 0xe0 | (it << 1 & 31)
    }
}

impl Arm<'_, '_> {
    pub(super) fn arm_set_it(&mut self, it: u8) {
        self.get(ST);
        self.i32c(i64::from(it));
        self.mem(I32_STORE8, a32::IT_OFFSET);
    }

    pub(super) fn arm_it(&mut self, words: &[u32; PAGE_WORDS], mut it: u8, features: u64) {
        self.at += 2;
        self.count += 1;
        while it != 0 && self.at < 4096 && !cfg!(armuser_a32_replay) {
            let Some(len) = self.arm_it_step(words, it, features) else {
                return;
            };
            self.at += len;
            self.count += 1;
            it = next(it);
        }
        if it != 0 {
            self.arm_set_it(it);
        }
        if self.at == 4096 {
            self.arm_cross(0, 0);
        } else {
            self.arm_exit(0, 0);
            if cfg!(armuser_a32_replay) {
                self.ret(LEAVE);
            } else {
                self.e.i32c(i64::from(offset(self.at)) + 1);
                self.set(K);
                self.br_loop();
            }
        }
    }

    // Private paths enter with architectural ITSTATE zero. Materialize the current position only
    // on exits that need it. A taken last branch can then use the ordinary jump or exchange unchanged.
    fn arm_it_step(&mut self, words: &[u32; PAGE_WORDS], it: u8, features: u64) -> Option<usize> {
        let (bits, len) = instruction(words, self.at, Mode::Thumb);
        let end = self.at + len;
        if end > 4096 && !cfg!(armuser_a32_replay) {
            self.arm_set_it(it);
            self.arm_exit(0, 0);
            self.ret(INTERP);
            return None;
        }
        self.it = it;
        let i = a32::decode_bytes(bits, true);
        let inline = if end <= 4096 && i.predicated(it) {
            self.arm_page_end(end);
            self.arm_condition(it >> 4);
            let inline = self.arm_op(i, (Mode::Thumb, bits), features);
            if it >> 4 < 14 {
                self.end();
            }
            inline
        } else {
            false
        };
        if !inline {
            self.arm_helper();
        }
        self.it = 0;
        inline.then_some(len)
    }

    #[cfg(armuser_a32_replay)]
    pub(super) fn arm_replay_it(&mut self, words: &[u32; PAGE_WORDS], entry: u32, features: u64) {
        self.get(ST);
        self.mem(I32_LOAD8_U, a32::IT_OFFSET);
        self.block(IF);
        let it = self.replay_it;
        if it != 0 && self.at == crate::bits::index(entry) & !1 {
            self.get(ST);
            self.mem(I32_LOAD8_U, a32::IT_OFFSET);
            self.i32c(i64::from(it));
            self.op(I32_EQ);
            self.block(IF);
            self.arm_set_it(0);
            if let Some(len) = self.arm_it_step(words, it, features) {
                self.arm_set_it(next(it));
                self.arm_exit(offset(len), 1);
                self.ret(LEAVE);
            }
            self.end();
        }
        self.arm_helper();
        self.end();
    }
}
