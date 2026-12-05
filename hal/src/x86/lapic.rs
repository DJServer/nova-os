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
const TIMER_DIVIDE: usize = 0x3e0;
const MASKED: u32 = 1 << 16;
const SOFTWARE_ENABLE: u32 = 1 << 8;
const DELIVERY_PENDING: u32 = 1 << 12;
const DIVIDE_BY_16: u32 = 3;
const DELIVERY_POLLS: usize = 100_000;

/// # Safety
/// Call at ring zero on the processor whose local APIC will be accessed.
pub unsafe fn enabled_xapic_base() -> Option<u64> {
    if core::arch::x86_64::__cpuid(1).edx & (1 << 9) == 0 {
        return None;
    }
    // SAFETY: CPUID confirmed the local APIC and the caller is in ring zero.
    let base = unsafe { read_msr(APIC_BASE) };
    let address = base & APIC_ADDRESS;
    (base & (APIC_ENABLE | X2APIC_ENABLE) == APIC_ENABLE && address != 0).then_some(address)
}

/// Access to this processor's local xAPIC through a supervisor MMIO mapping.
pub struct LocalApic {
    address: usize,
    _local: PhantomData<*mut ()>,
}

impl LocalApic {
    /// # Safety
    /// The address must map this CPU's enabled xAPIC page as uncacheable
    /// supervisor memory. It must stay mapped while any local handler uses it.
    pub unsafe fn new(address: usize) -> Self {
        Self {
            address,
            _local: PhantomData,
        }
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

    fn read(&self, offset: usize) -> u32 {
        let register = ptr::with_exposed_provenance::<u32>(self.address + offset);
        // SAFETY: This is an aligned, readable register of the live xAPIC page.
        unsafe { register.read_volatile() }
    }

    fn write(&self, offset: usize, value: u32) {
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
        if apic_id >= 0xff || !self.wait_for_delivery() {
            return false;
        }
        self.apic.write(ICR_HIGH, apic_id << 24);
        self.apic.write(ICR_LOW, u32::from(vector));
        self.wait_for_delivery()
    }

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
    // SAFETY: The local slot records the live, uncacheable xAPIC mapping.
    let lapic = unsafe { LocalApic::new(events.mmio.load(Ordering::Relaxed) as usize) };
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
