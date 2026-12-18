//! Permanent scheduler storage (ADR 0154). Domain accounting can be
//! updated outside the runtime lock. Keep these atomic rows mapped even
//! between two uses of a slot. Queues use the same lifetime for links.
use crate::{cputime::NO_DOMAIN, paging::ExecutionClock};
use core::{
    ptr, slice,
    sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering},
};
use nova_abi::{objects::Layout, smp::Link};

pub(crate) const BASE: u64 = 0xffff_fb80_0000_0000;
// The BSP publishes the completed arrays once before AP startup.
static READY: AtomicBool = AtomicBool::new(false);

pub(crate) struct Account {
    #[cfg(feature = "benchmark")]
    pub stats: crate::tasks::domain_metrics::Stats,
    pub used: AtomicU64,
    // Only runtime lock holders modify escrow. It survives rollover
    // until every corresponding AP loan returns.
    pub held: AtomicU64,
    pub limit: AtomicU64,
    pub guarantee: AtomicU64,
    pub weight: AtomicU64,
    pub parent: AtomicU16,
    pub holds: AtomicBool,
}

impl Account {
    fn new() -> Self {
        Self {
            #[cfg(feature = "benchmark")]
            stats: Default::default(),
            used: AtomicU64::new(0),
            held: AtomicU64::new(0),
            limit: AtomicU64::new(u64::MAX),
            guarantee: AtomicU64::new(0),
            weight: AtomicU64::new(nova_abi::domains::DEFAULT_CPU_WEIGHT),
            parent: AtomicU16::new(NO_DOMAIN),
            holds: AtomicBool::new(false),
        }
    }
}

const _: () =
    assert!(4096 % align_of::<Account>() == 0 && align_of::<Account>() >= align_of::<Link>());

// The independent physical-frame probe also checks this layout.
const _: () = assert!(
    size_of::<Account>() == if cfg!(feature = "benchmark") { 96 } else { 48 }
        && size_of::<Link>() == 6
        && size_of::<ExecutionClock>() == 24
        && align_of::<Account>() >= align_of::<ExecutionClock>()
        && align_of::<ExecutionClock>() >= align_of::<Link>()
);

pub(crate) fn pages(layout: Layout) -> usize {
    (layout.domains() * size_of::<Account>()
        + layout.tasks() * (size_of::<ExecutionClock>() + 2 * size_of::<Link>()))
    .div_ceil(4096)
}

fn accounts_ptr() -> *mut Account {
    ptr::with_exposed_provenance_mut(BASE as usize)
}

fn clocks_ptr(layout: Layout) -> *mut ExecutionClock {
    accounts_ptr().wrapping_add(layout.domains()).cast()
}

fn links_ptr(layout: Layout) -> *mut Link {
    clocks_ptr(layout).wrapping_add(layout.tasks()).cast()
}

pub(crate) fn clock(slot: usize) -> &'static ExecutionClock {
    assert!(READY.load(Ordering::Acquire));
    let layout = crate::paging::object_layout();
    assert!(slot < layout.tasks());
    // SAFETY: The permanent array is initialized before publication. The
    // execution claim serializes charges and retirement precedes slot reuse.
    unsafe { &*clocks_ptr(layout).add(slot) }
}

/// # Safety
/// Called once on the BSP after installing the private root. Its scheduler
/// region owns pages(layout) consecutive writable virtual pages forever.
pub(crate) unsafe fn initialize() {
    let layout = crate::paging::object_layout();
    assert!(!READY.load(Ordering::Relaxed));
    for i in 0..layout.domains() {
        // SAFETY: The account prefix is aligned and exclusively owned by the BSP.
        unsafe { accounts_ptr().add(i).write(Account::new()) };
    }
    for i in 0..layout.tasks() {
        // SAFETY: The BSP exclusively owns the aligned rows between accounts and links.
        unsafe { clocks_ptr(layout).add(i).write(ExecutionClock::new()) };
    }
    for i in 0..2 * layout.tasks() {
        // SAFETY: The aligned suffix fits both bands and follows all clocks.
        unsafe { links_ptr(layout).add(i).write(Link::new()) };
    }
    READY.store(true, Ordering::Release);
}

pub(crate) fn accounts() -> &'static [Account] {
    assert!(READY.load(Ordering::Acquire));
    // SAFETY: Publication follows initialization. Immutable mappings outlive
    // all references. Only atomic fields change under the CPU protocols.
    unsafe { slice::from_raw_parts(accounts_ptr(), crate::paging::object_layout().domains()) }
}

pub(crate) enum Band {
    Ordinary,
    Guaranteed,
}
impl AsRef<[Link]> for Band {
    fn as_ref(&self) -> &[Link] {
        assert!(READY.load(Ordering::Acquire));
        let layout = crate::paging::object_layout();
        let start = match self {
            Self::Ordinary => 0,
            Self::Guaranteed => layout.tasks(),
        };
        // SAFETY: Both adjacent arrays are permanently mapped, initialized
        // before publication, and accessed only through atomic queue links.
        unsafe { slice::from_raw_parts(links_ptr(layout).add(start), layout.tasks()) }
    }
}
