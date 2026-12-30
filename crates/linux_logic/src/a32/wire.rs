//! Fixed-size fields in the little-endian ARM layouts.

/// Both the source and destination records must contain the entire field.
pub struct Field<const OFFSET: usize, const WIDTH: usize>;

impl<const OFFSET: usize, const WIDTH: usize> Field<OFFSET, WIDTH> {
    #[inline]
    pub fn read<const N: usize>(bytes: &[u8; N]) -> [u8; WIDTH] {
        const { assert!(OFFSET + WIDTH <= N) };
        let mut out = [0; WIDTH];
        out.copy_from_slice(bytes.split_at(OFFSET).1.split_at(WIDTH).0);
        out
    }

    #[inline]
    pub fn write<const N: usize>(bytes: &mut [u8; N], field: [u8; WIDTH]) {
        const { assert!(OFFSET + WIDTH <= N) };
        bytes.split_at_mut(OFFSET).1.split_at_mut(WIDTH).0.copy_from_slice(&field);
    }
}

/// Convert an array of native long values to low words.
pub fn words<const N: usize>(native: &[u8]) -> Option<[u8; N]> {
    let (values, rest) = native.as_chunks::<8>();
    let mut out = [0; N];
    let (words, extra) = out.as_chunks_mut::<4>();
    if !rest.is_empty() || !extra.is_empty() || values.len() != words.len() {
        return None;
    }
    for (dst, src) in words.iter_mut().zip(values) {
        *dst = Field::<0, 4>::read(src);
    }
    Some(out)
}
