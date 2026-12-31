#![forbid(unsafe_code)]

pub fn call_chain(pc: u64, fp: u64, out: &mut [u64], mut read: impl FnMut(u64) -> Option<[u8; 16]>) -> usize {
    let Some(first) = out.first_mut() else { return 0 };
    *first = pc;
    let mut n = 1;
    let mut fp = fp;
    while n < out.len() && fp != 0 && fp.is_multiple_of(8) {
        let Some(record) = read(fp) else { break };
        let (prev, lr) = split(record);
        if lr == 0 {
            break;
        }
        if let Some(slot) = out.get_mut(n) {
            *slot = lr;
        }
        n += 1;
        if prev <= fp {
            break;
        }
        fp = prev;
    }
    n
}

fn split(r: [u8; 16]) -> (u64, u64) {
    let [a0, a1, a2, a3, a4, a5, a6, a7, b0, b1, b2, b3, b4, b5, b6, b7] = r;
    (u64::from_le_bytes([a0, a1, a2, a3, a4, a5, a6, a7]), u64::from_le_bytes([b0, b1, b2, b3, b4, b5, b6, b7]))
}
