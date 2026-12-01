use core::{arch::asm, mem::size_of};

core::arch::global_asm!(include_str!("x86.S"));

const KERNEL_CODE: u16 = 0x08;
const EXCEPTION_COUNT: usize = 32;

// Preset the accessed bits so the CPU can use the GDT on a read-only page.
static GDT: [u64; 3] = [0, 0x00af9b00_0000ffff, 0x00cf9300_0000ffff];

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

    fn for_handler(address: u64) -> Self {
        Self {
            offset_low: address as u16,
            selector: KERNEL_CODE,
            ist: 0,
            attributes: 0x8e, // Present, ring zero interrupt gate.
            offset_middle: (address >> 16) as u16,
            offset_high: (address >> 32) as u32,
            reserved: 0,
        }
    }
}

static mut IDT: [Gate; EXCEPTION_COUNT] = [Gate::EMPTY; EXCEPTION_COUNT];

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
}

/// # Safety
/// Invoke once on the bootstrap CPU at ring zero with interrupts masked.
/// Keep the GDT, IDT and exception entry code mapped after switching tables.
pub unsafe fn install_exception_tables() {
    let idt = (&raw mut IDT).cast::<Gate>();
    // SAFETY: The assembly table contains one valid code address for every exception vector.
    for (vector, stub) in unsafe { &nova_exception_stubs }.iter().enumerate() {
        // SAFETY: Only the bootstrap CPU can initialize the IDT, and it has not been loaded yet.
        unsafe {
            idt.add(vector)
                .write(Gate::for_handler(*stub as usize as u64))
        };
    }
    let gdtr = TableRegister {
        limit: (size_of::<[u64; 3]>() - 1) as u16,
        base: (&raw const GDT).addr() as u64,
    };
    let idtr = TableRegister {
        limit: (size_of::<[Gate; EXCEPTION_COUNT]>() - 1) as u16,
        base: idt.addr() as u64,
    };
    // SAFETY: Both descriptor tables reside in the mapped kernel image; the CPU copies the registers.
    unsafe { nova_load_descriptor_tables(&raw const gdtr, &raw const idtr) };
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

/// # Safety
/// Read CR3 at ring zero with PCID disabled.
pub unsafe fn active_root() -> u64 {
    let cr3: u64;
    // SAFETY: The caller is at ring zero with PCID disabled.
    unsafe { asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags)) };
    cr3 & !0xfff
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
/// a 16-byte-aligned stack top. The code, stack and descriptor tables must
/// be mapped in both address spaces. The argument must remain valid across
/// the switch. The old stack will not be used again.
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
