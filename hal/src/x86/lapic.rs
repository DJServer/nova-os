use core::{
    arch::asm,
    marker::PhantomData,
    ptr,
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
};
use nova_abi::{FRAME_SIZE, smp::Mailbox};

pub const WAKE_VECTOR: u8 = 0xf0;
pub const TIMER_VECTOR: u8 = 0xf1;
pub const TLB_VECTOR: u8 = 0xf2;
pub(super) const SPURIOUS_VECTOR: u8 = 0xff;

const APIC_BASE: u32 = 0x1b;
const APIC_ENABLE: u64 = 1 << 11;
const X2APIC_ENABLE: u64 = 1 << 10;
const APIC_ADDRESS: u64 = 0x000f_ffff_ffff_f000;
const GS_BASE: u32 = 0xc000_0101;
const VERSION: usize = 0x30;
const TPR: usize = 0x80;
const EOI: usize = 0xb0;
const SVR: usize = 0xf0;
const ICR_LOW: usize = 0x300;
const ICR_HIGH: usize = 0x310;
const LVT_CMCI: usize = 0x2f0;
const LVT_TIMER: usize = 0x320;
const LVT_THERMAL: usize = 0x330;
const LVT_PERFORMANCE: usize = 0x340;
const LVT_LINT0: usize = 0x350;
const LVT_LINT1: usize = 0x360;
const LVT_ERROR: usize = 0x370;
const TIMER_INITIAL: usize = 0x380;
#[cfg(feature = "hardware")]
const TIMER_CURRENT: usize = 0x390;
#[cfg(feature = "hardware")]
const PERIODIC: u32 = 1 << 17;
const TIMER_DIVIDE: usize = 0x3e0;
const MASKED: u32 = 1 << 16;
/// LVT delivery mode ExtINT: the legacy PIC supplies the vector.
const EXTINT: u32 = 0b111 << 8;
const SOFTWARE_ENABLE: u32 = 1 << 8;
const DELIVERY_PENDING: u32 = 1 << 12;
const DIVIDE_BY_16: u32 = 3;
const DELIVERY_POLLS: usize = 100_000;
const X2APIC_MSRS: u32 = 0x800;
const X2APIC_ICR: u32 = 0x830;
/// The `Events` access word that selects x2APIC MSRs instead of a mapping.
const MSR_ACCESS: u64 = 0;

/// How the executing processor's enabled local APIC is reached.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// xAPIC registers in the 4 KiB page at this physical address.
    Xapic(u64),
    /// x2APIC registers in MSRs 0x800 to 0x8ff, with 32-bit APIC IDs.
    X2apic,
}

/// # Safety
/// Call at ring zero on the processor whose local APIC will be accessed.
pub unsafe fn enabled_mode() -> Option<Mode> {
    let features = core::arch::x86_64::__cpuid(1);
    if features.edx & (1 << 9) == 0 {
        return None;
    }
    // SAFETY: CPUID confirmed the local APIC and the caller is in ring zero.
    let base = unsafe { read_msr(APIC_BASE) };
    let address = base & APIC_ADDRESS;
    match base & (APIC_ENABLE | X2APIC_ENABLE) {
        APIC_ENABLE if address != 0 => Some(Mode::Xapic(address)),
        // The enable bits can only be in this state if CPUID reports x2APIC.
        enabled if enabled == APIC_ENABLE | X2APIC_ENABLE && features.ecx & (1 << 21) != 0 => {
            Some(Mode::X2apic)
        }
        _ => None,
    }
}

/// Access to this processor's local APIC, through a supervisor MMIO mapping
/// of its xAPIC page or through its x2APIC MSRs.
pub struct LocalApic {
    // The mapped xAPIC page, or MSR_ACCESS.
    address: usize,
    _local: PhantomData<*mut ()>,
}

impl LocalApic {
    /// # Safety
    /// The address must map this CPU's enabled xAPIC page as uncacheable
    /// supervisor memory. It must stay mapped while any local handler uses it.
    pub unsafe fn new(address: usize) -> Self {
        assert_ne!(address as u64, MSR_ACCESS);
        Self {
            address,
            _local: PhantomData,
        }
    }

    /// # Safety
    /// This CPU's local APIC must be enabled in x2APIC mode, and stay so
    /// while any local handler uses it.
    pub unsafe fn x2apic() -> Self {
        Self {
            address: MSR_ACCESS as usize,
            _local: PhantomData,
        }
    }

    fn uses_msrs(&self) -> bool {
        self.address as u64 == MSR_ACCESS
    }

    /// # Safety
    /// This AP owns its LAPIC and has the AP interrupt gates installed. The
    /// BSP owns platform interrupt routing. Keep interrupts masked on entry.
    pub unsafe fn enable_receiver(&self, events: &'static Events) {
        let maximum = (self.read(VERSION) >> 16) & 0xff;
        self.write(TIMER_INITIAL, 0);
        self.write(LVT_TIMER, MASKED | u32::from(TIMER_VECTOR));
        for (minimum, offset) in [
            (1, LVT_LINT0),
            (2, LVT_LINT1),
            (3, LVT_ERROR),
            (4, LVT_PERFORMANCE),
            (5, LVT_THERMAL),
            (6, LVT_CMCI),
        ] {
            if maximum >= minimum {
                self.write(offset, self.read(offset) | MASKED);
            }
        }
        self.write(TPR, 0);
        events.mmio.store(self.address as u64, Ordering::Relaxed);
        // SAFETY: This secondary CPU owns its GS base and its persistent event slot.
        unsafe { write_msr(GS_BASE, (events as *const Events).addr() as u64) };
        self.write(SVR, SOFTWARE_ENABLE | u32::from(SPURIOUS_VECTOR));
    }

    /// # Safety
    /// This CPU owns its local APIC's ICR and keeps interrupts masked for this
    /// entire scope. Only send fixed interrupts to APs whose matching handlers
    /// are ready.
    pub unsafe fn with_sender<T>(&self, send: impl FnOnce(&Sender<'_>) -> T) -> T {
        let previous = self.read(SVR);
        if previous & SOFTWARE_ENABLE == 0 {
            self.write(
                SVR,
                previous & !0xff | SOFTWARE_ENABLE | u32::from(SPURIOUS_VECTOR),
            );
        }
        let sender = Sender {
            apic: self,
            previous,
        };
        send(&sender)
    }

    pub fn arm_one_shot(&self, ticks: u32) {
        self.write(TIMER_DIVIDE, DIVIDE_BY_16);
        self.write(LVT_TIMER, u32::from(TIMER_VECTOR));
        self.write(TIMER_INITIAL, ticks);
    }

    pub fn stop_timer(&self) {
        self.write(TIMER_INITIAL, 0);
    }

    /// Let the BSP's local APIC deliver fixed IPIs while the legacy PIC keeps
    /// reaching the BSP through LINT0 in virtual-wire mode (ADR 0116).
    ///
    /// # Safety
    /// Call on the BSP at ring zero with interrupts masked, with gates for
    /// [`WAKE_VECTOR`] and the spurious vector installed.
    pub unsafe fn enable_bsp_receiver(&self) {
        self.write(LVT_TIMER, MASKED | u32::from(TIMER_VECTOR));
        self.write(LVT_LINT0, EXTINT);
        self.write(TPR, 0);
        self.write(SVR, SOFTWARE_ENABLE | u32::from(SPURIOUS_VECTOR));
    }

    /// Count this APIC's timer, divided by 16, while `wait` runs.
    ///
    /// # Safety
    /// Call on the CPU that owns this APIC at ring zero with interrupts
    /// masked, its spurious gate installed and its timer unused.
    #[cfg(feature = "hardware")]
    pub unsafe fn count_during(&self, wait: impl FnOnce()) -> u32 {
        self.write(SVR, SOFTWARE_ENABLE | u32::from(SPURIOUS_VECTOR));
        self.write(TIMER_DIVIDE, DIVIDE_BY_16);
        self.write(LVT_TIMER, MASKED | u32::from(TIMER_VECTOR));
        self.write(TIMER_INITIAL, u32::MAX);
        wait();
        let left = self.read(TIMER_CURRENT);
        self.write(TIMER_INITIAL, 0);
        u32::MAX - left
    }

    /// Deliver `vector` every `ticks` ticks.
    #[cfg(feature = "hardware")]
    pub(super) fn start_periodic(&self, vector: u8, ticks: u32) {
        self.write(SVR, SOFTWARE_ENABLE | u32::from(SPURIOUS_VECTOR));
        self.write(TIMER_DIVIDE, DIVIDE_BY_16);
        self.write(LVT_TIMER, PERIODIC | u32::from(vector));
        self.write(TIMER_INITIAL, ticks);
    }

    /// The register page's address, or [`MSR_ACCESS`].
    #[cfg(feature = "hardware")]
    pub(super) fn access(&self) -> u64 {
        self.address as u64
    }

    /// # Safety
    /// `access` came from [`Self::access`] on this CPU, and is still mapped.
    #[cfg(feature = "hardware")]
    pub(super) unsafe fn from_access(access: u64) -> Self {
        Self {
            address: access as usize,
            _local: PhantomData,
        }
    }

    /// Acknowledge the interrupt this CPU's local APIC delivered last.
    pub fn end_of_interrupt(&self) {
        self.write(EOI, 0);
    }

    fn read(&self, offset: usize) -> u32 {
        if self.uses_msrs() {
            // SAFETY: x2APIC mode is enabled on this CPU, which maps each
            // 16-byte xAPIC register to one MSR. Only low halves are used.
            return unsafe { read_msr(X2APIC_MSRS + (offset >> 4) as u32) } as u32;
        }
        let register = ptr::with_exposed_provenance::<u32>(self.address + offset);
        // SAFETY: This is an aligned, readable register of the live xAPIC page.
        unsafe { register.read_volatile() }
    }

    fn write(&self, offset: usize, value: u32) {
        if self.uses_msrs() {
            // SAFETY: As in `read`. This CPU owns its local APIC registers.
            unsafe { write_msr(X2APIC_MSRS + (offset >> 4) as u32, u64::from(value)) };
            return;
        }
        let register = ptr::with_exposed_provenance_mut::<u32>(self.address + offset);
        // SAFETY: This is an aligned, writable register of this CPU's xAPIC page.
        unsafe { register.write_volatile(value) };
    }
}

pub struct Sender<'a> {
    apic: &'a LocalApic,
    previous: u32,
}

impl Sender<'_> {
    pub fn wake(&self, apic_id: u32) -> bool {
        self.send_fixed(apic_id, WAKE_VECTOR)
    }

    pub fn invalidate(&self, apic_id: u32) -> bool {
        self.send_fixed(apic_id, TLB_VECTOR)
    }

    fn send_fixed(&self, apic_id: u32, vector: u8) -> bool {
        if self.apic.uses_msrs() {
            // x2APIC IDs are 32-bit and all ones is the broadcast destination.
            if apic_id == u32::MAX {
                return false;
            }
            // SAFETY: x2APIC mode is enabled on this CPU and the caller owns
            // its ICR. One MSR write sends a fixed, physical, edge interrupt.
            unsafe { write_msr(X2APIC_ICR, u64::from(apic_id) << 32 | u64::from(vector)) };
            return true;
        }
        if apic_id >= 0xff || !self.wait_for_delivery() {
            return false;
        }
        self.apic.write(ICR_HIGH, apic_id << 24);
        self.apic.write(ICR_LOW, u32::from(vector));
        self.wait_for_delivery()
    }

    // The x2APIC ICR has no delivery status: the processor accepts each
    // write in order, so only the xAPIC path waits.
    fn wait_for_delivery(&self) -> bool {
        for _ in 0..DELIVERY_POLLS {
            if self.apic.read(ICR_LOW) & DELIVERY_PENDING == 0 {
                return true;
            }
            core::hint::spin_loop();
        }
        false
    }
}

impl Drop for Sender<'_> {
    fn drop(&mut self) {
        if self.previous & SOFTWARE_ENABLE == 0 {
            self.apic.write(SVR, self.previous);
        }
    }
}

pub struct Events {
    // The mapped xAPIC page, or MSR_ACCESS in x2APIC mode.
    mmio: AtomicU64,
    wakes: AtomicU32,
    ticks: AtomicU32,
    invalidation: Mailbox,
}

impl Events {
    pub const fn new() -> Self {
        Self {
            mmio: AtomicU64::new(0),
            wakes: AtomicU32::new(0),
            ticks: AtomicU32::new(0),
            invalidation: Mailbox::new(),
        }
    }

    pub fn wakes(&self) -> u32 {
        self.wakes.load(Ordering::Acquire)
    }

    pub fn ticks(&self) -> u32 {
        self.ticks.load(Ordering::Acquire)
    }

    pub fn request_invalidation(&self, page: u64) -> Option<u64> {
        if page >> 47 != 0x1ffff || !page.is_multiple_of(FRAME_SIZE) {
            return None;
        }
        self.invalidation.submit(page)
    }

    pub fn invalidation_response(&self, generation: u64) -> Option<u64> {
        self.invalidation.response(generation)
    }
}

impl Default for Events {
    fn default() -> Self {
        Self::new()
    }
}

/// Rebind this AP's event slot after an entry from ring three, which can
/// reload GS, then perform the work of an interrupted local vector.
///
/// # Safety
/// Call on the AP that owns `events`, in ring zero with interrupts masked,
/// once per entry from ring three. Its local APIC page must still be mapped.
pub unsafe fn recover_user_entry(events: &'static Events, vector: u64) {
    // SAFETY: This AP owns its GS base and the persistent event slot.
    unsafe { write_msr(GS_BASE, (events as *const Events).addr() as u64) };
    match u8::try_from(vector) {
        Ok(WAKE_VECTOR) => nova_ap_wake_handler(),
        Ok(TIMER_VECTOR) => nova_ap_timer_handler(),
        Ok(TLB_VECTOR) => nova_ap_tlb_handler(),
        _ => {}
    }
}

#[unsafe(no_mangle)]
extern "C" fn nova_ap_wake_handler() {
    // SAFETY: The AP gate is enabled only after the local event slot is bound.
    let events = unsafe { acknowledge_event() };
    events.wakes.fetch_add(1, Ordering::Release);
}

#[unsafe(no_mangle)]
extern "C" fn nova_ap_timer_handler() {
    // SAFETY: The AP gate is enabled only after the local event slot is bound.
    let events = unsafe { acknowledge_event() };
    events.ticks.fetch_add(1, Ordering::Release);
}

#[unsafe(no_mangle)]
extern "C" fn nova_ap_tlb_handler() {
    // SAFETY: The AP gate is enabled only after the local event slot is bound.
    let events = unsafe { acknowledge_event() };
    if let Some((generation, page)) = events.invalidation.pending() {
        // SAFETY: This ring-zero gate runs on a ready AP. The producer checked
        // that the address is a canonical supervisor page before publication.
        unsafe { super::invalidate_page(page) };
        events.invalidation.complete(generation, 0);
    }
}

unsafe fn acknowledge_event() -> &'static Events {
    // SAFETY: The AP's GS base names a persistent slot and its MMIO is still mapped.
    let events = unsafe { &*(read_msr(GS_BASE) as *const Events) };
    // The local slot records the live, uncacheable xAPIC mapping, or that
    // this CPU enabled its receiver in x2APIC mode.
    let lapic = LocalApic {
        address: events.mmio.load(Ordering::Relaxed) as usize,
        _local: PhantomData,
    };
    lapic.write(EOI, 0);
    events
}

unsafe fn read_msr(register: u32) -> u64 {
    let (low, high): (u32, u32);
    // SAFETY: The caller is in ring zero and the MSR is supported on this CPU.
    unsafe {
        asm!("rdmsr", in("ecx") register, out("eax") low, out("edx") high, options(nostack));
    }
    (u64::from(high) << 32) | u64::from(low)
}

unsafe fn write_msr(register: u32, value: u64) {
    // SAFETY: The caller is in ring zero and owns the selected MSR.
    unsafe {
        asm!(
            "wrmsr", in("ecx") register, in("eax") value as u32,
            in("edx") (value >> 32) as u32, options(nostack),
        );
    }
}
