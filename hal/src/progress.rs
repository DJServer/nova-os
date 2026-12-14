//! Probe only. APs count successful receives. Only the BSP arms a single
//! timeout after unlink commits, and observes the counters across device work.
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
pub static RECEIVES: AtomicU64 = AtomicU64::new(0);
pub static ARM: AtomicBool = AtomicBool::new(false);
pub static EXPIRE: AtomicBool = AtomicBool::new(false);
pub static DURING_TIMEOUT: AtomicU64 = AtomicU64::new(0);
pub static DURING_DELETE: AtomicU64 = AtomicU64::new(0);
pub static DURING_SERVICE: AtomicU64 = AtomicU64::new(0);

pub struct Window(&'static AtomicU64, u64);
impl Window {
    pub fn new(total: &'static AtomicU64) -> Self {
        Self(total, RECEIVES.load(SeqCst))
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        self.0.fetch_add(RECEIVES.load(SeqCst) - self.1, SeqCst);
    }
}
