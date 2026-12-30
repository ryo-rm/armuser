//! IPC_64 records have a 36-byte permission header. Times occupy two words.
use super::wire::Field;

// IPC_SET consumes the permissions and, for a queue, the byte limit.
pub fn permissions<const N: usize>(raw: &[u8; N]) -> [u8; 120] {
    let mut out = [0; 120];
    Field::<0, 22>::write(&mut out, Field::<0, 22>::read(raw));
    out
}

pub fn set_queue(raw: &[u8; 88]) -> [u8; 120] {
    let mut out = permissions(raw);
    Field::<88, 4>::write(&mut out, Field::<68, 4>::read(raw));
    out
}

pub fn queue(native: &[u8; 120]) -> [u8; 88] {
    fields!(native, 88, (0, 0, 26), (36, 48, 24), (60, 72, 4), (64, 80, 4), (68, 88, 4), (72, 96, 8))
}

pub fn semaphore(native: &[u8; 88]) -> [u8; 64] {
    fields!(native, 64, (0, 0, 26), (36, 48, 20))
}

pub fn segment(native: &[u8; 112]) -> [u8; 84] {
    fields!(native, 84, (0, 0, 26), (36, 48, 4), (40, 56, 36))
}

pub fn mq_attr(raw: [u8; 32]) -> [u8; 64] {
    let mut out = [0; 64];
    for (slot, value) in out.as_chunks_mut::<8>().0.iter_mut().zip(raw.as_chunks::<4>().0) {
        *slot = i64::from(i32::from_le_bytes(*value)).to_le_bytes();
    }
    out
}

pub fn sigevent(raw: [u8; 64]) -> [u8; 64] {
    fields!(&raw, 64, (0, 0, 4), (8, 4, 56))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions_omit_padding_and_counts() {
        let bytes = [0xaa; 120];
        let arm = queue(&bytes);
        assert_eq!(arm[26..36], [0; 10]);
        assert_eq!(arm[80..], [0; 8]);
        let input = set_queue(&arm);
        assert_eq!(input[..22], bytes[..22]);
        assert_eq!(input[22..88], [0; 66]);
        assert_eq!(input[88..92], bytes[88..92]);
        assert_eq!(input[92..], [0; 28]);
    }

    #[test]
    fn sigevent_widens_the_value_only() {
        let mut raw = [0xff; 64];
        raw[4..8].copy_from_slice(&12_u32.to_le_bytes());
        let event = sigevent(raw);
        assert_eq!(event[4..8], [0; 4]);
        assert_eq!(event[8..], raw[4..60]);
    }
}
