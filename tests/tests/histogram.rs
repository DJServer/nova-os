#[path = "../../hal/src/histogram.rs"]
mod histogram;
use histogram::*;
#[test]
fn buckets_cover_each_cycle_once_and_saturate() {
    for bin in 0..BINS {
        assert_eq!(bucket(upper(bin)), bin);
        if bin > 0 {
            assert_eq!(bucket(upper(bin - 1) + 1), bin);
        }
    }
    assert_eq!(bucket(0), 0);
}
