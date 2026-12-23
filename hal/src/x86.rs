use core::{
    arch::asm,
    mem::{offset_of, size_of},
};

pub mod ap;
pub mod lapic;
mod timer;
pub mod tsc;
#[cfg(feature = "hardware")]
pub use timer::use_apic_timer;
pub use timer::{TIMER_HZ, acknowledge_timer, mask_timer, start_timer};

core::arch::global_asm!(
    include_str!("x86.S"),
    tss_selector = const TSS_SELECTOR,
    user_exit = const USER_EXIT_VECTOR,
    user_ipc_vector = const USER_IPC_VECTOR,
    run_service_vector = const USER_RUN_SERVICE_VECTOR,
    console_write_vector = const USER_CONSOLE_WRITE_VECTOR,
    task_control_vector = const USER_TASK_CONTROL_VECTOR,
    ap_wake_vector = const lapic::WAKE_VECTOR,
    ap_timer_vector = const lapic::TIMER_VECTOR,
    ap_tlb_vector = const lapic::TLB_VECTOR,
    context_words = const size_of::<UserContext>() / size_of::<u64>(),
    fx_state_size = const FX_STATE_SIZE,
);

const KERNEL_CODE: u16 = 0x08;
const EXCEPTION_COUNT: usize = 32;
const GDT_ENTRIES: usize = 7;
const USER_DATA: u16 = 0x2b;
const USER_CODE: u16 = 0x33;
pub use nova_abi::user::{
    CONSOLE_WRITE_VECTOR as USER_CONSOLE_WRITE_VECTOR, EXIT_VECTOR as USER_EXIT_VECTOR,
    IPC_VECTOR as USER_IPC_VECTOR, RUN_SERVICE_VECTOR as USER_RUN_SERVICE_VECTOR,
    TASK_CONTROL_VECTOR as USER_TASK_CONTROL_VECTOR,
};
const IDT_ENTRIES: usize = 256;
const DOUBLE_FAULT_IST: u8 = 1;
pub const DOUBLE_FAULT_VECTOR: u64 = 8;
pub const TSS_SELECTOR: u16 = 0x18;

// The BSP initializes the GDT once. LTR sets the TSS descriptor's busy bit.
static mut GDT: [u64; GDT_ENTRIES] = [0; GDT_ENTRIES];

#[repr(C, packed)]
struct TaskStateSegment {
    reserved0: u32,
    rsp: [u64; 3],
    reserved1: u64,
    ist: [u64; 7],
    reserved2: u64,
    reserved3: u16,
    io_map_base: u16,
}

impl TaskStateSegment {
    const fn new(double_fault_stack_top: u64, kernel_stack_top: u64) -> Self {
        Self {
            reserved0: 0,
            rsp: [kernel_stack_top, 0, 0],
            reserved1: 0,
            ist: [double_fault_stack_top, 0, 0, 0, 0, 0, 0],
            reserved2: 0,
            reserved3: 0,
            io_map_base: size_of::<Self>() as u16,
        }
    }
}

const _: () = {
    assert!(size_of::<TaskStateSegment>() == 104);
    assert!(offset_of!(TaskStateSegment, ist) == 36);
    assert!(offset_of!(TaskStateSegment, io_map_base) == 102);
};

#[repr(C, align(16))]
struct AlignedTss(TaskStateSegment);

static mut TSS: AlignedTss = AlignedTss(TaskStateSegment::new(0, 0));

fn tss_descriptor(base: u64) -> [u64; 2] {
    let limit = size_of::<TaskStateSegment>() as u64 - 1;
    let low = limit | ((base & 0x00ff_ffff) << 16) | (0x89 << 40) | ((base & 0xff00_0000) << 32);
    [low, base >> 32]
}

fn gdt_for_tss(base: u64) -> [u64; GDT_ENTRIES] {
    let [tss_low, tss_high] = tss_descriptor(base);
    [
        0,
        0x00af9b00_0000ffff,
        0x00cf9300_0000ffff,
        tss_low,
        tss_high,
        0x00cff300_0000ffff, // Ring 3 data.
        0x00affb00_0000ffff, // Ring 3 64-bit code.
    ]
}

#[repr(C, packed)]
struct TableRegister {
    limit: u16,
    base: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Gate {
    offset_low: u16,
    selector: u16,
    ist: u8,
    attributes: u8,
    offset_middle: u16,
    offset_high: u32,
    reserved: u32,
}

impl Gate {
    const EMPTY: Self = Self {
        offset_low: 0,
        selector: 0,
        ist: 0,
        attributes: 0,
        offset_middle: 0,
        offset_high: 0,
        reserved: 0,
    };

    fn for_handler(address: u64, ist: u8, privilege: u8) -> Self {
        Self {
            offset_low: address as u16,
            selector: KERNEL_CODE,
            ist,
            attributes: 0x8e | (privilege << 5),
            offset_middle: (address >> 16) as u16,
            offset_high: (address >> 32) as u32,
            reserved: 0,
        }
    }
}

static mut IDT: [Gate; IDT_ENTRIES] = [Gate::EMPTY; IDT_ENTRIES];

#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct UserContext {
    fx: [u8; FX_STATE_SIZE],
    high_registers: [u64; 8],
    rdi: u64,
    rsi: u64,
    rbp_rbx: [u64; 2],
    rdx: u64,
    rcx: u64,
    rax: u64,
    rip: u64,
    cs: u64,
    rflags: u64,
    rsp: u64,
    ss: u64,
}

// FXSAVE64 layout. Untouched bytes start at zero, including the empty x87
// tag word and all register data. FCW and MXCSR have architectural defaults.
const FX_STATE_SIZE: usize = 512;
const INITIAL_FX_STATE: [u8; FX_STATE_SIZE] = {
    let mut state = [0; FX_STATE_SIZE];
    state[0] = 0x7f;
    state[1] = 0x03;
    state[24] = 0x80;
    state[25] = 0x1f;
    state
};

const _: () = {
    assert!(core::mem::align_of::<UserContext>() == 16);
    assert!(size_of::<UserContext>() == FX_STATE_SIZE + 160);
    assert!(offset_of!(UserContext, high_registers) == FX_STATE_SIZE);
    assert!(offset_of!(UserContext, rip) == FX_STATE_SIZE + 120);
    assert!(offset_of!(UserContext, cs) == FX_STATE_SIZE + 128);
    assert!(offset_of!(UserContext, rdx) == FX_STATE_SIZE + 96);
    assert!(offset_of!(UserContext, rdi) == FX_STATE_SIZE + 64);
    assert!(offset_of!(UserContext, rsi) == FX_STATE_SIZE + 72);
};

impl UserContext {
    pub fn initial(entry: u64, stack: u64, task_id: u64, generation: u64) -> Self {
        Self {
            fx: INITIAL_FX_STATE,
            high_registers: [0; 8],
            rdi: task_id,
            rsi: 0,
            rbp_rbx: [0; 2],
            rdx: generation,
            rcx: 0,
            rax: 0,
            rip: entry,
            cs: u64::from(USER_CODE),
            rflags: 0x202, // Reserved bit 1 and IF. IOPL remains zero.
            rsp: stack,
            ss: u64::from(USER_DATA),
        }
    }

    pub fn is_user(&self) -> bool {
        self.cs & 3 == 3
    }

    pub fn with_startup_argument(mut self, mode: u64, argument: u64) -> Self {
        self.rsi = argument;
        self.rcx = mode;
        self
    }

    pub fn set_status(&mut self, status: u64) {
        self.rax = status;
    }

    pub fn operation(&self) -> u64 {
        self.rax
    }

    pub fn arguments(&self) -> (u64, u64) {
        (self.rdi, self.rsi)
    }

    pub fn first_argument(&self) -> u64 {
        self.rdi
    }

    pub fn set_ipc_reply(&mut self, reply: nova_abi::ipc::Reply) {
        self.set_status(reply.status);
        self.set_value(reply.value);
    }

    pub fn set_auxiliary_value(&mut self, value: u64) {
        self.rsi = value;
    }

    pub fn instruction_pointer(&self) -> u64 {
        self.rip
    }

    /// Move the saved RIP, for example back to a trapping instruction so
    /// that it executes again.
    pub fn set_instruction_pointer(&mut self, rip: u64) {
        self.rip = rip;
    }

    pub fn value(&self) -> u64 {
        self.rdx
    }

    pub fn fourth_argument(&self) -> u64 {
        self.rcx
    }

    pub fn set_value(&mut self, value: u64) {
        self.rdx = value;
    }

    pub fn register(&self, register: Register) -> u64 {
        match register {
            Register::Rax => self.rax,
            Register::Rbx => self.rbp_rbx[1],
            Register::Rbp => self.rbp_rbx[0],
            Register::High(number) => self.high_registers[high_index(number)],
        }
    }

    pub fn set_register(&mut self, register: Register, value: u64) {
        match register {
            Register::Rax => self.rax = value,
            Register::Rbx => self.rbp_rbx[1] = value,
            Register::Rbp => self.rbp_rbx[0] = value,
            Register::High(number) => self.high_registers[high_index(number)] = value,
        }
    }

    /// The low 64 bits of XMM`index` in the saved FXSAVE64 image.
    pub fn xmm_low(&self, index: usize) -> u64 {
        assert!(index < 16);
        let start = 160 + 16 * index;
        u64::from_le_bytes(self.fx[start..start + 8].try_into().expect("eight bytes"))
    }
}

/// A general-purpose register saved in a [`UserContext`]. `High` names R8–R15.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Register {
    Rax,
    Rbx,
    Rbp,
    High(u8),
}

fn high_index(number: u8) -> usize {
    assert!((8..=15).contains(&number), "not a high register");
    usize::from(15 - number)
}

unsafe extern "C" {
    static nova_exception_stubs: [unsafe extern "C" fn(); EXCEPTION_COUNT];
    fn nova_load_descriptor_tables(gdtr: *const TableRegister, idtr: *const TableRegister);
    fn nova_switch_address_space(
        root: u64,
        stack_top: usize,
        entry: extern "C" fn(u64, *mut ()) -> !,
        argument: *mut (),
    ) -> !;
    fn nova_probe_instruction_fetch(address: u64);
    fn nova_probe_double_fault(unmapped_stack_top: u64) -> !;
    fn nova_user_exit_stub();
    fn nova_user_ipc_stub();
    fn nova_run_service_stub();
    fn nova_console_write_stub();
    fn nova_task_control_stub();
    fn nova_timer_stub();
    fn nova_spurious_pic_stub();
    fn nova_bsp_wake_stub();
    fn nova_bsp_spurious_stub();
    fn nova_resume_user(context: *const UserContext) -> !;
}

/// # Safety
/// Invoke once on the bootstrap CPU at ring zero with interrupts masked.
/// Supply the aligned tops of the writable emergency and ring-zero entry stacks.
/// Keep these stacks, GDT, IDT, TSS and exception code mapped across CR3.
pub unsafe fn install_exception_tables(double_fault_stack_top: u64, kernel_stack_top: u64) {
    let tss = &raw mut TSS;
    let gdt = &raw mut GDT;
    // SAFETY: The BSP owns both objects before their first load. The GDT remains
    // writable so the processor can mark the TSS descriptor busy.
    unsafe {
        tss.write(AlignedTss(TaskStateSegment::new(
            double_fault_stack_top,
            kernel_stack_top,
        )));
        gdt.write(gdt_for_tss(tss.addr() as u64));
    }
    let idt = (&raw mut IDT).cast::<Gate>();
    // SAFETY: The assembly table contains one valid code address for every exception vector.
    for (vector, stub) in unsafe { &nova_exception_stubs }.iter().enumerate() {
        let ist = if vector as u64 == DOUBLE_FAULT_VECTOR {
            DOUBLE_FAULT_IST
        } else {
            0
        };
        // SAFETY: Only the bootstrap CPU can initialize the IDT, and it has not been loaded yet.
        unsafe {
            idt.add(vector)
                .write(Gate::for_handler(*stub as usize as u64, ist, 0))
        };
    }
    // SAFETY: The BSP owns the unused IDT slots reserved for timer, spurious IRQ and user calls.
    unsafe {
        idt.add(timer::IRQ0_VECTOR as usize)
            .write(Gate::for_handler(nova_timer_stub as *const () as u64, 0, 0));
        idt.add(timer::SPURIOUS_VECTOR as usize)
            .write(Gate::for_handler(
                nova_spurious_pic_stub as *const () as u64,
                0,
                0,
            ));
        idt.add(USER_EXIT_VECTOR as usize).write(Gate::for_handler(
            nova_user_exit_stub as *const () as u64,
            0,
            3,
        ));
        idt.add(USER_IPC_VECTOR as usize).write(Gate::for_handler(
            nova_user_ipc_stub as *const () as u64,
            0,
            3,
        ));
        idt.add(USER_RUN_SERVICE_VECTOR as usize)
            .write(Gate::for_handler(
                nova_run_service_stub as *const () as u64,
                0,
                3,
            ));
        idt.add(USER_CONSOLE_WRITE_VECTOR as usize)
            .write(Gate::for_handler(
                nova_console_write_stub as *const () as u64,
                0,
                3,
            ));
        idt.add(USER_TASK_CONTROL_VECTOR as usize)
            .write(Gate::for_handler(
                nova_task_control_stub as *const () as u64,
                0,
                3,
            ));
        // APs wake the idle BSP through its local APIC (ADR 0116).
        idt.add(lapic::WAKE_VECTOR as usize)
            .write(Gate::for_handler(
                nova_bsp_wake_stub as *const () as u64,
                0,
                0,
            ));
        idt.add(lapic::SPURIOUS_VECTOR as usize)
            .write(Gate::for_handler(
                nova_bsp_spurious_stub as *const () as u64,
                0,
                0,
            ));
    };
    let gdtr = TableRegister {
        limit: (size_of::<[u64; GDT_ENTRIES]>() - 1) as u16,
        base: gdt.addr() as u64,
    };
    let idtr = TableRegister {
        limit: (size_of::<[Gate; IDT_ENTRIES]>() - 1) as u16,
        base: idt.addr() as u64,
    };
    // SAFETY: The mapped descriptor tables and TSS are valid and will outlive the loaded registers.
    unsafe { nova_load_descriptor_tables(&raw const gdtr, &raw const idtr) };
}

/// # Safety
/// Run in ring zero with interrupts masked, user segments and RSP0 installed.
/// Supply a valid initial or captured ring-three context. Its task root must
/// already be active and preserve the current kernel stack and context storage.
pub unsafe fn resume_user(context: &UserContext) -> ! {
    // SAFETY: The complete context belongs to the active address space.
    unsafe { nova_resume_user(context) }
}

/// # Safety
/// Call on the CPU that runs user tasks, in ring zero with interrupts
/// masked. Returning user gates must save and restore the legacy FP state.
pub unsafe fn enable_user_floating_point() {
    const CR0_MP_NE: u64 = (1 << 1) | (1 << 5);
    const CR0_EM_TS: u64 = (1 << 2) | (1 << 3);
    const CR4_OSFXSR_OSXMMEXCPT: u64 = (1 << 9) | (1 << 10);
    const CR4_OSXSAVE: u64 = 1 << 18;
    const EFER: u32 = 0xc000_0080;
    const EFER_FFXSR: u32 = 1 << 14;

    // SAFETY: These registers are available in long mode at CPL0. Enable
    // x87 and SSE, and keep AVX and other XSAVE-managed state unavailable.
    unsafe {
        asm!(
            "mov {control}, cr0",
            "and {control}, {cr0_mask}",
            "or {control}, {cr0_bits}",
            "mov cr0, {control}",
            "mov {control}, cr4",
            "and {control}, {cr4_mask}",
            "or {control}, {cr4_bits}",
            "mov cr4, {control}",
            control = out(reg) _,
            cr0_mask = const !(CR0_EM_TS as i32),
            cr0_bits = const CR0_MP_NE,
            cr4_mask = const !(CR4_OSXSAVE as i32),
            cr4_bits = const CR4_OSFXSR_OSXMMEXCPT,
            options(nostack),
        );
    }

    // SAFETY: EFER is available in long mode. If the loader enabled AMD's
    // fast FXSAVE mode, clear it so CPL0 saves and restores every XMM register.
    unsafe {
        asm!(
            "rdmsr",
            "test eax, {fast}",
            "jz 2f",
            "and eax, {mask}",
            "wrmsr",
            "2:",
            in("ecx") EFER,
            out("eax") _,
            out("edx") _,
            fast = const EFER_FFXSR,
            mask = const !EFER_FFXSR,
            options(nostack),
        );
    }
}

/// # Safety
/// Read the task register at ring zero after installing the descriptor tables.
pub unsafe fn task_register() -> u16 {
    let selector: u16;
    // SAFETY: The caller is at ring zero and the task register is initialized.
    unsafe { asm!("str {:x}", out(reg) selector, options(nomem, nostack, preserves_flags)) };
    selector
}

/// # Safety
/// Read privileged control registers only at ring zero in long mode.
pub unsafe fn check_paging_mode() -> Result<(), &'static str> {
    let (cr0, cr4): (u64, u64);
    let efer_low: u32;
    // SAFETY: The caller is in long mode at ring zero; CR0, CR4 and EFER are readable there.
    unsafe {
        asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack, preserves_flags));
        asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags));
        asm!(
            "rdmsr",
            in("ecx") 0xc000_0080u32,
            out("eax") efer_low,
            out("edx") _,
            options(nomem, nostack, preserves_flags)
        );
    }
    // A CR3 reload must invalidate old translations, including any loader aliases.
    const UNSUPPORTED_CR4: u64 = (1 << 7) | (1 << 12) | (1 << 17); // PGE, LA57, PCIDE
    if cr4 & UNSUPPORTED_CR4 != 0 {
        return Err("private paging requires four levels with PGE and PCID disabled");
    }
    if cr0 & (1 << 16) == 0 || efer_low & (1 << 11) == 0 {
        return Err("private paging requires supervisor write protection and NX");
    }
    Ok(())
}

/// Clear CR4.PGE and CR4.PCIDE, which firmware may have set and
/// [`check_paging_mode`] refuses.
///
/// # Safety
/// Call at ring zero in long mode with interrupts masked, before this CPU
/// relies on global or tagged translations.
#[cfg(feature = "hardware")]
pub unsafe fn normalize_paging_mode() {
    const EXTRA: u64 = (1 << 7) | (1 << 17);
    let mut cr4: u64;
    // SAFETY: The caller is at ring zero. Clearing either bit flushes the
    // TLB and changes no mapping.
    unsafe {
        asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags));
        if cr4 & EXTRA != 0 {
            cr4 &= !EXTRA;
            asm!("mov cr4, {}", in(reg) cr4, options(nostack, preserves_flags));
        }
    }
}

/// The base of the loaded GDT, which identifies the CPU: each one loads
/// its own table before it runs kernel work.
pub fn descriptor_table() -> u64 {
    let mut register = TableRegister { limit: 0, base: 0 };
    // SAFETY: SGDT writes ten bytes to this local record. The HAL runs in
    // ring zero, where UMIP does not restrict it.
    unsafe { asm!("sgdt [{}]", in(reg) &raw mut register, options(nostack, preserves_flags)) };
    register.base
}

/// # Safety
/// Read CR3 at ring zero with PCID disabled.
pub unsafe fn active_root() -> u64 {
    let cr3: u64;
    // SAFETY: The caller is at ring zero with PCID disabled.
    unsafe { asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags)) };
    cr3 & !0xfff
}

/// # Safety
/// Run at ring zero with PCID and PGE disabled. The new root must map the
/// active kernel code, stack, descriptor tables and data needed by the caller.
pub unsafe fn switch_root(root: u64) {
    // SAFETY: The caller supplies a valid root with the live kernel mappings.
    unsafe { asm!("mov cr3, {}", in(reg) root, options(nostack, preserves_flags)) };
}

/// # Safety
/// Read CR2 at ring zero immediately after a page fault.
pub unsafe fn fault_address() -> u64 {
    let cr2: u64;
    // SAFETY: The caller is the ring-zero page fault handler.
    unsafe { asm!("mov {}, cr2", out(reg) cr2, options(nomem, nostack, preserves_flags)) };
    cr2
}

/// # Safety
/// The ring-zero caller must supply a valid, aligned four-level root and
/// a 16-byte-aligned stack top. The code and descriptor tables must be
/// mapped in both address spaces, and the stack in the new one: the switch
/// loads RSP and then CR3 without touching memory between them. The caller
/// keeps interrupts masked. The argument must remain valid across the
/// switch. The old stack will not be used again.
pub unsafe fn enter_address_space(
    root: u64,
    stack_top: usize,
    entry: extern "C" fn(u64, *mut ()) -> !,
    argument: *mut (),
) -> ! {
    // SAFETY: The caller ensures the new tables and stack meet the switch ABI.
    unsafe { nova_switch_address_space(root, stack_top, entry, argument) }
}

/// # Safety
/// Run at ring zero in the address space whose page entry was just updated.
/// The linear address must be canonical.
pub unsafe fn invalidate_page(address: u64) {
    // SAFETY: The caller supplies a canonical page in the active address space.
    unsafe { asm!("invlpg [{}]", in(reg) address, options(nostack, preserves_flags)) };
}

/// # Safety
/// Invoke only in a terminal boot test on mapped, read-only kernel text.
pub unsafe fn probe_write_protection(address: u64) {
    // SAFETY: The address is kernel text. If protection fails, write back the original byte.
    unsafe {
        asm!(
            "mov al, byte ptr [{address}]",
            "mov byte ptr [{address}], al",
            address = in(reg) address,
            out("al") _,
            options(nostack, preserves_flags)
        )
    };
}

/// # Safety
/// Invoke only in a terminal boot test to read a canonical kernel address.
pub unsafe fn probe_read(address: u64) {
    // SAFETY: This probe either reads a single byte or enters the installed fatal handler.
    unsafe {
        asm!(
            "mov al, byte ptr [{address}]",
            address = in(reg) address,
            out("al") _,
            options(readonly, nostack, preserves_flags)
        )
    };
}

/// # Safety
/// Invoke only in a terminal test. The target must fault on instruction fetch,
/// or contain a valid instruction that returns using the existing stack.
pub unsafe fn probe_instruction_fetch(address: u64) {
    // SAFETY: The caller supplies the terminal test's return instruction.
    unsafe { nova_probe_instruction_fetch(address) };
}

/// # Safety
/// Use only in a terminal test with the double-fault IST installed. The page
/// immediately below the aligned stack top must be absent from the active root.
pub unsafe fn probe_double_fault(unmapped_stack_top: u64) -> ! {
    // SAFETY: The caller supplies the guard boundary of the test address space.
    unsafe { nova_probe_double_fault(unmapped_stack_top) }
}

/// Return the executing processor's local APIC ID from CPUID.
pub fn local_apic_id() -> Option<u32> {
    use core::arch::x86_64::{__cpuid, __cpuid_count};

    let maximum = __cpuid(0).eax;
    if maximum < 1 {
        return None;
    }
    let features = __cpuid(1);
    if features.edx & (1 << 9) == 0 {
        return None;
    }
    for leaf in [0x1f, 0xb] {
        if maximum >= leaf {
            let topology = __cpuid_count(leaf, 0);
            if topology.ebx & 0xffff != 0 {
                return Some(topology.edx);
            }
        }
    }
    if __cpuid(0x8000_0000).eax >= 0x8000_001e && __cpuid(0x8000_0001).ecx & (1 << 22) != 0 {
        return Some(__cpuid(0x8000_001e).eax);
    }
    Some(features.ebx >> 24)
}

/// Return how many low bits of an x2APIC ID number the hardware threads of
/// one core: the shift of the SMT level of CPUID leaf 0x1F or 0xB, or zero
/// when neither reports one (ADR 0125).
pub fn smt_shift() -> u32 {
    use core::arch::x86_64::{__cpuid, __cpuid_count};

    /// The level type of CPUID leaves 0x1F and 0xB that numbers threads.
    const SMT_LEVEL: u32 = 1;
    let maximum = __cpuid(0).eax;
    for leaf in [0x1f, 0xb] {
        if maximum >= leaf {
            let level = __cpuid_count(leaf, 0);
            if level.ebx & 0xffff != 0 && (level.ecx >> 8) & 0xff == SMT_LEVEL {
                return level.eax & 0x1f;
            }
        }
    }
    0
}

/// Read a cryptographic random word, or fail if RDRAND is unavailable.
pub fn secure_random() -> Option<u64> {
    use core::arch::x86_64::{__cpuid, _rdrand64_step};
    if __cpuid(1).ecx & (1 << 30) == 0 {
        return None;
    }
    let mut value = 0;
    for _ in 0..16 {
        // SAFETY: CPUID verified RDRAND and value is an exclusive local.
        if unsafe { _rdrand64_step(&mut value) } != 0 {
            return Some(value);
        }
    }
    None
}

/// Supply variation for short-lived network identifiers: TCP initial
/// sequence numbers, UDP source ports and DNS query IDs. RDRAND is preferred;
/// the TSC fallback is unpredictable only to an observer without timing data.
pub fn connection_nonce() -> u32 {
    use core::arch::x86_64::{__cpuid, _rdtsc};
    if let Some(value) = secure_random() {
        return value as u32;
    }
    if __cpuid(1).edx & (1 << 4) != 0 {
        // SAFETY: CPUID verified TSC and the kernel is at ring zero.
        let timestamp = unsafe { _rdtsc() };
        return (timestamp as u32).rotate_left(11) ^ (timestamp >> 32) as u32;
    }
    0
}

/// Allow a pending interrupt through without executing another HLT.
///
/// # Safety
/// The caller owns an interrupt-safe ring-zero stack, has IF clear and
/// holds no resource required by an enabled handler.
pub unsafe fn poll_interrupts() {
    // SAFETY: The caller permits delivery after the STI shadow and all
    // enabled gates return with this stack and the original context.
    unsafe { core::arch::asm!("sti", "nop", "pause", "cli", options(nostack)) }
}

/// Halt until the next interrupt, then mask interrupts again. The one
/// instruction shadow of STI delays a pending interrupt until HLT, so an
/// interrupt that arrived before the call still ends the halt.
///
/// # Safety
/// Call at ring zero with interrupts masked. Every unmasked interrupt source
/// must have a gate that returns to ring zero without switching context.
pub unsafe fn wait_for_interrupt() {
    // SAFETY: The caller is at ring zero and its gates return here. Memory
    // is not `nomem`: the handlers that run inside change it.
    unsafe { core::arch::asm!("sti", "hlt", "cli", options(nostack)) }
}
