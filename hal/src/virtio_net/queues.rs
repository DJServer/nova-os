use core::{
    arch::asm,
    hint::spin_loop,
    ptr,
    sync::atomic::{Ordering, fence},
};

use super::Adapter;
use crate::{
    input, output,
    pci::{Function, RootBus},
};

const PAGE: usize = 4096;
const MAX_QUEUE: u16 = 256;
const QUEUE_BYTES: usize = 3 * PAGE;
const DESCRIPTOR_BYTES: usize = 16;
const VIRTIO_HEADER: usize = 10;
const FRAME_OFFSET: usize = 16;
const BUFFER_BYTES: usize = 1536;
const DMA_BYTES: usize = 2 * QUEUE_BYTES + PAGE;
const RX_QUEUE: u16 = 0;
const TX_QUEUE: u16 = 1;
const QUEUE_PFN: u16 = 8;
const QUEUE_SIZE: u16 = 12;
const QUEUE_SELECT: u16 = 14;
const QUEUE_NOTIFY: u16 = 16;
const STATUS: u16 = 18;
const DEVICE_ACKNOWLEDGE: u8 = 1;
const DEVICE_DRIVER: u8 = 2;
const DRIVER_OK: u8 = 4;
const IO_ENABLED: u16 = 1;
const BUS_MASTER: u16 = 1 << 2;
const DISABLE_INTX: u16 = 1 << 10;
const NO_INTERRUPT: u16 = 1;
const DESC_NEXT: u16 = 1;
const DESC_WRITE: u16 = 2;
const POLL_BUDGET: usize = 2_000_000;
const ETHERNET_HEADER: usize = 14;

pub const FRAME_CAPACITY: usize = 1514;
const _: () = assert!(FRAME_OFFSET + FRAME_CAPACITY <= BUFFER_BYTES && 2 * BUFFER_BYTES <= PAGE);

/// Physically contiguous, coherent RAM retained by the kernel for its lifetime.
#[repr(C, align(4096))]
pub struct DmaMemory([u8; DMA_BYTES]);

impl DmaMemory {
    pub const ZEROED: Self = Self([0; DMA_BYTES]);
}

#[derive(Debug)]
pub enum QueueError {
    InvalidDma,
    UnsupportedInterruptMode,
    InactiveIo,
    DeviceReset,
    UnsupportedQueueSize,
    DeviceStart,
    FrameLength,
    InvalidCompletion,
    TransmitTimeout,
}

impl Adapter {
    /// Run an exclusive, polling-only session and reset the device on return.
    ///
    /// # Safety
    /// The caller owns the PCI ports and adapter exclusively on the BSP with
    /// interrupts masked. No driver may have used the adapter since discovery.
    /// The raw pointer and physical address must refer to the same aligned,
    /// coherent, contiguous `DmaMemory` reserved for the life of the kernel.
    /// No other CPU code or device may access that region during the session.
    pub unsafe fn with_queues<T>(
        &self,
        memory: *mut DmaMemory,
        physical: u64,
        operation: impl FnOnce(&mut Queues) -> Result<T, QueueError>,
    ) -> Result<T, QueueError> {
        // SAFETY: The caller provides the exclusive polling and DMA ownership.
        let mut session = unsafe { self.open_queues(memory, physical) }?;
        let result = operation(session.queues());
        session.close()?;
        result
    }

    /// Open a polling session whose rings can survive between trap calls.
    ///
    /// # Safety
    /// The DMA memory is exclusively reserved, coherent and mapped at both
    /// addresses for the life of the kernel. The caller holds exclusive use of
    /// the adapter until the session closes. Access and teardown run only on the
    /// BSP with interrupts masked. Virtio interrupts remain disabled between calls.
    pub unsafe fn open_queues(
        &self,
        memory: *mut DmaMemory,
        physical: u64,
    ) -> Result<QueueSession, QueueError> {
        if physical == 0
            || physical & (PAGE as u64 - 1) != 0
            || physical > (1 << 44) - DMA_BYTES as u64
            || !memory.is_aligned()
            || memory.is_null()
        {
            return Err(QueueError::InvalidDma);
        }
        if self.msix {
            return Err(QueueError::UnsupportedInterruptMode);
        }
        // SAFETY: The caller holds exclusive use of the BSP configuration ports.
        let bus = unsafe { RootBus::open() };
        let command = bus.read(self.address, 4) as u16;
        if command & IO_ENABLED == 0 {
            return Err(QueueError::InactiveIo);
        }
        let quiescent = (command | DISABLE_INTX) & !BUS_MASTER;
        bus.set_command(self.address, quiescent);
        let device = Device { base: self.base };
        device.reset()?;
        // SAFETY: The aligned region is valid and exclusively ours. Reset and
        // disabled bus mastering make all its bytes CPU-owned.
        unsafe { memory.cast::<u8>().write_bytes(0, DMA_BYTES) };
        // SAFETY: Reset disabled both queues and the DMA region is exclusive.
        let queues = match unsafe { Queues::start(&device, memory.cast(), physical) } {
            Ok(queues) => queues,
            Err(error) => {
                device.reset()?;
                bus.set_command(self.address, command);
                return Err(error);
            }
        };
        let session = QueueSession {
            queues,
            address: self.address,
            command: Some(command),
        };
        bus.set_command(self.address, quiescent | BUS_MASTER);
        output(
            self.base + STATUS,
            DEVICE_ACKNOWLEDGE | DEVICE_DRIVER | DRIVER_OK,
        );
        if input(self.base + STATUS) != DEVICE_ACKNOWLEDGE | DEVICE_DRIVER | DRIVER_OK {
            return Err(QueueError::DeviceStart);
        }
        device.notify(RX_QUEUE);
        Ok(session)
    }
}

pub struct QueueSession {
    queues: Queues,
    address: Function,
    command: Option<u16>,
}

impl QueueSession {
    pub fn queues(&mut self) -> &mut Queues {
        &mut self.queues
    }

    pub fn close(mut self) -> Result<(), QueueError> {
        self.shutdown()
    }

    fn shutdown(&mut self) -> Result<(), QueueError> {
        let Some(command) = self.command.take() else {
            return Ok(());
        };
        // SAFETY: The session owns the BSP configuration ports during teardown.
        let bus = unsafe { RootBus::open() };
        bus.set_command(self.address, (command | DISABLE_INTX) & !BUS_MASTER);
        self.queues.device.reset()?;
        bus.set_command(self.address, command);
        Ok(())
    }
}

impl Drop for QueueSession {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

struct Device {
    base: u16,
}

impl Device {
    fn reset(&self) -> Result<(), QueueError> {
        output(self.base + STATUS, 0);
        for _ in 0..POLL_BUDGET {
            if input(self.base + STATUS) == 0 {
                return Ok(());
            }
            spin_loop();
        }
        Err(QueueError::DeviceReset)
    }

    fn write16(&self, offset: u16, value: u16) {
        // SAFETY: base is the active legacy I/O BAR and callers pass 16-bit registers.
        unsafe {
            asm!("out dx, ax", in("dx") self.base + offset, in("ax") value,
                options(nostack, preserves_flags));
        }
    }

    fn write32(&self, offset: u16, value: u32) {
        // SAFETY: base is the active legacy I/O BAR and callers pass 32-bit registers.
        unsafe {
            asm!("out dx, eax", in("dx") self.base + offset, in("eax") value,
                options(nostack, preserves_flags));
        }
    }

    fn queue_size(&self) -> Result<u16, QueueError> {
        let count: u16;
        // SAFETY: QUEUE_SIZE is the 16-bit read-only register in the active BAR.
        unsafe {
            asm!("in ax, dx", in("dx") self.base + QUEUE_SIZE, out("ax") count,
                options(nostack, preserves_flags));
        }
        if !(2..=MAX_QUEUE).contains(&count) || !count.is_power_of_two() {
            return Err(QueueError::UnsupportedQueueSize);
        }
        Ok(count)
    }

    fn notify(&self, index: u16) {
        fence(Ordering::SeqCst);
        self.write16(QUEUE_NOTIFY, index);
    }
}

pub struct Queues {
    device: Device,
    rx: Ring,
    tx: Ring,
}

impl Queues {
    /// # Safety
    /// The contiguous DMA reservation is zeroed and exclusively CPU-owned, and
    /// bus mastering is disabled until both rings and features are configured.
    unsafe fn start(device: &Device, memory: *mut u8, physical: u64) -> Result<Self, QueueError> {
        output(device.base + STATUS, DEVICE_ACKNOWLEDGE);
        output(device.base + STATUS, DEVICE_ACKNOWLEDGE | DEVICE_DRIVER);
        // No mergeable buffers, offloads, event index or arbitrary layout.
        device.write32(4, 0);
        // SAFETY: The two queue and buffer spans are disjoint and fit in memory.
        let (mut rx, tx) = unsafe {
            (
                Ring::configure(device, memory, physical, RX_QUEUE)?,
                Ring::configure(device, memory, physical, TX_QUEUE)?,
            )
        };
        rx.publish();
        Ok(Self {
            device: Device { base: device.base },
            rx,
            tx,
        })
    }

    pub fn transmit(&mut self, frame: &[u8]) -> Result<(), QueueError> {
        if !(ETHERNET_HEADER..=FRAME_CAPACITY).contains(&frame.len()) {
            return Err(QueueError::FrameLength);
        }
        let ring = &mut self.tx;
        if ring.published != ring.consumed {
            return Err(QueueError::InvalidCompletion);
        }
        // SAFETY: TX is CPU-owned until publication. The frame and its zero
        // header fit in the two non-overlapping descriptor buffers.
        unsafe {
            ptr::copy_nonoverlapping(frame.as_ptr(), ring.buffer.add(FRAME_OFFSET), frame.len());
            ring.descriptors
                .add(24)
                .cast::<u32>()
                .write_volatile(frame.len() as u32);
        }
        ring.publish();
        self.device.notify(TX_QUEUE);
        for _ in 0..POLL_BUDGET {
            // Legacy transmit completions may report a nonzero used length.
            if ring.complete()?.is_some() {
                return Ok(());
            }
            spin_loop();
        }
        Err(QueueError::TransmitTimeout)
    }

    pub fn receive(
        &mut self,
        frame: &mut [u8; FRAME_CAPACITY],
    ) -> Result<Option<usize>, QueueError> {
        let ring = &mut self.rx;
        let Some(length) = ring.complete()? else {
            return Ok(None);
        };
        let length = length
            .checked_sub(VIRTIO_HEADER)
            .ok_or(QueueError::FrameLength)?;
        if !(ETHERNET_HEADER..=FRAME_CAPACITY).contains(&length) {
            return Err(QueueError::FrameLength);
        }
        // SAFETY: The consumed descriptor returned ownership of its buffer.
        // The validated packet length fits in both allocations.
        unsafe {
            ptr::copy_nonoverlapping(ring.buffer.add(FRAME_OFFSET), frame.as_mut_ptr(), length);
        }
        ring.publish();
        self.device.notify(RX_QUEUE);
        Ok(Some(length))
    }
}

struct Ring {
    descriptors: *mut u8,
    available: *mut u16,
    used: *const u8,
    buffer: *mut u8,
    count: u16,
    published: u16,
    consumed: u16,
}

impl Ring {
    /// # Safety
    /// index is RX_QUEUE or TX_QUEUE. memory covers the zeroed DMA reservation
    /// with the supplied physical base, and the device cannot access it yet.
    unsafe fn configure(
        device: &Device,
        memory: *mut u8,
        physical: u64,
        index: u16,
    ) -> Result<Self, QueueError> {
        device.write16(QUEUE_SELECT, index);
        let count = device.queue_size()?;
        let queue_offset = usize::from(index) * QUEUE_BYTES;
        let buffer_offset = 2 * QUEUE_BYTES + usize::from(index) * BUFFER_BYTES;
        let descriptor_end = usize::from(count) * DESCRIPTOR_BYTES;
        let available_end = descriptor_end + 2 * (3 + usize::from(count));
        let used_offset = available_end.next_multiple_of(PAGE);
        let target = physical + buffer_offset as u64;
        let flags = if index == RX_QUEUE { DESC_WRITE } else { 0 };
        // SAFETY: The supported count bounds the ring to three pages. All
        // typed fields are naturally aligned within the zeroed DMA region.
        let (descriptors, available, used, buffer) = unsafe {
            let descriptors = memory.add(queue_offset);
            let available = descriptors.add(descriptor_end).cast::<u16>();
            let used = descriptors.add(used_offset);
            let buffer = memory.add(buffer_offset);
            descriptors.cast::<u64>().write_volatile(target);
            descriptors
                .add(8)
                .cast::<u32>()
                .write_volatile(VIRTIO_HEADER as u32);
            descriptors
                .add(12)
                .cast::<u16>()
                .write_volatile(flags | DESC_NEXT);
            descriptors.add(14).cast::<u16>().write_volatile(1);
            descriptors
                .add(16)
                .cast::<u64>()
                .write_volatile(target + FRAME_OFFSET as u64);
            descriptors
                .add(24)
                .cast::<u32>()
                .write_volatile(FRAME_CAPACITY as u32);
            descriptors.add(28).cast::<u16>().write_volatile(flags);
            available.write_volatile(NO_INTERRUPT);
            (descriptors, available, used, buffer)
        };
        fence(Ordering::SeqCst);
        device.write32(
            QUEUE_PFN,
            ((physical + queue_offset as u64) / PAGE as u64) as u32,
        );
        Ok(Self {
            descriptors,
            available,
            used,
            buffer,
            count,
            published: 0,
            consumed: 0,
        })
    }

    fn publish(&mut self) {
        let slot = usize::from(self.published % self.count);
        // SAFETY: Only the driver writes the available ring. Slot is within
        // the queue, and there is one outstanding descriptor chain at most.
        unsafe {
            self.available.add(2 + slot).write_volatile(0);
            fence(Ordering::Release);
            self.published = self.published.wrapping_add(1);
            self.available.add(1).write_volatile(self.published);
        }
    }

    fn complete(&mut self) -> Result<Option<usize>, QueueError> {
        // SAFETY: The used index is aligned and the device publishes it with DMA.
        let index = unsafe { self.used.add(2).cast::<u16>().read_volatile() };
        if index == self.consumed {
            return Ok(None);
        }
        if index != self.published || index != self.consumed.wrapping_add(1) {
            return Err(QueueError::InvalidCompletion);
        }
        fence(Ordering::Acquire);
        let offset = 4 + 8 * usize::from(self.consumed % self.count);
        // SAFETY: Once the acquired used index advances, these aligned fields
        // belong to the completed entry. The modulo keeps the slot in bounds.
        let (id, length) = unsafe {
            let entry = self.used.add(offset).cast::<u32>();
            (entry.read_volatile(), entry.add(1).read_volatile())
        };
        if id != 0 {
            return Err(QueueError::InvalidCompletion);
        }
        self.consumed = index;
        Ok(Some(length as usize))
    }
}
