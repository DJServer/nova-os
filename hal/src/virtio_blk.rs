use core::{
    arch::asm,
    fmt,
    hint::spin_loop,
    ptr,
    sync::atomic::{Ordering, fence},
};

use nova_abi::storage::{
    SECTOR_BYTES, Sector,
    block::{BlockDevice, Error},
    virtio::{self, DMA_BYTES, DmaAddress, Layout, Operation, Request},
};

use crate::{
    input, output,
    pci::{Function, RootBus},
};

const TRANSITIONAL_ID: u32 = 0x1001_1af4;
const MODERN_ID: u32 = 0x1042_1af4;
const IO_ENABLED: u16 = 1;
const BUS_MASTER: u16 = 1 << 2;
const DISABLE_INTX: u16 = 1 << 10;

const FEATURES: u16 = 0;
const DRIVER_FEATURES: u16 = 4;
const QUEUE_PFN: u16 = 8;
const QUEUE_SIZE: u16 = 12;
const QUEUE_SELECT: u16 = 14;
const QUEUE_NOTIFY: u16 = 16;
const STATUS: u16 = 18;
const CONFIG: u16 = 20;
const ACKNOWLEDGE: u8 = 1;
const DRIVER: u8 = 2;
const DRIVER_OK: u8 = 4;
const FAILED: u8 = 128;
const READY: u8 = ACKNOWLEDGE | DRIVER | DRIVER_OK;
const NO_INTERRUPT: u16 = 1;
const POLL_BUDGET: usize = 2_000_000;

#[repr(C, align(4096))]
pub struct DmaMemory([u8; DMA_BYTES]);

impl DmaMemory {
    pub const ZEROED: Self = Self([0; DMA_BYTES]);
}

#[derive(Debug)]
pub enum InitError {
    Ambiguous,
    UnsupportedTransport,
    InactiveIo,
    InvalidIoBar,
    InvalidDma,
    Reset,
    Features,
    QueueSize,
    Capacity,
    Start,
}

pub struct Disk {
    address: Function,
    io: Ports,
    quiescent: u16,
    memory: *mut u8,
    dma: DmaAddress,
    layout: Layout,
    capacity: u64,
    read_only: bool,
    consumed: u16,
    failed: bool,
}

impl Disk {
    /// Discover and initialize the single legacy-interface Virtio block device.
    ///
    /// # Safety
    /// The BSP owns PCI configuration and the device, with interrupts masked.
    /// The physical address and pointer must describe the same coherent,
    /// contiguous DMA region, reserved and mapped for the kernel's lifetime.
    /// All access stays on the BSP and no other driver may use those resources.
    pub unsafe fn probe(
        memory: *mut DmaMemory,
        physical: Option<u64>,
    ) -> Result<Option<Self>, InitError> {
        // SAFETY: Exclusive PCI mechanism 1 ownership is supplied by the caller.
        let bus = unsafe { RootBus::open() };
        let mut devices = bus
            .functions()
            .filter(|&(_, identity)| matches!(identity, TRANSITIONAL_ID | MODERN_ID));
        let Some((address, identity)) = devices.next() else {
            return Ok(None);
        };
        if devices.next().is_some() {
            return Err(InitError::Ambiguous);
        }
        let header = bus.read(address, 0x0c);
        let command = bus.read(address, 4);
        if identity != TRANSITIONAL_ID
            || bus.read(address, 8) as u8 != 0
            || (header >> 16) & 0x7f != 0
            || bus.msix_enabled(address, command) != Some(false)
        {
            return Err(InitError::UnsupportedTransport);
        }
        if command as u16 & IO_ENABLED == 0 {
            return Err(InitError::InactiveIo);
        }
        let bar = bus.read(address, 0x10);
        let base = u16::try_from(bar & !3).map_err(|_| InitError::InvalidIoBar)?;
        if bar & 3 != 1 || base == 0 || base.checked_add(CONFIG + 7).is_none() {
            return Err(InitError::InvalidIoBar);
        }
        let Some(dma) = physical.and_then(DmaAddress::new) else {
            return Err(InitError::InvalidDma);
        };
        if memory.is_null() || !memory.is_aligned() {
            return Err(InitError::InvalidDma);
        }

        let quiescent = (command as u16 | DISABLE_INTX) & !BUS_MASTER;
        bus.set_command(address, quiescent);
        let io = Ports(base);
        io.reset()?;
        let memory = memory.cast::<u8>();
        // SAFETY: PCI bus mastering is disabled and reset cleared the queue.
        // The caller supplies the whole reserved, aligned DMA region.
        unsafe { memory.write_bytes(0, DMA_BYTES) };
        let configure = || {
            io.status(ACKNOWLEDGE);
            io.status(ACKNOWLEDGE | DRIVER);
            let features =
                virtio::features(io.read32(FEATURES)).map_err(|_| InitError::Features)?;
            let read_only = features & virtio::READ_ONLY != 0;
            io.write32(DRIVER_FEATURES, features);
            io.write16(QUEUE_SELECT, 0);
            let layout = Layout::new(io.read16(QUEUE_SIZE)).ok_or(InitError::QueueSize)?;
            let capacity = io.capacity()?;
            // SAFETY: Bus mastering is disabled and layout bounds and aligns the flags.
            unsafe {
                memory
                    .add(layout.available)
                    .cast::<u16>()
                    .write_volatile(NO_INTERRUPT)
            };
            fence(Ordering::SeqCst);
            io.write32(QUEUE_PFN, dma.pfn());
            bus.set_command(address, quiescent | BUS_MASTER);
            io.status(READY);
            if input(base + STATUS) != READY {
                return Err(InitError::Start);
            }
            Ok(Self {
                address,
                io,
                quiescent,
                memory,
                dma,
                layout,
                capacity,
                read_only,
                consumed: 0,
                failed: false,
            })
        };
        match configure() {
            Ok(disk) => Ok(Some(disk)),
            Err(error) => {
                bus.set_command(address, quiescent);
                let _ = io.reset();
                Err(error)
            }
        }
    }

    pub fn address(&self) -> impl fmt::Display {
        self.address
    }

    pub fn capacity(&self) -> u64 {
        self.capacity
    }

    pub fn read_only(&self) -> bool {
        self.read_only
    }

    fn submit(&mut self, operation: Operation, buffer: Option<&Sector>) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Device);
        }
        let request = Request::new(operation, self.capacity, self.dma)?;
        // SAFETY: No request is outstanding. The checked DMA layout separates
        // the aligned descriptors, ring entries, header, bounce sector and status.
        unsafe {
            ptr::copy_nonoverlapping(request.header.as_ptr(), self.memory.add(virtio::HEADER), 16);
            let data = self.memory.add(virtio::DATA);
            if let Some(buffer) = buffer {
                ptr::copy_nonoverlapping(buffer.as_ptr(), data, SECTOR_BYTES);
            } else if matches!(operation, Operation::Read(_)) {
                data.write_bytes(0, SECTOR_BYTES);
            }
            self.memory.add(virtio::STATUS).write_volatile(u8::MAX);
            let descriptors = self.memory.cast::<virtio::Descriptor>();
            for (index, descriptor) in request.descriptors.into_iter().enumerate() {
                descriptors.add(index).write_volatile(descriptor);
            }
            self.memory
                .add(self.layout.available_slot(self.consumed))
                .cast::<u16>()
                .write_volatile(0);
            fence(Ordering::Release);
            self.memory
                .add(self.layout.available + 2)
                .cast::<u16>()
                .write_volatile(self.consumed.wrapping_add(1));
        }
        fence(Ordering::SeqCst);
        self.io.write16(QUEUE_NOTIFY, 0);
        #[cfg(feature = "benchmark")]
        let _poll = crate::metrics::Timer::new(crate::metrics::POLL);

        #[cfg(feature = "storage-progress")]
        if crate::progress::EXPIRE.swap(false, Ordering::SeqCst) {
            // Real submitted request. Withhold completion observation for
            // one entire poll budget, then use the normal stop path.
            let _window = crate::progress::Window::new(&crate::progress::DURING_TIMEOUT);
            for _ in 0..POLL_BUDGET {
                spin_loop();
            }
            return self.stop(Error::Timeout);
        }
        for _ in 0..POLL_BUDGET {
            // SAFETY: The checked queue layout aligns the device-written used index.
            let used = unsafe {
                self.memory
                    .add(self.layout.used + 2)
                    .cast::<u16>()
                    .read_volatile()
            };
            match virtio::completion_pending(self.consumed, used) {
                Ok(true) => spin_loop(),
                Ok(false) => return self.finish(operation, used),
                Err(error) => return self.stop(error),
            }
        }
        self.stop(Error::Timeout)
    }

    fn finish(&mut self, operation: Operation, used: u16) -> Result<(), Error> {
        fence(Ordering::Acquire);
        // SAFETY: The device just released this used slot and its status byte.
        // The layout constrains the slot even if the reported head is invalid,
        // and each aligned eight-byte element holds the head id and length.
        let (id, written, status) = unsafe {
            let element = self.memory.add(self.layout.used_slot(self.consumed));
            let id = element.cast::<u32>().read_volatile();
            let written = element.add(4).cast::<u32>().read_volatile();
            let status = self.memory.add(virtio::STATUS).read_volatile();
            (id, written, status)
        };
        // A short completion would return the zeroed bounce sector as data.
        if id != 0 || status > 2 || written < operation.written_bytes() {
            return self.stop(Error::Device);
        }
        self.consumed = used;
        match status {
            0 => Ok(()),
            _ => Err(Error::Device),
        }
    }

    fn stop(&mut self, reason: Error) -> Result<(), Error> {
        self.failed = true;
        // SAFETY: The driver still owns PCI configuration on the BSP.
        let bus = unsafe { RootBus::open() };
        bus.set_command(self.address, self.quiescent);
        self.io.status(READY | FAILED);
        Err(reason)
    }
}

impl BlockDevice for Disk {
    fn read(&mut self, sector: u64) -> Result<Sector, Error> {
        self.submit(Operation::Read(sector), None)?;
        let mut bytes = [0; SECTOR_BYTES];
        // SAFETY: A valid completion returned the whole bounce buffer to the
        // driver. Its mapped bytes do not overlap the local destination.
        unsafe {
            ptr::copy_nonoverlapping(
                self.memory.add(virtio::DATA),
                bytes.as_mut_ptr(),
                SECTOR_BYTES,
            );
        }
        Ok(bytes)
    }

    fn write(&mut self, sector: u64, data: &Sector) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::Device);
        }
        self.submit(Operation::Write(sector), Some(data))?;
        self.submit(Operation::Flush, None)
    }
}

#[derive(Clone, Copy)]
struct Ports(u16);

impl Ports {
    fn status(self, value: u8) {
        output(self.0 + STATUS, value);
    }

    fn reset(self) -> Result<(), InitError> {
        self.status(0);
        for _ in 0..POLL_BUDGET {
            if input(self.0 + STATUS) == 0 {
                return Ok(());
            }
            spin_loop();
        }
        Err(InitError::Reset)
    }

    fn capacity(self) -> Result<u64, InitError> {
        // Read split config registers as a stable pair. A hot-resize feature
        // is not exposed, and the driver retains this boot-time bound.
        for _ in 0..16 {
            let high = self.read32(CONFIG + 4);
            let low = self.read32(CONFIG);
            if high == self.read32(CONFIG + 4) {
                let capacity = (u64::from(high) << 32) | u64::from(low);
                if capacity != 0 {
                    return Ok(capacity);
                }
                break;
            }
        }
        Err(InitError::Capacity)
    }

    fn read16(self, offset: u16) -> u16 {
        let value;
        // SAFETY: The active legacy BAR comprises this 16-bit queue register.
        unsafe {
            asm!("in ax, dx", in("dx") self.0 + offset, out("ax") value,
                options(nomem, nostack, preserves_flags));
        }
        value
    }

    fn read32(self, offset: u16) -> u32 {
        let value;
        // SAFETY: The active legacy BAR comprises this 32-bit register.
        unsafe {
            asm!("in eax, dx", in("dx") self.0 + offset, out("eax") value,
                options(nomem, nostack, preserves_flags));
        }
        value
    }

    fn write16(self, offset: u16, value: u16) {
        // SAFETY: This is a writable 16-bit register in the owned legacy BAR.
        unsafe {
            asm!("out dx, ax", in("dx") self.0 + offset, in("ax") value,
                options(nostack, preserves_flags));
        }
    }

    fn write32(self, offset: u16, value: u32) {
        // SAFETY: This is a writable 32-bit register in the owned legacy BAR.
        unsafe {
            asm!("out dx, eax", in("dx") self.0 + offset, in("eax") value,
                options(nostack, preserves_flags));
        }
    }
}
