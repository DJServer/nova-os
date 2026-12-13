pub const BINS: usize = 256;
pub fn bucket(value: u64) -> usize {
    let shift = value.max(1).ilog2().saturating_sub(3);
    (shift as usize * 8 + (value >> shift) as usize).min(BINS - 1)
}
pub fn upper(bin: usize) -> u64 {
    if bin == BINS - 1 {
        return u64::MAX;
    }
    let shift = (bin / 8).saturating_sub(1);
    (((bin - 8 * shift + 1) as u64) << shift) - 1
}
