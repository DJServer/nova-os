use core::arch::asm;

use super::{
    AlignedTss, DOUBLE_FAULT_IST, EXCEPTION_COUNT, GDT_ENTRIES, Gate, TableRegister,
    TaskStateSegment, USER_EXIT_VECTOR, gdt_for_tss,
    lapic::{SPURIOUS_VECTOR, TIMER_VECTOR, TLB_VECTOR, WAKE_VECTOR},
    nova_load_descriptor_tables,
};

const VECTORS: usize = 256;
const USER_CALLS: usize = 5;

// The BSP initializes the table before release. Every AP subsequently reads
// the same gates, whose IST selector resolves through that CPU's own TSS.
static mut IDT: [Gate; VECTORS] = [Gate::EMPTY; VECTORS];

pub struct Descriptors {
    gdt: [u64; GDT_ENTRIES],
    tss: AlignedTss,
}

impl Descriptors {
    pub const EMPTY: Self = Self {
        gdt: [0; GDT_ENTRIES],
        tss: AlignedTss(TaskStateSegment::new(0, 0)),
    };
}

unsafe extern "C" {
    fn nova_ap_stop() -> !;
    fn nova_ap_probe_guard(address: u64) -> u64;
    fn nova_ap_wake_stub();
    fn nova_ap_timer_stub();
    fn nova_ap_tlb_stub();
    fn nova_ap_spurious_stub();
    static nova_ap_exception_stubs: [unsafe extern "C" fn(); EXCEPTION_COUNT];
    static nova_ap_user_call_stubs: [unsafe extern "C" fn(); USER_CALLS];
}

/// # Safety
/// One BSP call before release. The table must remain mapped and immutable
/// after any AP loads it.
///
/// Every gate uses the AP's IST. A ring-three arrival saves the user context
/// there and the kernel then leaves that stack, so nested local interrupts
/// never find it in use. User system calls get DPL 3 gates; any other
/// software interrupt from ring three raises #GP and ends the slice.
pub unsafe fn prepare_idt() {
    let mut gates =
        [Gate::for_handler(nova_ap_stop as *const () as u64, DOUBLE_FAULT_IST, 0); VECTORS];
    // SAFETY: The assembly tables hold one valid code address per entry.
    let (exceptions, calls) = unsafe { (&nova_ap_exception_stubs, &nova_ap_user_call_stubs) };
    for (gate, stub) in gates.iter_mut().zip(exceptions) {
        *gate = Gate::for_handler(*stub as usize as u64, DOUBLE_FAULT_IST, 0);
    }
    for (offset, stub) in calls.iter().enumerate() {
        gates[USER_EXIT_VECTOR as usize + offset] =
            Gate::for_handler(*stub as usize as u64, DOUBLE_FAULT_IST, 3);
    }
    for (vector, handler) in [
        (WAKE_VECTOR, nova_ap_wake_stub as *const ()),
        (TIMER_VECTOR, nova_ap_timer_stub as *const ()),
        (TLB_VECTOR, nova_ap_tlb_stub as *const ()),
        (SPURIOUS_VECTOR, nova_ap_spurious_stub as *const ()),
    ] {
        gates[usize::from(vector)] = Gate::for_handler(handler as u64, DOUBLE_FAULT_IST, 0);
    }
    // SAFETY: The BSP is the only owner until AP release.
    unsafe { (&raw mut IDT).write(gates) };
}

/// # Safety
/// Ring zero with interrupts masked. The AP owns these descriptors and
/// stacks for the rest of the boot. All tables, stacks and handlers remain
/// mapped when the AP leaves the loader root.
pub unsafe fn install(storage: *mut Descriptors, stack: u64, emergency: u64) {
    // SAFETY: The raw fields are within this AP's reserved writable object.
    let (gdt, tss) = unsafe { (&raw mut (*storage).gdt, &raw mut (*storage).tss) };
    // SAFETY: No other CPU accesses these GDT and TSS fields.
    unsafe {
        tss.write(AlignedTss(TaskStateSegment::new(emergency, stack)));
        gdt.write(gdt_for_tss(tss.addr() as u64));
    }
    let gdtr = TableRegister {
        limit: (size_of::<[u64; GDT_ENTRIES]>() - 1) as u16,
        base: gdt.addr() as u64,
    };
    let idtr = TableRegister {
        limit: (size_of::<[Gate; VECTORS]>() - 1) as u16,
        base: (&raw const IDT).addr() as u64,
    };
    // SAFETY: The AP's descriptors and the published IDT are initialized.
    unsafe { nova_load_descriptor_tables(&raw const gdtr, &raw const idtr) };
}

/// # Safety
/// Invoke only on an AP with its isolated IDT and IST active. The address
/// must be a canonical kernel guard page under the current root.
pub unsafe fn probe_guard(address: u64) -> u64 {
    // SAFETY: The isolated #PF handler recognizes this instruction and returns
    // its interrupt stack pointer. An unexpected fault parks only this AP.
    unsafe { nova_ap_probe_guard(address) }
}

pub fn stack_pointer() -> u64 {
    let rsp;
    // SAFETY: Reading RSP does not modify the running stack.
    unsafe { asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)) };
    rsp
}

pub fn interrupts_masked() -> bool {
    let flags: u64;
    // SAFETY: PUSHFQ and POP read the local flags without changing them.
    unsafe { asm!("pushfq", "pop {}", out(reg) flags, options(preserves_flags)) };
    flags & (1 << 9) == 0
}

/// # Safety
/// The local APIC gates and event slot must be live. Invoke in ring zero
/// with IF clear, and retain that state on return.
pub unsafe fn idle_interruptible() {
    // SAFETY: STI's interrupt shadow makes entry to HLT indivisible with
    // respect to maskable interrupts. The caller handles pending events first.
    unsafe { asm!("sti", "hlt", "cli", options(nostack)) };
}
