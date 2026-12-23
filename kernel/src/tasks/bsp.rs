//! Program ownership is selected before publication and never changes
//! while a task, observer or loan can refer to the program (ADR 0177).
use super::{Program, RUNTIME, RuntimeSlot};
use core::{
    cell::RefCell,
    sync::atomic::{AtomicBool, Ordering},
};

struct Private(RefCell<RuntimeSlot>);

// SAFETY: Only the BSP startup, trap and retirement paths below borrow
// this cell. AP settlement and observation use only the separate shared
// slot. The BSP masks interrupts through each borrow. RefCell rejects
// reentry and no borrow may cross a return to user mode.
unsafe impl Sync for Private {}

static PRIVATE: Private = Private(RefCell::new(RuntimeSlot(None)));
// Written only on the BSP between programs. This is a routing flag,
// never a synchronization mechanism for publishing tasks to APs.
static LOCAL: AtomicBool = AtomicBool::new(false);

pub(super) fn local() -> bool {
    LOCAL.load(Ordering::Relaxed)
}

pub(super) fn select(program: Program) {
    assert!(PRIVATE.0.borrow().0.is_none());
    let fixed = matches!(program, Program::Demo | Program::Hello);
    #[cfg(feature = "serial-console")]
    let fixed = fixed || matches!(program, Program::Increment(_) | Program::Desktop);
    LOCAL.store(
        !crate::ap::observer::enabled() && (fixed || !crate::cpusets::has_ap()),
        Ordering::Relaxed,
    );
}

/// Only BSP callers. Borrow in place to keep the program off the trap stack.
#[inline]
pub(super) fn with_slot<T>(access: impl FnOnce(&mut RuntimeSlot) -> T) -> T {
    if local() {
        access(&mut PRIVATE.0.borrow_mut())
    } else {
        let cpu = super::this_cpu();
        access(&mut super::guard::Reporting::new(RUNTIME.lock(cpu), cpu))
    }
}
